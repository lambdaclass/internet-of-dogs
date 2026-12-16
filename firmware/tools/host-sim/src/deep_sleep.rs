//! Milestone 4: deep sleep, crashes and the boot-loop breaker, across
//! simulated RTC memory.
//!
//! [`SimChip`] is the part of the ESP32-S3 that survives a reset: the two
//! RTC slow-memory images, byte for byte as the board stores them (the
//! encoded [`RtcState`] and [`SleepMeta`]), the RTC timer (seconds since
//! power-up; it keeps counting through deep sleep and every reset except a
//! power-on), and the reset cause the next boot reads. Its methods repeat the
//! board crate's steps with the same `tracker-core` calls:
//!
//! | `SimChip`                     | board (`boards/lilygo-t-sim7080g-s3`)         |
//! | ----------------------------- | --------------------------------------------- |
//! | [`SimChip::boot`]             | `sleep::inspect_boot`                         |
//! | [`SimChip::panic`]            | `panic.rs` + `rtc_mem::record_panic_in_rtc`   |
//! | [`SimChip::deep_sleep`]       | `sleep::enter_deep_sleep` (`sleep_now`)       |
//! | [`SimChip::boot_loop_sleep`]  | `sleep::enter_boot_loop_sleep`                |
//! | [`SimChip::hang_until_watchdog`] | `watchdog.rs` (MWDT / RWDT reset)          |
//! | [`SimChip::brownout`]         | `sleep::reset_cause` (`SysBrownOut`)          |
//!
//! [`Collar`] adds the flash queue and runs the real [`run_wake_cycle`] on
//! each wake. [`run`] plays a timeline: an early (button) wake during an
//! upload backoff, a crash loop that trips the breaker and recovers after the
//! 900 s cooldown, an unannounced watchdog reset and a power loss. Every boot
//! records the controller's clock next to the RTC timer; both start at zero
//! on power-on, so the reconciliation is correct exactly when they agree.

use std::cell::Cell;
use std::convert::Infallible;
use std::fmt;
use std::mem;
use std::ops::Range;

use embassy_futures::block_on;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{StorageError, TelemetryQueue};
use tracker_core::cycle::FlushStatus;
use tracker_core::ports::{
    BatteryReader, PositionSource, TelemetryUplink, UplinkResponse, WakeClock,
};
use tracker_core::{
    BatteryPercent, BatterySnapshot, BootEffects, Coordinates, DeviceConfig, FixError,
    MicroDegrees, ResetCause, RtcState, RtcStateError, SleepMeta, TelemetryFix, UnixTime,
    UploadOutcome, WakePorts, WakeSummary, panic_location_code, run_wake_cycle,
};

/// The board's shortest armed sleep (`sleep::MIN_SLEEP_S`).
pub const MIN_SLEEP_S: u32 = 1;
/// RTC memory content after a power-on: noise that never decodes.
const POWER_ON_NOISE: u8 = 0xA5;
/// UTC at the first power-on, for the fixes' timestamps.
const START_UTC: u32 = 1_765_000_000;
/// Time to a GNSS fix.
const GNSS_S: u32 = 12;
/// Active time of one upload request.
const REQUEST_S: u32 = 4;
/// The simulated telemetry partition: four 4 KiB sectors.
const QUEUE_FLASH_BYTES: usize = 4 * SECTOR_SIZE;
const QUEUE_REGION: Range<u32> = 0..QUEUE_FLASH_BYTES as u32;

/// The simulated telemetry partition (see [`Collar::queue_flash_mut`]).
pub type QueueFlash = SimNorFlash<QUEUE_FLASH_BYTES>;

/// What ends a deep sleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeSource {
    /// The RTC timer, after the armed duration.
    Timer,
    /// A wake pin (button, PMU interrupt, modem ring) `after_s` seconds
    /// into the sleep, if that is before the timer.
    Pin {
        /// Seconds into the sleep.
        after_s: u32,
    },
}

/// What [`SimChip::boot`] found and did (the board's `BootReport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boot {
    /// The reset cause.
    pub cause: ResetCause,
    /// The state after [`RtcState::apply_boot`], as written back.
    pub state: RtcState,
    /// The state image decoded (otherwise: defaults).
    pub restored: bool,
    /// The sleep record, if it decoded.
    pub meta: Option<SleepMeta>,
    /// What [`RtcState::apply_boot`] changed.
    pub effects: BootEffects,
    /// The boot-loop breaker is open.
    pub boot_looping: bool,
    /// The RTC timer at boot: real seconds since power-on.
    pub rtc_timer_s: u32,
}

impl Boot {
    /// The controller's clock agrees with the RTC timer.
    #[must_use]
    pub const fn clock_matches_rtc(&self) -> bool {
        self.state.monotonic_secs == self.rtc_timer_s
    }
}

/// The ESP32-S3's persistent parts (see the module docs).
#[derive(Clone, Debug)]
pub struct SimChip {
    state_image: [u8; RtcState::ENCODED_LEN],
    meta_image: [u8; SleepMeta::ENCODED_LEN],
    rtc_timer_s: u32,
    next_reset: ResetCause,
}

impl Default for SimChip {
    fn default() -> Self {
        Self::power_on()
    }
}

impl SimChip {
    /// A chip just powered on: RTC memory holds noise, the timer is zero.
    #[must_use]
    pub const fn power_on() -> Self {
        Self {
            state_image: [POWER_ON_NOISE; RtcState::ENCODED_LEN],
            meta_image: [POWER_ON_NOISE; SleepMeta::ENCODED_LEN],
            rtc_timer_s: 0,
            next_reset: ResetCause::PowerOn,
        }
    }

    /// The battery is pulled and put back: RTC memory and the timer are
    /// lost.
    pub fn power_cycle(&mut self) {
        *self = Self::power_on();
    }

    /// The RTC timer: seconds since power-on.
    #[must_use]
    pub const fn rtc_timer_s(&self) -> u32 {
        self.rtc_timer_s
    }

    /// The state image as the next boot would decode it.
    #[must_use]
    pub fn stored_state(&self) -> (RtcState, Option<RtcStateError>) {
        RtcState::decode_or_default(&self.state_image)
    }

    /// Flips one bit of the state image (a torn write, a cosmic ray).
    pub fn corrupt_state_image(&mut self, byte: usize) {
        if let Some(slot) = self.state_image.get_mut(byte % RtcState::ENCODED_LEN) {
            *slot ^= 0x10;
        }
    }

    /// `sleep::inspect_boot`: decodes both images, writes the sleep record
    /// back with its flags cleared, applies the boot and writes the state
    /// back.
    pub fn boot(&mut self) -> Boot {
        let cause = self.next_reset;
        let (mut state, error) = RtcState::decode_or_default(&self.state_image);
        let restored = error.is_none();
        let meta = SleepMeta::decode(&self.meta_image).ok();
        self.meta_image = meta.map_or(SleepMeta::EMPTY, SleepMeta::cleared).encode();
        let effects = state.apply_boot(restored, meta, cause, self.rtc_timer_s);
        let boot_looping = state.is_boot_looping(state.monotonic_secs);
        self.state_image = state.encode();
        Boot {
            cause,
            state,
            restored,
            meta,
            effects,
            boot_looping,
            rtc_timer_s: self.rtc_timer_s,
        }
    }

    /// Time passes with the chip awake.
    pub const fn run_for(&mut self, seconds: u32) {
        self.rtc_timer_s = self.rtc_timer_s.saturating_add(seconds);
    }

    /// A panic `uptime_s` into the boot: the board's panic handler records
    /// it in RTC memory (`rtc_mem::record_panic_in_rtc`) and resets.
    /// Returns the panics in the open window.
    pub fn panic(&mut self, uptime_s: u32, code: u16) -> u8 {
        self.run_for(uptime_s);
        let (mut state, _) = RtcState::decode_or_default(&self.state_image);
        let count = state.record_panic_at_uptime(uptime_s, code);
        self.state_image = state.encode();
        let meta = SleepMeta::decode(&self.meta_image).unwrap_or(SleepMeta::EMPTY);
        self.meta_image = SleepMeta {
            panic_recorded: true,
            deep_sleep_entered: false,
            ..meta
        }
        .encode();
        self.next_reset = ResetCause::Software;
        count
    }

    /// The firmware hangs `uptime_s` into the boot until a hardware
    /// watchdog resets the chip. Nothing is recorded before the reset.
    pub const fn hang_until_watchdog(&mut self, uptime_s: u32) {
        self.run_for(uptime_s);
        self.next_reset = ResetCause::Watchdog;
    }

    /// The supply sags below the brown-out threshold `uptime_s` into the
    /// boot (a weak battery under a modem transmit burst): the detector
    /// resets the chip, nothing is recorded before the reset. RTC slow
    /// memory and the RTC timer are kept, as for a watchdog reset (the
    /// detector trips well above the RTC domain's retention voltage); a
    /// battery that dies outright is [`Self::power_cycle`] instead.
    pub const fn brownout(&mut self, uptime_s: u32) {
        self.run_for(uptime_s);
        self.next_reset = ResetCause::Brownout;
    }

    /// `sleep_now`: saves `state` and a [`SleepMeta::before_sleep`] record,
    /// arms `max(sleep_s, 1)` s and sleeps until `wake`. Returns the seconds
    /// slept.
    pub fn deep_sleep(&mut self, state: &RtcState, sleep_s: u32, wake: WakeSource) -> u32 {
        self.state_image = state.encode();
        self.meta_image = SleepMeta::before_sleep(sleep_s, self.rtc_timer_s).encode();
        let armed = sleep_s.max(MIN_SLEEP_S);
        let slept = match wake {
            WakeSource::Timer => armed,
            WakeSource::Pin { after_s } => after_s.min(armed),
        };
        self.run_for(slept);
        self.next_reset = ResetCause::DeepSleepWake;
        slept
    }

    /// `sleep::enter_boot_loop_sleep`: the cooldown on the timer alone.
    /// Returns the seconds slept.
    pub fn boot_loop_sleep(&mut self, mut state: RtcState) -> u32 {
        let sleep_s = state.begin_boot_loop_cooldown();
        self.deep_sleep(&state, sleep_s, WakeSource::Timer)
    }
}

/// How the backend answers during one wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// `201 Created` for every batch.
    Up,
    /// `503 Service Unavailable`.
    Down,
}

/// One wake of [`Collar::wake`].
#[derive(Clone, Copy, Debug)]
pub struct WakeRun {
    /// The controller's account.
    pub summary: WakeSummary,
    /// Upload requests sent.
    pub requests: u32,
    /// Seconds the wake took (the board's `UptimeClock`).
    pub elapsed_s: u32,
    /// The state to sleep with.
    pub state: RtcState,
}

/// A provisioned collar: a [`SimChip`] and the telemetry partition.
#[derive(Clone, Debug, Default)]
pub struct Collar {
    /// The chip.
    pub chip: SimChip,
    queue_flash: QueueFlash,
}

impl Collar {
    /// A collar fresh from the factory (just powered on).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The telemetry partition, for fault injection (a power cut torn into
    /// a queue write).
    pub const fn queue_flash_mut(&mut self) -> &mut QueueFlash {
        &mut self.queue_flash
    }

    /// Fixes queued in the telemetry partition, read the way the next boot
    /// reads them (the partition is reopened).
    ///
    /// # Errors
    ///
    /// A storage error from the simulated flash.
    pub fn queue_len(&mut self) -> Result<usize, StorageError> {
        let mut queue = TelemetryQueue::new(mem::take(&mut self.queue_flash), QUEUE_REGION)?;
        let len = block_on(queue.len());
        self.queue_flash = queue.into_flash();
        len
    }

    /// The provisioned wake (`main.rs` `run_wake`): reopens the queue and
    /// runs [`run_wake_cycle`] on `boot`'s state with a canned GNSS fix, a
    /// battery at 80 % and `backend`, then advances the chip by the time the
    /// wake took.
    ///
    /// # Errors
    ///
    /// A storage error from the simulated flash (a harness bug).
    pub fn wake(&mut self, boot: &Boot, backend: Backend) -> Result<WakeRun, StorageError> {
        let mut state = boot.state;
        let spent = Cell::new(0_u32);
        let mut queue = TelemetryQueue::new(mem::take(&mut self.queue_flash), QUEUE_REGION)?;
        let mut uplink = SimUplink {
            spent: &spent,
            backend,
            requests: 0,
        };
        let summary = block_on(run_wake_cycle(
            &mut state,
            &DeviceConfig::DEFAULT,
            WakePorts {
                gnss: &mut CannedGnss {
                    spent: &spent,
                    utc_at_start: START_UTC.saturating_add(self.chip.rtc_timer_s),
                },
                uplink: &mut uplink,
                queue: &mut queue,
                battery: &mut FixedBattery,
                clock: &mut SpentClock(&spent),
            },
        ));
        self.queue_flash = queue.into_flash();
        let elapsed_s = spent.get();
        self.chip.run_for(elapsed_s);
        Ok(WakeRun {
            summary,
            requests: uplink.requests,
            elapsed_s,
            state,
        })
    }
}

/// GNSS stand-in: a fix after [`GNSS_S`] seconds, always at one spot.
struct CannedGnss<'a> {
    spent: &'a Cell<u32>,
    utc_at_start: u32,
}

impl PositionSource for CannedGnss<'_> {
    type Error = FixError;

    async fn acquire_fix(&mut self, _timeout_s: u32) -> Result<TelemetryFix, FixError> {
        self.spent.set(self.spent.get().saturating_add(GNSS_S));
        let coordinates = Coordinates::new(
            MicroDegrees::new(-34_603_700),
            MicroDegrees::new(-58_381_600),
        )?;
        let at = UnixTime::from_secs(self.utc_at_start.saturating_add(self.spent.get()));
        Ok(TelemetryFix::new(coordinates, at))
    }
}

/// Uplink stand-in: answers per [`Backend`] after [`REQUEST_S`] seconds.
struct SimUplink<'a> {
    spent: &'a Cell<u32>,
    backend: Backend,
    requests: u32,
}

impl TelemetryUplink for SimUplink<'_> {
    type Error = Infallible;

    async fn upload(&mut self, _batch: &[TelemetryFix]) -> Result<UplinkResponse, Infallible> {
        self.spent.set(self.spent.get().saturating_add(REQUEST_S));
        self.requests = self.requests.saturating_add(1);
        let status = match self.backend {
            Backend::Up => 201,
            Backend::Down => 503,
        };
        Ok(UplinkResponse::new(UploadOutcome::from_http_status(status)))
    }
}

/// Battery stand-in: 80 %, not charging.
struct FixedBattery;

impl BatteryReader for FixedBattery {
    type Error = Infallible;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, Infallible> {
        Ok(Some(BatterySnapshot {
            level: BatteryPercent::saturating(80),
            charging: false,
        }))
    }
}

/// Wake clock: the seconds the stand-ins spent.
struct SpentClock<'a>(&'a Cell<u32>);

impl WakeClock for SpentClock<'_> {
    fn elapsed_s(&mut self) -> u32 {
        self.0.get()
    }
}

// ---------------------------------------------------------------------------
// The timeline
// ---------------------------------------------------------------------------

/// What happened after one boot.
#[derive(Clone, Debug)]
pub enum Action {
    /// A provisioned wake, then a deep sleep.
    Wake {
        /// The wake.
        run: Box<WakeRun>,
        /// What ended the sleep.
        source: WakeSource,
        /// Seconds slept.
        slept_s: u32,
    },
    /// A panic: recorded by the handler, then a software reset.
    Panic {
        /// Seconds into the boot.
        uptime_s: u32,
        /// Panics in the open window after this one.
        in_window: u8,
    },
    /// A hang until a hardware watchdog reset; nothing recorded.
    Watchdog {
        /// Seconds into the boot.
        uptime_s: u32,
    },
    /// The breaker's timer-only cooldown sleep.
    BootLoopSleep {
        /// Seconds slept.
        slept_s: u32,
    },
    /// The battery is pulled after this boot.
    PowerLoss,
}

/// One boot and what followed.
#[derive(Clone, Debug)]
pub struct Step {
    /// What the step demonstrates.
    pub label: &'static str,
    /// The boot.
    pub boot: Boot,
    /// What followed it.
    pub action: Action,
}

/// The result of [`run`].
#[derive(Clone, Debug, Default)]
pub struct Timeline {
    /// Every boot, in order.
    pub steps: Vec<Step>,
}

/// The location code of the simulated crash.
#[must_use]
pub const fn crash_code() -> u16 {
    panic_location_code("src/main.rs", 321)
}

/// Seconds into a boot at which the simulated crashes happen.
pub const CRASH_UPTIME_S: u32 = 5;
/// Seconds into a boot at which the simulated hang starts.
pub const HANG_S: u32 = 30;
/// When the button ends the sleep that follows the failed upload.
pub const BUTTON_AFTER_S: u32 = 40;

/// Plays the timeline (see the module docs).
///
/// # Errors
///
/// A storage error from the simulated flash (a harness bug).
pub fn run() -> Result<Timeline, StorageError> {
    let mut collar = Collar::new();
    let mut timeline = Timeline::default();

    let wake = |collar: &mut Collar,
                timeline: &mut Timeline,
                label: &'static str,
                backend: Backend,
                source: WakeSource|
     -> Result<(), StorageError> {
        let boot = collar.chip.boot();
        let run = collar.wake(&boot, backend)?;
        let slept_s = collar
            .chip
            .deep_sleep(&run.state, run.summary.next_sleep_s, source);
        timeline.steps.push(Step {
            label,
            boot,
            action: Action::Wake {
                run: Box::new(run),
                source,
                slept_s,
            },
        });
        Ok(())
    };

    wake(
        &mut collar,
        &mut timeline,
        "first power-on",
        Backend::Up,
        WakeSource::Timer,
    )?;
    wake(
        &mut collar,
        &mut timeline,
        "backend down: upload backoff",
        Backend::Down,
        WakeSource::Pin {
            after_s: BUTTON_AFTER_S,
        },
    )?;
    wake(
        &mut collar,
        &mut timeline,
        "button wake inside the backoff",
        Backend::Up,
        WakeSource::Timer,
    )?;
    wake(
        &mut collar,
        &mut timeline,
        "timer wake, backoff over",
        Backend::Up,
        WakeSource::Timer,
    )?;

    for label in ["crash 1", "crash 2", "crash 3"] {
        let boot = collar.chip.boot();
        let in_window = collar.chip.panic(CRASH_UPTIME_S, crash_code());
        timeline.steps.push(Step {
            label,
            boot,
            action: Action::Panic {
                uptime_s: CRASH_UPTIME_S,
                in_window,
            },
        });
    }
    let boot = collar.chip.boot();
    let slept_s = collar.chip.boot_loop_sleep(boot.state);
    timeline.steps.push(Step {
        label: "boot loop: breaker open",
        boot,
        action: Action::BootLoopSleep { slept_s },
    });
    wake(
        &mut collar,
        &mut timeline,
        "cooldown over: recovered",
        Backend::Up,
        WakeSource::Timer,
    )?;

    let boot = collar.chip.boot();
    collar.chip.hang_until_watchdog(HANG_S);
    timeline.steps.push(Step {
        label: "hang",
        boot,
        action: Action::Watchdog { uptime_s: HANG_S },
    });
    wake(
        &mut collar,
        &mut timeline,
        "unannounced watchdog reset counted",
        Backend::Up,
        WakeSource::Timer,
    )?;

    let boot = collar.chip.boot();
    collar.chip.power_cycle();
    timeline.steps.push(Step {
        label: "battery pulled",
        boot,
        action: Action::PowerLoss,
    });
    wake(
        &mut collar,
        &mut timeline,
        "power-on after the power loss",
        Backend::Up,
        WakeSource::Timer,
    )?;
    wake(
        &mut collar,
        &mut timeline,
        "back to normal",
        Backend::Up,
        WakeSource::Timer,
    )?;
    Ok(timeline)
}

impl Timeline {
    /// The step with `label`.
    #[must_use]
    pub fn step(&self, label: &str) -> Option<&Step> {
        self.steps.iter().find(|step| step.label == label)
    }

    /// The invariants every timeline must keep; empty if all hold.
    ///
    /// - The controller's clock equals the RTC timer at every boot, minus
    ///   the time spent hung before unannounced watchdog resets (nothing
    ///   could record it); a power loss restarts both at zero.
    /// - A deep-sleep wake with a restored state is reconciled.
    /// - An open breaker is always followed by the cooldown sleep, and the
    ///   controller's own boot-loop guard never fires (the board's runs
    ///   first).
    #[must_use]
    pub fn violations(&self) -> Vec<String> {
        let mut violations = Vec::new();
        let mut lag_s = 0_u32;
        for step in &self.steps {
            let boot = &step.boot;
            if boot.cause == ResetCause::PowerOn {
                lag_s = 0;
            }
            if boot.state.monotonic_secs.saturating_add(lag_s) != boot.rtc_timer_s {
                violations.push(format!(
                    "{}: clock {} s + lag {lag_s} s != RTC timer {} s",
                    step.label, boot.state.monotonic_secs, boot.rtc_timer_s
                ));
            }
            if boot.cause == ResetCause::DeepSleepWake
                && boot.restored
                && boot.effects.reconciled_sleep.is_none()
            {
                violations.push(format!("{}: deep-sleep wake not reconciled", step.label));
            }
            match &step.action {
                Action::BootLoopSleep { .. } if !boot.boot_looping => {
                    violations.push(format!("{}: cooldown without an open breaker", step.label));
                }
                Action::BootLoopSleep { .. } => {}
                _ if boot.boot_looping => {
                    violations.push(format!("{}: breaker open but no cooldown", step.label));
                }
                Action::Wake { run, .. } if run.summary.boot_loop => {
                    violations.push(format!("{}: the controller's guard fired", step.label));
                }
                Action::Watchdog { uptime_s } => lag_s = lag_s.saturating_add(*uptime_s),
                Action::Wake { .. } | Action::Panic { .. } | Action::PowerLoss => {}
            }
        }
        violations
    }
}

impl fmt::Display for Timeline {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "[deep-sleep] {} boots over simulated RTC memory ({} B RtcState + {} B SleepMeta)",
            self.steps.len(),
            RtcState::ENCODED_LEN,
            SleepMeta::ENCODED_LEN
        )?;
        for step in &self.steps {
            let boot = &step.boot;
            write!(
                f,
                "  RTC {:>6} s  boot #{:<3} {:<13} clock {:>6} s",
                boot.rtc_timer_s,
                boot.state.boot_count,
                format!("{:?}", boot.cause),
                boot.state.monotonic_secs
            )?;
            if let Some((planned, actual)) = boot.effects.reconciled_sleep {
                write!(f, " (slept {actual}/{planned} s)")?;
            }
            if let Some(code) = boot.effects.hw_fault_recorded {
                write!(f, " (fault {code:#06x} counted)")?;
            }
            if !boot.restored {
                f.write_str(" (RTC state defaulted)")?;
            }
            write!(f, "  {}: ", step.label)?;
            match &step.action {
                Action::Wake {
                    run,
                    source,
                    slept_s,
                } => writeln!(
                    f,
                    "wake {} requests, flush {}, sleep {} s, woke by {} after {slept_s} s",
                    run.requests,
                    FlushDisplay(run.summary.flush.status),
                    run.summary.next_sleep_s,
                    match source {
                        WakeSource::Timer => "timer",
                        WakeSource::Pin { .. } => "button",
                    }
                )?,
                Action::Panic {
                    uptime_s,
                    in_window,
                } => writeln!(
                    f,
                    "panic {:#06x} at {uptime_s} s ({in_window} in window)",
                    crash_code()
                )?,
                Action::Watchdog { uptime_s } => {
                    writeln!(f, "hung at {uptime_s} s, watchdog reset")?;
                }
                Action::BootLoopSleep { slept_s } => {
                    writeln!(f, "breaker open, timer-only sleep {slept_s} s")?;
                }
                Action::PowerLoss => writeln!(f, "power lost")?,
            }
        }
        Ok(())
    }
}

/// Short form of a [`FlushStatus`].
struct FlushDisplay(FlushStatus);

impl fmt::Display for FlushDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            FlushStatus::BackoffActive { remaining_s } => {
                write!(f, "backoff ({remaining_s} s left)")
            }
            status => write!(f, "{status:?}"),
        }
    }
}
