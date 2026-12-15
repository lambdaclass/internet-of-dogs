//! Multi-wake fault scenario.
//!
//! The real [`run_wake_cycle`] controller drives a real [`TelemetryQueue`]
//! and [`ConfigStore`] on simulated NOR flash ([`SimNorFlash`]), against a
//! scripted backend, battery and GNSS, through a backend outage, a lost
//! acknowledgement, a power cut in the middle of a flash write, a fix the
//! backend rejects, a critical battery and a boot loop ([`PLAN`]).
//!
//! Every wake is a fresh boot, as after ESP32-S3 deep sleep: the RTC state is
//! decoded from its [`RtcState::ENCODED_LEN`]-byte RTC-memory image, the
//! configuration is loaded from the config partition and the queue is
//! reopened from the telemetry partition. Nothing else survives a wake.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::fmt;
use std::mem;
use std::ops::Range;

use embassy_futures::block_on;
use storage::sim_flash::{FlashStats, SECTOR_SIZE, SimNorFlash, Tear};
use storage::{ConfigStore, StorageError, TelemetryQueue};
use tracker_core::cycle::{FlushStatus, GnssOutcome, QueueWrite, SkipReason};
use tracker_core::ports::{
    BatteryReader, PositionSource, QueuePushOutcome, TelemetryUplink, UplinkResponse, WakeClock,
};
use tracker_core::rtc_state::{BOOT_LOOP_PANIC_THRESHOLD, BOOT_LOOP_WINDOW_S};
use tracker_core::{
    BatteryPercent, BatterySnapshot, Coordinates, DeviceConfig, MicroDegrees, RtcState,
    RtcStateError, TelemetryFix, UnixTime, UploadOutcome, WakePorts, WakeSummary, run_wake_cycle,
};

/// Size of the simulated telemetry partition: four 4 KiB sectors.
pub const QUEUE_FLASH_BYTES: usize = 4 * SECTOR_SIZE;
const CONFIG_FLASH_BYTES: usize = 2 * SECTOR_SIZE;
const QUEUE_REGION: Range<u32> = 0..QUEUE_FLASH_BYTES as u32;
const CONFIG_REGION: Range<u32> = 0..CONFIG_FLASH_BYTES as u32;

type QueueFlash = SimNorFlash<QUEUE_FLASH_BYTES>;
type ConfigFlash = SimNorFlash<CONFIG_FLASH_BYTES>;

/// Fixes per upload request (below the default of 4, so batching shows).
pub const BATCH_FIXES: usize = 2;
/// Panic code the boot path records for the simulated crashes.
pub const PANIC_CODE: u16 = 0x0B01;
/// Device identity provisioned into the config partition.
pub const DEVICE_ID: [u8; 16] = [
    0x5e, 0x7a, 0x3c, 0x10, 0x9b, 0x2d, 0x4f, 0x61, 0x8a, 0x07, 0xc4, 0x3e, 0x52, 0xd1, 0x96, 0x0f,
];

/// Wall-clock UTC when the scenario starts (2025-12-06T05:46:40Z).
const START_UTC: u32 = 1_765_000_000;
/// Active time of one upload request.
const REQUEST_S: u32 = 4;
/// Reset to wake-cycle start after a brown-out.
const REBOOT_S: u32 = 2;
/// Time between the crashes of a boot loop.
const CRASH_INTERVAL_S: u32 = 20;
/// GPS week-number rollover: receivers with a stale epoch report dates
/// exactly 1024 weeks early.
const GPS_WEEK_ROLLOVER_S: u32 = 1024 * 7 * 86_400;
/// The backend rejects fixes dated before 2020-01-01...
const BACKEND_MIN_UTC: u32 = 1_577_836_800;
/// ...or more than a day in the future.
const BACKEND_MAX_SKEW_S: u32 = 86_400;
/// Reference position; scripted fixes are offset north from it.
const BASE_LAT_MICRODEG: i32 = -34_603_700;
const BASE_LON_MICRODEG: i32 = -58_381_600;
/// One metre of latitude, to within 0.1 %.
const MICRODEG_PER_METRE: i32 = 9;

/// How the scripted backend answers during one wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendMode {
    /// Validates and stores idempotently: `201`, `409` when the batch
    /// repeats stored fixes (the new ones are stored too), `400` when a fix
    /// is implausibly dated (nothing is stored).
    Up,
    /// `503 Service Unavailable`; nothing is stored.
    Down,
    /// Validates and stores the batch, but the gateway times out: `504`.
    /// The device never learns that the batch was stored.
    CommitThenTimeout,
}

/// A fix the scripted GNSS reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixPlan {
    /// Metres north of the reference position.
    pub north_m: i32,
    /// Dated 1024 weeks in the past (GPS week rollover).
    pub bogus_date: bool,
}

impl FixPlan {
    const fn at(north_m: i32) -> Option<Self> {
        Some(Self {
            north_m,
            bogus_date: false,
        })
    }

    fn fix(self, utc: u32) -> Option<TelemetryFix> {
        let latitude =
            BASE_LAT_MICRODEG.saturating_add(self.north_m.saturating_mul(MICRODEG_PER_METRE));
        let coordinates = Coordinates::new(
            MicroDegrees::new(latitude),
            MicroDegrees::new(BASE_LON_MICRODEG),
        )
        .ok()?;
        let recorded_at = if self.bogus_date {
            utc.saturating_sub(GPS_WEEK_ROLLOVER_S)
        } else {
            utc
        };
        TelemetryFix::new(coordinates, UnixTime::from_secs(recorded_at))
            .with_altitude_m(25.0)
            .and_then(|fix| fix.with_accuracy_m(4.5))
            .ok()
    }
}

/// One scripted wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakePlan {
    /// What happens, in words.
    pub event: &'static str,
    /// Battery level reported by the PMU.
    pub battery_pct: u8,
    /// External power present.
    pub charging: bool,
    /// What GNSS reports if asked (`None`: no fix within the timeout).
    pub fix: Option<FixPlan>,
    /// Backend behaviour.
    pub backend: BackendMode,
    /// Power fails during the first flash write or erase of the wake.
    pub power_cut: bool,
    /// Crash-and-reboot cycles recorded by the boot path before this wake.
    pub panics_before: u8,
}

impl WakePlan {
    const fn new(event: &'static str, battery_pct: u8, fix: Option<FixPlan>) -> Self {
        Self {
            event,
            battery_pct,
            charging: false,
            fix,
            backend: BackendMode::Up,
            power_cut: false,
            panics_before: 0,
        }
    }
}

/// The scripted wakes (the device runs [`DeviceConfig::DEFAULT`] timings:
/// Normal mode, 5-minute cadence, 25 m stationary radius).
pub const PLAN: [WakePlan; 10] = [
    WakePlan::new("pet walking, backend up", 41, FixPlan::at(0)),
    WakePlan::new("pet walking, backend up", 39, FixPlan::at(220)),
    WakePlan {
        backend: BackendMode::Down,
        ..WakePlan::new("backend outage (503)", 36, FixPlan::at(450))
    },
    WakePlan {
        backend: BackendMode::CommitThenTimeout,
        ..WakePlan::new(
            "backend stores the batch, gateway answers 504",
            33,
            FixPlan::at(610),
        )
    },
    WakePlan {
        power_cut: true,
        ..WakePlan::new(
            "power cut while the fix is written to flash",
            30,
            FixPlan::at(612),
        )
    },
    WakePlan::new(
        "reboot after the power cut, backend up",
        29,
        FixPlan::at(605),
    ),
    WakePlan::new(
        "pet asleep; GNSS dates its fix 1024 weeks early",
        18,
        Some(FixPlan {
            north_m: 598,
            bogus_date: true,
        }),
    ),
    WakePlan::new("battery critical: one last-gasp fix", 9, FixPlan::at(600)),
    WakePlan {
        panics_before: BOOT_LOOP_PANIC_THRESHOLD,
        ..WakePlan::new(
            "firmware crashes three times in a minute",
            9,
            FixPlan::at(600),
        )
    },
    WakePlan {
        charging: true,
        ..WakePlan::new(
            "charger connected, boot-loop window expired",
            11,
            FixPlan::at(603),
        )
    },
];

/// What one wake did, as observed from outside the device.
#[derive(Clone, Debug, PartialEq)]
pub struct WakeRecord {
    /// 1-based position in [`PLAN`].
    pub wake: usize,
    /// The script for this wake.
    pub plan: WakePlan,
    /// The controller's own account of the wake.
    pub summary: WakeSummary,
    /// RTC memory did not decode at boot (and why); defaults were used.
    pub rtc_reset: Option<RtcStateError>,
    /// HTTP statuses the backend returned, in order.
    pub statuses: Vec<u16>,
    /// GNSS acquisitions started.
    pub gnss_calls: u32,
    /// PMU battery reads.
    pub battery_reads: u32,
    /// Telemetry-flash reads, writes and erases during the wake.
    pub flash_ops: u32,
    /// `false` if power failed: the wake's RTC state was never written.
    pub committed: bool,
    /// Queued fixes when the next boot reopens the queue.
    pub queued_after: usize,
    /// The RTC state the next boot decodes.
    pub rtc_after: RtcState,
}

impl WakeRecord {
    /// Peripheral accesses of any kind during the wake.
    #[must_use]
    pub fn peripheral_calls(&self) -> usize {
        let calls = self.gnss_calls + self.battery_reads + self.flash_ops;
        usize::try_from(calls)
            .unwrap_or(usize::MAX)
            .saturating_add(self.statuses.len())
    }

    /// Seconds until the next upload is allowed, measured at wake end.
    #[must_use]
    pub const fn backoff_remaining_s(&self) -> u32 {
        let wake_end = self
            .rtc_after
            .monotonic_secs
            .saturating_sub(self.summary.next_sleep_s);
        self.rtc_after.backoff.remaining_s(wake_end)
    }
}

/// Result of [`run`].
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    /// One record per entry of [`PLAN`].
    pub wakes: Vec<WakeRecord>,
    /// `recorded_at` of every fix the backend stored.
    pub backend_fixes: BTreeSet<u32>,
}

impl Scenario {
    /// Fixes that were durably queued and carry a plausible date: exactly
    /// the fixes the backend must end up with.
    #[must_use]
    pub fn deliverable_fixes(&self) -> BTreeSet<u32> {
        self.wakes
            .iter()
            .filter(|record| {
                record.committed && matches!(record.summary.queue_write, QueueWrite::Stored(_))
            })
            .filter_map(|record| record.summary.fix)
            .map(|fix| fix.recorded_at().as_secs())
            .filter(|&secs| secs >= BACKEND_MIN_UTC)
            .collect()
    }

    /// The RTC state after the last wake.
    #[must_use]
    pub fn final_rtc(&self) -> RtcState {
        self.wakes
            .last()
            .map_or(RtcState::DEFAULT, |record| record.rtc_after)
    }
}

/// Runs [`PLAN`] on a freshly provisioned device.
///
/// # Errors
///
/// A storage error while opening the simulated partitions or loading the
/// configuration, which would be a harness bug.
pub fn run() -> Result<Scenario, StorageError> {
    let mut device = Device::provision()?;
    let mut backend = Backend::default();
    let wakes = PLAN
        .iter()
        .enumerate()
        .map(|(index, plan)| device.wake(index + 1, plan, &mut backend))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Scenario {
        wakes,
        backend_fixes: backend.stored,
    })
}

/// Wall clock and wake-relative clock.
#[derive(Debug, Default)]
struct Clock {
    /// Seconds since [`START_UTC`] at the start of the current wake.
    real_s: Cell<u32>,
    /// Seconds into the current wake.
    elapsed_s: Cell<u32>,
}

impl Clock {
    fn spend(&self, seconds: u32) {
        self.elapsed_s
            .set(self.elapsed_s.get().saturating_add(seconds));
    }

    fn utc(&self) -> u32 {
        START_UTC
            .saturating_add(self.real_s.get())
            .saturating_add(self.elapsed_s.get())
    }

    /// Ends the current wake; the next one starts `then_s` later.
    fn finish_wake(&self, then_s: u32) {
        let end = self.real_s.get().saturating_add(self.elapsed_s.get());
        self.real_s.set(end.saturating_add(then_s));
        self.elapsed_s.set(0);
    }
}

#[derive(Debug, Default)]
struct Backend {
    stored: BTreeSet<u32>,
}

impl Backend {
    fn handle(&mut self, mode: BackendMode, batch: &[TelemetryFix], now_utc: u32) -> u16 {
        if mode == BackendMode::Down {
            return 503;
        }
        let latest = now_utc.saturating_add(BACKEND_MAX_SKEW_S);
        let implausible = batch.iter().any(|fix| {
            let secs = fix.recorded_at().as_secs();
            secs < BACKEND_MIN_UTC || secs > latest
        });
        if implausible {
            return 400;
        }
        let mut repeated = false;
        for fix in batch {
            repeated |= !self.stored.insert(fix.recorded_at().as_secs());
        }
        match mode {
            BackendMode::CommitThenTimeout => 504,
            _ if repeated => 409,
            _ => 201,
        }
    }
}

/// Error of the scripted GNSS: no fix within the timeout.
#[derive(Debug)]
struct NoFix;

struct SimGnss<'a> {
    clock: &'a Clock,
    plan: Option<FixPlan>,
    calls: u32,
}

impl PositionSource for SimGnss<'_> {
    type Error = NoFix;

    async fn acquire_fix(&mut self, timeout_s: u32) -> Result<TelemetryFix, NoFix> {
        self.calls += 1;
        match self.plan.take() {
            Some(plan) => {
                // Time to fix: a third of the granted window (warm or cold).
                self.clock.spend(timeout_s / 3);
                plan.fix(self.clock.utc()).ok_or(NoFix)
            }
            None => {
                self.clock.spend(timeout_s);
                Err(NoFix)
            }
        }
    }
}

struct SimBattery {
    reading: BatterySnapshot,
    reads: u32,
}

impl BatteryReader for SimBattery {
    type Error = Infallible;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, Infallible> {
        self.reads += 1;
        Ok(Some(self.reading))
    }
}

struct SimUplink<'a> {
    clock: &'a Clock,
    backend: &'a mut Backend,
    mode: BackendMode,
    statuses: Vec<u16>,
}

impl TelemetryUplink for SimUplink<'_> {
    type Error = Infallible;
    const MAX_BATCH_FIXES: usize = BATCH_FIXES;

    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, Infallible> {
        self.clock.spend(REQUEST_S);
        let status = self.backend.handle(self.mode, batch, self.clock.utc());
        self.statuses.push(status);
        Ok(UplinkResponse::new(UploadOutcome::from_http_status(status)))
    }
}

struct SimWakeClock<'a>(&'a Clock);

impl WakeClock for SimWakeClock<'_> {
    fn elapsed_s(&mut self) -> u32 {
        self.0.elapsed_s.get()
    }
}

/// Everything that survives between wakes.
struct Device {
    rtc_memory: [u8; RtcState::ENCODED_LEN],
    queue_flash: QueueFlash,
    config_flash: ConfigFlash,
    clock: Clock,
}

impl Device {
    /// Factory state: erased telemetry partition, provisioned configuration,
    /// RTC memory holding power-on noise.
    fn provision() -> Result<Self, StorageError> {
        let config = DeviceConfig {
            device_id: DEVICE_ID,
            config_version: 1,
            ..DeviceConfig::DEFAULT
        };
        let mut store = ConfigStore::new(ConfigFlash::new(), CONFIG_REGION)?;
        block_on(store.save(&config))?;
        Ok(Self {
            rtc_memory: [0xA5; RtcState::ENCODED_LEN],
            queue_flash: QueueFlash::new(),
            config_flash: store.into_flash(),
            clock: Clock::default(),
        })
    }

    fn wake(
        &mut self,
        wake: usize,
        plan: &WakePlan,
        backend: &mut Backend,
    ) -> Result<WakeRecord, StorageError> {
        // Boot path: decode RTC memory. After a panic reset the board records
        // the panic and saves the state at once; the monotonic clock is not
        // advanced by crashes.
        let (mut rtc, rtc_reset) = RtcState::decode_or_default(&self.rtc_memory);
        for _ in 0..plan.panics_before {
            rtc.record_panic(rtc.monotonic_secs, PANIC_CODE);
            self.rtc_memory = rtc.encode();
            self.clock.finish_wake(CRASH_INTERVAL_S);
        }

        let mut config_store = ConfigStore::new(mem::take(&mut self.config_flash), CONFIG_REGION)?;
        let config = block_on(config_store.load())?.unwrap_or(DeviceConfig::DEFAULT);
        self.config_flash = config_store.into_flash();

        let mut flash = mem::take(&mut self.queue_flash);
        if plan.power_cut {
            flash.fail_after_ops(1, Tear::Midway);
        }
        let ops_before = flash_ops(flash.stats());
        let mut queue = TelemetryQueue::new(flash, QUEUE_REGION)?;
        let mut gnss = SimGnss {
            clock: &self.clock,
            plan: plan.fix,
            calls: 0,
        };
        let mut battery = SimBattery {
            reading: BatterySnapshot {
                level: BatteryPercent::saturating(plan.battery_pct),
                charging: plan.charging,
            },
            reads: 0,
        };
        let mut uplink = SimUplink {
            clock: &self.clock,
            backend,
            mode: plan.backend,
            statuses: Vec::new(),
        };
        let summary = block_on(run_wake_cycle(
            &mut rtc,
            &config,
            WakePorts {
                gnss: &mut gnss,
                uplink: &mut uplink,
                queue: &mut queue,
                battery: &mut battery,
                clock: &mut SimWakeClock(&self.clock),
            },
        ));
        let mut flash = queue.into_flash();
        let flash_ops = flash_ops(flash.stats()).saturating_sub(ops_before);

        let committed = flash.is_powered();
        if committed {
            // The board saves the RTC state right before deep sleep.
            self.rtc_memory = rtc.encode();
            self.clock.finish_wake(summary.next_sleep_s);
        } else {
            // Brown-out: this wake's RTC state is never saved, so the next
            // boot sees the image from before the previous sleep, and the
            // flash exactly as the cut left it.
            let mut rebooted = QueueFlash::new();
            *rebooted.image_mut() = *flash.image();
            flash = rebooted;
            self.clock.finish_wake(REBOOT_S);
        }

        let mut queue = TelemetryQueue::new(flash, QUEUE_REGION)?;
        let queued_after = block_on(queue.len())?;
        self.queue_flash = queue.into_flash();

        Ok(WakeRecord {
            wake,
            plan: *plan,
            summary,
            rtc_reset,
            statuses: uplink.statuses,
            gnss_calls: gnss.calls,
            battery_reads: battery.reads,
            flash_ops,
            committed,
            queued_after,
            rtc_after: RtcState::decode_or_default(&self.rtc_memory).0,
        })
    }
}

const fn flash_ops(stats: FlashStats) -> u32 {
    stats
        .reads
        .saturating_add(stats.writes)
        .saturating_add(stats.erases)
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "[scenario] {} wakes: run_wake_cycle + TelemetryQueue on a {} KiB SimNorFlash \
             (4 KiB sectors), {BATCH_FIXES} fixes per request",
            self.wakes.len(),
            QUEUE_FLASH_BYTES / 1024
        )?;
        writeln!(
            f,
            "  {:<3} {:<5} {:<8} {:<9} {:<16} {:<11} {:<8} {:<17} {:<7} sleep",
            "#", "boot", "battery", "tier", "GNSS", "queue", "uplink", "flush", "queued"
        )?;
        for record in &self.wakes {
            write_wake(f, record)?;
        }
        let rtc = self.final_rtc();
        let missing: Vec<_> = self
            .deliverable_fixes()
            .difference(&self.backend_fixes)
            .copied()
            .collect();
        writeln!(
            f,
            "  backend stored {} fixes; durably queued fixes missing at the backend: {}",
            self.backend_fixes.len(),
            if missing.is_empty() {
                "none".to_owned()
            } else {
                format!("{missing:?}")
            }
        )?;
        writeln!(
            f,
            "  final RTC state: {} boots, {} dropped as malformed, {} evicted, {} panics in window",
            rtc.boot_count, rtc.dropped_malformed, rtc.dropped_queue_full, rtc.panic_count_window
        )
    }
}

fn write_wake(f: &mut fmt::Formatter<'_>, record: &WakeRecord) -> fmt::Result {
    let summary = &record.summary;
    let battery = summary.battery.map_or_else(
        || "-".to_owned(),
        |snapshot| {
            let plug = if snapshot.charging { "+" } else { "" };
            format!("{}%{plug}", snapshot.level.get())
        },
    );
    let gnss = match summary.gnss {
        GnssOutcome::Fixed { timeout_s } => format!("fix (<= {timeout_s} s)"),
        GnssOutcome::Failed { timeout_s } => format!("none ({timeout_s} s)"),
        GnssOutcome::Skipped(SkipReason::CriticalBattery) => "skipped (batt)".to_owned(),
        GnssOutcome::Skipped(SkipReason::BootLoop) => "skipped (loop)".to_owned(),
    };
    let queue = match summary.queue_write {
        QueueWrite::NoFix => "-".to_owned(),
        QueueWrite::Stored(QueuePushOutcome::Stored) => "+1".to_owned(),
        QueueWrite::Stored(QueuePushOutcome::StoredWithEviction { evicted }) => {
            format!("+1 -{evicted}")
        }
        QueueWrite::Failed => "write lost".to_owned(),
    };
    let uplink = if record.statuses.is_empty() {
        "-".to_owned()
    } else {
        record
            .statuses
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let flush = match summary.flush.status {
        FlushStatus::Skipped(_) => "skipped".to_owned(),
        FlushStatus::BackoffActive { remaining_s } => format!("backoff {remaining_s} s"),
        status => format!("{status:?}"),
    };
    writeln!(
        f,
        "  {:<3} {:<5} {:<8} {:<9} {:<16} {:<11} {:<8} {:<17} {:<7} {} s",
        record.wake,
        summary.boot_count,
        battery,
        format!("{:?}", summary.tier),
        gnss,
        queue,
        uplink,
        flush,
        record.queued_after,
        summary.next_sleep_s
    )?;
    for note in notes(record) {
        writeln!(f, "      {note}")?;
    }
    Ok(())
}

fn notes(record: &WakeRecord) -> Vec<String> {
    let summary = &record.summary;
    let mut notes = vec![record.plan.event.to_owned()];
    if let Some(error) = record.rtc_reset {
        notes.push(format!(
            "cold boot: RTC memory rejected ({error}), defaults"
        ));
    }
    if record.plan.panics_before > 0 {
        notes.push(format!(
            "{} panics (code {PANIC_CODE:#06x}) within {BOOT_LOOP_WINDOW_S} s: boot-loop breaker, \
             {} peripheral accesses",
            record.plan.panics_before,
            record.peripheral_calls()
        ));
    }
    if !record.committed {
        notes.push(format!(
            "power lost mid-write: wake never committed; reboot reopens the queue from raw flash \
             ({} fixes intact) and RTC state from the last sleep",
            record.queued_after
        ));
    }
    if summary.flush.duplicates > 0 {
        notes.push(format!(
            "{} fixes acknowledged by 409 (stored before the lost 504)",
            summary.flush.duplicates
        ));
    }
    if summary.flush.dropped_malformed > 0 {
        notes.push(format!(
            "{} fix dropped after 400 (implausible date), queue not blocked",
            summary.flush.dropped_malformed
        ));
    }
    let failures = record.rtc_after.backoff.consecutive_failures();
    if record.committed && failures > 0 {
        notes.push(format!(
            "upload backoff after {failures} consecutive failure(s): next attempt in {} s",
            record.backoff_remaining_s()
        ));
    }
    if summary.stationary_streak >= 2 && matches!(summary.gnss, GnssOutcome::Fixed { .. }) {
        notes.push(format!(
            "stationary for {} fixes: sleep stretched",
            summary.stationary_streak
        ));
    }
    notes
}
