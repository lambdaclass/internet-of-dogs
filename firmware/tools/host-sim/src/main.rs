//! `host-sim`: prints the summary of the portable firmware crates, runs the
//! milestone 1 multi-wake fault scenario and validates the board partition
//! table. Exits non-zero if the scenario loses a durably queued fix or the
//! partition table is invalid.

use std::process::ExitCode;

use host_sim::partitions::{self, BOARD_PARTITIONS_CSV, FLASH_SIZE};
use host_sim::report::Summary;
use host_sim::scenario;

fn main() -> ExitCode {
    print!("{Summary}");

    println!();
    match scenario::run() {
        Ok(outcome) => {
            print!("{outcome}");
            if !outcome
                .deliverable_fixes()
                .is_subset(&outcome.backend_fixes)
            {
                eprintln!("[scenario] a durably queued fix never reached the backend");
                return ExitCode::FAILURE;
            }
        }
        Err(error) => {
            eprintln!("[scenario] storage error: {error}");
            return ExitCode::FAILURE;
        }
    }

    let required = [
        storage::CONFIG_PARTITION_LABEL,
        storage::TELEMETRY_PARTITION_LABEL,
    ];
    let table = partitions::parse(BOARD_PARTITIONS_CSV)
        .and_then(|table| partitions::validate(&table, FLASH_SIZE, &required).map(|()| table));
    match table {
        Ok(table) => {
            println!("\n[partitions] boards/lilygo-t-sim7080g-s3/partitions.csv: valid");
            for partition in &table {
                println!("  {partition}");
            }
            println!(
                "  unallocated: {} KiB of {} KiB",
                partitions::unallocated_bytes(&table, FLASH_SIZE) / 1024,
                FLASH_SIZE / 1024
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("\n[partitions] invalid partition table: {error}");
            ExitCode::FAILURE
        }
    }
}
