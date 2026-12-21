//! Milestone V4: deterministic end-to-end fault simulation (a VOPR in the
//! style of TigerBeetle's).
//!
//! One run ([`run`]) takes a `u64` seed and:
//!
//! 1. generates the whole fault-phase schedule from the seed
//!    ([`workload::generate`]): battery and charger, GNSS positions inside
//!    or outside the Home safe zone, no-fix and future-dated (malformed)
//!    fixes, coverage outages, `5xx`/`429` storms, flash power cuts on the
//!    telemetry and config partitions with every tear mode, and owner
//!    `PATCH`es of the configuration;
//! 2. provisions a fresh device and a 150 m safe zone on the backend
//!    (`--backend-url`, e.g. `backend/docker-compose.yml`, or the
//!    in-process [`crate::mock_backend`]), as a throwaway owner: every
//!    device route needs an owner session, so [`run`] signs in one new
//!    owner per call through `POST /api/v1/auth/dev-session` (the API must
//!    run with `DEV_AUTH_ENABLED=true`), and [`run_with_api`] reuses the
//!    session of the client it is given (`host-sim vopr` signs in once and
//!    reuses it for every seed, the determinism re-run and the concurrency
//!    smoke);
//! 3. runs the real collar firmware ([`collar`]) wake by wake. Every upload
//!    is a real HTTP request through a seeded fault-injecting reverse proxy
//!    ([`proxy`]) that drops requests, loses answers after the backend
//!    committed (`504`), injects `5xx`/`429`, holds and reorders requests,
//!    replays late duplicates, and patches the configuration right before
//!    (or between) uploads;
//! 4. appends a fault-free recovery tail until the queue is drained,
//!    nothing is held by the proxy, and the collar runs the backend's
//!    latest configuration, failing if that takes more wakes than the
//!    bound computed when uploads resume;
//! 5. checks every invariant with an independent reference model
//!    ([`oracle`]) against the backend's history, alerts and configuration,
//!    and hashes the logical trace ([`trace`]).
//!
//! Same seed, same trace hash: nothing in the trace depends on wall-clock
//! time, thread scheduling, ids the backend assigns, or the owner account
//! (its session token never leaves [`BackendApi`] and the proxy's
//! `Authorization` header).
//!
//! `max_batches_per_wake` is kept at `2..=6` in generated patches: with
//! `1`, a malformed fix in the oldest batch stalls the queue, because the
//! wake cycle's one-fix-at-a-time isolation does not persist across wakes
//! and the single allowed request is always the full batch again (a
//! liveness gap in `tracker-core::cycle::flush_queue`, reported with the
//! V4 work rather than fixed here).

pub mod cli;
pub mod collar;
pub mod oracle;
pub mod prng;
pub mod proxy;
pub mod trace;
pub mod workload;

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tracker_core::cycle::{FlushStatus, QueueWrite};
use tracker_core::{BatteryPercent, DeviceConfig, TrackingMode, parse_uuid};

use crate::backend_api::{AlertRecord, BackendApi, HistoryPoint};
use collar::{Collar, CollarError, WakeResult, gnss_fix, probe_capacity};
use oracle::{
    ExchangeObservation, Expectations, ExpectedFix, Oracle, Violation, WakeObservation,
    check_alerts, check_config_monotonic, check_counters, check_history,
};
use proxy::{ActionCounts, Proxy, ProxyController, WakeRegime};
use trace::{
    DbAlert, DbPoint, ExchangeRecord, Header, PatchRecord, ReleaseRecord, Trace, WakeRecord, offset,
};
use workload::{
    FUTURE_FIX_BASE, FlashTarget, Gnss, HOME, PatchEvent, Profile, SAFE_ZONE_RADIUS_M, WakePlan,
    is_inside,
};

/// Default logical epoch: 2026-04-01T00:00:00Z (after the GNSS driver's
/// 2026-01-01 floor, and in the past for the backend's clock-skew check).
pub const DEFAULT_EPOCH_UNIX: u32 = 1_775_001_600;
/// Default fault-phase wakes.
pub const DEFAULT_WAKES: usize = 50;
/// Hard cap on recovery-tail wakes (the upload backoff alone can need
/// `2070 s / 15 s` = 138 wakes in Live mode).
pub const MAX_RECOVERY_WAKES: usize = 300;
/// Fixed part of the convergence bound, wakes.
pub const CONVERGENCE_BASE_WAKES: usize = 6;
/// Full fixes one batch request is guaranteed to carry
/// (`sim7080g::GUARANTEED_BATCH_FIXES`).
const GUARANTEED_BATCH_FIXES: usize = 4;
/// Wakes one malformed fix in the oldest batch may cost before isolation
/// drops it (`tracker_core::cycle::MAX_BATCH_FIXES`).
const WAKES_PER_MALFORMED: usize = 8;
/// Backlog fixes leave this many free slots before the queue evicts.
const BACKLOG_MARGIN: usize = 3;
/// A relay only acknowledges points recorded within a year of the epoch.
const RELAY_HORIZON_S: u32 = 365 * 86_400;
/// Trace lines printed with a failure.
const FAILURE_TRACE_LINES: usize = 30;

/// Parameters of one run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunConfig {
    /// The seed.
    pub seed: u64,
    /// Fault profile.
    pub profile: Profile,
    /// Fault-phase wakes.
    pub wakes: usize,
    /// Logical epoch (wall clock of the first wake), Unix seconds.
    pub epoch_unix: u32,
}

impl RunConfig {
    /// A run of `seed` with the profile `--profile auto` picks.
    #[must_use]
    pub fn for_seed(seed: u64, wakes: usize) -> Self {
        Self {
            seed,
            profile: Profile::for_seed(seed),
            wakes,
            epoch_unix: DEFAULT_EPOCH_UNIX,
        }
    }
}

/// How a run went, for summaries and tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Fault-phase wakes.
    pub wakes: usize,
    /// Recovery-tail wakes until convergence.
    pub recovery_wakes: usize,
    /// The convergence bound, wakes after uploads resumed.
    pub convergence_bound: usize,
    /// The recovery-tail wake (1-based) where uploads resumed and the bound
    /// started; earlier tail wakes were waiting out an upload backoff.
    pub convergence_start: usize,
    /// Backlog fixes queued before the first wake.
    pub backlog: usize,
    /// Fixes produced (backlog included).
    pub fixes_generated: usize,
    /// Fixes durably queued.
    pub durable: usize,
    /// Rows in `telemetry`.
    pub delivered: usize,
    /// Fixes evicted by the full queue.
    pub evicted: usize,
    /// Fixes dropped as malformed.
    pub malformed_dropped: usize,
    /// Proxy actions.
    pub proxy: ActionCounts,
    /// Owner patches.
    pub owner_patches: usize,
    /// Patches the proxy ran before forwarding.
    pub proxy_patches: usize,
    /// Power cuts that hit the telemetry partition.
    pub queue_cuts_hit: usize,
    /// Power cuts that hit the config partition.
    pub config_cuts_hit: usize,
    /// Planned power cuts that found no operation to interrupt.
    pub cuts_missed: usize,
    /// Cuts that hit, by tear mode (`Before`, `Midway`, `After`).
    pub tears_hit: [usize; 3],
    /// Wakes that never reached deep sleep.
    pub brownouts: usize,
    /// Upstream statuses of batch requests.
    pub upstream_status: BTreeMap<u16, usize>,
    /// Statuses the collar saw.
    pub collar_status: BTreeMap<u16, usize>,
    /// Requests that ended in a transport error (drops and outages).
    pub transport_errors: usize,
    /// Points the backend received after a newer one (ignored for
    /// geofence state).
    pub stale_geofence: u64,
    /// Points ignored for the battery tier.
    pub stale_battery: u64,
    /// Points skipped as duplicates by the backend.
    pub backend_duplicates: u64,
    /// Alerts in the backend.
    pub alerts: usize,
    /// Configuration version reached.
    pub final_config_version: u32,
    /// `RtcState::dropped_queue_full` at the end.
    pub dropped_queue_full: u32,
    /// `RtcState::dropped_malformed` at the end.
    pub dropped_malformed: u32,
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let statuses = |map: &BTreeMap<u16, usize>| {
            map.iter()
                .map(|(status, count)| format!("{status}x{count}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let p = &self.proxy;
        writeln!(
            f,
            "  fixes: generated {} (backlog {}), durable {}, stored {}, evicted {}, malformed dropped {}; rtc dropped_queue_full {}, dropped_malformed {}",
            self.fixes_generated,
            self.backlog,
            self.durable,
            self.delivered,
            self.evicted,
            self.malformed_dropped,
            self.dropped_queue_full,
            self.dropped_malformed
        )?;
        writeln!(
            f,
            "  proxy: {} requests: forward {}, drop {}, lost504 {}, injected {}, hold {}, relay {}, dup-late {}, patch+forward {} ({} between batches); {} late releases",
            p.requests,
            p.forward,
            p.drop,
            p.lost504,
            p.injected,
            p.hold,
            p.relay,
            p.dup_late,
            p.patch_before,
            p.patch_between_batches,
            p.released
        )?;
        writeln!(
            f,
            "  upstream: {} | collar saw: {} + {} transport errors | backend duplicates {}, stale points (geofence/battery) {}/{}",
            statuses(&self.upstream_status),
            statuses(&self.collar_status),
            self.transport_errors,
            self.backend_duplicates,
            self.stale_geofence,
            self.stale_battery
        )?;
        write!(
            f,
            "  flash cuts hit: queue {}, config {} (Before/Midway/After {}/{}/{}), missed {}; brown-outs {} | patches: owner {}, proxy {}; config v{} | alerts {} | recovery {} wakes (bound {} from tail wake {})",
            self.queue_cuts_hit,
            self.config_cuts_hit,
            self.tears_hit[0],
            self.tears_hit[1],
            self.tears_hit[2],
            self.cuts_missed,
            self.brownouts,
            self.owner_patches,
            self.proxy_patches,
            self.final_config_version,
            self.alerts,
            self.recovery_wakes,
            self.convergence_bound,
            self.convergence_start
        )
    }
}

/// A run that kept every invariant.
#[derive(Clone, Debug)]
pub struct RunReport {
    /// What ran.
    pub config: RunConfig,
    /// SHA-256 of the trace, 64 lower-case hex digits.
    pub trace_hash: String,
    /// The logical trace.
    pub trace: Trace,
    /// Counters.
    pub stats: Stats,
    /// The oracle's final expectations.
    pub expectations: Expectations,
    /// The backend's telemetry history.
    pub history: Vec<HistoryPoint>,
    /// The backend's alerts.
    pub alerts: Vec<AlertRecord>,
    /// Stored configuration versions, per wake.
    pub config_versions: Vec<(usize, u32)>,
    /// Wall-clock duration (not part of the trace).
    pub elapsed: Duration,
}

/// A run that broke an invariant (or could not run).
#[derive(Clone, Debug)]
pub struct Failure {
    /// What ran.
    pub config: RunConfig,
    /// Backend base URL, `None` for the in-process mock.
    pub backend_url: Option<String>,
    /// The broken invariant.
    pub violation: Violation,
    /// The wake it was detected in, if any.
    pub wake: Option<usize>,
    /// The last trace lines.
    pub trace_tail: Vec<String>,
}

impl Failure {
    /// The command that replays this run.
    #[must_use]
    pub fn replay_command(&self) -> String {
        replay_command(&self.config, self.backend_url.as_deref())
    }
}

/// The command that replays `config` against `backend_url` (`None`: the
/// in-process mock).
#[must_use]
pub fn replay_command(config: &RunConfig, backend_url: Option<&str>) -> String {
    let target =
        backend_url.map_or_else(|| "--mock".to_owned(), |url| format!("--backend-url {url}"));
    let mut command = format!(
        "cargo run --manifest-path firmware/Cargo.toml -p host-sim -- vopr {target} --seed 0x{:x} --wakes {} --profile {}",
        config.seed, config.wakes, config.profile
    );
    if config.epoch_unix != DEFAULT_EPOCH_UNIX {
        command.push_str(&format!(" --epoch-unix {}", config.epoch_unix));
    }
    command
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "[vopr] FAIL seed=0x{:x} profile={} wakes={}",
            self.config.seed, self.config.profile, self.config.wakes
        )?;
        writeln!(f, "  invariant: {}", self.violation.invariant)?;
        if let Some(wake) = self.wake {
            writeln!(f, "  wake: {wake}")?;
        }
        writeln!(f, "  detail: {}", self.violation.detail)?;
        if !self.trace_tail.is_empty() {
            writeln!(f, "  last trace lines:")?;
            for line in &self.trace_tail {
                writeln!(f, "    {line}")?;
            }
        }
        write!(f, "  replay: {}", self.replay_command())
    }
}

impl std::error::Error for Failure {}

impl From<CollarError> for Violation {
    fn from(error: CollarError) -> Self {
        Self::new("harness", format!("collar: {error}"))
    }
}

/// Owner accounts the VOPR signs in as are labelled with this.
const OWNER_LABEL: &str = "vopr";

/// A client for `backend_url` that is up (`GET /health`) and acts as a
/// new throwaway owner, signed in once through the development sign-in
/// (`POST /api/v1/auth/dev-session`, which needs `DEV_AUTH_ENABLED=true`
/// on the API), to share across every run of an invocation with
/// [`run_with_api`] and [`oracle::run_concurrency_smoke`].
///
/// # Errors
///
/// The URL is invalid, the backend is down, or the sign-in failed (with a
/// hint to set `DEV_AUTH_ENABLED=true` when development sign-in is off).
pub fn owner_api(backend_url: &str) -> Result<BackendApi, Violation> {
    let api = BackendApi::new(backend_url).map_err(harness)?;
    api.health()?;
    api.create_ephemeral_owner(OWNER_LABEL)
        .map_err(|error| harness(format!("signing in the VOPR owner: {error}")))
}

/// Runs one seed against `backend_url` as a new throwaway owner (`mock`
/// tells the replay command to use `--mock`). To run many seeds, sign in
/// once with [`owner_api`] and call [`run_with_api`] instead.
///
/// # Errors
///
/// The first broken invariant, with the trace tail and a replay command.
pub fn run(backend_url: &str, config: &RunConfig, mock: bool) -> Result<RunReport, Box<Failure>> {
    let replay_url = (!mock).then(|| backend_url.to_owned());
    match owner_api(backend_url) {
        Ok(api) => run_as_owner(&api, config, replay_url),
        Err(violation) => Err(Box::new(Failure {
            config: config.clone(),
            backend_url: replay_url,
            violation,
            wake: None,
            trace_tail: Vec::new(),
        })),
    }
}

/// Runs one seed with `api`, reusing its owner session (a new throwaway
/// owner signs in first if it has none). `mock` tells the replay command to use `--mock`.
///
/// # Errors
///
/// The first broken invariant, with the trace tail and a replay command.
pub fn run_with_api(
    api: &BackendApi,
    config: &RunConfig,
    mock: bool,
) -> Result<RunReport, Box<Failure>> {
    let replay_url = (!mock).then(|| api.base_url());
    match api.ensure_owner_session(OWNER_LABEL) {
        Ok(api) => run_as_owner(&api, config, replay_url),
        Err(error) => Err(Box::new(Failure {
            config: config.clone(),
            backend_url: replay_url,
            violation: harness(format!("signing in the VOPR owner: {error}")),
            wake: None,
            trace_tail: Vec::new(),
        })),
    }
}

/// [`run_with_api`] once `api` has an owner session.
fn run_as_owner(
    api: &BackendApi,
    config: &RunConfig,
    replay_url: Option<String>,
) -> Result<RunReport, Box<Failure>> {
    let started = Instant::now();
    let mut trace = Trace::new();
    let mut wake = None;
    match Runner::start(api, config, &mut trace)
        .and_then(|mut runner| runner.run(&mut trace, &mut wake).map(|done| (runner, done)))
    {
        Ok((_runner, done)) => Ok(RunReport {
            config: config.clone(),
            trace_hash: trace.hash(),
            trace,
            stats: done.stats,
            expectations: done.expectations,
            history: done.history,
            alerts: done.alerts,
            config_versions: done.config_versions,
            elapsed: started.elapsed(),
        }),
        Err(violation) => Err(Box::new(Failure {
            config: config.clone(),
            backend_url: replay_url,
            violation,
            wake,
            trace_tail: trace.tail(FAILURE_TRACE_LINES).to_vec(),
        })),
    }
}

struct Done {
    stats: Stats,
    expectations: Expectations,
    history: Vec<HistoryPoint>,
    alerts: Vec<AlertRecord>,
    config_versions: Vec<(usize, u32)>,
}

struct Runner<'c> {
    config: &'c RunConfig,
    api: BackendApi,
    // Declared before `controller` users go away; dropped last.
    proxy: Proxy,
    controller: ProxyController,
    collar: Collar,
    oracle: Oracle,
    device_id: String,
    backend_version: u32,
    plans: Vec<WakePlan>,
    stats: Stats,
}

fn ensure(
    condition: bool,
    invariant: &'static str,
    detail: impl FnOnce() -> String,
) -> Result<(), Violation> {
    if condition {
        Ok(())
    } else {
        Err(Violation::new(invariant, detail()))
    }
}

fn harness(detail: impl fmt::Display) -> Violation {
    Violation::new("harness", detail.to_string())
}

impl<'c> Runner<'c> {
    /// Provisions the run's device as `api`'s owner (`api` must carry an
    /// owner session).
    fn start(
        api: &BackendApi,
        config: &'c RunConfig,
        trace: &mut Trace,
    ) -> Result<Self, Violation> {
        ensure(
            config.epoch_unix >= sim7080g::MIN_VALID_UNIX_TIME + 86_400,
            "harness",
            || "--epoch-unix must be at least one day after 2026-01-01".to_owned(),
        )?;
        let schedule = workload::generate(config.seed, config.profile, config.wakes);
        let api = api.clone();
        api.health()?;

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let created = api.create_device(
            &format!("VOPR 0x{:x}", config.seed),
            &format!("host-sim-vopr-{:x}-{stamp}", config.seed),
        )?;
        ensure(created.token.is_well_formed(), "harness", || {
            format!("device token is not ptk_ + 64 hex ({})", created.token)
        })?;
        ensure(
            created
                .config
                .get("config_version")
                .and_then(serde_json::Value::as_u64)
                == Some(1),
            "harness",
            || format!("new device config is not version 1: {}", created.config),
        )?;
        let uuid = parse_uuid(&created.id)
            .ok_or_else(|| harness(format!("device id {:?} is not a UUID", created.id)))?;
        api.create_safe_zone(
            &created.id,
            "Home",
            (f64::from(HOME.0) / 1e6, f64::from(HOME.1) / 1e6),
            SAFE_ZONE_RADIUS_M,
        )?;

        // The proxy's own configuration patches act as the same owner.
        let proxy = Proxy::start(
            &api.base_url(),
            api.session_token().cloned(),
            config.seed,
            config.epoch_unix.saturating_add(RELAY_HORIZON_S),
        )
        .map_err(|error| harness(format!("starting the proxy: {error}")))?;
        let controller = proxy.controller();
        controller.set_device(&created.id);

        let mut collar = Collar::provision(
            uuid,
            created.token,
            u64::from(config.epoch_unix),
            schedule.queue_sectors,
        )?;
        let capacity = probe_capacity(schedule.queue_sectors)?;
        let mut oracle = Oracle::new(capacity);
        let mut stats = Stats {
            wakes: config.wakes,
            ..Stats::default()
        };
        if schedule.backlog {
            // A collar that was offline for hours before the run: real
            // GNSS fixes, one per minute, all at home, filling the queue to
            // `BACKLOG_MARGIN` fixes below capacity.
            let count = capacity.saturating_sub(BACKLOG_MARGIN);
            let positions = workload::backlog_positions(config.seed, count);
            let mut fixes = Vec::with_capacity(count);
            for (index, north_m) in positions.iter().enumerate() {
                let back = u32::try_from((count - index) * 60).unwrap_or(u32::MAX);
                let at = config.epoch_unix.saturating_sub(back);
                let fix = gnss_fix(*north_m, at, 90)?;
                oracle.generated(expected_fix(&fix, *north_m, false))?;
                fixes.push(fix);
            }
            collar.prefill(&fixes)?;
            stats.backlog = count;
        }
        let scan = times(&collar.scan()?);
        oracle.initial_scan(&scan)?;
        trace.record(Header {
            seed: config.seed,
            profile: config.profile.name(),
            wakes: config.wakes,
            queue_sectors: schedule.queue_sectors,
            backlog: stats.backlog,
        });
        Ok(Self {
            config,
            api,
            proxy,
            controller,
            collar,
            oracle,
            device_id: created.id,
            backend_version: 1,
            plans: schedule.plans,
            stats,
        })
    }

    fn run(&mut self, trace: &mut Trace, wake: &mut Option<usize>) -> Result<Done, Violation> {
        let plans = std::mem::take(&mut self.plans);
        for plan in &plans {
            *wake = Some(plan.wake);
            self.step(plan, "fault", false, trace)?;
        }

        // Recovery: no new faults; every held request is delivered first.
        let mut convergence: Option<(usize, usize)> = None;
        let mut converged = false;
        for index in 1..=MAX_RECOVERY_WAKES {
            let number = self.config.wakes + index;
            *wake = Some(number);
            let queued_before = self.oracle.last_scan().to_vec();
            let plan = WakePlan::recovery(number);
            let result = self.step(&plan, "recovery", index == 1, trace)?;
            if convergence.is_none()
                && !matches!(
                    result.summary.flush.status,
                    FlushStatus::BackoffActive { .. }
                )
            {
                let batches = usize::from(result.config_at_boot.max_batches_per_wake.max(1));
                let per_wake = (GUARANTEED_BATCH_FIXES * batches).saturating_sub(1).max(1);
                let malformed = queued_before
                    .iter()
                    .filter(|at| self.oracle.fix(**at).is_some_and(|fix| fix.malformed))
                    .count();
                let bound = CONVERGENCE_BASE_WAKES
                    + queued_before.len().div_ceil(per_wake)
                    + WAKES_PER_MALFORMED * malformed;
                convergence = Some((index, bound));
                self.stats.convergence_bound = bound;
                self.stats.convergence_start = index;
            }
            let stored = self.collar.load_config()?;
            if self.oracle.last_scan().is_empty()
                && self.controller.held_len() == 0
                && stored.config_version == self.backend_version
            {
                self.stats.recovery_wakes = index;
                converged = true;
                break;
            }
            if let Some((since, bound)) = convergence {
                ensure(index + 1 - since < bound, "bounded-convergence", || {
                    format!(
                        "uploads resumed at recovery wake {since}; {} wakes later {} fixes are still queued, {} requests held, collar config v{} vs backend v{} (bound {bound} wakes)",
                        index + 1 - since,
                        self.oracle.last_scan().len(),
                        self.controller.held_len(),
                        stored.config_version,
                        self.backend_version
                    )
                })?;
            }
        }
        ensure(converged, "bounded-convergence", || {
            format!("no convergence within {MAX_RECOVERY_WAKES} recovery wakes")
        })?;
        *wake = None;
        self.reconcile(trace)
    }

    fn record_patch(&mut self, event: &PatchEvent, trace: &mut Trace) {
        trace.record(PatchRecord(event));
        self.backend_version = self.backend_version.max(event.version);
    }

    fn step(
        &mut self,
        plan: &WakePlan,
        phase: &'static str,
        release_all: bool,
        trace: &mut Trace,
    ) -> Result<WakeResult, Violation> {
        let wake = plan.wake;
        if let Some(patch) = &plan.owner_patch {
            let config = self.api.patch_config(&self.device_id, &patch.to_json())?;
            let version = config
                .get("config_version")
                .and_then(serde_json::Value::as_u64)
                .and_then(|version| u32::try_from(version).ok())
                .ok_or_else(|| harness(format!("PATCH answer without a version: {config}")))?;
            let event = PatchEvent {
                wake,
                trigger: "owner-before-wake".to_owned(),
                version,
                patch: patch.clone(),
            };
            self.record_patch(&event, trace);
            self.stats.owner_patches += 1;
        }
        let releases = if release_all {
            self.controller.flush_all(wake)
        } else {
            self.controller.flush_due(wake)
        };
        for release in &releases {
            trace.record(ReleaseRecord(release));
        }

        self.controller.begin_wake(WakeRegime {
            wake,
            storm: plan.storm,
            faults: plan.faults,
        });
        let proxy_url = self.proxy.base_url();
        let result = self.collar.wake(plan, &proxy_url, &self.controller)?;
        let errors = self.controller.take_errors();
        if let Some(error) = errors.first() {
            return Err(harness(format!("proxy: {error}")));
        }

        // The fix this wake produced, checked against the plan.
        if let Some(fix) = result.summary.fix {
            let at = fix.recorded_at().as_secs();
            let (north_m, malformed, expected_at) = match plan.gnss {
                Gnss::Fix { north_m } => (
                    north_m,
                    false,
                    u32::try_from(result.utc_start.saturating_add(2)).unwrap_or(u32::MAX),
                ),
                Gnss::Malformed { north_m } => (
                    north_m,
                    true,
                    FUTURE_FIX_BASE.saturating_add(u32::try_from(wake).unwrap_or(0)),
                ),
                Gnss::NoFix => {
                    return Err(Violation::new(
                        "gnss-pipeline",
                        format!("wake {wake}: a fix at {at} without a GNSS fix"),
                    ));
                }
            };
            let expected = expected_fix(&fix, north_m, malformed);
            ensure(
                at == expected_at
                    && fix.battery().map(BatteryPercent::get) == Some(plan.battery_pct)
                    && expected.lat_microdeg == HOME.0 + north_m * crate::e2e::MICRODEG_PER_METRE
                    && expected.lon_microdeg == HOME.1,
                "gnss-pipeline",
                || {
                    format!(
                        "wake {wake}: fix {fix:?} differs from the plan {:?}",
                        plan.gnss
                    )
                },
            )?;
            self.oracle.generated(expected)?;
        }

        // Proxy patches, then every upstream commit in upstream order.
        let patches = self.controller.take_patches();
        self.stats.proxy_patches += patches.len();
        for event in &patches {
            self.backend_version = self.backend_version.max(event.version);
        }
        for commit in self.controller.take_commits() {
            *self.stats.upstream_status.entry(commit.status).or_default() += 1;
            self.oracle.observe_commit(&commit)?;
        }

        // What the next boot finds on flash.
        let scan = times(&self.collar.scan()?);
        let observations: Vec<ExchangeObservation> = result
            .exchanges
            .iter()
            .map(|exchange| ExchangeObservation {
                peeked: exchange.peeked.clone(),
                sent: exchange.sent.clone(),
                outcome: exchange.outcome,
            })
            .collect();
        let push_evicted = match result.summary.queue_write {
            QueueWrite::Stored(outcome) => Some(outcome.evicted()),
            QueueWrite::NoFix | QueueWrite::Failed => None,
        };
        self.oracle.observe_wake(&WakeObservation {
            wake,
            committed: result.committed,
            scan_after: &scan,
            exchanges: &observations,
            push_evicted,
            flush_dropped_malformed: result.summary.flush.dropped_malformed,
        })?;
        let stored = self.collar.load_config()?;
        self.oracle
            .observe_config(wake, stored.config_version, self.backend_version)?;

        // Trace and counters.
        for exchange in &result.exchanges {
            let seq = exchange.proxy.as_ref().map(|record| record.seq);
            for event in patches.iter().filter(|event| {
                seq.is_some_and(|seq| {
                    event
                        .trigger
                        .starts_with(&format!("before-forward:seq={seq}:"))
                })
            }) {
                self.record_patch(event, trace);
            }
            let record = exchange.proxy.as_ref();
            trace.record(ExchangeRecord {
                wake,
                seq,
                peeked: exchange.peeked.len(),
                sent: exchange.sent.len(),
                action: record.map(|record| record.action.clone()),
                backend_status: record.and_then(|record| record.backend_status),
                collar_status: record.and_then(|record| record.collar_status),
                outcome: exchange.outcome,
                config_version: exchange.config_version,
            });
            match record.and_then(|record| record.collar_status) {
                Some(status) => *self.stats.collar_status.entry(status).or_default() += 1,
                None => self.stats.transport_errors += 1,
            }
        }
        let rtc = self.collar.rtc();
        trace.record(WakeRecord {
            wake,
            phase,
            t_offset_s: i64::try_from(result.utc_start).unwrap_or(i64::MAX)
                - i64::from(self.config.epoch_unix),
            battery_pct: plan.battery_pct,
            charging: plan.charging,
            gnss: plan.gnss,
            coverage: plan.coverage,
            storm: plan.storm,
            cut: plan.cut.zip(result.cut_hit),
            committed: result.committed,
            summary: result.summary,
            queued_after: scan.len(),
            stored_config_version: stored.config_version,
            dropped_queue_full: rtc.dropped_queue_full,
            dropped_malformed: rtc.dropped_malformed,
            consecutive_failures: rtc.backoff.consecutive_failures(),
        });
        if !result.committed {
            self.stats.brownouts += 1;
        }
        if let (Some(cut), Some(hit)) = (plan.cut, result.cut_hit) {
            if hit {
                match cut.target {
                    FlashTarget::Queue => self.stats.queue_cuts_hit += 1,
                    FlashTarget::Config => self.stats.config_cuts_hit += 1,
                }
                let index = match cut.tear {
                    storage::sim_flash::Tear::Before => 0,
                    storage::sim_flash::Tear::Midway => 1,
                    storage::sim_flash::Tear::After => 2,
                };
                if let Some(slot) = self.stats.tears_hit.get_mut(index) {
                    *slot += 1;
                }
            } else {
                self.stats.cuts_missed += 1;
            }
        }
        Ok(result)
    }

    fn reconcile(&mut self, trace: &mut Trace) -> Result<Done, Violation> {
        let history = self.api.history(&self.device_id)?;
        let alerts = self.api.alerts(&self.device_id)?;
        ensure(alerts.len() < 500, "harness", || {
            "500 alerts: the API limit, cannot reconcile".to_owned()
        })?;
        ensure(history.len() < 5000, "harness", || {
            "5000 rows: the API limit, cannot reconcile".to_owned()
        })?;
        let expectations = self.oracle.expectations();
        check_history(&expectations, &history)?;
        check_alerts(&expectations.alerts, &alerts)?;
        check_config_monotonic(self.oracle.config_versions())?;
        let rtc = self.collar.rtc();
        check_counters(self.oracle.fates(), &rtc)?;
        ensure(
            self.collar.scan()?.is_empty(),
            "telemetry-exactly-once",
            || "the queue is not empty after the recovery tail".to_owned(),
        )?;
        ensure(
            self.collar.zero_to_one_bits() == 0,
            "flash-integrity",
            || {
                format!(
                    "{} bits were written from 0 to 1 without an erase",
                    self.collar.zero_to_one_bits()
                )
            },
        )?;
        ensure(self.collar.queue_formats() == 0, "flash-integrity", || {
            format!(
                "the telemetry queue erased its partition {} times",
                self.collar.queue_formats()
            )
        })?;

        let backend = self.api.get_config(&self.device_id)?;
        let stored = self.collar.load_config()?;
        check_config_matches(&stored, &backend)?;

        // The token never leaks into logs or the trace.
        let token = self.collar.token();
        let rendered = format!("{token} {token:?} {:?}", self.collar);
        ensure(
            !rendered.contains(token.expose())
                && !trace
                    .lines()
                    .iter()
                    .any(|line| line.contains(token.expose())),
            "token-redaction",
            || "the device token appears in a log line or the trace".to_owned(),
        )?;

        // The reconciled logical DB view.
        let epoch = self.config.epoch_unix;
        let mut rows: Vec<&HistoryPoint> = history.iter().collect();
        rows.sort_by_key(|point| point.recorded_at);
        for point in rows {
            trace.record(DbPoint {
                t_offset_s: offset(point.recorded_at, epoch),
                lat_microdeg: proxy::microdegrees(point.latitude),
                lon_microdeg: proxy::microdegrees(point.longitude),
                battery_pct: point.battery_pct,
            });
        }
        let mut sorted: Vec<(u32, &str)> = alerts
            .iter()
            .map(|alert| (alert.recorded_at, alert.alert_type.as_str()))
            .collect();
        sorted.sort_unstable();
        for (recorded_at, alert_type) in sorted {
            trace.record(DbAlert {
                alert_type: alert_type.to_owned(),
                t_offset_s: offset(recorded_at, epoch),
            });
        }

        let fates = self.oracle.fates();
        let stats = &mut self.stats;
        stats.proxy = self.controller.counts();
        stats.fixes_generated = expectations.generated.len();
        stats.durable = fates.durable.len();
        stats.delivered = history.len();
        stats.evicted = fates.evicted.len();
        stats.malformed_dropped = fates.malformed_dropped.len();
        stats.stale_geofence = fates.stale_geofence;
        stats.stale_battery = fates.stale_battery;
        stats.backend_duplicates = fates.backend_duplicates;
        stats.alerts = alerts.len();
        stats.final_config_version = stored.config_version;
        stats.dropped_queue_full = rtc.dropped_queue_full;
        stats.dropped_malformed = rtc.dropped_malformed;
        trace.record(format!(
            "end wakes={} recovery_wakes={} convergence_bound={} rows={} alerts={} config_version={}",
            stats.wakes,
            stats.recovery_wakes,
            stats.convergence_bound,
            stats.delivered,
            stats.alerts,
            stats.final_config_version
        ));
        Ok(Done {
            stats: self.stats.clone(),
            expectations,
            history,
            alerts,
            config_versions: self.oracle.config_versions().to_vec(),
        })
    }
}

fn times(fixes: &[tracker_core::TelemetryFix]) -> Vec<u32> {
    fixes
        .iter()
        .map(|fix| fix.recorded_at().as_secs())
        .collect()
}

fn expected_fix(fix: &tracker_core::TelemetryFix, north_m: i32, malformed: bool) -> ExpectedFix {
    let coordinates = fix.coordinates();
    ExpectedFix {
        recorded_at: fix.recorded_at().as_secs(),
        lat_microdeg: coordinates.latitude().get(),
        lon_microdeg: coordinates.longitude().get(),
        battery_pct: fix.battery().map(BatteryPercent::get),
        inside: is_inside(north_m),
        malformed,
    }
}

/// The collar's stored configuration equals the backend's on the version
/// and all nine tunable fields.
///
/// # Errors
///
/// The first difference.
pub fn check_config_matches(
    stored: &DeviceConfig,
    backend: &serde_json::Value,
) -> Result<(), Violation> {
    let int = |name: &str| backend.get(name).and_then(serde_json::Value::as_u64);
    let mode = match stored.tracking_mode {
        TrackingMode::Normal => "normal",
        TrackingMode::Live => "live",
        TrackingMode::Eco => "eco",
    };
    let fields = [
        ("config_version", u64::from(stored.config_version)),
        ("normal_interval_s", u64::from(stored.normal_interval_s)),
        ("live_interval_s", u64::from(stored.live_interval_s)),
        ("eco_interval_s", u64::from(stored.eco_interval_s)),
        (
            "stationary_max_interval_s",
            u64::from(stored.stationary_max_interval_s),
        ),
        ("stationary_radius_m", u64::from(stored.stationary_radius_m)),
        ("gnss_timeout_warm_s", u64::from(stored.gnss_timeout_warm_s)),
        ("gnss_timeout_cold_s", u64::from(stored.gnss_timeout_cold_s)),
        (
            "max_batches_per_wake",
            u64::from(stored.max_batches_per_wake),
        ),
    ];
    for (name, value) in fields {
        ensure(int(name) == Some(value), "config-convergence", || {
            format!("collar {name} = {value}, backend {backend}")
        })?;
    }
    ensure(
        backend
            .get("tracking_mode")
            .and_then(serde_json::Value::as_str)
            == Some(mode),
        "config-convergence",
        || format!("collar tracking_mode = {mode}, backend {backend}"),
    )
}
