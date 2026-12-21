//! The two-layer hardware watchdog (milestone 6).
//!
//! `esp_hal::init` disables every watchdog the ROM and the bootloader left
//! running. Right after the scheduler starts, before the boot is even
//! inspected, [`Watchdogs::arm`] enables two of them again:
//!
//! | Layer          | Timer           | Timeout                   | On expiry                     | Fed                                  |
//! | -------------- | --------------- | ------------------------- | ----------------------------- | ------------------------------------ |
//! | phase watchdog | TIMG0 MWDT      | [`PHASE_TIMEOUT`] (45 s)  | `ResetSystem` (`CoreMwdt0`)   | at every progress boundary           |
//! | wake ceiling   | RTC WDT (RWDT)  | [`WAKE_CEILING`] (300 s)  | `ResetCore` (`CoreRtcWdt`)    | never during a wake cycle; only between two warm Live cycles |
//!
//! - The **phase watchdog** catches a stalled executor: a blocking loop, a
//!   ROM call that never returns, a deadlock in a driver. [`Watchdogs::feed`]
//!   is called at every point that proves progress: between boot phases,
//!   after every flash operation (`flash::PartitionFlash`), in every modem
//!   delay and, every [`FEED_PERIOD`], while a modem command waits on its
//!   deadline (`modem_hw::BoardModemControl`), per downloaded OTA block, and
//!   on each poll of bench mode and of the maintenance window. A hang
//!   anywhere else stops the feeding and resets the chip within 45 s.
//! - The **wake ceiling** bounds every provisioned wake cycle. Feeding it
//!   needs `&mut Rwdt`, which only bench mode and the USB maintenance
//!   window are handed ([`AttendedWatchdogs`]), plus the Live warm loop of
//!   `main.rs` between two cycles ([`Watchdogs::feed_between_live_cycles`]).
//!   No code inside `tracker_core::run_wake_cycle` (nor the modem pins,
//!   the CA sync or the modem park) ever receives `&mut Rwdt`: a cycle
//!   cannot feed it, by construction, so a cycle that keeps making
//!   "progress" forever (a retry loop, a modem that answers but never
//!   attaches) still ends in a reset after 300 s instead of draining the
//!   battery.
//! - **Live warm loop.** In Live mode a boot may chain several wake cycles,
//!   with the modem parked idle and the chip awake in between
//!   (`tracker_core::policy::live_warm_decision`). `main.rs` feeds the
//!   ceiling only at that clean top-level boundary: after a cycle has
//!   finished, the modem is parked (`ModemSession::park_idle` succeeded) and
//!   the decision is `StayWarm`, on each 1 s tick of the idle wait, and
//!   once more right before the next cycle starts. Each cycle therefore
//!   still gets exactly one 300 s budget, the wait between two cycles is
//!   bounded by its own tick count (at most the Live interval, 300 s), and
//!   the whole chain by `tracker_core::policy::MAX_LIVE_WARM_CYCLES`. The
//!   phase watchdog keeps watching the wait: a stalled executor stops the
//!   ticks and resets the chip within 45 s.
//!
//! Both resets keep RTC slow memory: MWDT stage action 3 and RWDT
//! `ResetCore` reset the digital core and leave the RTC domain alone. The
//! next boot reads the reset reason (`sleep::reset_cause`), counts the
//! unannounced reset as a fault (`panic_code::WDT_RESET`) in the
//! [`tracker_core::RtcState`] it restores, and feeds the boot-loop breaker
//! like a panic.
//!
//! Both are disabled right before the chip sleeps
//! ([`Watchdogs::disable_for_sleep`]): the RWDT lives in the RTC domain,
//! which stays powered in deep sleep, and esp-hal requires it disabled
//! before `LowPower::sleep_deep` so it cannot reset the chip in the middle
//! of (or right out of) a long sleep. Every boot arms both again. They are
//! also disabled before every intentional software reset
//! ([`Watchdogs::disable_before_reset`]).
//!
//! Feature `bench-wdt-test` ([`hang_after_release`]) proves the reset on a
//! bench board: in bench mode, a press-and-release of the user button hangs
//! the firmware in a spin loop.

use core::cell::RefCell;

use esp_hal::peripherals::TIMG0;
use esp_hal::rtc_cntl::{Rwdt, RwdtStage, RwdtStageAction};
use esp_hal::time::Duration;
use esp_hal::timer::timg::{MwdtStage, MwdtStageAction, Wdt};
use log::info;

use crate::stack::StackMonitor;

/// Phase watchdog timeout: the longest the firmware may go without proving
/// progress.
pub const PHASE_TIMEOUT: Duration = Duration::from_secs(45);

/// Wake ceiling: the longest a provisioned wake may run.
pub const WAKE_CEILING: Duration = Duration::from_secs(300);

/// How often a modem command waiting on its deadline feeds the phase
/// watchdog (the executor is alive as long as this timer fires).
pub const FEED_PERIOD: embassy_time::Duration = embassy_time::Duration::from_secs(5);

/// The phase watchdog (owned) and the knowledge that the wake ceiling is
/// armed. The ceiling itself is the `Rtc::rwdt` the caller keeps: every
/// operation on it takes `&mut Rwdt` explicitly.
pub struct Watchdogs {
    phase: RefCell<Wdt<TIMG0<'static>>>,
}

impl Watchdogs {
    /// Arms both layers (see the module docs) and feeds them once.
    pub fn arm(mut phase: Wdt<TIMG0<'static>>, ceiling: &mut Rwdt) -> Self {
        phase.set_timeout(MwdtStage::Stage0, PHASE_TIMEOUT);
        phase.enable();
        // `enable` already selects this action for stage 0 (and turns the
        // other stages off); stated here so the policy does not hang on a
        // driver default.
        phase.set_stage_action(MwdtStage::Stage0, MwdtStageAction::ResetSystem);
        phase.feed();

        ceiling.set_timeout(RwdtStage::Stage0, WAKE_CEILING);
        ceiling.enable();
        // `enable` rewrites the whole configuration register with stage 0
        // = `ResetSystem` (which would also reset the RTC domain and lose
        // RTC slow memory), so the action is set after it.
        ceiling.set_stage_action(RwdtStage::Stage0, RwdtStageAction::ResetCore);
        ceiling.feed();

        info!(
            "watchdogs armed: phase (TIMG0 MWDT) {} s, wake ceiling (RWDT) {} s",
            PHASE_TIMEOUT.as_secs(),
            WAKE_CEILING.as_secs()
        );
        Self {
            phase: RefCell::new(phase),
        }
    }

    /// Proves progress: feeds the phase watchdog, and samples the stack
    /// depth ([`StackMonitor::sample`]) since every progress boundary is a
    /// good place to look. Never touches the wake ceiling.
    pub fn feed(&self) {
        // Single task, and no borrow is held across an `.await`: the
        // borrow always succeeds; a reentrant call would just skip a feed.
        if let Ok(mut phase) = self.phase.try_borrow_mut() {
            phase.feed();
        }
        StackMonitor::sample();
    }

    /// Feeds both layers between two warm Live wake cycles of one boot.
    ///
    /// Only `main.rs`'s warm loop calls this, at the top-level boundary
    /// between cycles: after a cycle has finished, the modem has been parked
    /// idle and `tracker_core::policy::live_warm_decision` returned
    /// `StayWarm`, on every tick of the idle wait and right before the next
    /// cycle. Nothing inside a wake cycle receives `&mut Rwdt`, so every
    /// cycle stays bounded by the [`WAKE_CEILING`] (see the module docs).
    pub fn feed_between_live_cycles(&self, ceiling: &mut Rwdt) {
        self.feed();
        ceiling.feed();
    }

    /// Disables both layers immediately before `LowPower::sleep_deep`.
    pub fn disable_for_sleep(&self, ceiling: &mut Rwdt) {
        self.disable(ceiling);
    }

    /// Disables both layers immediately before an intentional
    /// `software_reset` (an OTA rollback, a console `reboot`), so the reset
    /// is never mistaken for a hang even if the RTC-domain watchdog survived
    /// it.
    pub fn disable_before_reset(&self, ceiling: &mut Rwdt) {
        self.disable(ceiling);
    }

    fn disable(&self, ceiling: &mut Rwdt) {
        ceiling.disable();
        if let Ok(mut phase) = self.phase.try_borrow_mut() {
            phase.disable();
        }
    }
}

/// Both layers, lent to the only code allowed to feed the wake ceiling:
/// bench mode and the USB maintenance window, which legitimately run for as
/// long as someone is at the bench.
pub struct AttendedWatchdogs<'a> {
    watchdogs: &'a Watchdogs,
    ceiling: &'a mut Rwdt,
}

impl<'a> AttendedWatchdogs<'a> {
    /// Lends `ceiling` (the `Rtc::rwdt`) next to the phase watchdog.
    pub const fn new(watchdogs: &'a Watchdogs, ceiling: &'a mut Rwdt) -> Self {
        Self { watchdogs, ceiling }
    }

    /// Feeds both layers.
    pub fn feed(&mut self) {
        self.watchdogs.feed();
        self.ceiling.feed();
    }

    /// See [`Watchdogs::disable_before_reset`].
    pub fn disable_before_reset(&mut self) {
        self.watchdogs.disable_before_reset(self.ceiling);
    }
}

/// `bench-wdt-test`: once the user button is released, hangs the firmware
/// in a spin loop that feeds nothing, so the phase watchdog resets the chip
/// within [`PHASE_TIMEOUT`]. The next boot reports a `CoreMwdt0` reset and
/// counts it as `WDT_RESET`.
///
/// Waits for the release (GPIO0 is a strapping pin: the chip must not reset
/// while it is held low). Gives up after 10 s without hanging.
#[cfg(feature = "bench-wdt-test")]
pub async fn hang_after_release(button: &esp_hal::gpio::Input<'_>) {
    use embassy_time::{Instant, Timer};

    log::warn!("bench-wdt-test: user button pressed; hanging once it is released");
    let deadline = Instant::now() + embassy_time::Duration::from_secs(10);
    while button.is_low() {
        if Instant::now() >= deadline {
            log::warn!("bench-wdt-test: button still held; no hang");
            return;
        }
        Timer::after(embassy_time::Duration::from_millis(20)).await;
    }
    log::warn!("bench-wdt-test: inducing hang to test hardware watchdog");
    loop {
        core::hint::spin_loop();
    }
}
