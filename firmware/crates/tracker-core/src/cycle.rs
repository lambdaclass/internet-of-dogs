//! Tracking modes, battery protection, and the wake-cycle controller.
//!
//! [`run_wake_cycle`] is the whole firmware "brain" for one wake: it reads
//! the battery, acquires a fix, queues it durably, flushes the queue to the
//! backend, and returns how long to deep-sleep. It is hardware-agnostic: the
//! board, the host simulator and the tests drive it through
//! [`crate::ports`].

use crate::backoff::UploadOutcome;
use crate::battery::{BatterySnapshot, BatteryTier, classify_battery_tier_with_hysteresis};
use crate::config::{ConfigError, DeviceConfig};
use crate::policy::{compute_sleep_seconds, next_stationary_state};
use crate::ports::{
    BatteryReader, PositionSource, QueuePushOutcome, TelemetryQueuePort, TelemetryUplink, WakeClock,
};
use crate::rtc_state::{BOOT_LOOP_SLEEP_S, RtcState};
use crate::telemetry::{Coordinates, TelemetryFix, UnixTime};

/// User-selected tracking mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrackingMode {
    /// Duty-cycled tracking: periodic hot fixes and batched uploads.
    #[default]
    Normal,
    /// Lost-pet mode: fix and report as often as the hardware allows.
    Live,
    /// Maximum battery life: sparse fixes and infrequent uploads.
    Eco,
}

/// Applies battery protection on top of the user-selected mode.
///
/// - [`BatteryTier::Critical`] forces [`TrackingMode::Eco`], whatever was requested.
/// - [`BatteryTier::Low`] downgrades [`TrackingMode::Live`] to
///   [`TrackingMode::Normal`]; live tracking keeps the modem awake almost
///   continuously.
/// - [`BatteryTier::Normal`] honours the request.
///
/// Protection only ever lowers the energy budget: the result is never more
/// power-hungry than `requested`.
#[must_use]
pub const fn effective_mode(requested: TrackingMode, tier: BatteryTier) -> TrackingMode {
    match (tier, requested) {
        (BatteryTier::Critical, _) => TrackingMode::Eco,
        (BatteryTier::Low, TrackingMode::Live) => TrackingMode::Normal,
        (BatteryTier::Low | BatteryTier::Normal, mode) => mode,
    }
}

/// One step of the collar's wake cycle.
///
/// The scheduler decides the sequence of actions; the board executes them
/// through the [`crate::ports`] traits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CycleAction {
    /// Power the GNSS engine and acquire a position fix.
    AcquireFix,
    /// Attach to the cellular network and upload queued telemetry.
    UploadBatch,
    /// Deep-sleep for the given number of seconds.
    Sleep {
        /// Sleep duration in seconds.
        seconds: u32,
    },
}

/// Largest upload batch the wake cycle can buffer (the effective batch size
/// is `min(TelemetryUplink::MAX_BATCH_FIXES, MAX_BATCH_FIXES)`).
pub const MAX_BATCH_FIXES: usize = 8;

/// Isolation requests one wake may send on top of its request limit: enough
/// to retry every fix of one rejected full batch. Isolation does not survive
/// the wake, so a wake with no request left for it would send the same batch
/// again on the next one, forever.
const MAX_EXTRA_ISOLATION_REQUESTS: usize = MAX_BATCH_FIXES;

/// Inert value used to fill batch buffers before they are overwritten.
const PLACEHOLDER_FIX: TelemetryFix =
    TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(0));

/// The ports one wake cycle needs, borrowed for its duration.
#[derive(Debug)]
pub struct WakePorts<'a, G, U, Q, B, C> {
    /// GNSS receiver.
    pub gnss: &'a mut G,
    /// Cellular uplink to the backend.
    pub uplink: &'a mut U,
    /// Durable telemetry queue.
    pub queue: &'a mut Q,
    /// Battery fuel gauge.
    pub battery: &'a mut B,
    /// Time elapsed within this wake.
    pub clock: &'a mut C,
}

/// Why a phase of the wake cycle was skipped on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SkipReason {
    /// The boot-loop breaker is tripped: no peripheral is touched.
    BootLoop,
    /// The battery is (still) critical: GNSS is skipped to save energy. The
    /// wake that enters the critical tier is the exception: it takes one
    /// last-gasp fix (see [`run_wake_cycle`]).
    CriticalBattery,
}

/// What happened to GNSS this wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GnssOutcome {
    /// Not attempted.
    Skipped(SkipReason),
    /// A fix was acquired within `timeout_s`.
    Fixed {
        /// Timeout that was granted (warm or cold).
        timeout_s: u32,
    },
    /// No fix within `timeout_s` (or a driver error).
    Failed {
        /// Timeout that was granted (warm or cold).
        timeout_s: u32,
    },
}

/// What happened when queuing this wake's fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueueWrite {
    /// No fix to queue.
    NoFix,
    /// Queued (possibly after evicting the oldest fixes).
    Stored(QueuePushOutcome),
    /// The storage failed; the fix is lost.
    Failed,
}

/// How the upload flush ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FlushStatus {
    /// Not attempted.
    Skipped(SkipReason),
    /// The upload backoff has not expired yet.
    BackoffActive {
        /// Seconds until uploads are allowed again.
        remaining_s: u32,
    },
    /// Nothing was queued.
    QueueEmpty,
    /// Every queued fix was acknowledged or dropped.
    Drained,
    /// The wake sent every request it may (`max_batches_per_wake`, plus the
    /// isolation of a rejected batch); fixes remain queued.
    BatchLimit,
    /// The backend rejected the device or its credentials: long backoff.
    AuthRejected,
    /// The backend failed transiently (`5xx`, `429`...): exponential backoff.
    TransientFailure,
    /// No HTTP status was obtained: exponential backoff.
    TransportError,
    /// The queue failed to read or pop; the flush stopped.
    QueueError,
}

/// Upload activity of one wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FlushReport {
    /// How the flush ended.
    pub status: FlushStatus,
    /// Upload requests sent.
    pub requests: u8,
    /// Fixes acknowledged with `2xx`.
    pub accepted: u32,
    /// Fixes acknowledged with `409` (already stored by the backend).
    pub duplicates: u32,
    /// Fixes dropped as malformed.
    pub dropped_malformed: u32,
}

impl FlushReport {
    const fn new(status: FlushStatus) -> Self {
        Self {
            status,
            requests: 0,
            accepted: 0,
            duplicates: 0,
            dropped_malformed: 0,
        }
    }
}

/// Everything one wake did, for logging, telemetry and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WakeSummary {
    /// [`RtcState::boot_count`] of this wake.
    pub boot_count: u32,
    /// Monotonic time at which the wake started.
    pub started_at_s: u32,
    /// `true` if the boot-loop breaker kept this wake inert.
    pub boot_loop: bool,
    /// `true` if the supplied configuration was invalid and
    /// [`DeviceConfig::DEFAULT`] was used instead.
    pub config_fallback: bool,
    /// Battery reading, if one was obtained.
    pub battery: Option<BatterySnapshot>,
    /// `true` if the fuel gauge returned an error (the previous tier was kept).
    pub battery_read_failed: bool,
    /// Battery tier after hysteresis.
    pub tier: BatteryTier,
    /// Tracking mode this wake ran under, after battery protection (the
    /// mode of the configuration the wake started with, even if a
    /// [`Self::config_update`] arrived).
    pub mode: TrackingMode,
    /// GNSS activity.
    pub gnss: GnssOutcome,
    /// The fix acquired this wake, as queued.
    pub fix: Option<TelemetryFix>,
    /// Queue write for that fix.
    pub queue_write: QueueWrite,
    /// Stationary streak after this wake.
    pub stationary_streak: u16,
    /// Upload activity.
    pub flush: FlushReport,
    /// A newer, valid configuration received from the backend. The board
    /// persists it (`storage::ConfigStore::save`) and boots with it from the
    /// next wake on; [`Self::next_sleep_s`] already follows it.
    pub config_update: Option<DeviceConfig>,
    /// Configuration updates that were received but rejected (invalid, for
    /// another device, or older than the running version). Echoes of the
    /// running version are not counted.
    pub config_updates_rejected: u8,
    /// Seconds to deep-sleep before the next wake. Computed from
    /// [`Self::config_update`] when one was accepted (battery protection
    /// still applies), so a remote mode change takes effect with this sleep
    /// rather than one interval later.
    pub next_sleep_s: u32,
}

impl WakeSummary {
    /// The action that ends this wake.
    #[must_use]
    pub const fn next_action(&self) -> CycleAction {
        CycleAction::Sleep {
            seconds: self.next_sleep_s,
        }
    }

    const fn new(
        boot_count: u32,
        started_at_s: u32,
        tier: BatteryTier,
        mode: TrackingMode,
    ) -> Self {
        Self {
            boot_count,
            started_at_s,
            boot_loop: false,
            config_fallback: false,
            battery: None,
            battery_read_failed: false,
            tier,
            mode,
            gnss: GnssOutcome::Skipped(SkipReason::BootLoop),
            fix: None,
            queue_write: QueueWrite::NoFix,
            stationary_streak: 0,
            flush: FlushReport::new(FlushStatus::Skipped(SkipReason::BootLoop)),
            config_update: None,
            config_updates_rejected: 0,
            next_sleep_s: BOOT_LOOP_SLEEP_S,
        }
    }
}

/// Runs one wake of the collar.
///
/// 1. Increments [`RtcState::boot_count`].
/// 2. Boot-loop guard: if [`RtcState::is_boot_looping`], touches no port and
///    sleeps [`BOOT_LOOP_SLEEP_S`].
/// 3. Reads the battery and applies tier hysteresis
///    ([`classify_battery_tier_with_hysteresis`]) against
///    [`RtcState::last_battery_tier`]. A failed read keeps the previous tier.
/// 4. [`BatteryTier::Critical`]: allows a single upload request (plus the
///    isolation of a rejected batch, below), then sleeps
///    [`crate::policy::CRITICAL_SLEEP_S`] (or until the backoff
///    expires, if later). GNSS is skipped, except on the wake that *enters*
///    the critical tier: that one takes a single **last-gasp fix**, so the
///    backend receives the critical battery level (and raises its
///    `critical_battery` alert, which needs a point with `battery_pct <= 10`)
///    together with the last known position. Without it the owner would
///    never learn that the collar is about to die.
/// 5. Otherwise:
///    - **GNSS** with the warm timeout if a previous fix is known, cold
///      otherwise. A fix gets the battery level attached, updates
///      [`RtcState::last_known_utc`] and the stationary tracker, and is
///      pushed to the durable queue (evictions are counted in
///      [`RtcState::dropped_queue_full`]). A GNSS failure does not abort the
///      wake: older fixes are still flushed.
///    - **Upload**, strictly after GNSS (the SIM7080G shares one RF front end
///      between GNSS and LTE), only if the backoff has expired and the queue
///      is not empty, for at most `max_batches_per_wake` requests:
///      - Only the fixes the request carried count
///        ([`crate::ports::UplinkResponse::fixes_sent`]); the rest stays
///        queued for the next request.
///      - `Accepted` / `DuplicateAccepted`: pop the batch, reset the backoff.
///      - `MalformedRejected`: a multi-fix batch is retried one fix at a
///        time to isolate the offender; a rejected single fix is popped and
///        counted in [`RtcState::dropped_malformed`]. Nothing blocks the
///        queue and no backoff is applied. The first [`MAX_BATCH_FIXES`] of
///        these retries do not count against `max_batches_per_wake`, so
///        even a wake limited to one request gets past a malformed fix.
///      - `AuthOrDeviceRejected`: keep the data, long backoff, stop.
///      - `TransientFailure` or a transport error: keep the data,
///        exponential backoff, stop.
/// 6. Computes the next sleep ([`compute_sleep_seconds`]) and advances
///    [`RtcState::monotonic_secs`] to the projected start of the next wake
///    (`now + sleep`). If a configuration update was accepted this wake, the
///    sleep is computed from it (its intervals, and its tracking mode after
///    the same battery protection, [`effective_mode`]) rather than from the
///    configuration the wake started with.
///
/// A configuration piggybacked on a response becomes
/// [`WakeSummary::config_update`] if [`DeviceConfig::check_update`] accepts
/// it; an echo of the running version is ignored, anything else is counted
/// in [`WakeSummary::config_updates_rejected`].
///
/// # Remote mode changes take effect within one interval
///
/// The update arrives at the end of a wake, after GNSS and the upload, so
/// this wake still ran under the old configuration ([`WakeSummary::mode`]).
/// Its sleep, however, already follows the new one: a backend
/// `PATCH /config` from Normal to Live is adopted at the next upload and the
/// collar wakes `live_interval_s` later, instead of sleeping one more Normal
/// interval first. A critical battery still sleeps
/// [`crate::policy::CRITICAL_SLEEP_S`] and a low battery still demotes Live
/// to Normal.
///
/// An invalid `config` is replaced by [`DeviceConfig::DEFAULT`] (flagged in
/// [`WakeSummary::config_fallback`]); the cycle itself never fails.
pub async fn run_wake_cycle<G, U, Q, B, C>(
    rtc: &mut RtcState,
    config: &DeviceConfig,
    ports: WakePorts<'_, G, U, Q, B, C>,
) -> WakeSummary
where
    G: PositionSource,
    U: TelemetryUplink,
    Q: TelemetryQueuePort,
    B: BatteryReader,
    C: WakeClock,
{
    let WakePorts {
        gnss,
        uplink,
        queue,
        battery,
        clock,
    } = ports;

    rtc.boot_count = rtc.boot_count.wrapping_add(1);
    let wake_start = rtc.monotonic_secs;
    let mut now = Now { wake_start, clock };

    let mut summary = WakeSummary::new(
        rtc.boot_count,
        wake_start,
        rtc.last_battery_tier,
        TrackingMode::Eco,
    );

    // 2. Boot-loop guard: touch nothing, not even the PMU.
    if rtc.is_boot_looping(now.get()) {
        summary.boot_loop = true;
        summary.next_sleep_s = BOOT_LOOP_SLEEP_S;
        rtc.monotonic_secs = now.get().saturating_add(BOOT_LOOP_SLEEP_S);
        return summary;
    }

    let config = if config.validate().is_ok() {
        config
    } else {
        summary.config_fallback = true;
        &DeviceConfig::DEFAULT
    };

    // 3. Battery tier with hysteresis.
    let previous_tier = rtc.last_battery_tier;
    match battery.read_battery().await {
        Ok(Some(snapshot)) => {
            summary.battery = Some(snapshot);
            rtc.last_battery_tier = classify_battery_tier_with_hysteresis(
                snapshot.level,
                snapshot.charging,
                rtc.last_battery_tier,
            );
        }
        Ok(None) => {}
        Err(_) => summary.battery_read_failed = true,
    }
    let tier = rtc.last_battery_tier;
    let mode = effective_mode(config.tracking_mode, tier);
    summary.tier = tier;
    summary.mode = mode;

    let max_requests = if tier == BatteryTier::Critical {
        // 4. Survival: a single upload request (and the isolation of a
        //    rejected batch) at most, and no GNSS except one last-gasp fix
        //    on entering the tier.
        if previous_tier == BatteryTier::Critical {
            summary.gnss = GnssOutcome::Skipped(SkipReason::CriticalBattery);
        } else {
            acquire_and_queue(rtc, config, gnss, queue, summary.battery, &mut summary).await;
        }
        1
    } else {
        // 5a. GNSS first: LTE and GNSS share the SIM7080G RF front end.
        acquire_and_queue(rtc, config, gnss, queue, summary.battery, &mut summary).await;
        config.max_batches_per_wake
    };
    summary.stationary_streak = rtc.stationary_streak;

    // 5b. Upload, strictly after GNSS.
    flush_queue(
        rtc,
        uplink,
        queue,
        &mut now,
        max_requests,
        config,
        &mut summary,
    )
    .await;

    // 6. Next sleep, under the configuration adopted this wake if any (the
    //    update is already validated by `check_update`); project the
    //    monotonic clock to the next wake.
    let adopted = summary.config_update;
    let (sleep_config, sleep_mode) = match adopted.as_ref() {
        Some(updated) => (updated, effective_mode(updated.tracking_mode, tier)),
        None => (config, mode),
    };
    let end = now.get();
    summary.next_sleep_s = compute_sleep_seconds(
        sleep_mode,
        sleep_config,
        rtc.stationary_streak,
        tier,
        rtc.backoff.remaining_s(end),
    );
    rtc.monotonic_secs = end.saturating_add(summary.next_sleep_s);
    summary
}

/// Monotonic time within a wake: wake start plus elapsed seconds.
struct Now<'c, C> {
    wake_start: u32,
    clock: &'c mut C,
}

impl<C: WakeClock> Now<'_, C> {
    fn get(&mut self) -> u32 {
        self.wake_start.saturating_add(self.clock.elapsed_s())
    }
}

async fn acquire_and_queue<G, Q>(
    rtc: &mut RtcState,
    config: &DeviceConfig,
    gnss: &mut G,
    queue: &mut Q,
    battery: Option<BatterySnapshot>,
    summary: &mut WakeSummary,
) where
    G: PositionSource,
    Q: TelemetryQueuePort,
{
    let timeout_s = u32::from(if rtc.last_fix.is_some() {
        config.gnss_timeout_warm_s
    } else {
        config.gnss_timeout_cold_s
    });
    let mut fix = match gnss.acquire_fix(timeout_s).await {
        Ok(fix) => fix,
        Err(_) => {
            summary.gnss = GnssOutcome::Failed { timeout_s };
            return;
        }
    };
    summary.gnss = GnssOutcome::Fixed { timeout_s };

    if fix.battery().is_none()
        && let Some(snapshot) = battery
    {
        fix = fix.with_battery(snapshot.level);
    }
    rtc.last_known_utc = Some(fix.recorded_at());
    let (anchor, streak) = next_stationary_state(
        rtc.last_fix,
        rtc.stationary_streak,
        fix.coordinates(),
        config.stationary_radius_m,
    );
    rtc.last_fix = Some(anchor);
    rtc.stationary_streak = streak;
    summary.fix = Some(fix);

    summary.queue_write = match queue.push(&fix).await {
        Ok(outcome) => {
            rtc.dropped_queue_full = rtc.dropped_queue_full.saturating_add(outcome.evicted());
            QueueWrite::Stored(outcome)
        }
        Err(_) => QueueWrite::Failed,
    };
}

async fn flush_queue<U, Q, C>(
    rtc: &mut RtcState,
    uplink: &mut U,
    queue: &mut Q,
    now: &mut Now<'_, C>,
    max_requests: u8,
    config: &DeviceConfig,
    summary: &mut WakeSummary,
) where
    U: TelemetryUplink,
    Q: TelemetryQueuePort,
    C: WakeClock,
{
    let report = &mut summary.flush;
    *report = FlushReport::new(FlushStatus::QueueEmpty);

    let start = now.get();
    if !rtc.backoff.is_due(start) {
        report.status = FlushStatus::BackoffActive {
            remaining_s: rtc.backoff.remaining_s(start),
        };
        return;
    }

    let full_batch = U::MAX_BATCH_FIXES.clamp(1, MAX_BATCH_FIXES);
    // Fixes of a rejected multi-fix batch still to be retried one at a time.
    let mut isolating: usize = 0;
    // Requests that count against `max_requests`, and isolation requests
    // that still do not.
    let mut counted: u8 = 0;
    let mut extra_left = MAX_EXTRA_ISOLATION_REQUESTS;
    let mut buffer = [PLACEHOLDER_FIX; MAX_BATCH_FIXES];

    loop {
        let limit = if isolating > 0 { 1 } else { full_batch };
        let window = buffer.get_mut(..limit).unwrap_or_default();
        let count = match queue.peek_batch(window).await {
            Ok(count) => count.min(limit),
            Err(_) => {
                report.status = FlushStatus::QueueError;
                return;
            }
        };
        if count == 0 {
            report.status = if report.requests == 0 {
                FlushStatus::QueueEmpty
            } else {
                FlushStatus::Drained
            };
            return;
        }
        if isolating > 0 && extra_left > 0 {
            extra_left -= 1;
        } else if counted < max_requests {
            counted += 1;
        } else {
            report.status = FlushStatus::BatchLimit;
            return;
        }
        let batch = buffer.get(..count).unwrap_or_default();

        report.requests = report.requests.saturating_add(1);
        let result = uplink.upload(batch).await;
        let at = now.get();
        // Fixes the request actually carried (the oldest `count` at most).
        let sent = match result {
            Ok(response) => match response.fixes_sent {
                None => Some((response, count)),
                Some(0) => None,
                Some(sent) => Some((response, sent.min(count))),
            },
            Err(_) => None,
        };
        let Some((response, count)) = sent else {
            // No status, or nothing was sent: keep the data, back off.
            rtc.backoff.record_transient_failure(at, rtc.boot_count);
            report.status = FlushStatus::TransportError;
            return;
        };

        if let Some(candidate) = response.config_update {
            let newest = summary.config_update.as_ref().unwrap_or(config);
            match newest.check_update(&candidate) {
                Ok(()) => summary.config_update = Some(candidate),
                // Every upload response echoes the current configuration;
                // the version already running is not an update.
                Err(ConfigError::StaleVersion { current, offered }) if current == offered => {}
                Err(_) => {
                    summary.config_updates_rejected =
                        summary.config_updates_rejected.saturating_add(1);
                }
            }
        }

        match response.outcome {
            UploadOutcome::Accepted | UploadOutcome::DuplicateAccepted => {
                if queue.pop_batch(count).await.is_err() {
                    // Acknowledged but still queued: the next wake re-sends
                    // it and the backend answers 409, which is harmless.
                    report.status = FlushStatus::QueueError;
                    return;
                }
                rtc.backoff.reset();
                let count = u32::try_from(count).unwrap_or(u32::MAX);
                if response.outcome == UploadOutcome::Accepted {
                    report.accepted = report.accepted.saturating_add(count);
                } else {
                    report.duplicates = report.duplicates.saturating_add(count);
                }
                isolating = isolating.saturating_sub(1);
            }
            UploadOutcome::MalformedRejected if count > 1 => {
                // Find the offender(s) without discarding the good fixes.
                isolating = count;
            }
            UploadOutcome::MalformedRejected => {
                if queue.pop_batch(1).await.is_err() {
                    report.status = FlushStatus::QueueError;
                    return;
                }
                rtc.dropped_malformed = rtc.dropped_malformed.saturating_add(1);
                report.dropped_malformed = report.dropped_malformed.saturating_add(1);
                isolating = isolating.saturating_sub(1);
            }
            UploadOutcome::AuthOrDeviceRejected => {
                rtc.backoff.record_auth_failure(at, rtc.boot_count);
                report.status = FlushStatus::AuthRejected;
                return;
            }
            UploadOutcome::TransientFailure => {
                rtc.backoff.record_transient_failure(at, rtc.boot_count);
                report.status = FlushStatus::TransientFailure;
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [TrackingMode; 3] = [TrackingMode::Normal, TrackingMode::Live, TrackingMode::Eco];
    const TIERS: [BatteryTier; 3] = [BatteryTier::Normal, BatteryTier::Low, BatteryTier::Critical];

    /// Relative energy cost of a mode; higher is hungrier.
    fn cost(mode: TrackingMode) -> u8 {
        match mode {
            TrackingMode::Eco => 0,
            TrackingMode::Normal => 1,
            TrackingMode::Live => 2,
        }
    }

    #[test]
    fn default_mode_is_normal() {
        assert_eq!(TrackingMode::default(), TrackingMode::Normal);
    }

    #[test]
    fn healthy_battery_honours_request() {
        for mode in MODES {
            assert_eq!(effective_mode(mode, BatteryTier::Normal), mode);
        }
    }

    #[test]
    fn low_battery_disables_live_tracking() {
        assert_eq!(
            effective_mode(TrackingMode::Live, BatteryTier::Low),
            TrackingMode::Normal
        );
        assert_eq!(
            effective_mode(TrackingMode::Normal, BatteryTier::Low),
            TrackingMode::Normal
        );
        assert_eq!(
            effective_mode(TrackingMode::Eco, BatteryTier::Low),
            TrackingMode::Eco
        );
    }

    #[test]
    fn critical_battery_forces_eco() {
        for mode in MODES {
            assert_eq!(
                effective_mode(mode, BatteryTier::Critical),
                TrackingMode::Eco
            );
        }
    }

    #[test]
    fn protection_never_raises_energy_budget() {
        for mode in MODES {
            for tier in TIERS {
                assert!(cost(effective_mode(mode, tier)) <= cost(mode));
            }
        }
    }
}
