//! End-to-end smoke test: the portable crates link together on the host, the
//! summary reflects their real behaviour, and the board partition table is
//! sound.

use host_sim::drivers::{self, DEMO_DEVICE_ID, gnss_pipeline, modem_duty_cycle, pmu_bring_up};
use host_sim::partitions::{self, BOARD_PARTITIONS_CSV, FLASH_SIZE, PartitionType};
use host_sim::report::Summary;
use sim7080g::state::StateKind;
use tracker_core::UploadOutcome;

#[test]
fn summary_covers_every_portable_crate() {
    let summary = Summary.to_string();
    for needle in [
        "[tracker-core]",
        "[sim7080g]",
        "[axp2101]",
        "[storage]",
        "DC1 (ESP32-S3 core) is not controllable",
        "telemetry batch budget 960 B",
        "AT+SHREQ POST = 3",
        "DC3 3000 mV -> code 102",
        "+CGNSINF: 1,1,20261214143000.000",
        "\"recorded_at\":\"2026-12-14T14:30:00Z\"",
        "simulated wake: PoweredOff -> Idle -> GnssActive -> Idle -> CellularActive -> Idle -> PoweredOff",
        "-> 201 Accepted",
        "bring-up (init_t_sim7080g_s3 on SimPmu): 9 writes",
        "DC1 untouched: true; 0x82 written: false; re-run writes: 0",
        "rejected: true (0 I2C transactions)",
        "battery 4012 mV",
    ] {
        assert!(
            summary.contains(needle),
            "summary is missing `{needle}`:\n{summary}"
        );
    }
}

#[test]
fn modem_cycle_never_holds_gnss_and_cellular_together() {
    let cycle = modem_duty_cycle().unwrap();
    let states = cycle.states;
    assert_eq!(states.first(), Some(&StateKind::PoweredOff));
    assert_eq!(states.last(), Some(&StateKind::PoweredOff));
    for pair in states.windows(2) {
        assert!(
            !matches!(
                pair,
                [StateKind::GnssActive, StateKind::CellularActive]
                    | [StateKind::CellularActive, StateKind::GnssActive]
            ),
            "direct RF handover: {pair:?}"
        );
    }
    assert!(cycle.shutdown.graceful && cycle.shutdown.rails_off);
    assert_eq!(cycle.response.status, 201);
    assert_eq!(cycle.response.outcome, UploadOutcome::Accepted);
    assert_eq!(cycle.stats.boots, 1);
    assert_eq!(cycle.stats.http_requests, 1);
}

#[test]
fn uploaded_body_is_the_backend_telemetry_request() {
    let cycle = modem_duty_cycle().unwrap();
    // The JSON is checked field by field in `sim7080g`; here, only that the
    // wake attached the PMU battery reading and the attach-time RSSI.
    assert!(cycle.body.starts_with('{') && cycle.body.ends_with('}'));
    assert!(cycle.body.contains("\"battery_pct\":87"), "{}", cycle.body);
    assert!(cycle.body.contains("\"signal_rssi\":-73"), "{}", cycle.body);
    let uuid = tracker_core::config::format_uuid(&DEMO_DEVICE_ID);
    assert!(cycle.body.contains(uuid.as_str()));
}

#[test]
fn gnss_pipeline_and_pmu_bring_up_hold_their_invariants() {
    let gnss = gnss_pipeline().unwrap();
    assert!(gnss.json.contains("\"latitude\":-34.6037"), "{}", gnss.json);
    assert!(gnss.no_fix.is_err());
    let (bytes, packed, offered) = gnss.batch;
    assert!(bytes <= sim7080g::SAFE_BATCH_BODY_BYTES);
    assert!(packed >= 1 && packed < offered);

    let pmu = pmu_bring_up().unwrap();
    assert!(!pmu.dc1_violated && !pmu.dc1_voltage_written);
    assert!(pmu.bldo1_disable_rejected);
    assert_eq!(pmu.bldo1_disable_transactions, 0);
    assert_eq!(pmu.rerun_writes, 0);
    assert_eq!(drivers::register_name(0x84), "Dc3Voltage");
}

#[test]
fn board_partition_table_is_valid() {
    let table = partitions::parse(BOARD_PARTITIONS_CSV).unwrap();
    let required = [
        storage::CONFIG_PARTITION_LABEL,
        storage::TELEMETRY_PARTITION_LABEL,
    ];
    partitions::validate(&table, FLASH_SIZE, &required).unwrap();

    let names: Vec<&str> = table.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["otadata", "app0", "app1", "config", "telemetry"]);

    let app_slots: Vec<_> = table
        .iter()
        .filter(|p| p.kind == PartitionType::App)
        .collect();
    assert_eq!(app_slots.len(), 2, "two OTA slots");
    assert!(app_slots.iter().all(|slot| slot.size == 3 * 1024 * 1024));

    let telemetry = table
        .iter()
        .find(|p| p.name == storage::TELEMETRY_PARTITION_LABEL)
        .unwrap();
    assert_eq!(telemetry.size, 1024 * 1024);
    assert!(table.iter().all(|p| p.end() <= u64::from(FLASH_SIZE)));
}
