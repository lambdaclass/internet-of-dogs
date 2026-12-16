//! Deep sleep, its wake sources, and the boot-time bookkeeping around it.
//!
//! Every boot of the collar ends in [`enter_deep_sleep`] (or, in a boot
//! loop, [`enter_boot_loop_sleep`]), and every boot starts with
//! [`inspect_boot`]:
//!
//! - **Boot**: the ESP32-S3 reset reason is reduced to a
//!   [`ResetCause`]; the [`RtcState`] and [`SleepMeta`] images are read from
//!   RTC slow memory ([`rtc_mem`]); [`RtcState::apply_boot`] reconciles the
//!   clock with the RTC timer after a deep sleep and counts an unannounced
//!   watchdog or brown-out reset as a fault; the result is written back at
//!   once, so a panic later in this boot builds on it.
//! - **Wake sources** ([`WakePins`], all active low, `Pull::Up`, armed as
//!   `LowLevel` on the RTC (ext1) path):
//!   - GPIO0, the user button (external pull-up);
//!   - GPIO6, the AXP2101 `IRQ` output (open drain): charger plugged in or
//!     out, and a short press of the power key
//!     ([`IrqMask::SLEEP_WAKE_DEFAULTS`]);
//!   - GPIO3, the SIM7080G ring indicator;
//!   - and the RTC timer, always.
//! - **Anti-wake-storm guard**: a pin that is already low when the collar
//!   goes to sleep is **not** armed (and logged), because a level wake on a
//!   stuck line would end every sleep at once and drain the battery in a
//!   reboot loop. The timer still wakes the collar, and the next sleep
//!   re-checks the pin. The PMU's pending interrupts are cleared first
//!   (write-1-to-clear), so its `IRQ` line is released before the check.
//! - **Boot loop**: after [`tracker_core::rtc_state::BOOT_LOOP_PANIC_THRESHOLD`]
//!   panics within [`tracker_core::rtc_state::BOOT_LOOP_WINDOW_S`], the boot
//!   sleeps [`tracker_core::rtc_state::BOOT_LOOP_SLEEP_S`] on the timer
//!   alone, before any other peripheral is touched.
//!
//! Both hardware watchdogs ([`crate::watchdog`]) are disabled immediately
//! before `LowPower::sleep_deep`, the last call of every boot: the RTC
//! watchdog would otherwise reset the chip in the middle of a long sleep.
//! The stack high-water mark ([`StackMonitor`]) is logged just before.
//!
//! Deep sleep keeps RTC slow memory powered: the sleep configuration clears
//! `rtc_slowmem_pd_en` explicitly (esp-hal 1.2.3's ESP32-S3 sleep code does
//! not act on that flag, so this is belt and braces; the 1,000-wake bench
//! soak confirms it on hardware).
//!
//! BLDO1 (the ESP32-S3 <-> SIM7080G level shifter) is intentionally left
//! **on** during deep sleep: the driver refuses to switch it off at all, and
//! it keeps the ring-indicator wake line and the UART lines at defined
//! levels while the modem (`DC3`) and the GNSS antenna (`BLDO2`) are off.
//! Its quiescent current is part of the sleep budget to measure.

use embassy_time::with_timeout;
use esp_hal::delay::Delay;
use esp_hal::gpio::{Event, Input, InputConfig, Pull, WakeupConfig};
use esp_hal::peripherals::{GPIO0, GPIO3, GPIO6};
use esp_hal::rtc_cntl::sleep::{LowPower, RtcSleepConfig};
use esp_hal::rtc_cntl::{Rtc, SocResetReason, WakeupReason, reset_reason, wakeup_cause};
use esp_hal::system::Cpu;
use esp_hal::time::{Duration, Instant};
use log::{error, info, warn};
use tracker_core::rtc_state::{BOOT_LOOP_PANIC_THRESHOLD, BOOT_LOOP_WINDOW_S};
use tracker_core::{BootEffects, ResetCause, RtcState, RtcStateError, SleepMeta};

use axp2101::IrqMask;

use crate::board;
use crate::modem_hw::{ModemPins, PMU_TIMEOUT, SharedPmu};
use crate::rtc_mem::{self, RtcLoadOutcome};
use crate::stack::StackMonitor;
use crate::watchdog::Watchdogs;

/// The shortest sleep armed: the timer needs a deadline the sleep
/// transition can still catch.
const MIN_SLEEP_S: u32 = 1;

/// Time for the console to drain before the chip powers down.
const LOG_FLUSH_MS: u32 = 20;

/// The GPIO wake sources, configured as inputs with pull-ups.
pub struct WakePins {
    /// GPIO0, the user (BOOT) button.
    pub button: Input<'static>,
    /// GPIO6, the AXP2101 `IRQ` output.
    pub pmu_irq: Input<'static>,
    /// GPIO3, the SIM7080G ring indicator.
    pub modem_ri: Input<'static>,
}

impl WakePins {
    /// Configures the three pins as inputs with pull-ups.
    pub fn new(button: GPIO0<'static>, pmu_irq: GPIO6<'static>, modem_ri: GPIO3<'static>) -> Self {
        crate::check_pin_map(&button, board::USER_BUTTON, "user button");
        crate::check_pin_map(&pmu_irq, board::pmu::IRQ, "PMU IRQ");
        crate::check_pin_map(&modem_ri, board::modem::RI, "modem RI");
        Self {
            button: Input::new(button, pull_up()),
            pmu_irq: Input::new(pmu_irq, pull_up()),
            modem_ri: Input::new(modem_ri, pull_up()),
        }
    }

    /// Arms every pin that is high as a low-level wake source on the RTC
    /// path, and skips (logs) every pin that is already low.
    fn arm(&mut self) {
        let wakeup = WakeupConfig::default().with_low_power_path(true);
        for (name, gpio, pin) in [
            ("user button", board::USER_BUTTON, &mut self.button),
            ("PMU IRQ", board::pmu::IRQ, &mut self.pmu_irq),
            ("modem RI", board::modem::RI, &mut self.modem_ri),
        ] {
            if pin.is_low() {
                warn!(
                    "wake pin {name} (GPIO{gpio}) is low: not armed, so a stuck line cannot \
                     wake the collar in a loop (the timer still does)"
                );
                continue;
            }
            pin.listen(Event::LowLevel);
            match pin.apply_wakeup_config(&wakeup) {
                Ok(()) => info!("wake pin {name} (GPIO{gpio}): armed (low level)"),
                Err(error) => {
                    pin.unlisten();
                    error!("wake pin {name} (GPIO{gpio}) not armed: {error}");
                }
            }
        }
    }
}

/// What putting the chip to sleep takes: the low-power controller, the RTC
/// (its timer, and its watchdog to disable) and the phase watchdog.
pub struct SleepControl<'a, 'd> {
    /// The low-power controller.
    pub lpwr: LowPower<'d>,
    /// The RTC timer and the RTC watchdog (the wake ceiling).
    pub rtc: &'a mut Rtc<'d>,
    /// The watchdogs, disabled right before the sleep.
    pub watchdogs: &'a Watchdogs,
}

fn pull_up() -> InputConfig {
    InputConfig::default().with_pull(Pull::Up)
}

/// What [`inspect_boot`] found.
pub struct BootReport {
    /// The ESP32-S3 reset reason (`None` if the ROM reported an unknown
    /// code).
    pub reset_reason: Option<SocResetReason>,
    /// The reset reason as the RTC bookkeeping sees it.
    pub cause: ResetCause,
    /// The sources that ended the deep sleep (empty if this boot is not a
    /// deep-sleep wake).
    pub wakeup: WakeupReason,
    /// The user button ended the deep sleep.
    pub woke_by_button: bool,
    /// The PMU interrupt ended the deep sleep.
    pub woke_by_pmu: bool,
    /// The modem ring indicator ended the deep sleep.
    pub woke_by_modem_ri: bool,
    /// The RTC timer, seconds since power-up.
    pub rtc_now_s: u32,
    /// Whether the [`RtcState`] image decoded.
    pub rtc_load: RtcLoadOutcome,
    /// The [`SleepMeta`] image (its flags are now cleared in RTC memory).
    pub sleep_meta: Result<SleepMeta, RtcStateError>,
    /// What [`RtcState::apply_boot`] changed.
    pub effects: BootEffects,
    /// The boot-loop breaker is open: sleep, do nothing else.
    pub boot_looping: bool,
}

impl BootReport {
    /// Logs the report and the state it produced.
    pub fn log(&self, state: &RtcState) {
        info!(
            "boot: reset {:?} ({:?}), wakeup {:?}, RTC timer {} s",
            self.reset_reason, self.cause, self.wakeup, self.rtc_now_s
        );
        if self.woke_by_button || self.woke_by_pmu || self.woke_by_modem_ri {
            info!(
                "  woken by: button={} PMU IRQ={} modem RI={}",
                self.woke_by_button, self.woke_by_pmu, self.woke_by_modem_ri
            );
        }
        info!(
            "  RTC state: {} (boot #{}, clock {} s, {} panic(s) in window, last panic code \
             {:#06x})",
            self.rtc_load,
            state.boot_count,
            state.monotonic_secs,
            state.panic_count_window,
            state.last_panic_code
        );
        match self.sleep_meta {
            Ok(meta) => info!(
                "  sleep meta: planned {} s from RTC {} s, deep_sleep_entered={} \
                 panic_recorded={}",
                meta.planned_sleep_s,
                meta.pre_sleep_rtc_s,
                meta.deep_sleep_entered,
                meta.panic_recorded
            ),
            Err(error) => info!("  sleep meta: none ({error})"),
        }
        if let Some((planned, actual)) = self.effects.reconciled_sleep {
            info!("  deep sleep: planned {planned} s, slept {actual} s; clock reconciled");
        }
        if let Some(code) = self.effects.hw_fault_recorded {
            warn!(
                "  unannounced {:?} reset counted as a fault (code {code:#06x})",
                self.cause
            );
        }
        if self.boot_looping {
            error!(
                "  boot loop: {} panic(s) within {} s (threshold {})",
                state.panic_count_window, BOOT_LOOP_WINDOW_S, BOOT_LOOP_PANIC_THRESHOLD
            );
        }
    }
}

/// The reset reason as the RTC bookkeeping sees it. Exhaustive on purpose:
/// a new esp-hal reason must be classified, not defaulted.
pub const fn reset_cause(reason: Option<SocResetReason>) -> ResetCause {
    match reason {
        Some(SocResetReason::ChipPowerOn) => ResetCause::PowerOn,
        Some(SocResetReason::CoreDeepSleep) => ResetCause::DeepSleepWake,
        Some(SocResetReason::CoreSw | SocResetReason::CpuSw) => ResetCause::Software,
        Some(
            SocResetReason::CoreMwdt0
            | SocResetReason::CoreMwdt1
            | SocResetReason::CoreRtcWdt
            | SocResetReason::CpuMwdt0
            | SocResetReason::CpuMwdt1
            | SocResetReason::CpuRtcWdt
            | SocResetReason::SysRtcWdt
            | SocResetReason::SysSuperWdt,
        ) => ResetCause::Watchdog,
        Some(SocResetReason::SysBrownOut) => ResetCause::Brownout,
        Some(
            SocResetReason::SysClkGlitch
            | SocResetReason::CoreEfuseCrc
            | SocResetReason::CoreUsbUart
            | SocResetReason::CoreUsbJtag
            | SocResetReason::CorePwrGlitch,
        )
        | None => ResetCause::Other,
    }
}

fn whole_secs(duration: Duration) -> u32 {
    u32::try_from(duration.as_secs()).unwrap_or(u32::MAX)
}

/// Reads the reset reason, the wake source and both RTC images, applies
/// them ([`RtcState::apply_boot`]) and writes the state back. Touches no
/// peripheral besides reading the RTC timer and the wake record.
pub fn inspect_boot(rtc_timer: &Rtc<'_>, wake_pins: &WakePins) -> (RtcState, BootReport) {
    let reset_reason = reset_reason(Cpu::ProCpu);
    let cause = reset_cause(reset_reason);
    let rtc_now_s = whole_secs(rtc_timer.time_since_power_up());

    let (mut state, rtc_load) = rtc_mem::load_rtc_state();
    let sleep_meta = rtc_mem::take_sleep_meta();
    let effects = state.apply_boot(rtc_load.restored(), sleep_meta.ok(), cause, rtc_now_s);
    let boot_looping = state.is_boot_looping(state.monotonic_secs);
    rtc_mem::save_rtc_state(&state);

    let report = BootReport {
        reset_reason,
        cause,
        wakeup: wakeup_cause(),
        woke_by_button: wake_pins.button.caused_wakeup(),
        woke_by_pmu: wake_pins.pmu_irq.caused_wakeup(),
        woke_by_modem_ri: wake_pins.modem_ri.caused_wakeup(),
        rtc_now_s,
        rtc_load,
        sleep_meta,
        effects,
        boot_looping,
    };
    (state, report)
}

/// The boot-loop breaker: counts the wake, projects the clock
/// [`tracker_core::rtc_state::BOOT_LOOP_SLEEP_S`] ahead
/// ([`RtcState::begin_boot_loop_cooldown`]) and sleeps that long on the
/// timer alone. No GPIO wake source is armed and no other peripheral is
/// touched, since any of them may be what crashes.
pub fn enter_boot_loop_sleep(mut control: SleepControl<'_, '_>, mut state: RtcState) -> ! {
    let sleep_s = state.begin_boot_loop_cooldown();
    error!(
        "boot loop (last panic code {:#06x}): timer-only deep sleep for {sleep_s} s, nothing \
         else touched",
        state.last_panic_code
    );
    sleep_now(&mut control, &state, sleep_s)
}

/// Ends the wake: prepares the wake sources and the pins, saves the state
/// and sleeps `sleep_s` seconds (at least [`MIN_SLEEP_S`]) unless a wake pin
/// ends the sleep first.
///
/// 1. PMU: enables exactly [`IrqMask::SLEEP_WAKE_DEFAULTS`] and clears every
///    pending interrupt, each step bounded by [`PMU_TIMEOUT`] (a failure is
///    logged; the anti-wake-storm check below covers a line left low).
/// 2. Modem pins: GPIO4/5/41/42 high-impedance ([`ModemPins::isolate`]).
/// 3. Wake pins: GPIO0/6/3 armed as low-level RTC wake sources if high,
///    skipped (logged) if low.
/// 4. The state and a [`SleepMeta::before_sleep`] record go to RTC memory,
///    the stack high-water mark is logged, the log drains for
///    [`LOG_FLUSH_MS`] ms, the timer deadline is armed, both watchdogs are
///    disabled and the chip enters deep sleep. The wake is a reset.
///
/// BLDO1 stays on (see the module docs).
pub async fn enter_deep_sleep(
    mut control: SleepControl<'_, '_>,
    mut wake_pins: WakePins,
    modem_pins: ModemPins,
    pmu: Option<&SharedPmu>,
    state: RtcState,
    sleep_s: u32,
) -> ! {
    match pmu {
        Some(pmu) => prepare_pmu_irq(pmu).await,
        None => warn!("no PMU: its IRQ line wakes the collar only if it was left configured"),
    }
    let _isolated = modem_pins.isolate();
    wake_pins.arm();
    info!(
        "deep sleep for {} s (boot #{}, clock {} s at wake)",
        sleep_s.max(MIN_SLEEP_S),
        state.boot_count,
        state.monotonic_secs
    );
    sleep_now(&mut control, &state, sleep_s)
}

/// Saves `state` and the sleep record, logs the stack high-water mark,
/// drains the log, arms the timer, disables both watchdogs and sleeps.
/// `sleep_s` is what the clock projection assumed; the reconciliation on the
/// next boot measures the real sleep against it.
fn sleep_now(control: &mut SleepControl<'_, '_>, state: &RtcState, sleep_s: u32) -> ! {
    StackMonitor::log();
    Delay::new().delay_millis(LOG_FLUSH_MS);

    let pre_sleep_rtc_s = whole_secs(control.rtc.time_since_power_up());
    rtc_mem::save_rtc_state(state);
    rtc_mem::save_sleep_meta(&SleepMeta::before_sleep(sleep_s, pre_sleep_rtc_s));

    let duration = Duration::from_secs(u64::from(sleep_s.max(MIN_SLEEP_S)));
    control.lpwr.set_wakeup_deadline(Instant::now() + duration);
    let mut config = RtcSleepConfig::deep();
    config.set_rtc_slowmem_pd_en(false);
    // Last thing before the sleep: the RTC watchdog lives in the RTC domain
    // and must not reset the chip during (or right out of) a long sleep;
    // the next boot arms both watchdogs again.
    control.watchdogs.disable_for_sleep(&mut control.rtc.rwdt);
    control.lpwr.sleep_deep(config)
}

/// Enables the PMU's sleep wake interrupts and clears what is pending.
async fn prepare_pmu_irq(pmu: &SharedPmu) {
    {
        let mut guard = pmu.lock().await;
        match with_timeout(
            PMU_TIMEOUT,
            guard.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS),
        )
        .await
        {
            Ok(Ok(())) => info!("PMU IRQ wake sources: {}", IrqMask::SLEEP_WAKE_DEFAULTS),
            Ok(Err(error)) => error!("PMU IRQ enable failed: {error}"),
            Err(_) => error!("PMU IRQ enable timed out"),
        }
    }
    clear_pmu_irqs(pmu, "before sleep").await;
}

/// Clears the PMU's pending interrupts (write-1-to-clear) and logs them;
/// `when` says where in the boot. A pending enabled interrupt holds the
/// `IRQ` line (GPIO6) low.
pub async fn clear_pmu_irqs(pmu: &SharedPmu, when: &str) {
    let mut guard = pmu.lock().await;
    match with_timeout(PMU_TIMEOUT, guard.clear_irq_status()).await {
        Ok(Ok(pending)) if pending.is_empty() => info!("PMU IRQs {when}: none pending"),
        Ok(Ok(pending)) => info!("PMU IRQs {when}: cleared {pending}"),
        Ok(Err(error)) => error!("PMU IRQ clear {when} failed: {error}"),
        Err(_) => error!("PMU IRQ clear {when} timed out"),
    }
}
