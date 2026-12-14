//! `host-sim`: prints the M0 summary of the portable firmware crates and
//! validates the board partition table.

use std::process::ExitCode;

use host_sim::partitions::{self, BOARD_PARTITIONS_CSV, FLASH_SIZE};
use host_sim::report::Summary;

fn main() -> ExitCode {
    print!("{Summary}");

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
