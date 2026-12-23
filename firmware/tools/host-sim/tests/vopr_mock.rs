//! Milestone V4: the deterministic fault simulation (`host_sim::vopr`)
//! against the in-process mock backend (`127.0.0.1:0`), without Docker.
//! The same runs go against `backend/docker-compose.yml` with
//! `cargo run -p host-sim -- vopr --backend-url http://localhost:8080`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test helpers outside #[test] functions may assert freely"
)]

use std::collections::BTreeSet;

use host_sim::backend_api::{AlertRecord, BackendApi, HistoryPoint};
use host_sim::mock_backend::MockBackend;
use host_sim::vopr::cli::CURATED_SEEDS;
use host_sim::vopr::oracle::{
    check_alerts, check_config_monotonic, check_history, run_concurrency_smoke,
};
use host_sim::vopr::workload::Profile;
use host_sim::vopr::{
    DEFAULT_EPOCH_UNIX, RunConfig, RunReport, Stats, owner_api, run, run_with_api,
};

/// `trace_hash` of every curated seed x 50 wakes, recorded at `358b731`. The
/// trace holds only logical values, so every platform gives these hashes,
/// against the mock and against the real backend (CI job `vopr-e2e`).
///
/// A pure refactor leaves them alone. If one changes, diff the output of
/// `host-sim vopr --mock --seed <seed> --dump-trace` before and after, and
/// update the table only if the new behavior is intended.
const GOLDEN_TRACE_HASHES: [(u64, &str); 5] = [
    (
        0x5eed_0000,
        "001de7994c469bcc0ba0314876627303cc60cf0fc135016ba5e8f2009000c501",
    ),
    (
        0x5eed_0001,
        "3a6ba156881ca752e7db7fa3001b8fdfbe5146aed11efcb6615108ed385196b9",
    ),
    (
        0x5eed_0002,
        "f35e146d65ea64eb35848ee54de7825b19c3bbf6f0499f8f4ded1ca014b2bf4b",
    ),
    (
        0x5eed_0003,
        "ad3420609fc5bb106fd4db5cb556118c33b29e4e781abacf097c8052f3a96448",
    ),
    (
        0x5eed_0004,
        "52d33b6f50ad46aff7e4b43f4e7f2d90a6db8bc3daf9eecaff6d984f638cd362",
    ),
];

fn run_on_fresh_mock(config: &RunConfig) -> RunReport {
    let mock = MockBackend::start().unwrap();
    match run(&mock.base_url(), config, true) {
        Ok(report) => report,
        Err(failure) => panic!("{failure}"),
    }
}

#[test]
fn vopr_all_five_profiles_pass_against_mock() {
    let mut profiles = BTreeSet::new();
    let mut total = Stats::default();
    let mut tears = [0; 3];
    for seed in CURATED_SEEDS {
        let config = RunConfig::for_seed(seed, 50);
        let report = run_on_fresh_mock(&config);
        profiles.insert(config.profile.name());
        let stats = &report.stats;
        // Exactly once: every row is a deliverable fix, nothing is missing.
        assert_eq!(stats.delivered, report.history.len());
        assert_eq!(
            report.expectations.deliverable().len(),
            stats.delivered,
            "seed {seed:#x}: deliverable fixes are exactly the stored rows"
        );
        // Converged within the bound, counted from the tail wake where
        // uploads resumed.
        assert!(stats.convergence_start >= 1 && stats.recovery_wakes >= stats.convergence_start);
        assert!(stats.recovery_wakes - stats.convergence_start < stats.convergence_bound);
        total.proxy.add(&stats.proxy);
        total.owner_patches += stats.owner_patches;
        total.proxy_patches += stats.proxy_patches;
        total.queue_cuts_hit += stats.queue_cuts_hit;
        total.config_cuts_hit += stats.config_cuts_hit;
        total.brownouts += stats.brownouts;
        total.evicted += stats.evicted;
        total.malformed_dropped += stats.malformed_dropped;
        total.backlog += stats.backlog;
        total.stale_geofence += stats.stale_geofence;
        total.stale_battery += stats.stale_battery;
        total.backend_duplicates += stats.backend_duplicates;
        total.dropped_queue_full += stats.dropped_queue_full;
        total.dropped_malformed += stats.dropped_malformed;
        total.alerts += stats.alerts;
        for (sum, hit) in tears.iter_mut().zip(stats.tears_hit) {
            *sum += hit;
        }
        for (status, count) in &stats.collar_status {
            *total.collar_status.entry(*status).or_default() += count;
        }
    }
    assert_eq!(
        profiles,
        Profile::ALL.iter().map(|profile| profile.name()).collect(),
        "the curated seeds cover every profile"
    );

    // Every fault class was exercised.
    let proxy = &total.proxy;
    assert!(proxy.drop > 0, "dropped requests: {proxy:?}");
    assert!(proxy.lost504 > 0, "504 after commit: {proxy:?}");
    assert!(proxy.injected > 0, "5xx/429 injections: {proxy:?}");
    let storm_statuses: usize = [429, 500, 502, 503]
        .iter()
        .filter_map(|status| total.collar_status.get(status))
        .sum();
    assert!(storm_statuses > 0, "{:?}", total.collar_status);
    assert!(
        proxy.hold > 0 && proxy.relay > 0 && proxy.dup_late > 0,
        "{proxy:?}"
    );
    assert!(
        proxy.released > 0,
        "delayed and reordered releases: {proxy:?}"
    );
    assert!(proxy.patch_before > 0, "{proxy:?}");
    assert!(proxy.patch_between_batches > 0, "{proxy:?}");
    assert!(total.owner_patches > 0 && total.proxy_patches > 0);
    assert!(total.queue_cuts_hit > 0 && total.config_cuts_hit > 0);
    assert!(
        tears.iter().all(|&hit| hit > 0),
        "tear modes hit: {tears:?}"
    );
    assert!(total.brownouts > 0);
    assert!(total.backlog > 0 && total.evicted > 0);
    assert!(
        total.dropped_queue_full > 0,
        "RtcState counted the evictions"
    );
    assert!(total.malformed_dropped > 0 && total.dropped_malformed > 0);
    assert!(
        total.stale_geofence > 0 && total.stale_battery > 0,
        "out-of-order points"
    );
    assert!(total.backend_duplicates > 0, "409 deduplication");
    assert!(total.alerts > 0);
}

#[test]
fn vopr_curated_seeds_match_the_golden_trace_hashes() {
    assert_eq!(GOLDEN_TRACE_HASHES.map(|(seed, _)| seed), CURATED_SEEDS);
    let changed: Vec<String> = GOLDEN_TRACE_HASHES
        .iter()
        .filter_map(|&(seed, golden)| {
            let actual = run_on_fresh_mock(&RunConfig::for_seed(seed, 50)).trace_hash;
            (actual != golden).then(|| format!("{seed:#x}: golden {golden}, now {actual}"))
        })
        .collect();
    assert!(
        changed.is_empty(),
        "the simulated behavior changed (see GOLDEN_TRACE_HASHES):\n{}",
        changed.join("\n")
    );
}

#[test]
fn vopr_same_seed_produces_identical_trace_hash() {
    for profile in [Profile::ReorderConfig, Profile::FlashCuts] {
        let config = RunConfig {
            seed: 0x00c0_ffee,
            profile,
            wakes: 40,
            epoch_unix: DEFAULT_EPOCH_UNIX,
        };
        let first = run_on_fresh_mock(&config);
        let second = run_on_fresh_mock(&config);
        assert_eq!(first.trace_hash.len(), 64);
        assert!(
            first
                .trace_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        assert_eq!(first.trace.lines(), second.trace.lines());
        assert_eq!(first.trace_hash, second.trace_hash);
    }
}

#[test]
fn vopr_different_seeds_produce_different_trace_hashes() {
    let a = run_on_fresh_mock(&RunConfig {
        profile: Profile::Mix,
        ..RunConfig::for_seed(1, 30)
    });
    let b = run_on_fresh_mock(&RunConfig {
        profile: Profile::Mix,
        ..RunConfig::for_seed(2, 30)
    });
    assert_ne!(a.trace_hash, b.trace_hash);
    // The trace never records ids or tokens the backend assigns.
    assert!(a.trace.lines().iter().all(|line| !line.contains("ptk_")
        && !line.contains("pts_")
        && !line.contains("device_id")));
}

#[test]
fn vopr_oracle_catches_injected_violations() {
    // A run with malformed drops, alerts and config changes.
    let report = run_on_fresh_mock(&RunConfig::for_seed(0x5eed_0004, 50));
    assert_eq!(report.config.profile, Profile::Mix);
    let expectations = &report.expectations;
    let history: &[HistoryPoint] = &report.history;
    let alerts: &[AlertRecord] = &report.alerts;
    assert!(history.len() > 10 && alerts.len() > 2);
    assert!(!expectations.malformed_dropped.is_empty());

    // The unmodified data passes: failures below come from the mutations.
    check_history(expectations, history).unwrap();
    check_alerts(&expectations.alerts, alerts).unwrap();
    check_config_monotonic(&report.config_versions).unwrap();

    // (a) A missing row.
    let missing: Vec<HistoryPoint> = history[1..].to_vec();
    let error = check_history(expectations, &missing).unwrap_err();
    assert_eq!(error.invariant, "telemetry-exactly-once", "{error}");

    // (b) A fabricated row (never generated, never queued).
    let mut fabricated = history.to_vec();
    let mut extra = history[0].clone();
    extra.recorded_at -= 1;
    fabricated.push(extra);
    let error = check_history(expectations, &fabricated).unwrap_err();
    assert_eq!(error.invariant, "no-fabricated-rows", "{error}");

    // (c) A duplicate row.
    let mut duplicated = history.to_vec();
    duplicated.push(history[history.len() / 2].clone());
    let error = check_history(expectations, &duplicated).unwrap_err();
    assert_eq!(error.invariant, "telemetry-exactly-once", "{error}");

    // A row whose payload differs from the queued fix.
    let mut altered = history.to_vec();
    altered[0].latitude += 0.001;
    let error = check_history(expectations, &altered).unwrap_err();
    assert_eq!(error.invariant, "row-payload", "{error}");

    // A malformed fix that made it into the history.
    let dropped = *expectations.malformed_dropped.iter().next().unwrap();
    let fix = expectations.generated[&dropped];
    let mut leaked = history.to_vec();
    leaked.push(HistoryPoint {
        recorded_at: dropped,
        latitude: f64::from(fix.lat_microdeg) / 1e6,
        longitude: f64::from(fix.lon_microdeg) / 1e6,
        battery_pct: fix.battery_pct,
    });
    assert!(check_history(expectations, &leaked).is_err());

    // (d) A regressed config_version.
    let mut versions = report.config_versions.clone();
    let (wake, top) = *versions.last().unwrap();
    assert!(top >= 2);
    versions.push((wake + 1, top - 1));
    let error = check_config_monotonic(&versions).unwrap_err();
    assert_eq!(error.invariant, "config-monotonic", "{error}");

    // (e) A missing alert, then a duplicated one.
    let error = check_alerts(&expectations.alerts, &alerts[1..]).unwrap_err();
    assert_eq!(error.invariant, "alerts-exactly-once", "{error}");
    let mut repeated = alerts.to_vec();
    repeated.push(alerts[0].clone());
    let error = check_alerts(&expectations.alerts, &repeated).unwrap_err();
    assert_eq!(error.invariant, "alerts-exactly-once", "{error}");
    // An alert of the wrong type at the right time.
    let mut retyped = alerts.to_vec();
    retyped[0].alert_type = if retyped[0].alert_type == "low_battery" {
        "critical_battery".to_owned()
    } else {
        "low_battery".to_owned()
    };
    assert!(check_alerts(&expectations.alerts, &retyped).is_err());
}

#[test]
fn vopr_runs_share_one_owner_sign_in() {
    let mock = MockBackend::start().unwrap();
    let api = owner_api(&mock.base_url()).unwrap();
    assert!(
        api.session_token()
            .is_some_and(|token| token.is_well_formed())
    );
    let config = RunConfig {
        profile: Profile::ReorderConfig,
        ..RunConfig::for_seed(3, 20)
    };
    let first = run_with_api(&api, &config, true).unwrap_or_else(|failure| panic!("{failure}"));
    let second = run_with_api(&api, &config, true).unwrap_or_else(|failure| panic!("{failure}"));
    assert_eq!(first.trace_hash, second.trace_hash);
    // The proxy's own PATCHes went through as the owner too.
    assert!(
        first.stats.proxy.patch_before > 0,
        "{:?}",
        first.stats.proxy
    );
    let report = run_concurrency_smoke(&api, 3, DEFAULT_EPOCH_UNIX).unwrap();
    assert_eq!(report.points, 4);
    // Two runs, three devices, one owner: one sign-in, no 401.
    let requests = mock.requests();
    let sign_ins = requests
        .iter()
        .filter(|request| request.path == "/api/v1/auth/dev-session")
        .map(|request| request.status)
        .collect::<Vec<_>>();
    assert_eq!(sign_ins, [200]);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/api/v1/devices")
            .map(|request| request.status)
            .collect::<Vec<_>>(),
        [201, 201, 201]
    );
    assert!(requests.iter().all(|request| request.status != 401));
    // The trace never carries the session token.
    let secret = api.session_token().unwrap().expose().to_owned();
    assert!(
        first
            .trace
            .lines()
            .iter()
            .all(|line| !line.contains(&secret))
    );
    let unauthenticated = host_sim::backend_api::BackendApi::new(&mock.base_url()).unwrap();
    // Without a session, run_with_api signs in one new owner itself.
    run_with_api(&unauthenticated, &config, true).unwrap_or_else(|failure| panic!("{failure}"));
    assert_eq!(
        mock.requests()
            .iter()
            .filter(|request| request.path == "/api/v1/auth/dev-session")
            .count(),
        2
    );
}

#[test]
fn vopr_concurrency_smoke_passes_against_mock() {
    let mock = MockBackend::start().unwrap();
    let api = BackendApi::new(&mock.base_url()).unwrap();
    let report = run_concurrency_smoke(&api, 10, DEFAULT_EPOCH_UNIX).unwrap();
    assert_eq!(report.rounds, 10);
    assert_eq!(report.final_version, 11);
    assert_eq!(report.points, 11);
    // Both requests of every round reached the mock.
    let requests = mock.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method == "PATCH" && request.status == 200)
            .count(),
        10
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.path == "/api/v1/telemetry/batch" && request.status == 201)
            .count(),
        11
    );
}

#[test]
fn vopr_failures_print_a_replay_command() {
    let config = RunConfig {
        seed: 0x5eed_0003,
        profile: Profile::EvictionMalformed,
        wakes: 50,
        epoch_unix: DEFAULT_EPOCH_UNIX,
    };
    assert_eq!(
        host_sim::vopr::replay_command(&config, Some("http://localhost:8080")),
        "cargo run --manifest-path firmware/Cargo.toml -p host-sim -- vopr --backend-url \
         http://localhost:8080 --seed 0x5eed0003 --wakes 50 --profile eviction-malformed"
    );
    // An unreachable backend fails the run with the seed and the replay.
    let failure = run("http://127.0.0.1:9", &config, false).unwrap_err();
    let rendered = failure.to_string();
    assert_eq!(failure.violation.invariant, "harness");
    assert!(rendered.contains("seed=0x5eed0003"), "{rendered}");
    assert!(
        rendered.contains("--seed 0x5eed0003 --wakes 50"),
        "{rendered}"
    );
}
