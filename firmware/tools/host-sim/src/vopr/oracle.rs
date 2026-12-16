//! Independent reference model of a VOPR run and its invariants.
//!
//! The oracle never trusts the firmware's or the backend's own account. It
//! is fed three kinds of observations:
//!
//! - **Flash scans**: the fixes actually readable from the telemetry
//!   partition at every boot (reopened from raw bytes, so torn writes are
//!   judged by what really landed), plus the fixes each upload request read
//!   from the queue. A fix seen in either is *durably queued*. Fixes that
//!   leave the queue are classified as acknowledged (popped after a `2xx`
//!   or `409` the collar saw), dropped as malformed (popped after a
//!   single-fix `400`), or evicted (they must be the oldest queued fixes,
//!   and in a completed wake exactly as many as the push reported).
//! - **The proxy's commit log**: every batch that reached the backend, in
//!   backend order. Replaying it through a model of
//!   `backend/src/pet_tracker/ingest.gleam` (dedupe on `recorded_at`,
//!   points sorted oldest first within a batch) yields the rows the backend
//!   must hold, and an independent geofence and battery-tier state machine
//!   yields the alerts it must have raised (stale points ignored).
//! - **Configuration versions** stored on the collar after every wake.
//!
//! The final checks ([`check_history`], [`check_alerts`],
//! [`check_config_monotonic`], [`check_counters`]) are pure functions, so
//! tests can feed them mutated data and see them fail.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Barrier;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tracker_core::{RtcState, UnixTime, UploadOutcome};

use super::proxy::{Commit, microdegrees};
use super::workload::HOME;
use crate::backend_api::{AlertRecord, ApiError, BackendApi, HistoryPoint};

/// A broken invariant (or a harness failure, `invariant == "harness"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// Short invariant name.
    pub invariant: &'static str,
    /// What was observed.
    pub detail: String,
}

impl Violation {
    /// A violation of `invariant`.
    #[must_use]
    pub fn new(invariant: &'static str, detail: impl Into<String>) -> Self {
        Self {
            invariant,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.invariant, self.detail)
    }
}

impl std::error::Error for Violation {}

impl From<ApiError> for Violation {
    fn from(error: ApiError) -> Self {
        Self::new("harness", format!("backend API: {error}"))
    }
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

/// A fix the GNSS produced, as the backend must store it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpectedFix {
    /// `recorded_at`, Unix seconds.
    pub recorded_at: u32,
    /// Latitude, microdegrees.
    pub lat_microdeg: i32,
    /// Longitude, microdegrees.
    pub lon_microdeg: i32,
    /// Battery percentage attached by the wake cycle.
    pub battery_pct: Option<u8>,
    /// Inside the Home safe zone.
    pub inside: bool,
    /// Future-dated: the backend must reject it.
    pub malformed: bool,
}

/// An alert the backend must hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExpectedAlert {
    /// `recorded_at` of the point that raised it.
    pub recorded_at: u32,
    /// `alert_type`.
    pub alert_type: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Normal,
    Low,
    Critical,
}

/// The backend's battery tier rule (`domain/battery.gleam`): worse is
/// immediate at 20 % / 10 %, better needs 25 % (to Normal) or 15 %
/// (Critical to Low).
const fn next_tier(current: Tier, pct: u8) -> Tier {
    match current {
        Tier::Normal if pct <= 10 => Tier::Critical,
        Tier::Normal if pct <= 20 => Tier::Low,
        Tier::Low if pct <= 10 => Tier::Critical,
        Tier::Low | Tier::Critical if pct >= 25 => Tier::Normal,
        Tier::Critical if pct >= 15 => Tier::Low,
        tier => tier,
    }
}

/// One upload request, as the oracle needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExchangeObservation {
    /// `recorded_at` of the fixes read from the queue for the request.
    pub peeked: Vec<u32>,
    /// The ones the request carried (the oldest `fixes_sent`).
    pub sent: Vec<u32>,
    /// What the collar concluded (`None`: transport error).
    pub outcome: Option<UploadOutcome>,
}

/// One wake, as the oracle needs it.
#[derive(Clone, Debug)]
pub struct WakeObservation<'a> {
    /// Wake number.
    pub wake: usize,
    /// The wake reached deep sleep.
    pub committed: bool,
    /// Queue contents at the next boot, oldest first.
    pub scan_after: &'a [u32],
    /// Upload requests, in order.
    pub exchanges: &'a [ExchangeObservation],
    /// Evictions the push reported, if the push completed.
    pub push_evicted: Option<u32>,
    /// `FlushReport::dropped_malformed` of the wake.
    pub flush_dropped_malformed: u32,
}

/// Where every durably queued fix ended up, and counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fates {
    /// Fixes seen on flash (scans or reads by an upload).
    pub durable: BTreeSet<u32>,
    /// Popped after an acknowledgement the collar saw.
    pub acked: BTreeSet<u32>,
    /// Popped after a single-fix `400`.
    pub malformed_dropped: BTreeSet<u32>,
    /// Evicted to make room (never delivered unless an earlier request
    /// committed them).
    pub evicted: BTreeSet<u32>,
    /// Evictions reported by completed wakes (must equal
    /// `RtcState::dropped_queue_full`).
    pub committed_evictions: u64,
    /// Malformed drops in completed wakes (must equal
    /// `RtcState::dropped_malformed`).
    pub committed_malformed: u64,
    /// Evictions interrupted by a power cut (not counted by the RTC).
    pub crash_evictions: u64,
    /// Points the geofence model ignored as older than its state.
    pub stale_geofence: u64,
    /// Points the battery model ignored as older than its tier.
    pub stale_battery: u64,
    /// Points the backend skipped as duplicates.
    pub backend_duplicates: u64,
    /// Batches the backend rejected with `400`.
    pub rejected_batches: u64,
}

/// What the backend must hold at the end of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expectations {
    /// Every fix produced, by `recorded_at`.
    pub generated: BTreeMap<u32, ExpectedFix>,
    /// Fixes durably queued.
    pub durable: BTreeSet<u32>,
    /// Fixes evicted from the queue.
    pub evicted: BTreeSet<u32>,
    /// Fixes dropped as malformed.
    pub malformed_dropped: BTreeSet<u32>,
    /// Rows the backend must hold, from the commit log.
    pub stored: BTreeSet<u32>,
    /// Alerts the backend must hold, sorted.
    pub alerts: Vec<ExpectedAlert>,
}

impl Expectations {
    /// Durably queued fixes that were neither evicted nor dropped as
    /// malformed: each must be stored exactly once.
    #[must_use]
    pub fn deliverable(&self) -> BTreeSet<u32> {
        self.durable
            .iter()
            .filter(|at| !self.evicted.contains(at) && !self.malformed_dropped.contains(at))
            .copied()
            .collect()
    }
}

/// The reference model.
#[derive(Clone, Debug)]
pub struct Oracle {
    capacity: usize,
    generated: BTreeMap<u32, ExpectedFix>,
    fates: Fates,
    last_scan: Vec<u32>,
    stored: BTreeMap<u32, ExpectedFix>,
    zone: Option<(bool, u32)>,
    tier: Tier,
    tier_updated_at: Option<u32>,
    alerts: Vec<ExpectedAlert>,
    config_versions: Vec<(usize, u32)>,
}

impl Oracle {
    /// A model for a queue that holds `capacity` fixes before it evicts.
    #[must_use]
    pub const fn new(capacity: usize) -> Self {
        Self {
            capacity,
            generated: BTreeMap::new(),
            fates: Fates {
                durable: BTreeSet::new(),
                acked: BTreeSet::new(),
                malformed_dropped: BTreeSet::new(),
                evicted: BTreeSet::new(),
                committed_evictions: 0,
                committed_malformed: 0,
                crash_evictions: 0,
                stale_geofence: 0,
                stale_battery: 0,
                backend_duplicates: 0,
                rejected_batches: 0,
            },
            last_scan: Vec::new(),
            stored: BTreeMap::new(),
            zone: None,
            tier: Tier::Normal,
            tier_updated_at: None,
            alerts: Vec::new(),
            config_versions: Vec::new(),
        }
    }

    /// Records a fix the GNSS produced.
    ///
    /// # Errors
    ///
    /// Two fixes with the same `recorded_at`.
    pub fn generated(&mut self, fix: ExpectedFix) -> Result<(), Violation> {
        ensure(
            self.generated.insert(fix.recorded_at, fix).is_none(),
            "harness",
            || format!("two generated fixes at {}", fix.recorded_at),
        )
    }

    /// The fix generated at `recorded_at`.
    #[must_use]
    pub fn fix(&self, recorded_at: u32) -> Option<&ExpectedFix> {
        self.generated.get(&recorded_at)
    }

    /// Queue contents seen at the last boot, oldest first.
    #[must_use]
    pub fn last_scan(&self) -> &[u32] {
        &self.last_scan
    }

    /// Where fixes ended up so far.
    #[must_use]
    pub const fn fates(&self) -> &Fates {
        &self.fates
    }

    /// Stored configuration versions, per wake.
    #[must_use]
    pub fn config_versions(&self) -> &[(usize, u32)] {
        &self.config_versions
    }

    /// The queue contents before the first wake.
    ///
    /// # Errors
    ///
    /// A queued fix that was never generated.
    pub fn initial_scan(&mut self, scan: &[u32]) -> Result<(), Violation> {
        for at in scan {
            ensure(
                self.generated.contains_key(at),
                "no-fabricated-rows",
                || format!("queued fix {at} was never generated"),
            )?;
            self.fates.durable.insert(*at);
        }
        self.last_scan = scan.to_vec();
        Ok(())
    }

    /// Replays one upstream batch through the backend model.
    ///
    /// # Errors
    ///
    /// The upstream's status or counts disagree with the model, or it
    /// received a point that was never generated.
    pub fn observe_commit(&mut self, commit: &Commit) -> Result<(), Violation> {
        let at = |seq: u64| {
            format!(
                "upstream request {seq} (collar request {})",
                commit.origin_seq
            )
        };
        match commit.status {
            201 | 409 => {
                let mut points = commit.points.clone();
                // Stable, like the backend's `in_chronological_order`.
                points.sort_by_key(|point| point.recorded_at);
                let mut new = 0_u64;
                let mut duplicates = 0_u64;
                for point in points {
                    if self.stored.contains_key(&point.recorded_at) {
                        duplicates += 1;
                        continue;
                    }
                    let fix = *self.generated.get(&point.recorded_at).ok_or_else(|| {
                        Violation::new(
                            "no-fabricated-rows",
                            format!(
                                "{}: point {} was never generated",
                                at(commit.upstream_seq),
                                point.recorded_at
                            ),
                        )
                    })?;
                    ensure(!fix.malformed, "malformed-isolation", || {
                        format!(
                            "{}: the backend accepted future-dated point {}",
                            at(commit.upstream_seq),
                            point.recorded_at
                        )
                    })?;
                    ensure(
                        (fix.lat_microdeg, fix.lon_microdeg, fix.battery_pct)
                            == (point.lat_microdeg, point.lon_microdeg, point.battery_pct),
                        "row-payload",
                        || {
                            format!(
                                "{}: {point:?} differs from {fix:?}",
                                at(commit.upstream_seq)
                            )
                        },
                    )?;
                    self.stored.insert(point.recorded_at, fix);
                    new += 1;
                    self.geofence(fix.inside, fix.recorded_at);
                    self.battery(fix.battery_pct, fix.recorded_at);
                }
                self.fates.backend_duplicates += duplicates;
                if commit.status == 201 {
                    ensure(
                        new > 0
                            && commit.accepted == Some(new)
                            && commit.duplicates == Some(duplicates),
                        "backend-model",
                        || {
                            format!(
                                "{}: 201 accepted={:?} duplicates={:?}, model {new}/{duplicates}",
                                at(commit.upstream_seq),
                                commit.accepted,
                                commit.duplicates
                            )
                        },
                    )
                } else {
                    ensure(new == 0, "backend-model", || {
                        format!(
                            "{}: 409 but {new} points were new to the model",
                            at(commit.upstream_seq)
                        )
                    })
                }
            }
            400 => {
                self.fates.rejected_batches += 1;
                ensure(
                    commit.points.iter().any(|point| {
                        self.generated
                            .get(&point.recorded_at)
                            .is_some_and(|fix| fix.malformed)
                    }),
                    "backend-model",
                    || {
                        format!(
                            "{}: 400 for a batch without a malformed point",
                            at(commit.upstream_seq)
                        )
                    },
                )
            }
            status => Err(Violation::new(
                "backend-status",
                format!(
                    "{}: unexpected upstream status {status}",
                    at(commit.upstream_seq)
                ),
            )),
        }
    }

    fn geofence(&mut self, inside: bool, recorded_at: u32) {
        match self.zone {
            None => self.zone = Some((inside, recorded_at)),
            Some((was_inside, updated_at)) if recorded_at >= updated_at => {
                self.zone = Some((inside, recorded_at));
                let alert = match (was_inside, inside) {
                    (true, false) => Some("exited_safe_zone"),
                    (false, true) => Some("entered_safe_zone"),
                    _ => None,
                };
                if let Some(alert_type) = alert {
                    self.alerts.push(ExpectedAlert {
                        recorded_at,
                        alert_type,
                    });
                }
            }
            Some(_) => self.fates.stale_geofence += 1,
        }
    }

    fn battery(&mut self, pct: Option<u8>, recorded_at: u32) {
        let Some(pct) = pct else {
            return;
        };
        if self
            .tier_updated_at
            .is_some_and(|updated_at| recorded_at < updated_at)
        {
            self.fates.stale_battery += 1;
            return;
        }
        let next = next_tier(self.tier, pct);
        let alert = match (self.tier, next) {
            (Tier::Normal, Tier::Low) => Some("low_battery"),
            (Tier::Normal | Tier::Low, Tier::Critical) => Some("critical_battery"),
            _ => None,
        };
        self.tier = next;
        self.tier_updated_at = Some(recorded_at);
        if let Some(alert_type) = alert {
            self.alerts.push(ExpectedAlert {
                recorded_at,
                alert_type,
            });
        }
    }

    /// Classifies the fixes that left the queue during a wake.
    ///
    /// # Errors
    ///
    /// A fix vanished without an acknowledgement, a malformed drop or a
    /// FIFO eviction; evictions disagree with what the push reported; a
    /// valid fix was dropped as malformed; a queued fix was never
    /// generated.
    pub fn observe_wake(&mut self, observation: &WakeObservation<'_>) -> Result<(), Violation> {
        let wake = observation.wake;
        let after: BTreeSet<u32> = observation.scan_after.iter().copied().collect();
        let read = observation
            .exchanges
            .iter()
            .flat_map(|exchange| exchange.peeked.iter());
        for at in observation.scan_after.iter().chain(read) {
            ensure(
                self.generated.contains_key(at),
                "no-fabricated-rows",
                || format!("wake {wake}: queued fix {at} was never generated"),
            )?;
            self.fates.durable.insert(*at);
        }

        let mut candidates = self.last_scan.clone();
        for exchange in observation.exchanges {
            for at in &exchange.peeked {
                if !candidates.contains(at) {
                    candidates.push(*at);
                }
            }
        }
        let acked: BTreeSet<u32> = observation
            .exchanges
            .iter()
            .filter(|exchange| exchange.outcome.is_some_and(UploadOutcome::is_ack))
            .flat_map(|exchange| exchange.sent.iter().copied())
            .collect();
        let malformed: BTreeSet<u32> = observation
            .exchanges
            .iter()
            .filter(|exchange| {
                exchange.outcome == Some(UploadOutcome::MalformedRejected)
                    && exchange.sent.len() == 1
            })
            .flat_map(|exchange| exchange.sent.iter().copied())
            .collect();

        let mut evicted = Vec::new();
        let mut malformed_now = 0_u64;
        for at in candidates {
            if after.contains(&at) {
                continue;
            }
            if acked.contains(&at) {
                self.fates.acked.insert(at);
            } else if malformed.contains(&at) {
                ensure(
                    self.generated.get(&at).is_some_and(|fix| fix.malformed),
                    "malformed-isolation",
                    || format!("wake {wake}: valid fix {at} was dropped as malformed"),
                )?;
                self.fates.malformed_dropped.insert(at);
                malformed_now += 1;
            } else {
                evicted.push(at);
            }
        }

        ensure(
            self.last_scan.iter().take(evicted.len()).eq(evicted.iter()),
            "fifo-eviction",
            || {
                format!(
                    "wake {wake}: {} fixes left the queue unacknowledged but are not its oldest: {:?}",
                    evicted.len(),
                    evicted.iter().take(8).collect::<Vec<_>>()
                )
            },
        )?;
        if observation.committed {
            let reported = observation.push_evicted.unwrap_or(0);
            ensure(
                u64::try_from(evicted.len()).unwrap_or(u64::MAX) == u64::from(reported),
                "eviction-accounting",
                || {
                    format!(
                        "wake {wake}: {} fixes left the queue unacknowledged, the push reported {reported} evictions",
                        evicted.len()
                    )
                },
            )?;
            ensure(
                malformed_now == u64::from(observation.flush_dropped_malformed),
                "malformed-isolation",
                || {
                    format!(
                        "wake {wake}: {malformed_now} malformed fixes popped, the flush reported {}",
                        observation.flush_dropped_malformed
                    )
                },
            )?;
            self.fates.committed_evictions += u64::from(reported);
            self.fates.committed_malformed += u64::from(observation.flush_dropped_malformed);
        } else if !evicted.is_empty() {
            // A power cut: only an eviction (the push needed room) may have
            // removed fixes without an acknowledgement.
            let allowed = observation.push_evicted.map_or_else(
                || self.last_scan.len() >= self.capacity,
                |reported| usize::try_from(reported).ok() == Some(evicted.len()),
            );
            ensure(allowed, "power-cut-durability", || {
                format!(
                    "wake {wake}: {} queued fixes vanished across a power cut (queue held {} of {})",
                    evicted.len(),
                    self.last_scan.len(),
                    self.capacity
                )
            })?;
            self.fates.crash_evictions += u64::try_from(evicted.len()).unwrap_or(u64::MAX);
        }
        self.fates.evicted.extend(evicted);
        self.last_scan = observation.scan_after.to_vec();
        Ok(())
    }

    /// Records the configuration version stored after `wake`.
    ///
    /// # Errors
    ///
    /// The version went down, or is newer than any the backend issued.
    pub fn observe_config(
        &mut self,
        wake: usize,
        stored_version: u32,
        backend_version: u32,
    ) -> Result<(), Violation> {
        if let Some(&(previous_wake, previous)) = self.config_versions.last() {
            ensure(stored_version >= previous, "config-monotonic", || {
                format!(
                    "wake {wake}: stored config_version {stored_version} < {previous} (wake {previous_wake})"
                )
            })?;
        }
        ensure(
            stored_version <= backend_version,
            "config-monotonic",
            || {
                format!(
                    "wake {wake}: the collar stored config_version {stored_version}, the backend only issued up to {backend_version}"
                )
            },
        )?;
        self.config_versions.push((wake, stored_version));
        Ok(())
    }

    /// What the backend must hold.
    #[must_use]
    pub fn expectations(&self) -> Expectations {
        let mut alerts = self.alerts.clone();
        alerts.sort();
        Expectations {
            generated: self.generated.clone(),
            durable: self.fates.durable.clone(),
            evicted: self.fates.evicted.clone(),
            malformed_dropped: self.fates.malformed_dropped.clone(),
            stored: self.stored.keys().copied().collect(),
            alerts,
        }
    }
}

fn sample(set: &BTreeSet<u32>) -> Vec<u32> {
    set.iter().take(8).copied().collect()
}

/// Telemetry exactly-once: no duplicate rows, no row that was never durably
/// queued (or that is malformed or differs from its fix), the rows equal
/// what the commit log says the backend stored, and every deliverable fix
/// is present.
///
/// # Errors
///
/// The first violation.
pub fn check_history(expected: &Expectations, history: &[HistoryPoint]) -> Result<(), Violation> {
    let mut seen = BTreeSet::new();
    for point in history {
        ensure(
            seen.insert(point.recorded_at),
            "telemetry-exactly-once",
            || {
                format!(
                    "duplicate telemetry row at recorded_at {}",
                    point.recorded_at
                )
            },
        )?;
        let fix = expected.generated.get(&point.recorded_at).ok_or_else(|| {
            Violation::new(
                "no-fabricated-rows",
                format!("row at {} was never generated", point.recorded_at),
            )
        })?;
        ensure(
            expected.durable.contains(&point.recorded_at),
            "no-fabricated-rows",
            || format!("row at {} was never durably queued", point.recorded_at),
        )?;
        ensure(!fix.malformed, "malformed-isolation", || {
            format!("malformed fix {} is stored", point.recorded_at)
        })?;
        ensure(
            microdegrees(point.latitude) == fix.lat_microdeg
                && microdegrees(point.longitude) == fix.lon_microdeg
                && point.battery_pct == fix.battery_pct,
            "row-payload",
            || format!("row {point:?} differs from the queued fix {fix:?}"),
        )?;
    }
    let missing: BTreeSet<u32> = expected.deliverable().difference(&seen).copied().collect();
    ensure(missing.is_empty(), "telemetry-exactly-once", || {
        format!(
            "{} deliverable fixes are missing from telemetry, e.g. {:?}",
            missing.len(),
            sample(&missing)
        )
    })?;
    let unexpected: BTreeSet<u32> = seen.difference(&expected.stored).copied().collect();
    let absent: BTreeSet<u32> = expected.stored.difference(&seen).copied().collect();
    ensure(
        unexpected.is_empty() && absent.is_empty(),
        "backend-model",
        || {
            format!(
                "telemetry differs from the commit log: {} unexpected {:?}, {} absent {:?}",
                unexpected.len(),
                sample(&unexpected),
                absent.len(),
                sample(&absent)
            )
        },
    )
}

/// Alerts exactly-once: the backend's `(alert_type, recorded_at)` multiset
/// equals the reference model's.
///
/// # Errors
///
/// Missing, extra or duplicated alerts.
pub fn check_alerts(expected: &[ExpectedAlert], actual: &[AlertRecord]) -> Result<(), Violation> {
    let mut want: Vec<(u32, &str)> = expected
        .iter()
        .map(|alert| (alert.recorded_at, alert.alert_type))
        .collect();
    let mut got: Vec<(u32, &str)> = actual
        .iter()
        .map(|alert| (alert.recorded_at, alert.alert_type.as_str()))
        .collect();
    want.sort_unstable();
    got.sort_unstable();
    if want == got {
        return Ok(());
    }
    let mut missing = want.clone();
    for alert in &got {
        if let Some(index) = missing.iter().position(|candidate| candidate == alert) {
            missing.remove(index);
        }
    }
    let mut extra = got.clone();
    for alert in &want {
        if let Some(index) = extra.iter().position(|candidate| candidate == alert) {
            extra.remove(index);
        }
    }
    Err(Violation::new(
        "alerts-exactly-once",
        format!(
            "expected {} alerts, backend has {}; missing {:?}; extra {:?}",
            want.len(),
            got.len(),
            missing.iter().take(8).collect::<Vec<_>>(),
            extra.iter().take(8).collect::<Vec<_>>()
        ),
    ))
}

/// The stored configuration version never decreases.
///
/// # Errors
///
/// The first decrease.
pub fn check_config_monotonic(versions: &[(usize, u32)]) -> Result<(), Violation> {
    for pair in versions.windows(2) {
        if let [(wake_a, a), (wake_b, b)] = pair {
            ensure(b >= a, "config-monotonic", || {
                format!("config_version {a} at wake {wake_a} became {b} at wake {wake_b}")
            })?;
        }
    }
    Ok(())
}

/// The RTC counters match the evictions and malformed drops of the
/// completed wakes.
///
/// # Errors
///
/// A mismatch.
pub fn check_counters(fates: &Fates, rtc: &RtcState) -> Result<(), Violation> {
    ensure(
        u64::from(rtc.dropped_queue_full) == fates.committed_evictions,
        "eviction-accounting",
        || {
            format!(
                "RtcState::dropped_queue_full = {}, completed wakes evicted {}",
                rtc.dropped_queue_full, fates.committed_evictions
            )
        },
    )?;
    ensure(
        u64::from(rtc.dropped_malformed) == fates.committed_malformed,
        "malformed-isolation",
        || {
            format!(
                "RtcState::dropped_malformed = {}, completed wakes dropped {}",
                rtc.dropped_malformed, fates.committed_malformed
            )
        },
    )
}

/// Result of [`run_concurrency_smoke`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConcurrencyReport {
    /// Rounds of simultaneous `PATCH` + `POST`.
    pub rounds: usize,
    /// `config_version` after the last patch.
    pub final_version: u32,
    /// Rows stored.
    pub points: usize,
    /// Rounds whose upload saw the patched version (the patch won the
    /// device row lock).
    pub patch_first: usize,
}

fn rfc3339(secs: u32) -> String {
    String::from_utf8_lossy(&sim7080g::format_rfc3339_utc(UnixTime::from_secs(secs))).into_owned()
}

fn one_point_batch(device_id: &str, recorded_at: u32) -> Vec<u8> {
    json!({
        "device_id": device_id,
        "points": [{
            "recorded_at": rfc3339(recorded_at),
            "latitude": f64::from(HOME.0) / 1e6,
            "longitude": f64::from(HOME.1) / 1e6,
            "battery_pct": 80,
        }],
    })
    .to_string()
    .into_bytes()
}

fn answer_version(body: &[u8]) -> Option<u32> {
    serde_json::from_slice::<Value>(body)
        .ok()?
        .get("config")?
        .get("config_version")?
        .as_u64()
        .and_then(|version| u32::try_from(version).ok())
}

/// Lock-contention smoke test (not part of the trace hash): on a fresh
/// device, `rounds` times, two threads released by one [`Barrier`] send a
/// `PATCH .../config` and a one-point `POST /api/v1/telemetry/batch` at the
/// same instant. Every patch must answer `200` with the next version, every
/// upload `201` with a configuration that is either the one before or the
/// one after that round's patch, never a `5xx`. A final upload must carry
/// the latest version, and the history must hold every point exactly once.
///
/// The device belongs to `api`'s owner; if `api` has no owner session, a
/// throwaway owner is registered first. The uploads use the device's own
/// collar token.
///
/// # Errors
///
/// The first violation.
pub fn run_concurrency_smoke(
    api: &BackendApi,
    rounds: usize,
    epoch: u32,
) -> Result<ConcurrencyReport, Violation> {
    const INVARIANT: &str = "concurrency-smoke";
    let api = &api.ensure_owner_session("vopr-concurrency")?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let device = api.create_device(
        "VOPR concurrency smoke",
        &format!("host-sim-vopr-concurrency-{stamp}"),
    )?;
    let mut patch_first = 0;
    for round in 0..rounds {
        let base = u32::try_from(round).unwrap_or(u32::MAX);
        let body = one_point_batch(&device.id, epoch.saturating_add(base * 60 + 30));
        let patch = json!({ "max_batches_per_wake": 2 + base % 5 });
        let barrier = Barrier::new(2);
        let (patched, posted) = thread::scope(|scope| {
            let patcher = scope.spawn(|| {
                barrier.wait();
                api.patch_config(&device.id, &patch)
            });
            let poster = scope.spawn(|| {
                barrier.wait();
                api.post_batch(&device.token, &body)
            });
            (patcher.join(), poster.join())
        });
        let patched = patched
            .map_err(|_| Violation::new(INVARIANT, "the PATCH thread panicked"))?
            .map_err(|error| Violation::new(INVARIANT, format!("round {round}: {error}")))?;
        let posted = posted
            .map_err(|_| Violation::new(INVARIANT, "the POST thread panicked"))?
            .map_err(|error| Violation::new(INVARIANT, format!("round {round}: POST: {error}")))?;
        let before = 1 + base;
        let after = before + 1;
        ensure(
            patched
                .get("config_version")
                .and_then(Value::as_u64)
                .is_some_and(|version| version == u64::from(after)),
            INVARIANT,
            || format!("round {round}: PATCH answered {patched}"),
        )?;
        ensure(posted.status == 201, INVARIANT, || {
            format!(
                "round {round}: POST answered {} {}",
                posted.status,
                posted.text()
            )
        })?;
        let seen = answer_version(&posted.body);
        ensure(
            seen == Some(before) || seen == Some(after),
            INVARIANT,
            || {
                format!(
                    "round {round}: upload saw config_version {seen:?}, expected {before} or {after}"
                )
            },
        )?;
        if seen == Some(after) {
            patch_first += 1;
        }
    }
    let rounds_u32 = u32::try_from(rounds).unwrap_or(u32::MAX);
    let latest = 1 + rounds_u32;
    let last = epoch.saturating_add(rounds_u32 * 60 + 30);
    let posted = api
        .post_batch(&device.token, &one_point_batch(&device.id, last))
        .map_err(|error| Violation::new(INVARIANT, format!("final POST: {error}")))?;
    ensure(
        posted.status == 201 && answer_version(&posted.body) == Some(latest),
        INVARIANT,
        || format!("final upload: {} {}", posted.status, posted.text()),
    )?;
    let config = api.get_config(&device.id)?;
    ensure(
        config.get("config_version").and_then(Value::as_u64) == Some(u64::from(latest)),
        INVARIANT,
        || format!("GET config after {rounds} patches: {config}"),
    )?;
    let history = api.history(&device.id)?;
    let unique: BTreeSet<u32> = history.iter().map(|point| point.recorded_at).collect();
    ensure(
        history.len() == rounds + 1 && unique.len() == rounds + 1,
        INVARIANT,
        || {
            format!(
                "{} rows ({} distinct), expected {}",
                history.len(),
                unique.len(),
                rounds + 1
            )
        },
    )?;
    Ok(ConcurrencyReport {
        rounds,
        final_version: latest,
        points: history.len(),
        patch_first,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vopr::proxy::WirePoint;

    fn fix(at: u32, inside: bool, battery: u8) -> ExpectedFix {
        ExpectedFix {
            recorded_at: at,
            lat_microdeg: HOME.0 + if inside { 0 } else { 3600 },
            lon_microdeg: HOME.1,
            battery_pct: Some(battery),
            inside,
            malformed: false,
        }
    }

    fn commit(
        seq: u64,
        fixes: &[ExpectedFix],
        status: u16,
        accepted: u64,
        duplicates: u64,
    ) -> Commit {
        Commit {
            upstream_seq: seq,
            origin_seq: seq,
            wake: 1,
            released: false,
            points: fixes
                .iter()
                .map(|fix| WirePoint {
                    recorded_at: fix.recorded_at,
                    lat_microdeg: fix.lat_microdeg,
                    lon_microdeg: fix.lon_microdeg,
                    battery_pct: fix.battery_pct,
                })
                .collect(),
            status,
            accepted: Some(accepted),
            duplicates: Some(duplicates),
        }
    }

    #[test]
    fn stale_points_raise_no_alerts() {
        let mut oracle = Oracle::new(100);
        let fixes = [fix(10, true, 90), fix(20, false, 19), fix(30, true, 50)];
        for fix in fixes {
            oracle.generated(fix).unwrap();
        }
        // The newest point first, then the two older ones out of order.
        oracle
            .observe_commit(&commit(1, &fixes[2..], 201, 1, 0))
            .unwrap();
        oracle
            .observe_commit(&commit(2, &fixes[..2], 201, 2, 0))
            .unwrap();
        let expectations = oracle.expectations();
        assert!(expectations.alerts.is_empty(), "{:?}", expectations.alerts);
        assert_eq!(oracle.fates().stale_geofence, 2);
        assert_eq!(oracle.fates().stale_battery, 2);
        // A replay is all duplicates.
        oracle
            .observe_commit(&commit(3, &fixes, 409, 0, 3))
            .unwrap();
        assert!(
            oracle
                .observe_commit(&commit(4, &fixes, 201, 3, 0))
                .is_err()
        );
    }

    #[test]
    fn transitions_raise_one_alert_each() {
        let mut oracle = Oracle::new(100);
        let fixes = [
            fix(10, true, 30),
            fix(20, false, 20),
            fix(30, false, 22),
            fix(40, true, 10),
            fix(50, true, 14),
            fix(60, true, 25),
            fix(70, true, 20),
        ];
        for fix in fixes {
            oracle.generated(fix).unwrap();
        }
        oracle
            .observe_commit(&commit(1, &fixes, 201, 7, 0))
            .unwrap();
        let kinds: Vec<(u32, &str)> = oracle
            .expectations()
            .alerts
            .iter()
            .map(|alert| (alert.recorded_at, alert.alert_type))
            .collect();
        assert_eq!(
            kinds,
            [
                (20, "exited_safe_zone"),
                (20, "low_battery"),
                (40, "critical_battery"),
                (40, "entered_safe_zone"),
                (70, "low_battery"),
            ]
        );
    }

    #[test]
    fn unexplained_disappearance_is_caught() {
        let mut oracle = Oracle::new(100);
        for at in [1, 2, 3] {
            oracle.generated(fix(at, true, 90)).unwrap();
        }
        oracle.initial_scan(&[1, 2, 3]).unwrap();
        // Fix 2 vanished from the middle: not FIFO.
        let error = oracle
            .observe_wake(&WakeObservation {
                wake: 1,
                committed: true,
                scan_after: &[1, 3],
                exchanges: &[],
                push_evicted: Some(0),
                flush_dropped_malformed: 0,
            })
            .unwrap_err();
        assert_eq!(error.invariant, "fifo-eviction");
    }

    #[test]
    fn config_regressions_are_caught() {
        assert!(check_config_monotonic(&[(1, 0), (2, 1), (3, 1), (4, 3)]).is_ok());
        assert!(check_config_monotonic(&[(1, 2), (2, 1)]).is_err());
        let mut oracle = Oracle::new(1);
        oracle.observe_config(1, 2, 2).unwrap();
        assert!(oracle.observe_config(2, 1, 2).is_err());
        assert!(oracle.observe_config(3, 5, 4).is_err());
    }
}
