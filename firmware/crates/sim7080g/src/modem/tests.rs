//! Modem driver tests against the simulated SIM7080G: power sequencing,
//! escalating recovery, cellular attach, HTTPS and fault injection.

use std::boxed::Box;
use std::string::String;
use std::vec::Vec;

use embassy_futures::block_on;
use tracker_core::UploadOutcome;

use crate::at::Info;
use crate::cellular::{
    ATTACH_CSQ_RETRY_MS, CellularConfig, DEFAULT_XTRA_URL, MAX_XTRA_URL_LEN, NetworkMode,
    XTRA_FILE_PATH, XtraRefresh,
};
use crate::error::ModemError;
use crate::gnss::XtraStatus;
use crate::http::{
    DownloadSink, HttpEndpoint, MAX_HTTP_BODY_BYTES, MAX_RESPONSE_SCAN_BYTES, SHREAD_CHUNK_BYTES,
    SliceSink, TlsConfig,
};
use crate::modem::{Modem, RecoveryLevel};
use crate::sim::{
    Hang, SIM_IMAGE_MAGIC, SIM_XTRA_VALIDITY_HOURS, SimBody, SimConfig, SimControl, SimModem,
    SimReply, SimUart, sim_image_byte,
};
use crate::state::{CellularActive, Idle, PoweredOff, StateKind};
use crate::urc::{RegistrationStatus, parse_cereg_query};

type SimHandle<'a, S> = Modem<SimUart<'a>, SimControl<'a>, S>;

fn off(sim: &SimModem) -> SimHandle<'_, PoweredOff> {
    Modem::new(sim.uart(), sim.control())
}

fn idle(sim: &SimModem) -> SimHandle<'_, Idle> {
    block_on(off(sim).power_on()).expect("power on")
}

fn cellular(sim: &SimModem) -> SimHandle<'_, CellularActive> {
    let (modem, _) =
        block_on(idle(sim).attach_cellular(&CellularConfig::new("iot.test"))).expect("attach");
    modem
}

fn transcript(sim: &SimModem) -> String {
    let mut buf = [0_u8; crate::sim::SIM_TRANSCRIPT_CAPACITY];
    let len = sim.transcript(&mut buf);
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

const TLS: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.internet-of-dogs.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: "ca.pem",
    },
    bearer_token: Some("dev_token_123"),
};

const BODY: &[u8] =
    br#"{"device_id":"00000000-0000-0000-0000-000000000001","latitude":1.0,"longitude":2.0}"#;

// ---------------------------------------------------------------------------
// Power sequencing.
// ---------------------------------------------------------------------------

#[test]
fn cold_power_on_pulses_pwrkey_and_configures() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    assert_eq!(modem.state(), StateKind::Idle);
    let stats = sim.stats();
    assert_eq!(stats.dc3_on_events, 1);
    assert_eq!(stats.pwrkey_pulses, 1);
    assert_eq!(stats.boots, 1);
    let snapshot = sim.snapshot();
    assert!(snapshot.running && snapshot.dc3);
    assert!(!snapshot.antenna, "GNSS antenna stays off in Idle");
    assert!(!snapshot.pwrkey, "PWRKEY released after the pulse");
    let log = transcript(&sim);
    for command in ["ATE0", "AT+CMEE=1", "AT+CNETLIGHT=0"] {
        assert!(log.contains(command), "{command} missing from\n{log}");
    }
    assert!(modem.urcs().ready, "RDY was captured during the handshake");
}

#[test]
fn warm_power_on_skips_the_pwrkey_pulse() {
    let sim = SimModem::new(SimConfig {
        start_running: true,
        ..SimConfig::DEFAULT
    });
    let _modem = idle(&sim);
    assert_eq!(sim.stats().pwrkey_pulses, 0, "a pulse could switch it off");
}

#[test]
fn power_on_survives_byte_at_a_time_reads_and_boot_garbage() {
    let sim = SimModem::new(SimConfig {
        max_read_chunk: 1,
        boot_garbage: true,
        interleave_urc: Some("+CEREG: 2"),
        ..SimConfig::DEFAULT
    });
    let modem = idle(&sim);
    assert_eq!(modem.state(), StateKind::Idle);
}

#[test]
fn failed_power_on_cuts_power_and_keeps_ownership() {
    let sim = SimModem::new(SimConfig {
        hang: Hang::Forever,
        ..SimConfig::DEFAULT
    });
    let failed = block_on(off(&sim).power_on()).unwrap_err();
    assert_eq!(failed.error, ModemError::Unresponsive);
    assert_eq!(failed.modem.state(), StateKind::PoweredOff);
    let snapshot = sim.snapshot();
    assert!(!snapshot.dc3 && !snapshot.antenna && !snapshot.pwrkey);

    // The handle still owns the UART and the control lines: retry works.
    sim.configure(|config| config.hang = Hang::None);
    let modem = block_on(failed.modem.power_on()).expect("second attempt");
    assert_eq!(modem.state(), StateKind::Idle);
}

#[test]
fn control_failure_aborts_power_on() {
    let sim = SimModem::new(SimConfig {
        antenna_control_fails: true,
        ..SimConfig::DEFAULT
    });
    let failed = block_on(off(&sim).power_on()).unwrap_err();
    assert_eq!(failed.error, ModemError::Control);
    assert!(!sim.snapshot().dc3);
    let (_uart, _control) = failed.modem.release();
}

#[test]
fn graceful_power_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let (modem, report) = block_on(idle(&sim).power_off());
    assert_eq!(modem.state(), StateKind::PoweredOff);
    assert!(report.graceful);
    assert!(report.rails_off);
    assert!(transcript(&sim).contains("AT+CPOWD=1"));
    let snapshot = sim.snapshot();
    assert!(!snapshot.dc3 && !snapshot.running && !snapshot.antenna);
}

#[test]
fn power_off_of_a_dead_modem_still_cuts_the_rails() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    sim.set_hang(Hang::Forever);
    let (_modem, report) = block_on(modem.power_off());
    assert!(!report.graceful);
    assert!(report.rails_off);
    assert!(!sim.snapshot().dc3);
}

#[test]
fn force_power_off_from_any_state() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert!(sim.snapshot().antenna);
    let (modem, report) = block_on(gnss.force_power_off());
    assert_eq!(modem.state(), StateKind::PoweredOff);
    assert!(!report.graceful && report.rails_off);
    let snapshot = sim.snapshot();
    assert!(!snapshot.dc3 && !snapshot.antenna);
}

// ---------------------------------------------------------------------------
// Escalating recovery.
// ---------------------------------------------------------------------------

#[test]
fn recovery_stops_at_soft_at_when_the_modem_answers() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    let pulses = sim.stats().pwrkey_pulses;
    let (modem, report) = block_on(modem.recover_to_idle()).unwrap();
    assert_eq!(report.level, RecoveryLevel::SoftAt);
    assert!(!report.is_hard_reset());
    assert_eq!(modem.state(), StateKind::Idle);
    assert_eq!(sim.stats().pwrkey_pulses, pulses);
}

#[test]
fn recovery_escalates_to_a_pwrkey_toggle() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    sim.set_hang(Hang::UntilPwrkey);
    let (_modem, report) = block_on(modem.recover_to_idle()).unwrap();
    assert_eq!(report.level, RecoveryLevel::PwrKeyToggle);
    assert_eq!(sim.stats().boots, 2);
    assert_eq!(sim.stats().dc3_off_events, 0);
}

#[test]
fn recovery_escalates_to_a_hard_power_cycle() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    sim.set_hang(Hang::UntilPowerCycle);
    let before = sim.snapshot().now_ms;
    let (modem, report) = block_on(modem.recover_to_idle()).unwrap();
    assert_eq!(report.level, RecoveryLevel::HardPowerCycle);
    assert!(report.is_hard_reset());
    assert_eq!(sim.stats().dc3_off_events, 1);
    assert!(
        sim.snapshot().now_ms - before >= u64::from(modem.config().power_cycle_off_ms),
        "DC3 stayed off for the configured time"
    );
    // Fully usable afterwards.
    assert!(block_on(modem.start_gnss()).is_ok());
}

#[test]
fn exhausted_recovery_parks_the_modem_powered_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    sim.set_hang(Hang::Forever);
    let failed = block_on(modem.recover_to_idle()).unwrap_err();
    assert_eq!(failed.error, ModemError::Unresponsive);
    assert_eq!(failed.modem.state(), StateKind::PoweredOff);
    let snapshot = sim.snapshot();
    assert!(!snapshot.dc3 && !snapshot.antenna);
}

#[test]
fn soft_recovery_from_gnss_stops_the_engine_and_the_antenna() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert!(sim.snapshot().gnss_on && sim.snapshot().antenna);
    let (_idle, report) = block_on(gnss.recover_to_idle()).unwrap();
    assert_eq!(report.level, RecoveryLevel::SoftAt);
    let snapshot = sim.snapshot();
    assert!(!snapshot.gnss_on && !snapshot.antenna);
}

#[test]
fn soft_recovery_from_cellular_closes_the_session() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = cellular(&sim);
    assert!(sim.snapshot().pdp_active);
    let (_idle, report) = block_on(modem.recover_to_idle()).unwrap();
    assert_eq!(report.level, RecoveryLevel::SoftAt);
    assert!(!sim.snapshot().pdp_active);
}

#[test]
fn recovery_from_powered_off_boots_the_modem() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let (modem, report) = block_on(off(&sim).recover_to_idle()).unwrap();
    assert_eq!(modem.state(), StateKind::Idle);
    assert_eq!(report.level, RecoveryLevel::PwrKeyToggle);
}

// ---------------------------------------------------------------------------
// Fault injection on the AT stream.
// ---------------------------------------------------------------------------

#[test]
fn timed_out_command_does_not_desynchronise_the_next_one() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = idle(&sim);
    sim.configure(|config| config.faults = &[("AT+CSQ", SimReply::Silent)]);
    assert_eq!(block_on(modem.signal_quality()), Err(ModemError::Timeout));
    sim.configure(|config| config.faults = &[]);
    assert_eq!(block_on(modem.signal_quality()), Ok(Some(-73)));
}

#[test]
fn overlong_line_is_reported_and_its_late_ok_drained() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = idle(&sim);
    sim.configure(|config| config.faults = &[("AT+CSQ", SimReply::LongLine)]);
    assert_eq!(
        block_on(modem.signal_quality()),
        Err(ModemError::LineTooLong)
    );
    sim.configure(|config| {
        config.faults = &[];
        config.csq = 31;
    });
    // Without the drain, the late `OK` would answer this command.
    assert_eq!(block_on(modem.signal_quality()), Ok(Some(-51)));
}

#[test]
fn unexpected_power_down_is_reported_as_such() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = idle(&sim);
    sim.inject(b"\r\nUNDER-VOLTAGE POWER DOWN\r\n");
    sim.set_hang(Hang::Forever);
    assert_eq!(
        block_on(modem.signal_quality()),
        Err(ModemError::PoweredDown)
    );
    assert!(modem.urcs().powered_down);
}

#[test]
fn full_duty_cycle_with_urcs_interleaved_everywhere() {
    let sim = SimModem::new(SimConfig {
        interleave_urc: Some("+CEREG: 5"),
        max_read_chunk: 3,
        ..SimConfig::DEFAULT
    });
    let modem = idle(&sim);
    let mut gnss = block_on(modem.start_gnss()).unwrap();
    assert!(block_on(gnss.acquire_fix(&crate::GnssCriteria::DEFAULT, 10_000)).is_ok());
    let idle = block_on(gnss.stop_gnss()).unwrap();
    let (mut cellular, info) =
        block_on(idle.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert_eq!(info.registration, RegistrationStatus::Home);
    let mut response = [0_u8; 64];
    let reply =
        block_on(cellular.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut response)).unwrap();
    assert_eq!(reply.outcome, UploadOutcome::Accepted);
    let idle = block_on(cellular.detach_cellular()).unwrap();
    let (_off, report) = block_on(idle.power_off());
    assert!(report.graceful && report.rails_off);
    let stats = sim.stats();
    assert_eq!(
        (stats.starved_gnss_polls, stats.antenna_on_with_cellular_rf),
        (0, 0),
        "GNSS never shared the RF front end with cellular"
    );
}

// ---------------------------------------------------------------------------
// Cellular attach.
// ---------------------------------------------------------------------------

#[test]
fn attach_registers_reads_signal_and_activates_pdp() {
    let sim = SimModem::new(SimConfig {
        registration_polls: 3,
        ..SimConfig::DEFAULT
    });
    let config = CellularConfig {
        mode: NetworkMode::CatM,
        ..CellularConfig::new("iot.1nce.net")
    };
    let (modem, info) = block_on(idle(&sim).attach_cellular(&config)).unwrap();
    assert_eq!(modem.state(), StateKind::CellularActive);
    assert_eq!(info.rssi_dbm, Some(-73));
    assert_eq!(info.registration, RegistrationStatus::Home);
    assert!(!modem.pdp_dropped());
    assert!(sim.snapshot().pdp_active);
    assert_eq!(sim.snapshot().cfun, 1);
    let log = transcript(&sim);
    // In this order: the signal is read once the data session is up.
    let mut from = 0;
    for command in [
        "AT+CFUN=1",
        "AT+CPIN?",
        "AT+CNMP=38",
        "AT+CMNB=1",
        "AT+CEREG?",
        "AT+CNCFG=0,1,\"iot.1nce.net\"",
        "AT+CNACT=0,1",
        "AT+CSQ",
    ] {
        let at = log[from..]
            .find(command)
            .unwrap_or_else(|| panic!("{command} missing after byte {from} of\n{log}"));
        from += at + command.len();
    }
}

/// Virtual milliseconds and `AT+CSQ` commands one attach from `Idle` takes.
fn attach_cost(config: SimConfig) -> (Option<i16>, u64, usize) {
    let sim = SimModem::new(config);
    let modem = idle(&sim);
    sim.clear_transcript();
    let start_ms = sim.snapshot().now_ms;
    let (_modem, info) = block_on(modem.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    let log = transcript(&sim);
    // Never before the PDP context is confirmed.
    let csq = log.find("AT+CSQ").unwrap();
    assert!(log.find("AT+CNACT=0,1").unwrap() < csq, "{log}");
    (
        info.rssi_dbm,
        sim.snapshot().now_ms - start_ms,
        log.matches("AT+CSQ").count(),
    )
}

#[test]
fn attach_reads_the_signal_after_pdp_activation() {
    // A fast warm attach (firmware `1951B17SIM7080`, bench Run 2) answered
    // `+CSQ: 99,99` right after registering. Asked after the PDP context
    // is up, a known signal costs one command and no wait.
    let (rssi, known_ms, commands) = attach_cost(SimConfig::DEFAULT);
    assert_eq!((rssi, commands), (Some(-73), 1));

    // Not known yet: asked once more, ATTACH_CSQ_RETRY_MS later.
    let (rssi, retried_ms, commands) = attach_cost(SimConfig {
        csq_unknown_polls: 1,
        ..SimConfig::DEFAULT
    });
    assert_eq!((rssi, commands), (Some(-73), 2));
    assert!(
        retried_ms >= known_ms + u64::from(ATTACH_CSQ_RETRY_MS),
        "{retried_ms} vs {known_ms}"
    );

    // Still not known: no third try, and the attach succeeds anyway.
    let (rssi, _, commands) = attach_cost(SimConfig {
        csq_unknown_polls: 2,
        ..SimConfig::DEFAULT
    });
    assert_eq!((rssi, commands), (None, 2));
}

#[test]
fn a_failed_signal_read_never_fails_the_attach() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CSQ", SimReply::Error)],
        ..SimConfig::DEFAULT
    });
    let (modem, info) =
        block_on(idle(&sim).attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert_eq!(modem.state(), StateKind::CellularActive);
    assert_eq!(info.rssi_dbm, None);
    // An error is not retried (only `99,99` is).
    assert_eq!(transcript(&sim).matches("AT+CSQ").count(), 1);
    assert!(sim.snapshot().pdp_active);
}

#[test]
fn attach_accepts_roaming() {
    let sim = SimModem::new(SimConfig {
        registration_stat: 5,
        ..SimConfig::DEFAULT
    });
    let (_modem, info) =
        block_on(idle(&sim).attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert_eq!(info.registration, RegistrationStatus::Roaming);
}

#[test]
fn attach_failures_return_the_modem_idle() {
    let cases = [
        (
            SimConfig {
                sim_ready: false,
                ..SimConfig::DEFAULT
            },
            ModemError::SimNotReady,
        ),
        (
            SimConfig {
                registration_stat: 3,
                ..SimConfig::DEFAULT
            },
            ModemError::RegistrationDenied,
        ),
        (
            SimConfig {
                registration_polls: 1_000,
                ..SimConfig::DEFAULT
            },
            ModemError::RegistrationTimeout,
        ),
        (
            SimConfig {
                faults: &[("AT+CNACT=0,1", SimReply::Error)],
                ..SimConfig::DEFAULT
            },
            ModemError::CommandFailed,
        ),
    ];
    for (config, expected) in cases {
        let sim = SimModem::new(config);
        let attach = CellularConfig {
            attach_timeout_ms: 20_000,
            ..CellularConfig::new("iot.test")
        };
        let failed = block_on(idle(&sim).attach_cellular(&attach)).unwrap_err();
        assert_eq!(failed.error, expected);
        assert_eq!(failed.modem.state(), StateKind::Idle);
        assert!(!sim.snapshot().pdp_active);
    }
}

#[test]
fn unsafe_apn_is_rejected_before_any_io() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    let commands = sim.stats().commands;
    let failed =
        block_on(modem.attach_cellular(&CellularConfig::new("evil\"\r\nAT+CPOWD=1"))).unwrap_err();
    assert_eq!(failed.error, ModemError::InvalidArgument("apn"));
    assert_eq!(sim.stats().commands, commands);
}

#[test]
fn attach_reuses_an_already_active_pdp_context() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = cellular(&sim);
    // A context left up by an earlier session (e.g. across an MCU reset,
    // where the board rebuilds the handle in Idle) is reused, not re-opened.
    sim.clear_transcript();
    let idle: SimHandle<'_, Idle> = modem.into_state();
    let (_modem, info) = block_on(idle.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    let log = transcript(&sim);
    assert!(!log.contains("AT+CNACT=0,1"));
    // The signal is still read, after the context was found active.
    assert_eq!(info.rssi_dbm, Some(-73));
    assert!(
        log.find("AT+CNACT?").unwrap() < log.find("AT+CSQ").unwrap(),
        "{log}"
    );
}

#[test]
fn detach_closes_the_context_and_tolerates_an_already_dropped_one() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = cellular(&sim);
    let idle = block_on(modem.detach_cellular()).unwrap();
    assert_eq!(idle.state(), StateKind::Idle);
    assert!(!sim.snapshot().pdp_active);

    let modem = block_on(idle.attach_cellular(&CellularConfig::new("iot.test")))
        .unwrap()
        .0;
    // The modem refuses to deactivate: the handle stays CellularActive.
    sim.configure(|config| config.faults = &[("AT+CNACT=0,0", SimReply::Error)]);
    let idle = block_on(modem.detach_cellular());
    assert!(idle.is_err(), "context still reported active");
    let failed = idle.unwrap_err();
    assert_eq!(failed.modem.state(), StateKind::CellularActive);
    sim.configure(|config| config.faults = &[]);
    assert!(block_on(failed.modem.detach_cellular()).is_ok());
}

// ---------------------------------------------------------------------------
// Cellular RF (`AT+CFUN`): one RF front end for LTE and GNSS.
// ---------------------------------------------------------------------------

fn cfun<S: crate::state::ModemState>(modem: &mut SimHandle<'_, S>) -> Result<u8, ModemError> {
    block_on(modem.query(b"AT+CFUN?", "+CFUN:", crate::parse::u8_dec))
}

/// Information lines (not URCs) a command printed before its final result.
fn info_lines<S: crate::state::ModemState>(
    modem: &mut SimHandle<'_, S>,
    command: &[u8],
) -> (Result<(), ModemError>, Vec<String>) {
    let mut lines = Vec::new();
    let result = block_on(modem.exec(command, 10_000, Info::Any, &mut |line| {
        lines.push(String::from(line));
    }));
    (result, lines)
}

#[test]
fn simulated_cfun_behaves_like_the_real_modem() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = idle(&sim);
    assert_eq!(cfun(&mut modem), Ok(1), "boots with cellular RF on");

    // `AT+CFUN=0` powers the SIM down: `+CPIN: NOT READY`, then `OK`.
    assert_eq!(
        info_lines(&mut modem, b"AT+CFUN=0"),
        (Ok(()), std::vec![String::from("+CPIN: NOT READY")])
    );
    assert_eq!(cfun(&mut modem), Ok(0));
    assert_eq!(sim.snapshot().cfun, 0);
    assert_eq!(
        block_on(modem.query(b"AT+CPIN?", "+CPIN:", |rest| Some(String::from(rest)))),
        Err(ModemError::CmeError(10)),
        "SIM powered down"
    );
    assert_eq!(
        block_on(modem.query(b"AT+CEREG?", "+CEREG:", parse_cereg_query)),
        Ok(RegistrationStatus::NotSearching)
    );
    // Already off: `OK` alone.
    assert_eq!(info_lines(&mut modem, b"AT+CFUN=0"), (Ok(()), Vec::new()));

    assert_eq!(info_lines(&mut modem, b"AT+CFUN=1"), (Ok(()), Vec::new()));
    assert_eq!(cfun(&mut modem), Ok(1));
    // Idempotent.
    assert_eq!(info_lines(&mut modem, b"AT+CFUN=1"), (Ok(()), Vec::new()));
    assert_eq!(
        block_on(modem.query(b"AT+CPIN?", "+CPIN:", |rest| Some(String::from(rest)))),
        Ok(String::from("READY"))
    );
}

#[test]
fn cellular_rf_off_drops_registration_and_the_data_session() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = cellular(&sim);
    assert!(sim.snapshot().pdp_active);
    // Only reachable by bypassing the typestate (`Idle` has no PDP context).
    let mut modem: SimHandle<'_, Idle> = modem.into_state();
    let (result, _) = info_lines(&mut modem, b"AT+CFUN=0");
    assert_eq!(result, Ok(()));
    let snapshot = sim.snapshot();
    assert!(!snapshot.pdp_active && !snapshot.http_connected);
    // `+APP PDP: 0,DEACTIVE` followed the `OK`: the next command records it.
    assert_eq!(cfun(&mut modem), Ok(0));
    assert!(modem.urcs().pdp_deactivated);

    // Back on, the modem registers from scratch and attaches again.
    sim.clear_transcript();
    let (_modem, info) = block_on(modem.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert_eq!(info.registration, RegistrationStatus::Home);
    assert_eq!(
        transcript(&sim).matches("AT+CEREG?").count(),
        2,
        "searching, then home"
    );
}

#[test]
fn attach_turns_cellular_rf_back_on_after_gnss_before_the_sim_check() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let gnss = block_on(idle(&sim).start_gnss()).unwrap();
    let idle = block_on(gnss.stop_gnss()).unwrap();
    assert_eq!(sim.snapshot().cfun, 0, "cellular RF stays off after GNSS");
    sim.clear_transcript();

    let (modem, info) = block_on(idle.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert_eq!(modem.state(), StateKind::CellularActive);
    assert_eq!(info.registration, RegistrationStatus::Home);
    assert_eq!(sim.snapshot().cfun, 1);
    let log = transcript(&sim);
    assert!(
        log.starts_with("AT+CFUN=1\nAT+CPIN?\nAT+CNMP=38\n"),
        "{log}"
    );
    assert_eq!(log.matches("AT+CPIN?").count(), 1, "SIM ready at once");
}

#[test]
fn attach_waits_for_the_sim_to_reinitialise_after_cellular_rf_on() {
    let sim = SimModem::new(SimConfig {
        sim_reinit_ms: 2_500,
        ..SimConfig::DEFAULT
    });
    // Fresh from boot the SIM is ready: one `AT+CPIN?`, no wait.
    let modem = cellular(&sim);
    assert_eq!(transcript(&sim).matches("AT+CPIN?").count(), 1);

    let idle = block_on(modem.detach_cellular()).unwrap();
    let gnss = block_on(idle.start_gnss()).unwrap();
    let idle = block_on(gnss.stop_gnss()).unwrap();
    sim.clear_transcript();
    let before = sim.snapshot().now_ms;
    let (modem, _) = block_on(idle.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert_eq!(modem.state(), StateKind::CellularActive);
    // `+CME ERROR: 14` (busy), `+CPIN: NOT READY`, `+CME ERROR: 10`, 1 s
    // apart, then `READY`.
    let log = transcript(&sim);
    assert_eq!(log.matches("AT+CPIN?").count(), 4, "{log}");
    assert!(sim.snapshot().now_ms - before >= 3_000);
}

#[test]
fn a_sim_that_never_comes_back_fails_the_attach_after_the_configured_attempts() {
    let sim = SimModem::new(SimConfig {
        sim_reinit_ms: 60_000,
        ..SimConfig::DEFAULT
    });
    let gnss = block_on(idle(&sim).start_gnss()).unwrap();
    let idle = block_on(gnss.stop_gnss()).unwrap();
    sim.clear_transcript();
    let config = CellularConfig::new("iot.test");
    let failed = block_on(idle.attach_cellular(&config)).unwrap_err();
    assert_eq!(failed.error, ModemError::SimNotReady);
    assert_eq!(failed.modem.state(), StateKind::Idle);
    let log = transcript(&sim);
    assert_eq!(
        log.matches("AT+CPIN?").count(),
        usize::from(config.sim_ready_attempts),
        "{log}"
    );
    assert!(!log.contains("AT+CEREG?"), "{log}");
}

#[test]
fn failed_cellular_rf_on_ends_the_attach_before_the_sim_check() {
    const CASES: [(&[(&str, SimReply)], ModemError); 2] = [
        (&[("AT+CFUN=1", SimReply::Error)], ModemError::CommandFailed),
        (&[("AT+CFUN=1", SimReply::Silent)], ModemError::Timeout),
    ];
    for (faults, expected) in CASES {
        let sim = SimModem::new(SimConfig {
            faults,
            ..SimConfig::DEFAULT
        });
        let gnss = block_on(idle(&sim).start_gnss()).unwrap();
        let idle = block_on(gnss.stop_gnss()).unwrap();
        let before = sim.snapshot().now_ms;
        let failed = block_on(idle.attach_cellular(&CellularConfig::new("iot.test"))).unwrap_err();
        assert_eq!(failed.error, expected);
        assert_eq!(failed.modem.state(), StateKind::Idle);
        assert!(!sim.transcript_contains("AT+CPIN?"), "{expected:?}");
        assert_eq!(sim.snapshot().cfun, 0, "{expected:?}");
        if expected == ModemError::Timeout {
            assert_eq!(
                sim.snapshot().now_ms - before,
                u64::from(crate::modem::CFUN_TIMEOUT_MS)
            );
        }

        // The returned `Idle` modem attaches once the modem cooperates.
        sim.configure(|config| config.faults = &[]);
        let (modem, _) = block_on(
            failed
                .modem
                .attach_cellular(&CellularConfig::new("iot.test")),
        )
        .unwrap();
        assert_eq!(modem.state(), StateKind::CellularActive);
        assert_eq!(sim.snapshot().cfun, 1);
    }
}

// ---------------------------------------------------------------------------
// HTTPS.
// ---------------------------------------------------------------------------

#[test]
fn https_post_runs_the_documented_sequence() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    let mut response = [0_u8; 64];
    let reply =
        block_on(modem.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut response)).unwrap();
    assert_eq!(reply.status, 201);
    assert_eq!(reply.outcome, UploadOutcome::Accepted);
    let expected_body = SimConfig::DEFAULT.http_body;
    assert_eq!(reply.content_length as usize, expected_body.len());
    assert_eq!(&response[..reply.body_len], expected_body);

    let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
    let len = sim.last_body(&mut sent);
    assert_eq!(&sent[..len], BODY);

    let log = transcript(&sim);
    let expected = [
        "AT+SHCONF=\"URL\",\"https://api.internet-of-dogs.test\"",
        "AT+SHCONF=\"BODYLEN\",1024",
        "AT+SHCONF=\"HEADERLEN\",350",
        "AT+CSSLCFG=\"sslversion\",1,3",
        "AT+CSSLCFG=\"sni\",1,\"api.internet-of-dogs.test\"",
        "AT+SHSSL=1,\"ca.pem\"",
        "AT+SHCONN",
        "AT+SHCHEAD",
        "AT+SHAHEAD=\"Content-Type\",\"application/json\"",
        "AT+SHAHEAD=\"Authorization\",\"Bearer dev_token_123\"",
        &std::format!("AT+SHBOD={},10000", BODY.len()),
        "AT+SHREQ=\"/api/v1/telemetry\",3",
        &std::format!("AT+SHREAD=0,{}", expected_body.len()),
    ];
    let mut position = 0;
    for command in expected {
        let found = log[position..]
            .find(command)
            .unwrap_or_else(|| panic!("{command} missing (or out of order) in\n{log}"));
        position += found + command.len();
    }
    assert!(log.trim_end().ends_with("AT+SHDISC"), "{log}");
    assert!(!sim.snapshot().http_connected);
    assert_eq!(sim.stats().http_requests, 1);
}

#[test]
fn plain_http_and_skipped_response_body() {
    let sim = SimModem::new(SimConfig {
        shread_before_ok: true,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    let endpoint = HttpEndpoint {
        base_url: "http://192.168.1.10:8000",
        tls: TlsConfig::PlainHttp,
        bearer_token: None,
    };
    let reply =
        block_on(modem.http_post_json(&endpoint, "/api/v1/telemetry", BODY, &mut [])).unwrap();
    assert_eq!(reply.body_len, 0);
    let log = transcript(&sim);
    assert!(log.contains("AT+SHSSL=0,\"\""));
    assert!(!log.contains("sslversion"));
    assert!(!log.contains("Authorization"));
    assert!(!log.contains("AT+SHREAD"));

    // Data block before OK is accepted too.
    let mut response = [0_u8; 8];
    let reply = block_on(modem.http_post_json(&endpoint, "/api/v1/telemetry", BODY, &mut response))
        .unwrap();
    assert_eq!(reply.body_len, 8);
    assert_eq!(&response, b"{\"status");
}

#[test]
fn long_responses_are_read_in_offset_chunks() {
    let sim = SimModem::new(SimConfig {
        max_read_chunk: 5,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    let body: std::vec::Vec<u8> = (0..1500_u32).map(|i| b'a' + (i % 26) as u8).collect();
    assert!(sim.set_http_response(201, &body));
    sim.clear_transcript();
    let mut response = [0_u8; 2048];
    let reply =
        block_on(modem.http_post_json(&TLS, "/api/v1/telemetry/batch", BODY, &mut response))
            .unwrap();
    assert_eq!(reply.content_length, 1500);
    assert_eq!(reply.body_len, 1500);
    assert_eq!(reply.reads, 3);
    assert_eq!(&response[..1500], &body[..]);
    let log = transcript(&sim);
    let mut position = 0;
    for command in ["AT+SHREAD=0,512", "AT+SHREAD=512,512", "AT+SHREAD=1024,476"] {
        let found = log[position..]
            .find(command)
            .unwrap_or_else(|| panic!("{command} missing (or out of order) in\n{log}"));
        position += found + command.len();
    }
    assert_eq!(sim.stats().http_reads, 3);
}

#[test]
fn a_full_sink_stops_further_reads() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    assert!(sim.set_http_response(201, &[b'x'; 4000]));
    let mut response = [0_u8; 600];
    let reply = block_on(modem.http_post_json(&TLS, "/api", BODY, &mut response)).unwrap();
    assert_eq!((reply.body_len, reply.reads), (600, 2));
    assert_eq!(sim.stats().http_reads, 2);

    // A sink that wants everything but gives up after the first chunk.
    struct FirstChunkOnly(usize);
    impl crate::http::BodySink for FirstChunkOnly {
        fn wanted(&mut self, _status: u16, content_length: usize) -> usize {
            content_length
        }
        fn consume(&mut self, chunk: &[u8]) -> bool {
            self.0 += chunk.len();
            false
        }
    }
    let mut sink = FirstChunkOnly(0);
    let reply = block_on(modem.http_post_json_with(&TLS, "/api", BODY, &mut sink)).unwrap();
    assert_eq!(reply.reads, 1);
    assert!(sink.0 > 0 && sink.0 <= crate::http::SHREAD_CHUNK_BYTES);
    assert_eq!(reply.body_len, sink.0);
    // The stream is still in sync: the next command works.
    assert!(block_on(modem.signal_quality()).is_ok());
}

#[test]
fn http_statuses_map_to_upload_outcomes() {
    for (status, outcome) in [
        (200, UploadOutcome::Accepted),
        (409, UploadOutcome::DuplicateAccepted),
        (400, UploadOutcome::MalformedRejected),
        (401, UploadOutcome::AuthOrDeviceRejected),
        (503, UploadOutcome::TransientFailure),
    ] {
        let sim = SimModem::new(SimConfig {
            http_status: status,
            ..SimConfig::DEFAULT
        });
        let mut modem = cellular(&sim);
        let reply =
            block_on(modem.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut [])).unwrap();
        assert_eq!(reply.status, status);
        assert_eq!(reply.outcome, outcome);
    }
}

#[test]
fn invalid_requests_are_rejected_before_any_io() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    let commands = sim.stats().commands;
    let big = [b'x'; MAX_HTTP_BODY_BYTES + 1];
    assert_eq!(
        block_on(modem.http_post_json(&TLS, "/api", &big, &mut [])),
        Err(ModemError::BodyTooLarge {
            len: MAX_HTTP_BODY_BYTES + 1,
            max: MAX_HTTP_BODY_BYTES
        })
    );
    assert_eq!(
        block_on(modem.http_post_json(&TLS, "/api\r\nX-Evil: 1", BODY, &mut [])),
        Err(ModemError::InvalidArgument("path"))
    );
    let evil = HttpEndpoint {
        bearer_token: Some("t\"\r\nAT+CPOWD=1"),
        ..TLS
    };
    assert_eq!(
        block_on(modem.http_post_json(&evil, "/api", BODY, &mut [])),
        Err(ModemError::InvalidArgument("bearer_token"))
    );
    let mismatched = HttpEndpoint {
        base_url: "http://api.internet-of-dogs.test",
        ..TLS
    };
    assert_eq!(
        block_on(modem.http_post_json(&mismatched, "/api", BODY, &mut [])),
        Err(ModemError::InvalidArgument("base_url"))
    );
    assert_eq!(sim.stats().commands, commands, "nothing reached the modem");
}

#[test]
fn pdp_drop_mid_request_is_detected_and_the_session_closed() {
    let sim = SimModem::new(SimConfig {
        drop_pdp_on_request: true,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut [])),
        Err(ModemError::PdpDeactivated)
    );
    assert!(modem.pdp_dropped());
    assert!(transcript(&sim).trim_end().ends_with("AT+SHDISC"));
    // Later requests fail fast until the caller re-attaches.
    let commands = sim.stats().commands;
    assert_eq!(
        block_on(modem.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut [])),
        Err(ModemError::PdpDeactivated)
    );
    assert_eq!(sim.stats().commands, commands);
    // Detach confirms the context is gone and frees the RF.
    assert!(block_on(modem.detach_cellular()).is_ok());
}

#[test]
fn failed_connect_still_disconnects() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+SHCONN", SimReply::Cme(3))],
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut [])),
        Err(ModemError::CmeError(3))
    );
    assert!(transcript(&sim).trim_end().ends_with("AT+SHDISC"));
}

#[test]
fn ca_certificate_provisioning() {
    const PEM: &[u8] = b"-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = idle(&sim);
    assert_eq!(block_on(modem.provision_ca_cert("ca.pem", PEM)), Ok(()));
    assert_eq!(sim.stats().cert_bytes, PEM.len());
    let log = transcript(&sim);
    for command in [
        "AT+CFSINIT",
        &std::format!("AT+CFSWFILE=3,\"ca.pem\",0,{},10000", PEM.len()),
        "AT+CFSTERM",
        "AT+CSSLCFG=\"convert\",2,\"ca.pem\"",
    ] {
        assert!(log.contains(command), "{command} missing from\n{log}");
    }

    let commands = sim.stats().commands;
    assert_eq!(
        block_on(modem.provision_ca_cert("ca\".pem", PEM)),
        Err(ModemError::InvalidArgument("ca_cert_name"))
    );
    assert_eq!(
        block_on(modem.provision_ca_cert("ca.pem", b"")),
        Err(ModemError::InvalidArgument("pem"))
    );
    assert_eq!(sim.stats().commands, commands);

    // A failed write still closes the file system session.
    sim.configure(|config| config.faults = &[("AT+CFSWFILE", SimReply::Error)]);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.provision_ca_cert("ca.pem", PEM)),
        Err(ModemError::CommandFailed)
    );
    assert!(transcript(&sim).contains("AT+CFSTERM"));
}

#[test]
fn typestate_markers_are_zero_sized() {
    use core::mem::size_of;
    assert_eq!(
        size_of::<SimHandle<'static, Idle>>(),
        size_of::<SimHandle<'static, CellularActive>>()
    );
    assert_eq!(size_of::<crate::state::GnssActive>(), 0);
}

// ---------------------------------------------------------------------------
// HTTPS GET downloads.
// ---------------------------------------------------------------------------

/// A download sink that keeps everything (and checks the block contract).
#[derive(Default)]
struct Collect {
    status: Option<u16>,
    announced: Option<usize>,
    bytes: std::vec::Vec<u8>,
    blocks: usize,
    /// Stop after this many blocks.
    stop_after: Option<usize>,
}

impl DownloadSink for Collect {
    fn begin(&mut self, status: u16, content_length: usize) -> usize {
        self.status = Some(status);
        self.announced = Some(content_length);
        if status == 200 { content_length } else { 0 }
    }

    async fn write_block(&mut self, block: &[u8]) -> bool {
        assert!(!block.is_empty() && block.len() <= SHREAD_CHUNK_BYTES);
        self.bytes.extend_from_slice(block);
        self.blocks += 1;
        self.stop_after.is_none_or(|stop| self.blocks < stop)
    }
}

fn image_config(len: u32, seed: u32) -> SimConfig {
    SimConfig {
        http_get_body: SimBody::Image { len, seed },
        ..SimConfig::DEFAULT
    }
}

fn expected_image(len: u32, seed: u32) -> std::vec::Vec<u8> {
    (0..len as usize)
        .map(|index| sim_image_byte(seed, index))
        .collect()
}

#[test]
fn https_get_streams_a_multi_chunk_binary_body_past_the_scan_cap() {
    // Longer than the POST scan cap, not a multiple of the chunk size, and
    // full of AT framing bytes.
    let len = (MAX_RESPONSE_SCAN_BYTES + 3 * SHREAD_CHUNK_BYTES + 77) as u32;
    let sim = SimModem::new(image_config(len, 7));
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    let mut sink = Collect::default();
    let reply =
        block_on(modem.http_get_with(&TLS, "/api/v1/firmware/1.2.3.bin", len as usize, &mut sink))
            .unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.content_length, len);
    assert_eq!(reply.body_len, len as usize);
    let chunks = (len as usize).div_ceil(SHREAD_CHUNK_BYTES);
    assert_eq!(usize::from(reply.reads), chunks);
    assert_eq!(sink.blocks, chunks);
    assert_eq!(sink.bytes[0], SIM_IMAGE_MAGIC);
    assert!(sink.bytes.windows(4).any(|window| window == b"\r\nOK"));
    assert!(sink.bytes == expected_image(len, 7), "body differs");

    let log = transcript(&sim);
    let expected = [
        "AT+SHCONF=\"URL\",\"https://api.internet-of-dogs.test\"",
        "AT+SHSSL=1,\"ca.pem\"",
        "AT+SHCONN",
        "AT+SHCHEAD",
        "AT+SHAHEAD=\"Authorization\",\"Bearer dev_token_123\"",
        "AT+SHREQ=\"/api/v1/firmware/1.2.3.bin\",1",
        "AT+SHREAD=0,512",
        "AT+SHREAD=512,512",
    ];
    let mut position = 0;
    for command in expected {
        let found = log[position..]
            .find(command)
            .unwrap_or_else(|| panic!("{command} missing (or out of order) in\n{log}"));
        position += found + command.len();
    }
    assert!(!log.contains("Content-Type"), "{log}");
    assert!(!log.contains("AT+SHBOD"), "{log}");
    assert!(log.trim_end().ends_with("AT+SHDISC"), "{log}");
    assert!(!sim.snapshot().http_connected);
    let stats = sim.stats();
    assert_eq!(
        (stats.http_get_requests, stats.http_get_bytes),
        (1, len as usize)
    );
}

#[test]
fn https_get_survives_byte_reads_urcs_and_data_before_ok() {
    let len = 2 * SHREAD_CHUNK_BYTES as u32 + 9;
    let sim = SimModem::new(SimConfig {
        max_read_chunk: 1,
        interleave_urc: Some("+CEREG: 1"),
        shread_before_ok: true,
        ..image_config(len, 99)
    });
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    let reply = block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)).unwrap();
    assert_eq!(reply.body_len, len as usize);
    assert!(sink.bytes == expected_image(len, 99));
}

#[test]
fn get_with_a_slice_sink_and_a_static_body() {
    let sim = SimModem::new(SimConfig {
        http_get_body: SimBody::Static(b"{\"version\":\"1.2.3\"}"),
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    let mut buf = [0_u8; 64];
    let mut sink = SliceSink::new(&mut buf);
    let reply = block_on(modem.http_get_with(&TLS, "/api/v1/firmware", 64, &mut sink)).unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(&buf[..reply.body_len], b"{\"version\":\"1.2.3\"}");
}

#[test]
fn a_non_200_get_reports_the_status_and_skips_the_body() {
    let sim = SimModem::new(SimConfig {
        http_get_status: 404,
        ..image_config(3_000, 1)
    });
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    let reply = block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)).unwrap();
    assert_eq!(reply.status, 404);
    assert_eq!(reply.outcome, UploadOutcome::AuthOrDeviceRejected);
    assert_eq!((reply.reads, reply.body_len), (0, 0));
    assert_eq!(sink.status, Some(404));
    assert!(sink.bytes.is_empty());
    assert_eq!(sim.stats().http_reads, 0);
    assert!(!sim.snapshot().http_connected);
}

#[test]
fn an_oversized_get_is_refused_before_reading_the_body() {
    let sim = SimModem::new(image_config(10_000, 1));
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    assert_eq!(
        block_on(modem.http_get_with(&TLS, "/fw", 9_999, &mut sink)),
        Err(ModemError::BodyTooLarge {
            len: 10_000,
            max: 9_999
        })
    );
    assert_eq!(sink.status, None, "the sink never saw it");
    assert_eq!(sim.stats().http_reads, 0);
    assert!(!sim.snapshot().http_connected, "session closed");
    // Exactly at the limit is fine.
    let reply = block_on(modem.http_get_with(&TLS, "/fw", 10_000, &mut sink)).unwrap();
    assert_eq!(reply.body_len, 10_000);
}

#[test]
fn a_sink_that_stops_early_ends_the_download() {
    let sim = SimModem::new(image_config(5_000, 3));
    let mut modem = cellular(&sim);
    let mut sink = Collect {
        stop_after: Some(2),
        ..Collect::default()
    };
    let reply = block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)).unwrap();
    assert_eq!(reply.reads, 2);
    assert_eq!(reply.body_len, 2 * SHREAD_CHUNK_BYTES);
    assert!(reply.body_len < reply.content_length as usize);
    assert_eq!(sim.stats().http_reads, 2);
    assert!(!sim.snapshot().http_connected);
}

#[test]
fn a_pdp_drop_mid_download_is_reported_as_such() {
    let sim = SimModem::new(SimConfig {
        get_drop_pdp_at: Some(3_000),
        ..image_config(8_000, 5)
    });
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    assert_eq!(
        block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)),
        Err(ModemError::PdpDeactivated)
    );
    // Five full blocks arrived before the one holding byte 3000.
    assert_eq!(sink.bytes.len(), 5 * SHREAD_CHUNK_BYTES);
    assert!(modem.pdp_dropped());
    assert!(!sim.snapshot().pdp_active);
    // Refused at once until the context is re-established.
    assert_eq!(
        block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)),
        Err(ModemError::PdpDeactivated)
    );
}

#[test]
fn a_failed_read_mid_download_fails_the_request_and_disconnects() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+SHREAD=1024,", SimReply::Error)],
        ..image_config(4_000, 5)
    });
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    assert_eq!(
        block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)),
        Err(ModemError::CommandFailed)
    );
    assert_eq!(sink.bytes.len(), 2 * SHREAD_CHUNK_BYTES);
    assert!(!sim.snapshot().http_connected);
    assert!(transcript(&sim).trim_end().ends_with("AT+SHDISC"));
}

#[test]
fn a_power_down_mid_download_is_reported_as_such() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+SHREAD=1024,", SimReply::PowerDown)],
        ..image_config(4_000, 5)
    });
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    assert_eq!(
        block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)),
        Err(ModemError::PoweredDown)
    );
    assert_eq!(sink.bytes.len(), 2 * SHREAD_CHUNK_BYTES);
}

#[test]
fn a_power_down_while_reading_a_post_response_is_reported_as_such() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+SHREAD=", SimReply::PowerDown)],
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    let mut response = [0_u8; 64];
    assert_eq!(
        block_on(modem.http_post_json(&TLS, "/api/v1/telemetry", BODY, &mut response)),
        Err(ModemError::PoweredDown)
    );
}

#[test]
fn a_corrupted_byte_reaches_the_sink_as_corrupted() {
    let sim = SimModem::new(SimConfig {
        get_corrupt_at: Some(700),
        ..image_config(1_000, 2)
    });
    let mut modem = cellular(&sim);
    let mut sink = Collect::default();
    block_on(modem.http_get_with(&TLS, "/fw", 1 << 20, &mut sink)).unwrap();
    let expected = expected_image(1_000, 2);
    let differing: std::vec::Vec<usize> = (0..1_000)
        .filter(|&index| sink.bytes[index] != expected[index])
        .collect();
    assert_eq!(differing, [700]);
}

#[test]
fn invalid_gets_are_rejected_before_any_io() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    let commands = sim.stats().commands;
    let mut sink = Collect::default();
    assert_eq!(
        block_on(modem.http_get_with(&TLS, "/fw\r\nX-Evil: 1", 1, &mut sink)),
        Err(ModemError::InvalidArgument("path"))
    );
    let evil = HttpEndpoint {
        bearer_token: Some("a\"b"),
        ..TLS
    };
    assert!(block_on(modem.http_get_with(&evil, "/fw", 1, &mut sink)).is_err());
    assert_eq!(sim.stats().commands, commands, "nothing was sent");
}

// ---------------------------------------------------------------------------
// A-GNSS: XTRA download (`AT+HTTPTOFS`, `AT+CGNSCPY`, `AT+CGNSXTRA=1`), the
// opt-in `refresh_xtra`.
// ---------------------------------------------------------------------------

#[test]
fn xtra_refresh_downloads_copies_and_enables() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    assert_eq!(block_on(modem.query_xtra_status()), Ok(XtraStatus::Missing));
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Ok(XtraRefresh::Loaded { bytes: 34_335 })
    );
    let log = transcript(&sim);
    assert_eq!(
        log,
        format!(
            "AT+HTTPTOFS=\"{DEFAULT_XTRA_URL}\",\"{XTRA_FILE_PATH}\",60\nAT+CGNSCPY\nAT+CGNSXTRA=1\n"
        )
    );
    let stats = sim.stats();
    assert_eq!(
        (stats.file_downloads, stats.xtra_copies, stats.xtra_enables),
        (1, 1, 1)
    );
    assert!(sim.snapshot().pdp_active, "the data session stays up");
    assert_eq!(
        block_on(modem.query_xtra_status()),
        Ok(XtraStatus::Valid {
            age_hours: 0,
            validity_hours: SIM_XTRA_VALIDITY_HOURS
        })
    );
    assert!(XtraRefresh::Loaded { bytes: 1 }.is_loaded());

    // The loaded file survives the detach and is still there for GNSS.
    // XTRA stays enabled by `refresh_xtra`: `start_gnss` sends no
    // `AT+CGNSXTRA=1` of its own.
    let idle = block_on(modem.detach_cellular()).unwrap();
    let mut gnss = block_on(idle.start_gnss()).unwrap();
    assert!(block_on(gnss.query_xtra_status()).is_ok_and(|status| !status.needs_refresh()));
    assert!(sim.snapshot().xtra_enabled);
    assert_eq!(sim.stats().xtra_enables, 1);
}

#[test]
fn xtra_refresh_on_1951b17_fails_at_the_enable_after_loading() {
    // What `1951B17SIM7080` did on the bench: download and copy succeed,
    // then `AT+CGNSXTRA=1` is refused (`+CME ERROR: operation not
    // allowed`, `3` with `AT+CMEE=1`) and `AT+CGNSXTRA` reports a lone
    // `-2`. The error comes after the file is already in the engine.
    let sim = SimModem::new(SimConfig {
        faults: &[
            ("AT+CGNSXTRA=1", SimReply::Cme(3)),
            ("AT+CGNSXTRA", SimReply::Answer("+CGNSXTRA: -2")),
        ],
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Err(ModemError::CmeError(3))
    );
    assert!(
        transcript(&sim).ends_with("\nAT+CGNSCPY\nAT+CGNSXTRA=1\n"),
        "{}",
        transcript(&sim)
    );
    let stats = sim.stats();
    assert_eq!(
        (stats.file_downloads, stats.xtra_copies, stats.xtra_enables),
        (1, 1, 0),
        "loaded, never enabled"
    );
    assert_eq!(
        block_on(modem.query_xtra_status()),
        Err(ModemError::UnexpectedResponse),
        "+CGNSXTRA: -2 is no status"
    );
}

#[test]
fn xtra_refresh_accepts_a_bare_ok_from_cgnscpy() {
    // `1951B17SIM7080` answered one successful copy with `OK` alone, no
    // `+CGNSCPY: 0` (and another with `+CGNSCPY: 0`).
    let sim = SimModem::new(SimConfig {
        cgnscpy_reports_success: false,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    // Before any download the copy fails, and says so.
    assert_eq!(
        block_on(modem.query(b"AT+CGNSCPY", "+CGNSCPY:", crate::parse::u8_dec)),
        Ok(1)
    );
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Ok(XtraRefresh::Loaded { bytes: 34_335 })
    );
    assert!(
        transcript(&sim).ends_with("\nAT+CGNSCPY\nAT+CGNSXTRA=1\n"),
        "{}",
        transcript(&sim)
    );
    let stats = sim.stats();
    assert_eq!((stats.xtra_copies, stats.xtra_enables), (1, 1));
    assert_eq!(
        block_on(modem.query_xtra_status()),
        Ok(XtraStatus::Valid {
            age_hours: 0,
            validity_hours: SIM_XTRA_VALIDITY_HOURS
        })
    );

    // A `+CGNSCPY:` line without a code is not taken for a copy.
    for line in ["+CGNSCPY:", "+CGNSCPY: x", "+CGNSCPY: 256"] {
        let faults: &'static [(&'static str, SimReply)] =
            Box::leak(vec![("AT+CGNSCPY", SimReply::Answer(line))].into_boxed_slice());
        let sim = SimModem::new(SimConfig {
            faults,
            ..SimConfig::DEFAULT
        });
        let mut modem = cellular(&sim);
        sim.clear_transcript();
        assert_eq!(
            block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
            Err(ModemError::UnexpectedResponse),
            "{line}"
        );
        assert!(!transcript(&sim).contains("AT+CGNSXTRA=1"), "{line}");
    }
}

#[test]
fn xtra_refresh_passes_a_clamped_timeout_to_the_modem() {
    for (timeout_ms, argument) in [
        (0, ",10\n"),
        (9_999, ",10\n"),
        (120_000, ",120\n"),
        (u32::MAX, ",1000\n"),
    ] {
        let sim = SimModem::new(SimConfig::DEFAULT);
        let mut modem = cellular(&sim);
        sim.clear_transcript();
        assert!(block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, timeout_ms)).is_ok());
        let log = transcript(&sim);
        let first = log.lines().next().unwrap_or_default();
        assert!(
            first.starts_with("AT+HTTPTOFS=") && format!("{first}\n").ends_with(argument),
            "{timeout_ms}: {log}"
        );
    }
    // The longest URL still fits the command buffer.
    let longest = format!(
        "http://example.test/{}",
        "a".repeat(MAX_XTRA_URL_LEN - "http://example.test/".len())
    );
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    assert!(block_on(modem.refresh_xtra(&longest, 60_000)).is_ok());
}

#[test]
fn xtra_refresh_failures() {
    // A bad URL never reaches the modem.
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    let commands = sim.stats().commands;
    for bad in [
        "",
        "ftp://x/y",
        "http://x/\"y",
        "http://x/y\r\nAT+CPOWD=1",
        "http://x/a b",
    ] {
        assert_eq!(
            block_on(modem.refresh_xtra(bad, 60_000)),
            Err(ModemError::InvalidArgument("xtra_url")),
            "{bad:?}"
        );
    }
    assert_eq!(sim.stats().commands, commands, "nothing was sent");

    // HTTP and modem-side download failures: nothing is copied.
    for status in [404, 601, 603, 65_535] {
        let sim = SimModem::new(SimConfig {
            file_download_status: Some(status),
            ..SimConfig::DEFAULT
        });
        let mut modem = cellular(&sim);
        sim.clear_transcript();
        assert_eq!(
            block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
            Ok(XtraRefresh::DownloadFailed { status, bytes: 0 })
        );
        assert!(!transcript(&sim).contains("AT+CGNSCPY"), "{status}");
        assert_eq!(sim.stats().file_downloads, 0);
        assert!(!XtraRefresh::DownloadFailed { status, bytes: 0 }.is_loaded());
    }

    // `200` with an empty body is no file either.
    let sim = SimModem::new(SimConfig {
        file_download_len: 0,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Ok(XtraRefresh::DownloadFailed {
            status: 200,
            bytes: 0
        })
    );

    // The copy fails.
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CGNSCPY", SimReply::Answer("+CGNSCPY: 1"))],
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Ok(XtraRefresh::CopyFailed {
            bytes: 34_335,
            code: 1
        })
    );
    assert!(!transcript(&sim).contains("AT+CGNSXTRA=1"));

    // AT errors and a download that never reports back.
    for (faults, expected) in [
        (
            &[("AT+HTTPTOFS", SimReply::Error)][..],
            ModemError::CommandFailed,
        ),
        (
            &[("AT+HTTPTOFS", SimReply::Cme(50))][..],
            ModemError::CmeError(50),
        ),
        (
            &[("AT+CGNSCPY", SimReply::Error)][..],
            ModemError::CommandFailed,
        ),
        (
            &[("AT+CGNSXTRA=1", SimReply::Silent)][..],
            ModemError::Timeout,
        ),
    ] {
        let sim = SimModem::new(SimConfig {
            faults,
            ..SimConfig::DEFAULT
        });
        let mut modem = cellular(&sim);
        assert_eq!(
            block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
            Err(expected),
            "{faults:?}"
        );
    }
    let sim = SimModem::new(SimConfig {
        file_download_status: None,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    let started = sim.snapshot().now_ms;
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 30_000)),
        Err(ModemError::Timeout)
    );
    assert!(
        sim.snapshot().now_ms - started >= 30_000,
        "waited the whole budget"
    );
}

#[test]
fn xtra_refresh_detects_a_dropped_pdp_context() {
    // Dropped before the call: nothing is sent.
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    sim.inject(b"\r\n+APP PDP: 0,DEACTIVE\r\n");
    let _ = block_on(modem.signal_quality());
    assert!(modem.pdp_dropped());
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Err(ModemError::PdpDeactivated)
    );
    assert_eq!(transcript(&sim), "");

    // Dropped while the command is answered.
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut modem = cellular(&sim);
    sim.inject(b"\r\n+APP PDP: 0,DEACTIVE\r\n");
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Err(ModemError::PdpDeactivated)
    );

    // Dropped during the download, after `OK`.
    let sim = SimModem::new(SimConfig {
        drop_pdp_on_request: true,
        ..SimConfig::DEFAULT
    });
    let mut modem = cellular(&sim);
    assert_eq!(
        block_on(modem.refresh_xtra(DEFAULT_XTRA_URL, 60_000)),
        Err(ModemError::PdpDeactivated)
    );
    assert!(modem.pdp_dropped());
    assert_eq!(sim.stats().xtra_copies, 0);
}
