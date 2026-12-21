//! `host-sim`: prints the summary of the portable firmware crates (including
//! the milestone 2 driver runs), runs the milestone 1 multi-wake fault
//! scenario and the milestone 4 deep-sleep timeline, and validates the board
//! partition table. Exits non-zero if a simulated driver run fails or breaks
//! a power-safety invariant, the scenario loses a durably queued fix, the
//! deep-sleep timeline breaks an invariant (clock vs RTC timer,
//! reconciliation, breaker), or the partition table is invalid.
//!
//! `host-sim e2e --backend-url http://localhost:8080` runs the milestone 3
//! end-to-end flow against a real backend; `host-sim e2e --mock` runs it
//! against the in-process mock backend. Exits non-zero on any failed
//! expectation.
//!
//! Against a real backend, `e2e` and `vopr` sign in as a throwaway owner
//! through `POST /api/v1/auth/dev-session`, so the API must run with
//! `DEV_AUTH_ENABLED=true` (development only; `APP_ENV=production` refuses
//! it).
//!
//! `host-sim provision ... --out config.bin` builds a verified image of the
//! board's `config` partition holding the collar's runtime provisioning
//! (milestone 5) and prints the `espflash write-bin` command that installs
//! it; `host-sim inspect-config config.bin` shows what an image holds. The
//! token is never printed.
//!
//! `host-sim vopr (--backend-url http://localhost:8080 | --mock) [--seed S]
//! ...` runs the milestone V4 deterministic fault simulation (see
//! `host_sim::vopr::cli`). Exits non-zero on any broken invariant, after
//! printing the seed and the command that replays it.

use std::process::ExitCode;

use host_sim::deep_sleep;
use host_sim::drivers;
use host_sim::e2e;
use host_sim::mock_backend::MockBackend;
use host_sim::partitions::{self, BOARD_PARTITIONS_CSV, FLASH_SIZE};
use host_sim::provision::{self, INSPECT_USAGE, PROVISION_USAGE, TOKEN_ENV};
use host_sim::report::Summary;
use host_sim::scenario;
use host_sim::vopr;

const USAGE: &str = "usage: host-sim [e2e (--backend-url http://host:port | --mock) | vopr ...]
       host-sim provision --help
       host-sim inspect-config <path>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => summary(),
        ["e2e", "--backend-url", url] => run_e2e(url),
        ["vopr", rest @ ..] => vopr::cli::main(rest),
        ["e2e", "--mock"] => match MockBackend::start() {
            Ok(mock) => run_e2e(&mock.base_url()),
            Err(error) => {
                eprintln!("[e2e] cannot start the mock backend: {error}");
                ExitCode::FAILURE
            }
        },
        ["provision", "--help" | "-h"] => {
            println!("usage: {PROVISION_USAGE}");
            ExitCode::SUCCESS
        }
        ["provision", rest @ ..] => {
            match provision::provision(rest, std::env::var(TOKEN_ENV).ok()) {
                Ok(report) => {
                    print!("{report}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("[provision] {error}\nusage: {PROVISION_USAGE}");
                    ExitCode::FAILURE
                }
            }
        }
        ["inspect-config", path] => match provision::inspect(std::path::Path::new(path)) {
            Ok(report) => {
                print!("{report}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("[inspect-config] {error}\nusage: {INSPECT_USAGE}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}\n{}", vopr::cli::USAGE);
            ExitCode::from(2)
        }
    }
}

fn run_e2e(base_url: &str) -> ExitCode {
    let mut stdout = std::io::stdout();
    match e2e::run(base_url, &mut stdout) {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("[e2e] FAIL: {error}");
            ExitCode::FAILURE
        }
    }
}

fn summary() -> ExitCode {
    print!("{Summary}");

    if let Err(error) = check_drivers() {
        eprintln!("[drivers] {error}");
        return ExitCode::FAILURE;
    }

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

    println!();
    match deep_sleep::run() {
        Ok(timeline) => {
            print!("{timeline}");
            let violations = timeline.violations();
            if !violations.is_empty() {
                for violation in violations {
                    eprintln!("[deep-sleep] {violation}");
                }
                return ExitCode::FAILURE;
            }
        }
        Err(error) => {
            eprintln!("[deep-sleep] storage error: {error}");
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

/// Re-runs the simulated driver flows and enforces their invariants.
fn check_drivers() -> Result<(), String> {
    let pmu = drivers::pmu_bring_up()?;
    if pmu.dc1_violated || pmu.dc1_voltage_written {
        return Err("PMU bring-up touched DC1".to_owned());
    }
    if !pmu.bldo1_disable_rejected || pmu.bldo1_disable_transactions != 0 {
        return Err("BLDO1 disable was not rejected before I2C".to_owned());
    }
    drivers::gnss_pipeline()?;
    let cycle = drivers::modem_duty_cycle()?;
    if !(cycle.shutdown.graceful && cycle.shutdown.rails_off) {
        return Err(format!("unclean power-off: {:?}", cycle.shutdown));
    }
    Ok(())
}
