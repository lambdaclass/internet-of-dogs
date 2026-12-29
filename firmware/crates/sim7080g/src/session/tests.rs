//! Port-adapter tests: the adapters over the simulated SIM7080G, alone and
//! driven by the real `tracker_core::run_wake_cycle`.

use std::string::{String, ToString};
use std::vec::Vec;

use embassy_futures::block_on;
use tracker_core::cycle::{FlushStatus, GnssOutcome};
use tracker_core::sim::{FixedBattery, RamQueue, SimClock};
use tracker_core::{
    BatteryPercent, Coordinates, DeviceConfig, RtcState, TrackingMode, UnixTime, WakePorts,
    run_wake_cycle,
};

use super::*;
use crate::encode_telemetry_batch_json;
use crate::http::{MAX_HTTP_BODY_BYTES, SHREAD_CHUNK_BYTES, TlsConfig};
use crate::sim::{
    Hang, NO_FIX_CGNSINF, SIM_TRANSCRIPT_CAPACITY, SimBody, SimConfig, SimControl, SimModem,
    SimReply, SimUart, sim_image_byte,
};

type Slot<'a> = RefCell<ModemSlot<SimUart<'a>, SimControl<'a>>>;

const DEVICE: [u8; 16] = [
    0x5e, 0x7a, 0x3c, 0x10, 0x9b, 0x2d, 0x4f, 0x61, 0x8a, 0x07, 0xc4, 0x3e, 0x52, 0xd1, 0x96, 0x0f,
];
const DEVICE_TEXT: &str = "5e7a3c10-9b2d-4f61-8a07-c43e52d1960f";

const ENDPOINT: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.internet-of-dogs.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: "ca.pem",
    },
    bearer_token: Some("ptk_0123456789abcdef"),
};

fn settings() -> SessionSettings<'static> {
    SessionSettings::new(DEVICE, ENDPOINT, CellularConfig::new("iot.test"))
}

fn slot<'a>(sim: &'a SimModem<'a>) -> Slot<'a> {
    RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())))
}

fn state(slot: &Slot<'_>) -> Option<StateKind> {
    slot.try_borrow().ok().and_then(|slot| slot.state())
}

fn transcript(sim: &SimModem) -> String {
    let mut buf = [0_u8; SIM_TRANSCRIPT_CAPACITY];
    let len = sim.transcript(&mut buf);
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

fn config_json(version: u32, mode: &str) -> String {
    std::format!(
        r#"{{"device_id":"{DEVICE_TEXT}","config_version":{version},"tracking_mode":"{mode}","normal_interval_s":300,"live_interval_s":30,"eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,"gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}}"#
    )
}

/// A `201` batch answer with `rows` echoed telemetry rows before the config.
fn created(rows: usize, config: &str) -> String {
    let row = std::format!(
        r#"{{"device_id":"{DEVICE_TEXT}","recorded_at":"2026-12-14T14:30:00Z","received_at":"2026-12-14T14:30:01.204Z","latitude":-34.6037,"longitude":-58.3816,"altitude_m":25.5,"accuracy_m":4.5,"speed_mps":1.25,"battery_pct":87,"signal_rssi":null}}"#
    );
    let rows: Vec<String> = (0..rows).map(|_| row.clone()).collect();
    std::format!(
        r#"{{"accepted":{n},"duplicates":0,"telemetry":[{}],"geofence_status":[],"alerts_triggered":[],"config":{config}}}"#,
        rows.join(","),
        n = rows.len()
    )
}

fn fix(secs: u32) -> TelemetryFix {
    TelemetryFix::new(
        Coordinates::from_microdegrees(-34_603_700, -58_381_600).unwrap(),
        UnixTime::from_secs(secs),
    )
    .with_altitude_m(25.5)
    .unwrap()
    .with_accuracy_m(4.5)
    .unwrap()
    .with_speed_mps(1.25)
    .unwrap()
    .with_battery(BatteryPercent::new(87).unwrap())
    .with_signal_rssi_dbm(-85)
}

#[test]
fn fix_then_upload_then_graceful_power_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let (mut gnss, mut uplink) = (&session, &session);
    let config = config_json(2, "live");
    assert!(sim.set_http_response(201, created(1, &config).as_bytes()));

    let fix = block_on(gnss.acquire_fix(30)).unwrap();
    assert_eq!(state(&slot), Some(StateKind::Idle), "GNSS stopped, RF free");
    assert!(!sim.snapshot().antenna && !sim.snapshot().gnss_on);

    let response = block_on(uplink.upload(&[fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(response.fixes_sent, Some(1));
    let update = response.config_update.unwrap();
    assert_eq!(update.config_version, 2);
    assert_eq!(update.tracking_mode, TrackingMode::Live);
    assert_eq!(update.device_id, DEVICE);
    assert_eq!(state(&slot), Some(StateKind::CellularActive));

    // The body on the wire is exactly the batch encoding of the fix, with
    // the attach's signal strength (`+CSQ: 20` -> -73 dBm) stamped on it:
    // a GNSS fix has none of its own.
    assert_eq!(fix.signal_rssi_dbm(), None);
    assert_eq!(
        session.stats().last_attach.and_then(|info| info.rssi_dbm),
        Some(-73)
    );
    let mut expected = [0_u8; SAFE_BATCH_BODY_BYTES];
    let (len, packed) =
        encode_telemetry_batch_json(&DEVICE, &[fix.with_signal_rssi_dbm(-73)], &mut expected)
            .unwrap();
    assert_eq!(packed, 1);
    let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
    let sent_len = sim.last_body(&mut sent);
    assert_eq!(&sent[..sent_len], &expected[..len]);
    let log = transcript(&sim);
    assert!(
        log.contains("AT+SHREQ=\"/api/v1/telemetry/batch\",3"),
        "{log}"
    );
    let gnss_off = log.find("AT+CGNSPWR=0").unwrap();
    let attach = log.find("AT+CNACT=0,1").unwrap();
    assert!(gnss_off < attach, "GNSS released before LTE attaches");

    let report = block_on(session.power_off()).unwrap();
    assert!(report.graceful && report.rails_off);
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert!(!sim.snapshot().dc3);
    let stats = session.stats();
    assert_eq!(
        (
            stats.power_ons,
            stats.gnss_sessions,
            stats.attaches,
            stats.requests
        ),
        (1, 1, 1, 1)
    );
    assert_eq!(stats.last_status, Some(201));
    assert_eq!(stats.last_config_error, None);
}

#[test]
fn gnss_then_upload_hands_the_rf_front_end_over_with_cfun() {
    let sim = SimModem::new(SimConfig {
        // A SIM that takes 1.5 s to come back after `AT+CFUN=1`.
        sim_reinit_ms: 1_500,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let (mut gnss, mut uplink) = (&session, &session);
    assert!(sim.set_http_response(201, created(1, &config_json(2, "live")).as_bytes()));

    let fix = block_on(gnss.acquire_fix(30)).unwrap();
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert_eq!(sim.snapshot().cfun, 0, "cellular RF stays off until needed");

    let response = block_on(uplink.upload(&[fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(session.stats().last_status, Some(201));
    assert_eq!(state(&slot), Some(StateKind::CellularActive));
    assert_eq!(sim.snapshot().cfun, 1);
    let stats = sim.stats();
    assert_eq!(stats.starved_gnss_polls, 0, "GNSS never ran beside LTE");
    assert_eq!(stats.antenna_on_with_cellular_rf, 0);

    // The whole handover, in order.
    let log = transcript(&sim);
    let mut from = 0;
    for command in [
        "AT+CFUN=0",
        "AT+CGNSPWR=1",
        "AT+CGNSINF",
        "AT+CGNSPWR=0",
        "AT+CFUN=1",
        "AT+CPIN?",
        "AT+CEREG?",
        "AT+CNACT=0,1",
        "AT+SHCONN",
        "AT+SHREQ=\"/api/v1/telemetry/batch\",3",
    ] {
        let at = log[from..]
            .find(command)
            .unwrap_or_else(|| panic!("{command} missing after byte {from} of\n{log}"));
        from += at + command.len();
    }
    assert_eq!(log.matches("AT+CFUN=").count(), 2, "{log}");
    assert_eq!(
        log.matches("AT+CPIN?").count(),
        3,
        "busy, not ready, ready:\n{log}"
    );

    let report = block_on(session.power_off()).unwrap();
    assert!(report.graceful && report.rails_off);
}

#[test]
fn multi_kilobyte_responses_are_read_in_chunks() {
    let sim = SimModem::new(SimConfig {
        max_read_chunk: 7,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let body = created(16, &config_json(3, "eco"));
    assert!(body.len() > 4 * SHREAD_CHUNK, "{}", body.len());
    assert!(sim.set_http_response(201, body.as_bytes()));

    let response = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
    assert_eq!(response.config_update.map(|c| c.config_version), Some(3));
    let stats = session.stats();
    assert_eq!(
        usize::from(stats.last_reads),
        body.len().div_ceil(SHREAD_CHUNK)
    );
    let log = transcript(&sim);
    assert!(log.contains("AT+SHREAD=0,512"), "{log}");
    assert!(log.contains("AT+SHREAD=512,512"), "{log}");
}

const SHREAD_CHUNK: usize = crate::http::SHREAD_CHUNK_BYTES;

#[test]
fn reading_stops_once_the_root_object_closes() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    // The config comes first, then kilobytes the extractor does not need...
    // except that the root only closes at the end, so instead pad *after*
    // the root object: the modem reports the full length.
    let mut body = std::format!(r#"{{"config":{}}}"#, config_json(4, "normal")).into_bytes();
    body.extend(core::iter::repeat_n(b' ', 3 * SHREAD_CHUNK));
    assert!(sim.set_http_response(201, &body));
    let response = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
    assert_eq!(response.config_update.map(|c| c.config_version), Some(4));
    assert_eq!(
        session.stats().last_reads,
        1,
        "no chunk after the root closed"
    );
}

#[test]
fn conflict_answers_are_duplicates_with_a_config() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let body = std::format!(
        r#"{{"error":"All telemetry points in batch have already been received","accepted":0,"duplicates":2,"config":{}}}"#,
        config_json(2, "live")
    );
    assert!(sim.set_http_response(409, body.as_bytes()));
    let response = block_on((&session).upload(&[fix(1), fix(2)])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::DuplicateAccepted);
    assert_eq!(response.fixes_sent, Some(2));
    assert_eq!(response.config_update.map(|c| c.config_version), Some(2));
}

#[test]
fn rejections_skip_the_body() {
    for (status, outcome) in [
        (401, UploadOutcome::AuthOrDeviceRejected),
        (403, UploadOutcome::AuthOrDeviceRejected),
        (400, UploadOutcome::MalformedRejected),
        (503, UploadOutcome::TransientFailure),
    ] {
        let sim = SimModem::new(SimConfig::DEFAULT);
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings());
        assert!(sim.set_http_response(status, br#"{"error":"Invalid device token"}"#));
        let response = block_on((&session).upload(&[fix(1)])).unwrap();
        assert_eq!(response.outcome, outcome, "{status}");
        assert_eq!(response.config_update, None);
        assert!(!sim.transcript_contains("AT+SHREAD"), "{status}");
        assert_eq!(session.stats().last_config_error, None);
    }
}

#[test]
fn an_unusable_config_is_recorded_but_not_fatal() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    assert!(sim.set_http_response(201, br#"{"accepted":1,"duplicates":0}"#));
    let response = block_on((&session).upload(&[fix(1)])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(response.config_update, None);
    assert_eq!(
        session.stats().last_config_error,
        Some(ConfigParseError::NotFound)
    );
}

#[test]
fn batches_are_packed_by_bytes() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let fixes: Vec<_> = (0..8).map(|i| fix(1_797_258_600 + i)).collect();
    let response = block_on((&session).upload(&fixes)).unwrap();
    assert_eq!(
        response.fixes_sent,
        Some(5),
        "five full GNSS fixes per 960 B"
    );
    let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
    let len = sim.last_body(&mut sent);
    assert!(len <= SAFE_BATCH_BODY_BYTES);
    assert_eq!(
        <&ModemSession<'_, SimUart<'_>, SimControl<'_>> as TelemetryUplink>::MAX_BATCH_FIXES,
        tracker_core::cycle::MAX_BATCH_FIXES
    );
}

#[test]
fn a_dropped_pdp_context_is_reestablished_on_the_next_upload() {
    let sim = SimModem::new(SimConfig {
        drop_pdp_on_request: true,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut uplink = &session;
    assert_eq!(
        block_on(uplink.upload(&[fix(1)])),
        Err(SessionError::Modem(ModemError::PdpDeactivated))
    );
    assert_eq!(state(&slot), Some(StateKind::CellularActive));
    sim.configure(|config| config.drop_pdp_on_request = false);
    let response = block_on(uplink.upload(&[fix(1)])).unwrap();
    assert!(response.outcome.is_ack());
    assert_eq!(session.stats().attaches, 2);
    assert_eq!(session.stats().last_error, Some(ModemError::PdpDeactivated));
}

#[test]
fn no_fix_leaves_the_modem_idle_with_the_antenna_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    assert!(sim.set_gnss_report(NO_FIX_CGNSINF));
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let result = block_on((&session).acquire_fix(10));
    assert!(matches!(
        result,
        Err(SessionError::Modem(ModemError::NoFix { .. }))
    ));
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert!(!sim.snapshot().antenna);
}

#[test]
fn a_dead_modem_is_parked_powered_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    sim.set_hang(Hang::Forever);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    assert!(block_on((&session).acquire_fix(10)).is_err());
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert!(block_on((&session).upload(&[fix(1)])).is_err());
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert!(!sim.snapshot().dc3, "rails cut");
    let report = block_on(session.power_off()).unwrap();
    assert!(report.rails_off);
}

#[test]
fn power_off_from_gnss_or_cellular() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let idle = block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap();
    let gnss = block_on(idle.start_gnss()).unwrap();
    let gnss_slot = RefCell::new(ModemSlot::Gnss(gnss));
    let session = ModemSession::new(&gnss_slot, settings());
    let report = block_on(session.power_off()).unwrap();
    assert!(report.graceful && report.rails_off);
    assert!(!sim.snapshot().antenna);

    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    block_on((&session).upload(&[fix(1)])).unwrap();
    let report = block_on(session.power_off()).unwrap();
    assert!(report.graceful && report.rails_off);
    assert!(!sim.snapshot().pdp_active);
}

#[test]
fn an_unavailable_slot_is_an_error_not_a_panic() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let lost: Slot<'_> = RefCell::new(ModemSlot::InUse);
    let session = ModemSession::new(&lost, settings());
    assert_eq!(
        block_on((&session).acquire_fix(10)),
        Err(SessionError::Unavailable)
    );
    assert_eq!(
        block_on((&session).upload(&[fix(1)])),
        Err(SessionError::Unavailable)
    );
    assert_eq!(
        block_on(session.power_off()),
        Err(SessionError::Unavailable)
    );

    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let borrowed = slot.borrow();
    assert_eq!(
        block_on((&session).upload(&[fix(1)])),
        Err(SessionError::Unavailable)
    );
    drop(borrowed);
    assert_eq!(state(&slot), Some(StateKind::PoweredOff), "untouched");
    assert_eq!(sim.stats().boots, 0);
}

#[test]
fn an_empty_batch_is_refused_before_any_io() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    assert_eq!(
        block_on((&session).upload(&[])),
        Err(SessionError::Encode(ModemError::InvalidArgument("fixes")))
    );
    assert_eq!(sim.stats().commands, 0);
    assert_eq!(sim.stats().dc3_on_events, 0, "never powered on for nothing");
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert_eq!(session.stats(), SessionStats::default());
}

/// The `"signal_rssi"` of every point in the last body the modem sent, in
/// order (`None`: the member is absent).
fn sent_rssi(sim: &SimModem) -> Vec<Option<i16>> {
    let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
    let len = sim.last_body(&mut sent);
    let body = core::str::from_utf8(&sent[..len]).unwrap();
    let points = body.split_once("\"points\":[").unwrap().1;
    // Without the envelope's `cell`, whose neighbors are objects too.
    let points = points.split_once("}]").unwrap().0;
    points
        .split("},{")
        .map(|point| {
            point.split_once("\"signal_rssi\":").map(|(_, rest)| {
                let digits = rest.split(|c: char| c != '-' && !c.is_ascii_digit());
                digits.into_iter().next().unwrap().parse().unwrap()
            })
        })
        .collect()
}

#[test]
fn uploads_stamp_the_attach_signal_on_fixes_without_one() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    assert_eq!(gnss_fix.signal_rssi_dbm(), None);
    // An older fix queued with its own reading keeps it.
    let batch = [fix(1_797_258_600), gnss_fix];
    assert_eq!(batch[0].signal_rssi_dbm(), Some(-85));

    let response = block_on((&session).upload(&batch)).unwrap();
    assert_eq!(response.fixes_sent, Some(2));
    assert_eq!(sent_rssi(&sim), [Some(-85), Some(-73)]);
    let mut expected = [0_u8; SAFE_BATCH_BODY_BYTES];
    let stamped = [batch[0], gnss_fix.with_signal_rssi_dbm(-73)];
    let (len, _) = encode_telemetry_batch_json(&DEVICE, &stamped, &mut expected).unwrap();
    let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
    let sent_len = sim.last_body(&mut sent);
    assert_eq!(&sent[..sent_len], &expected[..len]);
    // Read once, after the PDP context came up, and not again for the POST.
    let log = transcript(&sim);
    assert_eq!(log.matches("AT+CSQ").count(), 1, "{log}");
    assert!(log.find("AT+CNACT=0,1").unwrap() < log.find("AT+CSQ").unwrap());
    assert!(log.find("AT+CSQ").unwrap() < log.find("AT+SHCONN").unwrap());

    // The next request on the same data session reuses the reading.
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_rssi(&sim), [Some(-73)]);
    assert_eq!(transcript(&sim).matches("AT+CSQ").count(), 1);
}

#[test]
fn the_session_helper_only_fills_a_missing_signal() {
    let bare = fix(1).with_signal_rssi_dbm(-85);
    assert_eq!(with_session_rssi(bare, Some(-73)), bare);
    assert_eq!(with_session_rssi(bare, None), bare);
    let gnss = TelemetryFix::new(bare.coordinates(), bare.recorded_at());
    assert_eq!(
        with_session_rssi(gnss, Some(-73)).signal_rssi_dbm(),
        Some(-73)
    );
    assert_eq!(with_session_rssi(gnss, None), gnss);
}

#[test]
fn an_unknown_attach_signal_is_read_again_once_the_http_session_is_open() {
    // The attach asks twice and gets `99,99` both times; the uplink asks a
    // third time after `AT+SHCONN`, stamps the answer on the body it then
    // encodes, and keeps it for later requests.
    let sim = SimModem::new(SimConfig {
        csq: 23,
        csq_unknown_polls: 2,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    let response = block_on((&session).upload(&[gnss_fix])).unwrap();
    assert!(response.outcome.is_ack());
    assert_eq!(response.fixes_sent, Some(1));
    assert_eq!(sent_rssi(&sim), [Some(-67)]);
    let log = transcript(&sim);
    assert_eq!(log.matches("AT+CSQ").count(), 3, "{log}");
    let (before_connect, connected) = log.split_once("AT+SHCONN").unwrap();
    assert_eq!(before_connect.matches("AT+CSQ").count(), 2, "{log}");
    assert!(
        connected.find("AT+CSQ").unwrap() < connected.find("AT+SHBOD").unwrap(),
        "{log}"
    );
    assert_eq!(session.stats().last_attach.unwrap().rssi_dbm, Some(-67));

    // The next request of the same attach knows it, and asks nothing.
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_rssi(&sim), [Some(-67)]);
    assert_eq!(transcript(&sim).matches("AT+CSQ").count(), 3);
}

#[test]
fn a_late_signal_read_that_fails_does_not_fail_the_upload() {
    for reply in [SimReply::Error, SimReply::Silent, SimReply::Answer("+CSQ:")] {
        let faults = [("AT+CSQ", reply)];
        let sim = SimModem::new(SimConfig {
            faults: &faults,
            ..SimConfig::DEFAULT
        });
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings());
        let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
        let response = block_on((&session).upload(&[gnss_fix])).unwrap();
        assert_eq!(response.outcome, UploadOutcome::Accepted, "{reply:?}");
        assert_eq!(sent_rssi(&sim), [None], "{reply:?}");
        assert!(!sim.snapshot().http_connected, "{reply:?}");
    }
}

#[test]
fn an_unknown_signal_is_left_out_and_does_not_fail_the_upload() {
    let sim = SimModem::new(SimConfig {
        csq_unknown_polls: u32::MAX,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    let older = fix(1_797_258_600);
    let response = block_on((&session).upload(&[older, gnss_fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(response.fixes_sent, Some(2));
    assert_eq!(sent_rssi(&sim), [Some(-85), None]);
    assert_eq!(session.stats().last_attach.unwrap().rssi_dbm, None);
}

// Serving cell ---------------------------------------------------------------------

/// `AT+CENG?` with the serving cell alone; the identity is synthetic.
const CENG_SERVING: &[&str] = &[
    "1,1,1,LTE CAT-M1",
    r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255""#,
];
/// `AT+CENG?` of the same cell with one neighbor.
const CENG_ONE_NEIGHBOR: &[&str] = &[
    "1,1,2,LTE CAT-M1",
    r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255""#,
    r#"1,"9260,70,-108,-72,-22,-14""#,
];
/// `AT+CENG?` of the same cell with two neighbors.
const CENG_TWO_NEIGHBORS: &[&str] = &[
    "1,1,3,LTE CAT-M1",
    r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255""#,
    r#"1,"9260,70,-108,-72,-22,-14""#,
    r#"2,"2175,301,255,255,255,255""#,
];
/// `AT+CPSI?` of the same serving cell.
const CPSI: &str =
    "LTE CAT-M1,Online,722-07,0x3039,1000001,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11";
/// `"cell"` of that serving cell, up to where `neighbors` would follow.
const SERVING_MEMBER: &str = "],\"cell\":{\"rat\":\"lte_cat_m\",\"mcc\":722,\"mnc\":7,\
     \"tac\":12345,\"cell_id\":1000001,\"pci\":69,\"earfcn\":9260,\"rsrp\":-103,\"rsrq\":-20,\
     \"rssi\":-67,\"sinr\":-11";

/// The last request body the modem sent.
fn sent_body(sim: &SimModem) -> String {
    let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
    let len = sim.last_body(&mut sent);
    String::from_utf8(sent[..len].to_vec()).unwrap()
}

#[test]
fn uploads_carry_the_serving_cell_and_its_neighbors() {
    let sim = SimModem::new(SimConfig {
        cell_ceng: Some(CENG_TWO_NEIGHBORS),
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    assert_eq!(session.stats().last_cell, None);
    let response = block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(response.fixes_sent, Some(1));

    let member = std::format!(
        "{SERVING_MEMBER},\"neighbors\":[{{\"earfcn\":9260,\"pci\":70,\"rsrp\":-108,\
         \"rsrq\":-22,\"rssi\":-72,\"sinr\":-14}},{{\"earfcn\":2175,\"pci\":301}}]}}}}"
    );
    let body = sent_body(&sim);
    assert!(body.ends_with(&member), "{body}");
    assert_eq!(sent_rssi(&sim), [Some(-73)], "AT+CSQ, not the cell's RSSI");
    assert!(!sim.snapshot().engineering_mode, "off again");

    // Read once, after the attach and before the HTTP session, and used for
    // every request of that attach.
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert!(sent_body(&sim).ends_with(&member));
    let log = transcript(&sim);
    assert_eq!(log.matches("AT+CENG?").count(), 1, "{log}");
    assert!(!log.contains("AT+CPSI?"), "{log}");
    let at = |command: &str| log.find(command).unwrap();
    assert!(at("AT+CNACT=0,1") < at("AT+CENG=1,1"), "{log}");
    assert!(at("AT+CENG=0") < at("AT+SHCONN"), "{log}");

    // The statistics are for logs: no identity in them, nor in `Debug`.
    let cell = session.stats().last_cell.unwrap();
    assert_eq!(cell.to_string(), "lte_cat_m rsrp=-103 neighbors=2");
    let debug = std::format!("{session:?}");
    assert!(
        !debug.contains("12345") && !debug.contains("1000001"),
        "{debug}"
    );
}

#[test]
fn the_cell_comes_from_cpsi_when_engineering_mode_has_none() {
    // `ERROR` to every `AT+CENG`, and a report without service.
    let faults: [&'static [(&'static str, SimReply)]; 2] = [&[("AT+CENG", SimReply::Error)], &[]];
    for faults in faults {
        let sim = SimModem::new(SimConfig {
            cell_cpsi: Some(CPSI),
            faults,
            ..SimConfig::DEFAULT
        });
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings());
        let response = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
        assert_eq!(response.outcome, UploadOutcome::Accepted);
        let body = sent_body(&sim);
        assert!(
            body.ends_with(&std::format!("{SERVING_MEMBER}}}}}")),
            "{body}"
        );
        assert_eq!(transcript(&sim).matches("AT+CPSI?").count(), 1);
    }
}

#[test]
fn without_a_cell_the_body_is_the_plain_batch() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let fix = fix(1_797_258_600);
    let response = block_on((&session).upload(&[fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    let mut expected = [0_u8; SAFE_BATCH_BODY_BYTES];
    let (len, _) = encode_telemetry_batch_json(&DEVICE, &[fix], &mut expected).unwrap();
    assert_eq!(sent_body(&sim).as_bytes(), &expected[..len]);
    assert_eq!(session.stats().last_cell, None);
    // Known signal: only the cell is asked again.
    let log = transcript(&sim);
    assert_eq!(log.matches("AT+CSQ").count(), 1, "{log}");
    assert_eq!(log.matches("AT+CENG?").count(), 2, "{log}");
}

#[test]
fn an_unknown_cell_is_read_again_once_the_http_session_is_open() {
    let sim = SimModem::new(SimConfig {
        cell_ceng: Some(CENG_TWO_NEIGHBORS),
        cell_unknown_polls: 1,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    for _ in 0..2 {
        block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
        assert!(sent_body(&sim).contains(SERVING_MEMBER));
    }
    let log = transcript(&sim);
    assert_eq!(log.matches("AT+CENG?").count(), 2, "kept afterwards: {log}");
    let (before_connect, connected) = log.split_once("AT+SHCONN").unwrap();
    assert_eq!(before_connect.matches("AT+CENG?").count(), 1, "{log}");
    assert!(
        connected.find("AT+CENG=0").unwrap() < connected.find("AT+SHBOD").unwrap(),
        "{log}"
    );
    assert!(session.stats().last_cell.is_some());
}

#[test]
fn the_cell_rssi_stands_in_for_a_signal_that_stays_unknown() {
    // `+CSQ: 99,99` throughout, `+CENG` right from the start: the bench.
    let sim = SimModem::new(SimConfig {
        csq_unknown_polls: u32::MAX,
        cell_ceng: Some(CENG_TWO_NEIGHBORS),
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    // One fix keeps its own reading.
    block_on((&session).upload(&[fix(1_797_258_600), gnss_fix])).unwrap();
    assert_eq!(sent_rssi(&sim), [Some(-85), Some(-67)]);
    // `AT+CSQ` had its late chance, and is still reported as unknown.
    let log = transcript(&sim);
    let (_, connected) = log.split_once("AT+SHCONN").unwrap();
    assert_eq!(connected.matches("AT+CSQ").count(), 1, "{log}");
    assert_eq!(session.stats().last_attach.unwrap().rssi_dbm, None);

    // A late `AT+CSQ` answer wins over the cell.
    let sim = SimModem::new(SimConfig {
        csq: 18,
        csq_unknown_polls: 2,
        cell_ceng: Some(CENG_TWO_NEIGHBORS),
        ..SimConfig::DEFAULT
    });
    let slot = self::slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_rssi(&sim), [Some(-77)]);
}

#[test]
fn a_cell_is_forgotten_when_the_modem_detaches() {
    let sim = SimModem::new(SimConfig {
        cell_ceng: Some(CENG_TWO_NEIGHBORS),
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let upload = || block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();

    upload();
    assert!(session.cell.get().is_some());
    block_on(session.park_idle()).unwrap();
    assert_eq!(session.cell.get(), None, "parked");
    upload();
    assert_eq!(
        transcript(&sim).matches("AT+CENG?").count(),
        2,
        "read again"
    );
    block_on(session.power_off()).unwrap();
    assert_eq!(session.cell.get(), None, "powered off");
    assert!(session.stats().last_cell.is_some(), "for the wake's log");

    // A download detaches by itself.
    let mut sink = Download::default();
    block_on(session.http_get_stream(FIRMWARE_PATH, 4_096, &mut sink)).unwrap();
    assert_eq!(session.cell.get(), None, "after a download");
}

#[test]
fn a_failing_cell_read_never_fails_the_upload() {
    for reply in [
        SimReply::Error,
        SimReply::Silent,
        SimReply::Answer("+CENG: garbage"),
    ] {
        let faults: &'static [(&'static str, SimReply)] = std::boxed::Box::leak(
            std::vec![("AT+CENG", reply), ("AT+CPSI", reply)].into_boxed_slice(),
        );
        let sim = SimModem::new(SimConfig {
            faults,
            ..SimConfig::DEFAULT
        });
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings());
        let response = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
        assert_eq!(response.outcome, UploadOutcome::Accepted, "{reply:?}");
        assert!(!sent_body(&sim).contains("cell"), "{reply:?}");
        assert_eq!(session.stats().hard_resets, 0, "{reply:?}");
    }
}

/// The commands from the PDP activation on.
fn since_attach(sim: &SimModem) -> Vec<String> {
    let log = transcript(sim);
    let start = log.find("AT+CNACT=0,1").unwrap();
    log[start..].lines().map(ToString::to_string).collect()
}

#[test]
fn without_a_neighbor_wait_the_at_sequence_is_pinned() {
    // The fleet's sequence, command by command: one attach, two requests.
    // The neighbors that would come later are not waited for.
    let sim = SimModem::new(SimConfig {
        cell_ceng: Some(CENG_SERVING),
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    for _ in 0..2 {
        block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
    }
    block_on(session.park_idle()).unwrap();

    let request = [
        "AT+SHDISC",
        "AT+SHCONF=\"URL\",\"https://api.internet-of-dogs.test\"",
        "AT+SHCONF=\"BODYLEN\",1024",
        "AT+SHCONF=\"HEADERLEN\",350",
        "AT+CSSLCFG=\"sslversion\",1,3",
        "AT+CSSLCFG=\"sni\",1,\"api.internet-of-dogs.test\"",
        "AT+SHSSL=1,\"ca.pem\"",
        "AT+SHCONN",
        "AT+SHCHEAD",
        "AT+SHAHEAD=\"Content-Type\",\"application/json\"",
        "AT+SHAHEAD=\"Authorization\",\"Bearer ptk_0123456789abcdef\"",
        "AT+SHBOD=377,10000",
        "AT+SHREQ=\"/api/v1/telemetry/batch\",3",
        "AT+SHREAD=0,19",
        "AT+SHDISC",
    ];
    let attach = [
        "AT+CNACT=0,1",
        "AT+CSQ",
        "AT+CENG=1,1",
        "AT+CENG?",
        "AT+CENG=0",
    ];
    let detach = ["AT+SHDISC", "AT+CNACT=0,0"];
    let expected = [&attach[..], &request, &request, &detach].concat();
    assert_eq!(since_attach(&sim), expected);
}

// Waiting for neighbor cells ---------------------------------------------------------

/// [`settings`] with the wait of the board's `ceng-neighbor-wait` feature.
fn settings_with_neighbor_wait() -> SessionSettings<'static> {
    SessionSettings {
        ceng_neighbor_wait_ms: 30_000,
        ..settings()
    }
}

/// The neighbors as an indoor bench saw them, counted from `AT+CENG=1,1`:
/// none at first, one from 12 s, two from 28 s. Registered at once, so the
/// virtual clock only moves with the wait.
const RAMP: SimConfig<'static> = SimConfig {
    registration_polls: 0,
    cell_ceng: Some(CENG_SERVING),
    cell_ceng_later: &[(12_000, CENG_ONE_NEIGHBOR), (28_000, CENG_TWO_NEIGHBORS)],
    ..SimConfig::DEFAULT
};

/// [`SimConfig::faults`].
type Faults = &'static [(&'static str, SimReply<'static>)];

/// How many neighbors the last request body names (`None`: no cell in it).
fn sent_neighbors(sim: &SimModem) -> Option<usize> {
    let body = sent_body(sim);
    let (_, cell) = body.split_once("\"cell\":")?;
    let neighbors = cell.split_once("\"neighbors\":");
    Some(neighbors.map_or(0, |(_, list)| list.matches("\"pci\":").count()))
}

#[test]
fn a_neighbor_wait_uploads_the_neighbors_that_show_up_late() {
    let sim = SimModem::new(RAMP);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings_with_neighbor_wait());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    let before_ms = sim.snapshot().now_ms;
    let response = block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(response.fixes_sent, Some(1));

    let member = std::format!(
        "{SERVING_MEMBER},\"neighbors\":[{{\"earfcn\":9260,\"pci\":70,\"rsrp\":-108,\
         \"rsrq\":-22,\"rssi\":-72,\"sinr\":-14}},{{\"earfcn\":2175,\"pci\":301}}]}}}}"
    );
    let body = sent_body(&sim);
    assert!(body.ends_with(&member), "{body}");
    assert_eq!(sent_rssi(&sim), [Some(-73)]);
    assert_eq!(session.stats().last_cell.unwrap().neighbors, 2);
    // It ends with the second neighbor, not with the budget.
    let waited_ms = sim.snapshot().now_ms - before_ms;
    assert!((28_000..30_000).contains(&waited_ms), "{waited_ms}");

    // Engineering mode is on from the attach to the last poll, across
    // `AT+SHCONN`, and off before the body is sent.
    let log = since_attach(&sim);
    let cell: Vec<&str> = log
        .iter()
        .map(String::as_str)
        .filter(|line| {
            ["AT+CENG", "AT+CPSI", "AT+SHCONN", "AT+SHBOD"]
                .iter()
                .any(|command| line.starts_with(command))
        })
        .collect();
    assert_eq!(cell[..2], ["AT+CENG=1,1", "AT+SHCONN"]);
    // 0, 2, .. 28 s.
    assert_eq!(cell[2..17], ["AT+CENG?"; 15]);
    assert_eq!(cell[17], "AT+CENG=0");
    assert!(cell[18].starts_with("AT+SHBOD="), "{cell:?}");
    assert_eq!(cell.len(), 19, "{cell:?}");
    assert!(!sim.snapshot().engineering_mode);

    // The next request of the attach has them already.
    let before_ms = sim.snapshot().now_ms;
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert!(sent_body(&sim).ends_with(&member));
    assert_eq!(sim.snapshot().now_ms, before_ms);
    // A new attach waits again.
    block_on(session.park_idle()).unwrap();
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_neighbors(&sim), Some(2));
    assert!(sim.snapshot().now_ms - before_ms >= 28_000);
}

#[test]
fn enough_neighbors_at_once_cost_no_wait() {
    let sim = SimModem::new(SimConfig {
        cell_ceng: Some(CENG_TWO_NEIGHBORS),
        cell_ceng_later: &[],
        ..RAMP
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings_with_neighbor_wait());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    let before_ms = sim.snapshot().now_ms;
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_neighbors(&sim), Some(2));
    assert_eq!(sim.snapshot().now_ms, before_ms);
}

#[test]
fn the_neighbor_wait_ends_with_its_budget_and_keeps_the_richest_answer() {
    // One neighbor, which is gone again from 20 s on.
    let sim = SimModem::new(SimConfig {
        cell_ceng_later: &[(12_000, CENG_ONE_NEIGHBOR), (20_000, CENG_SERVING)],
        ..RAMP
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings_with_neighbor_wait());
    let gnss_fix = block_on((&session).acquire_fix(30)).unwrap();
    let before_ms = sim.snapshot().now_ms;
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_neighbors(&sim), Some(1));
    assert_eq!(sim.snapshot().now_ms - before_ms, 30_000);
    assert_eq!(transcript(&sim).matches("AT+CENG?").count(), 16);
    assert!(!sim.snapshot().engineering_mode);

    // Too few neighbors is an answer too: the attach is not asked again.
    block_on((&session).upload(&[gnss_fix])).unwrap();
    assert_eq!(sent_neighbors(&sim), Some(1));
    assert_eq!(sim.snapshot().now_ms - before_ms, 30_000);
}

#[test]
fn a_wake_with_a_backlog_waits_for_neighbors_once() {
    // The wake ceiling (300 s) has no room for one wait per request. Neither
    // a lone serving cell nor no cell at all may bring the wait back.
    for cell_ceng in [Some(CENG_SERVING), None] {
        let sim = SimModem::new(SimConfig {
            cell_ceng,
            ..SimConfig::DEFAULT
        });
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings_with_neighbor_wait());
        let mut queue = RamQueue::<8>::new();
        for i in 0..8 {
            queue.insert(fix(1_797_250_000 + i));
        }
        let (mut pending, mut requests) = (queue.fixes().to_vec(), 0);
        let before_ms = sim.snapshot().now_ms;
        while !pending.is_empty() {
            let batch = &pending[..pending.len().min(CYCLE_MAX_BATCH_FIXES)];
            let response = block_on((&session).upload(batch)).unwrap();
            pending.drain(..response.fixes_sent.unwrap());
            requests += 1;
        }
        assert!(requests >= 2, "{requests}");
        assert_eq!(session.stats().attaches, 1);
        let waited_ms = sim.snapshot().now_ms - before_ms;
        assert!((30_000..40_000).contains(&waited_ms), "{waited_ms}");
    }
}

#[test]
fn a_failing_cell_read_ends_the_neighbor_wait_not_the_upload() {
    // (fault, AT+CENG? asked, neighbors sent)
    let cases: [(Faults, usize, Option<usize>); 4] = [
        // No engineering mode: the plain read, then `AT+CPSI?`, no wait.
        (&[("AT+CENG=1,1", SimReply::Error)], 0, Some(0)),
        // Silent: not asked any further.
        (&[("AT+CENG?", SimReply::Silent)], 1, None),
        // Refused or garbled: asked until the budget ends.
        (&[("AT+CENG?", SimReply::Error)], 16, Some(0)),
        (&[("AT+CENG?", SimReply::LongLine)], 16, Some(0)),
    ];
    for (faults, asked, neighbors) in cases {
        let sim = SimModem::new(SimConfig {
            cell_cpsi: Some(CPSI),
            faults,
            ..RAMP
        });
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings_with_neighbor_wait());
        let response = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
        assert_eq!(response.outcome, UploadOutcome::Accepted, "{faults:?}");
        assert_eq!(sent_neighbors(&sim), neighbors, "{faults:?}");
        let log = transcript(&sim);
        assert_eq!(log.matches("AT+CENG?").count(), asked, "{log}");
        assert_eq!(session.stats().hard_resets, 0, "{faults:?}");
        assert!(!sim.snapshot().engineering_mode, "{faults:?}");
    }
}

#[test]
fn a_lost_session_ends_the_neighbor_wait_at_once() {
    // The network drops the PDP context, and the body is refused with it; or
    // the modem switches itself off.
    let cases: [(Faults, ModemError); 2] = [
        (
            &[
                ("AT+CENG?", SimReply::Answer("+APP PDP: 0,DEACTIVE")),
                ("AT+SHBOD", SimReply::Error),
            ],
            ModemError::PdpDeactivated,
        ),
        (
            &[("AT+CENG?", SimReply::PowerDown)],
            ModemError::PoweredDown,
        ),
    ];
    for (faults, expected) in cases {
        let sim = SimModem::new(SimConfig { faults, ..RAMP });
        let slot = slot(&sim);
        let session = ModemSession::new(&slot, settings_with_neighbor_wait());
        let error = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap_err();
        assert_eq!(error, SessionError::Modem(expected));
        let log = transcript(&sim);
        assert_eq!(log.matches("AT+CENG?").count(), 1, "{log}");
        // The next wake starts over, waits and gets through.
        sim.configure(|config| config.faults = &[]);
        assert!(block_on(session.power_off()).unwrap().rails_off);
        let response = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap();
        assert_eq!(response.outcome, UploadOutcome::Accepted, "{expected}");
        assert_eq!(sent_neighbors(&sim), Some(2), "{expected}");
        assert_eq!(session.stats().attaches, 2, "{expected}");
        assert!(!sim.snapshot().engineering_mode, "{expected}");
    }
}

#[test]
fn engineering_mode_never_outlives_a_failed_session_or_the_attach() {
    // The HTTP session does not open: the wait is never reached.
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+SHCONN", SimReply::Error)],
        ..RAMP
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings_with_neighbor_wait());
    let error = block_on((&session).upload(&[fix(1_797_258_600)])).unwrap_err();
    assert_eq!(error, SessionError::Modem(ModemError::CommandFailed));
    assert_eq!(state(&slot), Some(StateKind::CellularActive));
    assert!(!sim.snapshot().engineering_mode);
    let log = since_attach(&sim);
    assert!(log.ends_with(&["AT+SHDISC".into(), "AT+CENG=0".into()]));
    assert!(!log.contains(&"AT+CENG?".into()), "{log:?}");

    // A download reads no cell: the detach switches the mode off.
    let sim = SimModem::new(RAMP);
    let slot = self::slot(&sim);
    let session = ModemSession::new(&slot, settings_with_neighbor_wait());
    let mut sink = Download::default();
    block_on(session.http_get_stream(FIRMWARE_PATH, 4_096, &mut sink)).unwrap();
    assert_eq!(state(&slot), Some(StateKind::Idle));
    let log = since_attach(&sim);
    assert_eq!(log.iter().filter(|line| *line == "AT+CENG=0").count(), 1);
    assert!(!sim.snapshot().engineering_mode);
}

#[test]
fn park_idle_detaches_but_keeps_the_modem_powered_for_a_hot_start() {
    // The engine reports the stalled `+CGNSXTRA: -2`, as on the real modem.
    let sim = SimModem::new(SimConfig {
        xtra_stalled: true,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let config = config_json(2, "live");
    assert!(sim.set_http_response(201, created(1, &config).as_bytes()));
    let (mut gnss, mut uplink) = (&session, &session);

    let fix = block_on(gnss.acquire_fix(30)).unwrap();
    block_on(uplink.upload(&[fix])).unwrap();
    assert_eq!(state(&slot), Some(StateKind::CellularActive));

    sim.clear_transcript();
    block_on(session.park_idle()).unwrap();
    assert_eq!(state(&slot), Some(StateKind::Idle));
    let snapshot = sim.snapshot();
    assert!(snapshot.dc3 && snapshot.running, "DC3 stays on");
    assert!(!snapshot.antenna && !snapshot.gnss_on, "BLDO2 off");
    assert!(!snapshot.pdp_active && !snapshot.http_connected, "detached");
    let log = transcript(&sim);
    assert!(
        log.contains("AT+SHDISC") && log.contains("AT+CNACT=0,0"),
        "{log}"
    );
    assert!(!log.contains("AT+CPOWD"), "{log}");

    // Parking an idle modem again costs nothing.
    let commands = sim.stats().commands;
    block_on(session.park_idle()).unwrap();
    assert_eq!(sim.stats().commands, commands);
    assert_eq!(state(&slot), Some(StateKind::Idle));

    // The next cycle: fix and upload without powering the modem on again.
    let fix = block_on(gnss.acquire_fix(30)).unwrap();
    let response = block_on(uplink.upload(&[fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert_eq!(sent_rssi(&sim), [Some(-73)]);
    let stats = session.stats();
    assert_eq!(
        (
            stats.power_ons,
            stats.gnss_sessions,
            stats.attaches,
            stats.requests,
            stats.hard_resets
        ),
        (1, 2, 2, 2, 0)
    );
    let sim_stats = sim.stats();
    assert_eq!((sim_stats.boots, sim_stats.dc3_on_events), (1, 1));
    assert_eq!(sim_stats.dc3_off_events, 0);
    assert_eq!(sim_stats.starved_gnss_polls, 0);
    // Only the first cycle cold-started: the second kept the ephemeris.
    assert_eq!(sim_stats.gnss_cold_starts, 1);
    assert!(!transcript(&sim).contains("AT+CGNSXTRA"));

    let report = block_on(session.power_off()).unwrap();
    assert!(report.graceful && report.rails_off);
}

#[test]
fn park_idle_never_powers_an_off_modem_on() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    block_on(session.park_idle()).unwrap();
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert_eq!(sim.stats().commands, 0);
    assert_eq!(sim.stats().dc3_on_events, 0);
    assert_eq!(session.stats().power_ons, 0);
}

#[test]
fn park_idle_recovers_a_modem_that_will_not_detach() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    block_on((&session).upload(&[fix(1)])).unwrap();
    // The modem refuses to deactivate the context: the soft level of the
    // recovery ladder answers, so the modem is parked Idle with no power
    // cycle (its best-effort `AT+CNACT=0,0` is refused again, so the
    // context may still be up in the modem).
    sim.configure(|config| config.faults = &[("AT+CNACT=0,0", SimReply::Error)]);
    assert_eq!(block_on(session.park_idle()), Ok(()));
    sim.configure(|config| config.faults = &[]);
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert!(sim.snapshot().dc3);
    assert_eq!(session.stats().hard_resets, 0);
    assert_eq!((sim.stats().boots, sim.stats().dc3_off_events), (1, 0));

    // The next cycle's GNSS start turns cellular RF off (dropping any
    // context), and its upload attaches afresh: still no power cycle.
    let fix = block_on((&session).acquire_fix(30)).unwrap();
    assert!(!sim.snapshot().pdp_active);
    assert!(
        block_on((&session).upload(&[fix]))
            .unwrap()
            .outcome
            .is_ack()
    );
    assert_eq!(session.stats().power_ons, 1);
    let report = block_on(session.power_off()).unwrap();
    assert!(report.graceful && report.rails_off);
}

#[test]
fn park_idle_reports_an_unavailable_slot() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let borrowed = slot.borrow();
    assert_eq!(
        block_on(session.park_idle()),
        Err(SessionError::Unavailable)
    );
    drop(borrowed);
    assert_eq!(sim.stats().commands, 0);
}

const CA_PEM: &[u8] =
    b"-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ2E=\n-----END CERTIFICATE-----\n";

#[test]
fn a_ca_certificate_is_provisioned_and_the_modem_left_idle() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Ok(())
    );
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert_eq!(sim.stats().cert_bytes, CA_PEM.len());
    assert_eq!(session.stats().power_ons, 1);
    assert_eq!(session.stats().hard_resets, 0);
    let log = transcript(&sim);
    for command in [
        "AT+CFSINIT",
        &std::format!("AT+CFSWFILE=3,\"ca.pem\",0,{},10000", CA_PEM.len()),
        "AT+CFSTERM",
        "AT+CSSLCFG=\"convert\",2,\"ca.pem\"",
    ] {
        assert!(log.contains(command), "{command} missing from\n{log}");
    }

    // The wake cycle then runs on the same, already powered, modem.
    let response = block_on((&session).upload(&[fix(1)])).unwrap();
    assert!(response.outcome.is_ack());
    assert_eq!(session.stats().power_ons, 1);
}

#[test]
fn a_ca_upload_detaches_an_active_data_session_first() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    block_on((&session).upload(&[fix(1)])).unwrap();
    assert_eq!(state(&slot), Some(StateKind::CellularActive));
    sim.clear_transcript();
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Ok(())
    );
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert!(!sim.snapshot().pdp_active);
    let log = transcript(&sim);
    let detach = log.find("AT+CNACT=0,0").expect("PDP context closed");
    let write = log.find("AT+CFSINIT").expect("file system opened");
    assert!(detach < write, "Idle is reached before the upload:\n{log}");

    // And from GNSS: the engine is stopped first.
    let sim = SimModem::new(SimConfig::DEFAULT);
    let idle = block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap();
    let gnss = block_on(idle.start_gnss()).unwrap();
    let gnss_slot = RefCell::new(ModemSlot::Gnss(gnss));
    let session = ModemSession::new(&gnss_slot, settings());
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Ok(())
    );
    assert_eq!(state(&gnss_slot), Some(StateKind::Idle));
    assert!(!sim.snapshot().antenna);
}

#[test]
fn bad_ca_input_is_refused_without_any_at_traffic() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let name_error = Err(SessionError::Modem(ModemError::InvalidArgument(
        "ca_cert_name",
    )));
    let long_name = "c".repeat(33);
    for name in [
        "",
        "ca pem",
        "../ca.pem",
        "ca\".pem",
        "ca.pem\r",
        &long_name,
    ] {
        assert_eq!(
            block_on(session.provision_ca_cert(name, CA_PEM)),
            name_error,
            "{name:?}"
        );
    }
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", b"")),
        Err(SessionError::Modem(ModemError::InvalidArgument("pem")))
    );
    let huge = std::vec![b'A'; MAX_CA_CERT_BYTES + 1];
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", &huge)),
        Err(SessionError::Modem(ModemError::BodyTooLarge {
            len: MAX_CA_CERT_BYTES + 1,
            max: MAX_CA_CERT_BYTES,
        }))
    );
    assert_eq!(sim.stats().commands, 0);
    assert_eq!(sim.stats().boots, 0);
    assert_eq!(state(&slot), Some(StateKind::PoweredOff), "never woken");
    assert_eq!(
        session.stats().last_error,
        Some(ModemError::BodyTooLarge {
            len: MAX_CA_CERT_BYTES + 1,
            max: MAX_CA_CERT_BYTES,
        })
    );
}

#[test]
fn a_failed_ca_upload_recovers_the_modem_to_idle() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CFSWFILE", SimReply::Error)],
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Err(SessionError::Modem(ModemError::CommandFailed))
    );
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert!(
        transcript(&sim).contains("AT+CFSTERM"),
        "file system closed"
    );
    assert_eq!(session.stats().hard_resets, 0, "a soft recovery sufficed");
    assert_eq!(session.stats().last_error, Some(ModemError::CommandFailed));

    // The fault cleared, the next attempt succeeds on the same modem.
    sim.configure(|config| config.faults = &[]);
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Ok(())
    );
    assert_eq!(sim.stats().cert_bytes, CA_PEM.len());
    assert_eq!(session.stats().power_ons, 1);
}

#[test]
fn a_modem_hung_during_the_ca_upload_is_power_cycled() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    assert!(block_on((&session).acquire_fix(10)).is_ok());
    assert_eq!(state(&slot), Some(StateKind::Idle));

    sim.set_hang(Hang::UntilPowerCycle);
    assert!(matches!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Err(SessionError::Modem(_))
    ));
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert_eq!(session.stats().hard_resets, 1);
    assert_eq!(
        block_on(session.provision_ca_cert("ca.pem", CA_PEM)),
        Ok(())
    );

    // A modem that never comes back is parked with its rails cut.
    sim.set_hang(Hang::Forever);
    assert!(block_on(session.provision_ca_cert("ca.pem", CA_PEM)).is_err());
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert!(!sim.snapshot().dc3, "rails cut");
}

#[test]
fn debug_output_redacts_the_token() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let rendered = std::format!("{session:?} {:?}", slot.borrow());
    assert!(!rendered.contains("ptk_"), "{rendered}");
    assert!(rendered.contains("<redacted>"));
    assert!(rendered.contains("PoweredOff"));
}

// ---------------------------------------------------------------------------
// The real wake cycle over the adapters.
// ---------------------------------------------------------------------------

#[test]
fn run_wake_cycle_drives_the_modem_end_to_end() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    assert!(sim.set_http_response(201, created(7, &config_json(2, "live")).as_bytes()));
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut queue = RamQueue::<8>::new();
    // Six fixes buffered while offline, plus the one this wake acquires.
    for i in 0..6 {
        queue.insert(fix(1_797_250_000 + i));
    }
    let config = DeviceConfig {
        device_id: DEVICE,
        config_version: 1,
        ..DeviceConfig::DEFAULT
    };
    let mut rtc = RtcState::DEFAULT;
    let summary = block_on(run_wake_cycle(
        &mut rtc,
        &config,
        WakePorts {
            gnss: &mut &session,
            uplink: &mut &session,
            queue: &mut queue,
            battery: &mut FixedBattery::new(BatteryPercent::new(64).unwrap(), false),
            clock: &mut &SimClock::new(),
        },
    ));
    assert!(matches!(summary.gnss, GnssOutcome::Fixed { .. }));
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!(summary.flush.accepted, 7);
    assert_eq!(summary.flush.requests, 2, "5 fixes, then 2");
    assert!(queue.fixes().is_empty());
    let update = summary.config_update.unwrap();
    assert_eq!(
        (update.config_version, update.tracking_mode),
        (2, TrackingMode::Live)
    );
    let fix = summary.fix.unwrap();
    assert_eq!(fix.battery().map(BatteryPercent::get), Some(64));
    assert!(block_on(session.power_off()).unwrap().rails_off);
    assert_eq!(session.stats().attaches, 1, "one attach for both requests");
}

// ---------------------------------------------------------------------------
// Downloads (`http_get_stream`).
// ---------------------------------------------------------------------------

/// Keeps the body; optionally hangs the simulated modem after a block.
#[derive(Default)]
struct Download<'s> {
    bytes: Vec<u8>,
    hang_after_block: Option<(&'s SimModem<'s>, usize, Hang)>,
}

impl DownloadSink for Download<'_> {
    fn begin(&mut self, status: u16, content_length: usize) -> usize {
        if status == 200 { content_length } else { 0 }
    }

    async fn write_block(&mut self, block: &[u8]) -> bool {
        self.bytes.extend_from_slice(block);
        if let Some((sim, after, hang)) = self.hang_after_block
            && self.bytes.len() >= after * SHREAD_CHUNK_BYTES
        {
            sim.set_hang(hang);
        }
        true
    }
}

fn image_sim<'a>(len: u32, seed: u32) -> SimModem<'a> {
    SimModem::new(SimConfig {
        http_get_body: SimBody::Image { len, seed },
        ..SimConfig::DEFAULT
    })
}

fn image(len: u32, seed: u32) -> Vec<u8> {
    (0..len as usize)
        .map(|index| sim_image_byte(seed, index))
        .collect()
}

const FIRMWARE_PATH: &str = "/api/v1/firmware/collar.bin";

#[test]
fn a_download_attaches_streams_and_leaves_the_modem_idle_and_detached() {
    let sim = image_sim(6_000, 11);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download::default();
    let response = block_on(session.http_get_stream(FIRMWARE_PATH, 1 << 20, &mut sink)).unwrap();
    assert_eq!((response.status, response.body_len), (200, 6_000));
    assert!(sink.bytes == image(6_000, 11));
    assert_eq!(state(&slot), Some(StateKind::Idle));
    let snapshot = sim.snapshot();
    assert!(!snapshot.pdp_active && !snapshot.http_connected && !snapshot.antenna);
    let stats = session.stats();
    assert_eq!((stats.power_ons, stats.attaches, stats.requests), (1, 1, 1));
    assert_eq!(stats.last_status, Some(200));
    assert_eq!(
        usize::from(stats.last_reads),
        6_000_usize.div_ceil(SHREAD_CHUNK_BYTES)
    );
    let log = transcript(&sim);
    assert!(
        log.contains("AT+SHREQ=\"/api/v1/firmware/collar.bin\",1"),
        "{log}"
    );
    assert!(log.contains("AT+CNACT=0,0"), "detached:\n{log}");
}

#[test]
fn a_download_from_gnss_stops_the_engine_first() {
    let sim = image_sim(700, 1);
    let idle = block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap();
    let gnss = block_on(idle.start_gnss()).unwrap();
    let slot: Slot<'_> = RefCell::new(ModemSlot::Gnss(gnss));
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download::default();
    let response = block_on(session.http_get_stream(FIRMWARE_PATH, 700, &mut sink)).unwrap();
    assert_eq!(response.body_len, 700);
    assert_eq!(state(&slot), Some(StateKind::Idle));
    let log = transcript(&sim);
    let stop = log.find("AT+CGNSPWR=0").expect("GNSS stopped");
    let attach = log.find("AT+CNACT=0,1").expect("attached");
    assert!(stop < attach, "{log}");
}

#[test]
fn a_non_200_download_is_an_answer_not_an_error() {
    let sim = SimModem::new(SimConfig {
        http_get_status: 404,
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download::default();
    let response = block_on(session.http_get_stream(FIRMWARE_PATH, 1 << 20, &mut sink)).unwrap();
    assert_eq!(
        (response.status, response.body_len, response.reads),
        (404, 0, 0)
    );
    assert!(sink.bytes.is_empty());
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert_eq!(session.stats().last_status, Some(404));
}

#[test]
fn an_oversized_download_is_refused_and_the_modem_left_idle() {
    let sim = image_sim(50_000, 1);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download::default();
    assert_eq!(
        block_on(session.http_get_stream(FIRMWARE_PATH, 49_999, &mut sink)),
        Err(SessionError::Modem(ModemError::BodyTooLarge {
            len: 50_000,
            max: 49_999
        }))
    );
    assert!(sink.bytes.is_empty());
    assert_eq!(sim.stats().http_reads, 0);
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert!(!sim.snapshot().pdp_active);
}

#[test]
fn a_pdp_drop_mid_download_is_recovered_by_the_next_attempt() {
    let sim = SimModem::new(SimConfig {
        http_get_body: SimBody::Image {
            len: 9_000,
            seed: 4,
        },
        get_drop_pdp_at: Some(4_100),
        ..SimConfig::DEFAULT
    });
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download::default();
    assert_eq!(
        block_on(session.http_get_stream(FIRMWARE_PATH, 1 << 20, &mut sink)),
        Err(SessionError::Modem(ModemError::PdpDeactivated))
    );
    assert_eq!(sink.bytes.len(), 8 * SHREAD_CHUNK_BYTES, "partial");
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert_eq!(session.stats().last_error, Some(ModemError::PdpDeactivated));
    assert_eq!(session.stats().hard_resets, 0);

    // The caller starts over; the session re-attaches.
    let mut sink = Download::default();
    let response = block_on(session.http_get_stream(FIRMWARE_PATH, 1 << 20, &mut sink)).unwrap();
    assert_eq!(response.body_len, 9_000);
    assert!(sink.bytes == image(9_000, 4));
    assert_eq!(session.stats().attaches, 2);
    assert_eq!(state(&slot), Some(StateKind::Idle));
}

#[test]
fn a_modem_hung_mid_download_is_power_cycled_back_to_idle() {
    let sim = image_sim(5_000, 8);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download {
        hang_after_block: Some((&sim, 3, Hang::UntilPowerCycle)),
        ..Download::default()
    };
    assert_eq!(
        block_on(session.http_get_stream(FIRMWARE_PATH, 1 << 20, &mut sink)),
        Err(SessionError::Modem(ModemError::Timeout))
    );
    assert_eq!(state(&slot), Some(StateKind::Idle));
    assert_eq!(session.stats().hard_resets, 1);

    // A modem that dies for good mid-download is parked with its rails
    // cut.
    let mut sink = Download {
        hang_after_block: Some((&sim, 1, Hang::Forever)),
        ..Download::default()
    };
    assert!(block_on(session.http_get_stream(FIRMWARE_PATH, 1 << 20, &mut sink)).is_err());
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
    assert!(!sim.snapshot().dc3, "rails cut");
}

#[test]
fn a_bad_download_path_is_refused_without_any_at_traffic() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = slot(&sim);
    let session = ModemSession::new(&slot, settings());
    let mut sink = Download::default();
    for path in ["firmware.bin", "/a b", "/a\"b", "/a\r\nX: 1"] {
        assert_eq!(
            block_on(session.http_get_stream(path, 1, &mut sink)),
            Err(SessionError::Modem(ModemError::InvalidArgument("path"))),
            "{path:?}"
        );
    }
    assert_eq!(sim.stats().commands, 0);
    assert_eq!(state(&slot), Some(StateKind::PoweredOff));
}
