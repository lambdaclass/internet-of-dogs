//! One provisioned wake of the collar.
//!
//! [`run_wake`] syncs the CA certificate if it changed, runs
//! [`run_wake_cycle`] over the modem session, persists every configuration
//! update as it arrives, and powers the modem off. In Live mode it chains
//! several cycles in one boot with the modem kept warm. It returns the sleep
//! the controller chose; entering it is the platform's job.
//!
//! # Live mode: warm cycles
//!
//! After each cycle, [`live_warm_decision`] picks between deep sleep and a
//! warm stay. A warm stay ([`LiveWarmDecision::StayWarm`]: Live mode, a fix,
//! nothing wrong, fewer than `MAX_LIVE_WARM_CYCLES` so far) parks the modem
//! idle with its supply still on (`ModemSession::park_idle`: GNSS antenna
//! off, data session detached), waits out the rest of the interval in 1 s
//! ticks, and runs the next cycle in the same boot, where the SIM7080G can
//! hot-start GNSS: the modem stays powered, and the driver cold-starts a
//! stalled engine only once per power-on (see `sim7080g::gnss`). The first
//! field walk measured 71 to 86 s between Live fixes with a deep sleep (and
//! a supply cut) after every cycle, for a 30 s interval.
//!
//! Between two cycles the RTC clock is set to the time really elapsed and
//! the state saved ([`save_state_mid_boot`]), so a reset in the next cycle
//! keeps the boot count, the anchor, the backoff and the counters. A park that fails or needs a hard reset, a modem not idle after
//! the park, or the user button pressed during the wait ends the chain with
//! a deep sleep.
//!
//! # The wake ceiling
//!
//! Each cycle, with the park after it, must end within the platform's wake
//! ceiling. Only [`WakePlatform::feed_between_cycles`] extends it, and it
//! needs `&mut` access to the platform. A cycle is lent `&P` at most (its
//! clock), so it cannot feed the ceiling, by construction: a cycle that
//! keeps making "progress" forever still ends in a reset. The chain calls it
//! at the clean boundary alone: once the modem is parked, on each tick of
//! the wait, and right before the next cycle.

use core::fmt;

use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use log::{error, info, warn};
use sim7080g::session::SessionStats;
use sim7080g::state::StateKind;
use sim7080g::{CellSummary, ModemControl, ModemSession, Transport};
use storage::{ConfigStore, QueueStats, TelemetryQueue};
use tracker_core::ports::{BatteryReader, WakeClock};
use tracker_core::{
    BatterySnapshot, BatteryTier, DeviceConfig, LiveWarmDecision, RtcState, WakePorts, WakeSummary,
    classify_battery_tier_with_hysteresis, live_warm_decision, run_wake_cycle,
};

use crate::Progress;
use crate::ca_sync::{CaSync, sync_ca_cert_to_modem};
use crate::rtc_image::{RtcImages, save_state_mid_boot};

/// What a wake needs from the board besides the modem, the stores and the
/// battery.
pub trait WakePlatform: Progress {
    /// Where [`Self::rtc_images`] keeps them.
    type Images: RtcImages;

    /// Microseconds since this boot. Never goes back.
    fn uptime_us(&self) -> u64;

    /// The user button is pressed now.
    fn button_pressed(&self) -> bool;

    /// Waits one second.
    async fn wait_1s(&mut self);

    /// Proves progress **and** restarts the wake ceiling. Only [`run_wake`]
    /// calls it, between two warm Live cycles (see the module docs).
    fn feed_between_cycles(&mut self);

    /// The images that survive a reset, to save the state between cycles.
    fn rtc_images(&mut self) -> &mut Self::Images;

    /// Last-resort safety net: switches the modem supply and the GNSS
    /// antenna off without asking the modem.
    async fn cut_modem_rails(&mut self);
}

/// What [`run_wake`] runs on.
pub struct Wake<'a, 's, T, C, F: MultiwriteNorFlash, Q: MultiwriteNorFlash, B, P> {
    /// The modem, in whichever state it is.
    pub session: &'a ModemSession<'s, T, C>,
    /// The CA certificate the backend is verified with (`None` over plain
    /// HTTP: nothing to sync).
    pub ca_cert_name: Option<&'a str>,
    /// The configuration, and the CA certificate with its sync record.
    pub config_store: &'a mut ConfigStore<F>,
    /// The fixes not delivered yet.
    pub queue: &'a mut TelemetryQueue<Q>,
    /// The fuel gauge.
    pub battery: &'a mut B,
    /// The clock, the button, the watchdogs, the RTC memory and the rails.
    pub platform: &'a mut P,
    /// The controller's state.
    pub rtc: &'a mut RtcState,
}

/// Runs the wake (see the module docs) with `config` and returns the sleep
/// the controller chose, seconds, already sized by a downlinked mode change.
/// `rtc.monotonic_secs` is projected to the end of that sleep.
pub async fn run_wake<T, C, F, Q, B, P>(
    wake: Wake<'_, '_, T, C, F, Q, B, P>,
    config: DeviceConfig,
) -> u32
where
    T: Transport,
    C: ModemControl,
    F: MultiwriteNorFlash,
    Q: MultiwriteNorFlash,
    B: BatteryReader,
    P: WakePlatform,
{
    let Wake {
        session,
        ca_cert_name,
        config_store,
        queue,
        battery,
        platform,
        rtc,
    } = wake;
    info!(
        "collar wake: config v{} {:?} for device {}",
        config.config_version,
        config.tracking_mode,
        config.device_uuid()
    );
    if let Some(name) = ca_cert_name {
        sync_ca_cert(session, config_store, name, battery, rtc.last_battery_tier).await;
    }

    let mut active_config = config;
    let mut warm_cycles: u16 = 0;
    // The session's hard resets already added to `rtc.modem_hard_resets`
    // (its counter runs over every cycle of this boot).
    let mut accounted_hard_resets: u16 = 0;
    let next_sleep_s = loop {
        let cycle = CycleStart {
            uptime_us: platform.uptime_us(),
            monotonic_s: rtc.monotonic_secs,
        };
        let prev_hard_resets = session.stats().hard_resets;
        let summary = run_wake_cycle(
            rtc,
            &active_config,
            WakePorts {
                gnss: &mut &*session,
                uplink: &mut &*session,
                queue: &mut *queue,
                battery: &mut *battery,
                clock: &mut CycleClock {
                    platform: &*platform,
                    start_us: cycle.uptime_us,
                },
            },
        )
        .await;
        platform.feed();

        if let Some(update) = summary.config_update {
            save_config_update(config_store, &update).await;
            active_config = update;
        }
        let stats = session.stats();
        log_wake(&summary, &stats, queue.stats());
        account_hard_resets(rtc, stats.hard_resets, &mut accounted_hard_resets);

        let cycle_elapsed_s = cycle.elapsed_s(platform);
        let had_hard_reset = stats.hard_resets > prev_hard_resets;
        let wait_s = match live_warm_decision(
            &summary,
            &active_config,
            cycle_elapsed_s,
            warm_cycles,
            had_hard_reset,
        ) {
            LiveWarmDecision::DeepSleep => break summary.next_sleep_s,
            LiveWarmDecision::StayWarm { wait_s } => wait_s,
        };

        let parked = session.park_idle().await;
        platform.feed();
        let park_hard_resets = session.stats().hard_resets;
        account_hard_resets(rtc, park_hard_resets, &mut accounted_hard_resets);
        let parked_state = session.state();
        if let Err(error) = parked {
            warn!("live warm-stay: parking the modem failed ({error}); deep sleep instead");
            break cycle.project_next_wake(rtc, platform, summary.next_sleep_s);
        }
        if park_hard_resets > stats.hard_resets || parked_state != Some(StateKind::Idle) {
            warn!(
                "live warm-stay: modem {:?} after the park ({} hard reset(s)); deep sleep instead",
                parked_state,
                park_hard_resets.saturating_sub(stats.hard_resets)
            );
            break cycle.project_next_wake(rtc, platform, summary.next_sleep_s);
        }
        info!(
            "live warm-stay: cycle #{} finished in {}s; parking modem Idle for {}s (DC3 on, \
             BLDO2 off)",
            warm_cycles.saturating_add(1),
            cycle_elapsed_s,
            wait_s
        );
        platform.feed_between_cycles();
        if !wait_between_cycles(platform, wait_s).await {
            info!("live warm-stay interrupted by user button; powering off modem");
            break cycle.project_next_wake(rtc, platform, summary.next_sleep_s);
        }

        // The cycle projected the clock to `end + next_sleep_s`; the next
        // cycle starts now instead.
        rtc.monotonic_secs = cycle.now_s(platform);
        let uptime_s = whole_secs(platform.uptime_us());
        save_state_mid_boot(platform.rtc_images(), rtc, uptime_s);
        platform.feed_between_cycles();
        warm_cycles = warm_cycles.saturating_add(1);
    };
    if warm_cycles > 0 {
        info!("live warm-stay: {warm_cycles} warm cycle(s) this boot; powering the modem off");
    }

    // Whatever happened, the radio is off before the collar sleeps.
    let shutdown = session.power_off().await;
    account_hard_resets(rtc, session.stats().hard_resets, &mut accounted_hard_resets);
    match shutdown {
        Ok(report) if report.rails_off => {
            if !report.graceful {
                warn!("modem did not confirm NORMAL POWER DOWN; rails cut");
            }
        }
        Ok(_) => {
            error!("modem rails not confirmed off; cutting them directly");
            platform.cut_modem_rails().await;
        }
        Err(error) => {
            error!("modem power-off failed ({error}); cutting the rails directly");
            platform.cut_modem_rails().await;
        }
    }
    next_sleep_s
}

/// Whole seconds in `us`, saturating.
fn whole_secs(us: u64) -> u32 {
    u32::try_from(us / 1_000_000).unwrap_or(u32::MAX)
}

/// When a cycle started, on both clocks.
struct CycleStart {
    uptime_us: u64,
    monotonic_s: u32,
}

impl CycleStart {
    /// Whole seconds since the cycle started.
    fn elapsed_s(&self, platform: &impl WakePlatform) -> u32 {
        whole_secs(platform.uptime_us().saturating_sub(self.uptime_us))
    }

    /// The controller's clock now.
    fn now_s(&self, platform: &impl WakePlatform) -> u32 {
        self.monotonic_s.saturating_add(self.elapsed_s(platform))
    }

    /// Ends a warm Live stay before its wait is over: projects the clock to
    /// the next wake from now (the cycle projected it from its own end) and
    /// returns `sleep_s`.
    fn project_next_wake(
        &self,
        rtc: &mut RtcState,
        platform: &impl WakePlatform,
        sleep_s: u32,
    ) -> u32 {
        rtc.monotonic_secs = self.now_s(platform).saturating_add(sleep_s);
        sleep_s
    }
}

/// The controller's clock during one cycle. Borrows the platform shared, so
/// the cycle cannot feed the wake ceiling.
struct CycleClock<'a, P> {
    platform: &'a P,
    start_us: u64,
}

impl<P: WakePlatform> WakeClock for CycleClock<'_, P> {
    fn elapsed_s(&mut self) -> u32 {
        whole_secs(self.platform.uptime_us().saturating_sub(self.start_us))
    }
}

/// The idle wait between two warm Live cycles: `wait_s` ticks of 1 s, each
/// feeding both watchdogs ([`WakePlatform::feed_between_cycles`]). Returns
/// `false` as soon as the user button is pressed.
async fn wait_between_cycles(platform: &mut impl WakePlatform, wait_s: u32) -> bool {
    for _ in 0..wait_s {
        if platform.button_pressed() {
            return false;
        }
        platform.wait_1s().await;
        platform.feed_between_cycles();
    }
    !platform.button_pressed()
}

/// Persists a configuration update the wake adopted.
async fn save_config_update<F: MultiwriteNorFlash>(
    store: &mut ConfigStore<F>,
    update: &DeviceConfig,
) {
    match store.save(update).await {
        Ok(()) => info!(
            "config v{} ({:?}) adopted and saved",
            update.config_version, update.tracking_mode
        ),
        Err(error) => error!(
            "config v{} adopted but not saved ({error}); the backend resends it",
            update.config_version
        ),
    }
}

/// Adds the session's hard resets not counted yet to
/// [`RtcState::modem_hard_resets`]; `accounted` is what was added so far.
fn account_hard_resets(rtc: &mut RtcState, session_total: u16, accounted: &mut u16) {
    let new = session_total.saturating_sub(*accounted);
    rtc.modem_hard_resets = rtc.modem_hard_resets.saturating_add(u32::from(new));
    *accounted = session_total;
}

/// Before the wake cycle: uploads the CA certificate stored in flash to the
/// modem if the modem does not hold this version yet (see
/// [`crate::ca_sync`]). Skipped on a critical battery, where the wake cycle
/// keeps the radio off.
async fn sync_ca_cert<T: Transport, C: ModemControl, F: MultiwriteNorFlash>(
    session: &ModemSession<'_, T, C>,
    store: &mut ConfigStore<F>,
    name: &str,
    battery: &mut impl BatteryReader,
    last_tier: BatteryTier,
) {
    let tier = match battery.read_battery().await {
        Ok(Some(snapshot)) => {
            classify_battery_tier_with_hysteresis(snapshot.level, snapshot.charging, last_tier)
        }
        Ok(None) | Err(_) => last_tier,
    };
    if tier == BatteryTier::Critical {
        warn!("CA certificate sync: deferred (critical battery, the radio stays off)");
        return;
    }
    match sync_ca_cert_to_modem(session, store, name).await {
        outcome @ (CaSync::Synced(_) | CaSync::AlreadySynced(_) | CaSync::MissingInFlash) => {
            info!("CA certificate sync: {outcome}");
        }
        outcome => warn!("CA certificate sync: {outcome}"),
    }
}

/// Logs one wake cycle. `stats` and `queue` are the session's and the
/// telemetry queue's counters, which add up over every cycle of this boot
/// (several in a warm Live chain).
fn log_wake(summary: &WakeSummary, stats: &SessionStats, queue: QueueStats) {
    info!(
        "wake #{}: tier={:?} mode={:?} battery={} gnss={:?} queue={:?} flush={:?} \
         requests={} accepted={} duplicates={} dropped={} next_sleep={}s",
        summary.boot_count,
        summary.tier,
        summary.mode,
        SnapshotDisplay(summary.battery.as_ref(), summary.battery_read_failed),
        summary.gnss,
        summary.queue_write,
        summary.flush.status,
        summary.flush.requests,
        summary.flush.accepted,
        summary.flush.duplicates,
        summary.flush.dropped_malformed,
        summary.next_sleep_s,
    );
    info!(
        "  modem: power_ons={} gnss={} attaches={} http={} last_status={:?} shread={} \
         hard_resets={} rssi={:?} cell={}",
        stats.power_ons,
        stats.gnss_sessions,
        stats.attaches,
        stats.requests,
        stats.last_status,
        stats.last_reads,
        stats.hard_resets,
        stats.last_attach.and_then(|attach| attach.rssi_dbm),
        CellDisplay(stats.last_cell),
    );
    if let Some(error) = stats.last_error {
        warn!("  modem: last error: {error}");
    }
    if let Some(error) = stats.last_config_error {
        warn!("  config downlink ignored: {error:?}");
    }
    if queue != QueueStats::default() {
        warn!(
            "  queue lost data: evicted={} skipped_invalid={} formats={}",
            queue.evicted, queue.skipped_invalid, queue.formats
        );
    }
    if summary.config_updates_rejected > 0 {
        warn!(
            "  {} config update(s) rejected (invalid, another device or stale)",
            summary.config_updates_rejected
        );
    }
}

/// `Display` adapter for the wake's battery snapshot, and whether the read
/// failed.
struct SnapshotDisplay<'a>(Option<&'a BatterySnapshot>, bool);

impl fmt::Display for SnapshotDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.0, self.1) {
            (Some(snapshot), _) => write!(
                f,
                "{}{}",
                snapshot.level,
                if snapshot.charging { " charging" } else { "" }
            ),
            (None, true) => f.write_str("read failed"),
            (None, false) => f.write_str("unknown"),
        }
    }
}

/// `Display` adapter for the serving cell of the last attach. Its identity
/// (`tac`, `cell_id`) is a coarse position and never reaches the log.
struct CellDisplay(Option<CellSummary>);

impl fmt::Display for CellDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(cell) => write!(f, "{cell}"),
            None => f.write_str("unknown"),
        }
    }
}
