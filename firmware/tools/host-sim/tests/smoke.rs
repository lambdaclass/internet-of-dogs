//! End-to-end smoke test: the portable crates link together on the host, the
//! summary reflects their real behaviour, and the board partition table is
//! sound.

use host_sim::partitions::{self, BOARD_PARTITIONS_CSV, FLASH_SIZE, PartitionType};
use host_sim::report::{Summary, modem_duty_cycle};
use sim7080g::state::StateKind;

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
    ] {
        assert!(
            summary.contains(needle),
            "summary is missing `{needle}`:\n{summary}"
        );
    }
}

#[test]
fn modem_cycle_never_holds_gnss_and_cellular_together() {
    let cycle = modem_duty_cycle();
    assert_eq!(cycle.first(), Some(&StateKind::PoweredOff));
    assert_eq!(cycle.last(), Some(&StateKind::PoweredOff));
    for pair in cycle.windows(2) {
        assert!(
            !matches!(
                pair,
                [StateKind::GnssActive, StateKind::CellularActive]
                    | [StateKind::CellularActive, StateKind::GnssActive]
            ),
            "direct RF handover: {pair:?}"
        );
    }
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
