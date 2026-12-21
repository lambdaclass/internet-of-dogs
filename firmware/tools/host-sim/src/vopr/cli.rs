//! `host-sim vopr`: command-line options and the seed-suite driver.
//!
//! ```text
//! host-sim vopr (--backend-url http://host:port | --mock)
//!               [--seed <u64|0xhex>] [--seeds <s1,s2,...>] [--random-seeds <N>]
//!               [--wakes <N>]                 # default 50
//!               [--profile <auto|mix|storm|flash-cuts|reorder-config|eviction-malformed>]
//!               [--epoch-unix <u32>]          # default 1775001600 (2026-04-01T00:00:00Z)
//!               [--check-determinism]         # run the first seed twice, compare hashes
//!               [--concurrency-check]         # parallel PATCH + POST lock-contention test
//!               [--dump-trace]                # print the full trace of passing runs too
//! ```
//!
//! Without a seed option the five curated CI seeds `0x5eed0000..=0x5eed0004`
//! run (one per profile with `--profile auto`, which maps `seed % 5` to a
//! profile). Any failure prints the seed, the profile, the broken
//! invariant, the trace tail and the command that replays it, and the
//! process exits non-zero.
//!
//! Every device route of the backend needs an owner session, so one
//! invocation signs in exactly one throwaway owner through the development
//! sign-in ([`super::owner_api`], `POST /api/v1/auth/dev-session`: start
//! the API with `DEV_AUTH_ENABLED=true`) and runs every seed, the
//! determinism re-run and the concurrency smoke as that owner.

use std::io::Write;
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::oracle::{Violation, run_concurrency_smoke};
use super::prng::{Rng, mix64};
use super::workload::Profile;
use super::{DEFAULT_EPOCH_UNIX, DEFAULT_WAKES, Failure, RunConfig, owner_api, run_with_api};
use crate::mock_backend::MockBackend;

/// The seeds `host-sim vopr` runs when none is given (and CI runs on every
/// PR): one per profile.
pub const CURATED_SEEDS: [u64; 5] = [
    0x5eed_0000,
    0x5eed_0001,
    0x5eed_0002,
    0x5eed_0003,
    0x5eed_0004,
];
/// Rounds of the concurrency smoke test.
pub const CONCURRENCY_ROUNDS: usize = 10;

/// The usage text.
pub const USAGE: &str = "usage: host-sim vopr (--backend-url http://host:port | --mock) \
[--seed <u64|0xhex>] [--seeds <s1,s2,...>] [--random-seeds <N>] [--wakes <N>] \
[--profile <auto|mix|storm|flash-cuts|reorder-config|eviction-malformed>] \
[--epoch-unix <u32>] [--check-determinism] [--concurrency-check] [--dump-trace]";

/// Which backend to run against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A real backend.
    Url(String),
    /// The in-process mock.
    Mock,
}

/// Parsed options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Backend.
    pub target: Target,
    /// Explicit seeds, in order.
    pub seeds: Vec<u64>,
    /// Extra random seeds to draw.
    pub random_seeds: usize,
    /// Fault-phase wakes per run.
    pub wakes: usize,
    /// `None`: `auto` (`seed % 5`).
    pub profile: Option<Profile>,
    /// Logical epoch.
    pub epoch_unix: u32,
    /// Run the first seed twice and compare trace hashes.
    pub check_determinism: bool,
    /// Run the lock-contention smoke test.
    pub concurrency_check: bool,
    /// Print the trace of passing runs.
    pub dump_trace: bool,
}

/// Parses `0x`-prefixed hex or decimal.
fn parse_u64(text: &str) -> Result<u64, String> {
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16),
        None => text.replace('_', "").parse::<u64>(),
    };
    parsed.map_err(|_| format!("not a u64: {text:?}"))
}

/// Parses the arguments after `vopr`.
///
/// # Errors
///
/// A message for the user (print it with [`USAGE`]).
pub fn parse_args(args: &[&str]) -> Result<Options, String> {
    let mut target = None;
    let mut seeds = Vec::new();
    let mut random_seeds = 0;
    let mut wakes = DEFAULT_WAKES;
    let mut profile = None;
    let mut epoch_unix = DEFAULT_EPOCH_UNIX;
    let mut check_determinism = false;
    let mut concurrency_check = false;
    let mut dump_trace = false;
    let mut iter = args.iter();
    while let Some(&arg) = iter.next() {
        let mut value = |name: &str| {
            iter.next()
                .copied()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg {
            "--backend-url" => target = Some(Target::Url(value(arg)?.to_owned())),
            "--mock" => target = Some(Target::Mock),
            "--seed" => seeds.push(parse_u64(value(arg)?)?),
            "--seeds" => {
                for seed in value(arg)?
                    .split(',')
                    .filter(|seed| !seed.trim().is_empty())
                {
                    seeds.push(parse_u64(seed.trim())?);
                }
            }
            "--random-seeds" => {
                random_seeds = value(arg)?
                    .parse()
                    .map_err(|_| "--random-seeds needs a count".to_owned())?;
            }
            "--wakes" => {
                wakes = value(arg)?
                    .parse()
                    .map_err(|_| "--wakes needs a count".to_owned())?;
            }
            "--profile" => {
                let name = value(arg)?;
                profile = if name == "auto" {
                    None
                } else {
                    Some(Profile::parse(name).ok_or_else(|| format!("unknown profile {name:?}"))?)
                };
            }
            "--epoch-unix" => {
                epoch_unix = value(arg)?
                    .parse()
                    .map_err(|_| "--epoch-unix needs Unix seconds".to_owned())?;
            }
            "--check-determinism" => check_determinism = true,
            "--concurrency-check" => concurrency_check = true,
            "--dump-trace" => dump_trace = true,
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    let target = target.ok_or("one of --backend-url or --mock is required")?;
    if wakes == 0 {
        return Err("--wakes must be at least 1".to_owned());
    }
    if seeds.is_empty() && random_seeds == 0 {
        seeds.extend(CURATED_SEEDS);
    }
    Ok(Options {
        target,
        seeds,
        random_seeds,
        wakes,
        profile,
        epoch_unix,
        check_determinism,
        concurrency_check,
        dump_trace,
    })
}

/// `count` seeds drawn from the clock and the process id (printed, so any
/// of them can be replayed).
#[must_use]
pub fn random_seeds(count: usize) -> Vec<u64> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let entropy = u64::try_from(nanos & u128::from(u64::MAX)).unwrap_or(0)
        ^ u64::from(std::process::id()).rotate_left(32);
    let mut rng = Rng::new(mix64(entropy));
    (0..count).map(|_| rng.next_u64()).collect()
}

fn report_failure(failure: &Failure) {
    eprintln!("{failure}");
}

/// Runs `host-sim vopr` with the arguments after `vopr`; prints progress to
/// stdout and failures to stderr.
pub fn main(args: &[&str]) -> ExitCode {
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mock;
    let (url, is_mock) = match &options.target {
        Target::Url(url) => (url.clone(), false),
        Target::Mock => match MockBackend::start() {
            Ok(started) => {
                mock = started;
                (mock.base_url(), true)
            }
            Err(error) => {
                eprintln!("[vopr] cannot start the mock backend: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    // One owner for the whole invocation (see the module docs).
    let api = match owner_api(&url) {
        Ok(api) => api,
        Err(violation) => {
            eprintln!("[vopr] FAIL: cannot prepare the backend at {url}: {violation}");
            return ExitCode::FAILURE;
        }
    };
    let session = api
        .session_token()
        .map_or_else(|| "<none>".to_owned(), ToString::to_string);
    println!("[vopr] owner signed in once for this invocation (session {session})");
    let mut seeds = options.seeds.clone();
    let drawn = random_seeds(options.random_seeds);
    if !drawn.is_empty() {
        let list: Vec<String> = drawn.iter().map(|seed| format!("0x{seed:x}")).collect();
        println!("[vopr] random seeds: {}", list.join(","));
    }
    seeds.extend(drawn);

    let suite = Instant::now();
    let mut failures = 0_usize;
    // Telemetry rows and devices this invocation wrote to the backend, so a
    // caller can check the database count exactly (CI does, with psql).
    let mut rows = 0_usize;
    let mut devices = 0_usize;
    let mut stdout = std::io::stdout();
    for (index, seed) in seeds.iter().enumerate() {
        let config = RunConfig {
            seed: *seed,
            profile: options.profile.unwrap_or_else(|| Profile::for_seed(*seed)),
            wakes: options.wakes,
            epoch_unix: options.epoch_unix,
        };
        let report = match run_with_api(&api, &config, is_mock) {
            Ok(report) => report,
            Err(failure) => {
                report_failure(&failure);
                failures += 1;
                continue;
            }
        };
        println!(
            "[vopr] PASS seed=0x{:x} profile={} wakes={} recovery_wakes={} trace_hash={} elapsed_ms={}",
            config.seed,
            config.profile,
            config.wakes,
            report.stats.recovery_wakes,
            report.trace_hash,
            report.elapsed.as_millis()
        );
        println!("{}", report.stats);
        rows += report.history.len();
        devices += 1;
        if options.dump_trace {
            for line in report.trace.lines() {
                println!("    {line}");
            }
        }
        let _ = stdout.flush();
        if index == 0 && options.check_determinism {
            match run_with_api(&api, &config, is_mock) {
                Ok(again) if again.trace_hash == report.trace_hash => {
                    rows += again.history.len();
                    devices += 1;
                    println!(
                        "[vopr] DETERMINISM PASS seed=0x{:x}: two runs, trace_hash {} == {} ({} lines)",
                        config.seed,
                        report.trace_hash,
                        again.trace_hash,
                        again.trace.lines().len()
                    );
                }
                Ok(again) => {
                    let first_difference = report
                        .trace
                        .lines()
                        .iter()
                        .zip(again.trace.lines())
                        .position(|(a, b)| a != b)
                        .unwrap_or_else(|| {
                            report.trace.lines().len().min(again.trace.lines().len())
                        });
                    let line = |lines: &[String]| {
                        lines
                            .get(first_difference)
                            .cloned()
                            .unwrap_or_else(|| "<end of trace>".to_owned())
                    };
                    report_failure(&Failure {
                        config: config.clone(),
                        backend_url: (!is_mock).then(|| url.clone()),
                        violation: Violation::new(
                            "determinism",
                            format!(
                                "trace_hash {} != {}; first difference at line {}:\n    run 1: {}\n    run 2: {}",
                                report.trace_hash,
                                again.trace_hash,
                                first_difference + 1,
                                line(report.trace.lines()),
                                line(again.trace.lines())
                            ),
                        ),
                        wake: None,
                        trace_tail: Vec::new(),
                    });
                    failures += 1;
                }
                Err(failure) => {
                    report_failure(&failure);
                    failures += 1;
                }
            }
        }
    }

    if options.concurrency_check {
        match run_concurrency_smoke(&api, CONCURRENCY_ROUNDS, options.epoch_unix) {
            Ok(report) => {
                rows += report.points;
                devices += 1;
                println!(
                    "[vopr] CONCURRENCY PASS: {} rounds of simultaneous PATCH + POST: no 5xx, {} rows stored once, config v{} reached (patch won the row lock in {} rounds)",
                    report.rounds, report.points, report.final_version, report.patch_first
                );
            }
            Err(violation) => {
                eprintln!("[vopr] CONCURRENCY FAIL: {violation}");
                failures += 1;
            }
        }
    }

    let elapsed = suite.elapsed();
    if failures == 0 {
        println!(
            "[vopr] BACKEND rows={rows} devices={devices} (telemetry rows and devices this invocation created)"
        );
        println!(
            "[vopr] ALL PASS: {} seed(s) x {} wakes in {:.1} s",
            seeds.len(),
            options.wakes,
            elapsed.as_secs_f64()
        );
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "[vopr] {failures} failure(s) over {} seed(s) in {:.1} s",
            seeds.len(),
            elapsed.as_secs_f64()
        );
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_ci_command() {
        let options = parse_args(&[
            "--backend-url",
            "http://localhost:8080",
            "--seeds",
            "0x5eed0000,0x5eed0001, 7",
            "--wakes",
            "50",
            "--check-determinism",
            "--concurrency-check",
        ])
        .unwrap();
        assert_eq!(
            options.target,
            Target::Url("http://localhost:8080".to_owned())
        );
        assert_eq!(options.seeds, [0x5eed_0000, 0x5eed_0001, 7]);
        assert_eq!(options.wakes, 50);
        assert!(options.check_determinism && options.concurrency_check);
        assert_eq!(options.profile, None);
    }

    #[test]
    fn defaults_and_errors() {
        let options = parse_args(&["--mock"]).unwrap();
        assert_eq!(options.seeds, CURATED_SEEDS);
        assert_eq!(options.epoch_unix, DEFAULT_EPOCH_UNIX);
        let options = parse_args(&["--mock", "--random-seeds", "3", "--profile", "storm"]).unwrap();
        assert!(options.seeds.is_empty());
        assert_eq!(options.profile, Some(Profile::Storm));
        assert_eq!(parse_u64("0x5EED_0000"), Ok(0x5eed_0000));
        for bad in [
            &[][..],
            &["--mock", "--wakes", "0"],
            &["--mock", "--profile", "nope"],
            &["--mock", "--seed"],
            &["--mock", "--seed", "0xzz"],
            &["--bogus"],
        ] {
            assert!(parse_args(bad).is_err(), "{bad:?}");
        }
        assert_eq!(random_seeds(4).len(), 4);
    }
}
