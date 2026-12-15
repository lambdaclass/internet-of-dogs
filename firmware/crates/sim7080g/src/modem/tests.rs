//! Modem driver tests against the simulated SIM7080G: power sequencing,
//! escalating recovery, cellular attach, HTTPS and fault injection.

use std::string::String;

use embassy_futures::block_on;
use tracker_core::UploadOutcome;

use crate::cellular::{CellularConfig, NetworkMode};
use crate::error::ModemError;
use crate::http::{HttpEndpoint, MAX_HTTP_BODY_BYTES, TlsConfig};
use crate::modem::{Modem, RecoveryLevel};
use crate::sim::{Hang, SimConfig, SimControl, SimModem, SimReply, SimUart};
use crate::state::{CellularActive, Idle, PoweredOff, StateKind};
use crate::urc::RegistrationStatus;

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
    base_url: "https://api.pet-tracker.test",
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
    let log = transcript(&sim);
    for command in [
        "AT+CPIN?",
        "AT+CNMP=38",
        "AT+CMNB=1",
        "AT+CEREG?",
        "AT+CSQ",
        "AT+CNCFG=0,1,\"iot.1nce.net\"",
        "AT+CNACT=0,1",
    ] {
        assert!(log.contains(command), "{command} missing from\n{log}");
    }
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
    let (_modem, _) = block_on(idle.attach_cellular(&CellularConfig::new("iot.test"))).unwrap();
    assert!(!transcript(&sim).contains("AT+CNACT=0,1"));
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
        "AT+SHCONF=\"URL\",\"https://api.pet-tracker.test\"",
        "AT+SHCONF=\"BODYLEN\",1024",
        "AT+SHCONF=\"HEADERLEN\",350",
        "AT+CSSLCFG=\"sslversion\",1,3",
        "AT+CSSLCFG=\"sni\",1,\"api.pet-tracker.test\"",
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
        base_url: "http://api.pet-tracker.test",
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
