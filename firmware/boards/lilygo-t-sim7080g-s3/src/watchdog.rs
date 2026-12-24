//! The two-layer hardware watchdog.
//!
//! `esp_hal::init` disables every watchdog the ROM and the bootloader left
//! running; [`Watchdogs::arm`] enables two of them again, before the boot is
//! even inspected. `firmware/README.md` ("Two-layer hardware watchdog") has
//! the full policy and the time budget of a wake.
//!
//! - The **phase watchdog** (TIMG0 MWDT, [`PHASE_TIMEOUT`]) catches a
//!   stalled executor. [`Watchdogs::feed`] is called at every point that
//!   proves progress; a hang anywhere else resets the chip.
//! - The **wake ceiling** (RTC WDT, [`WAKE_CEILING`]) bounds every
//!   provisioned wake cycle, even one that keeps making "progress" forever.
//!   Feeding it needs `&mut Rwdt`, which only bench mode and the USB
//!   maintenance window ([`AttendedWatchdogs`]) and the warm Live chain,
//!   between two cycles ([`Watchdogs::feed_between_live_cycles`]), are
//!   handed. No code inside `tracker_core::run_wake_cycle` (nor the modem
//!   pins, the CA sync or the modem park) ever receives it: a cycle cannot
//!   feed it, by construction.
//!
//! Both resets leave the RTC domain alone, so the next boot finds its state
//! in RTC slow memory and counts the unannounced reset as a fault.
//!
//! The RWDT lives in that domain, which stays powered in deep sleep, so both
//! layers are disabled right before the chip sleeps
//! ([`Watchdogs::disable_for_sleep`]), and also before every intentional
//! software reset ([`Watchdogs::disable_before_reset`]).

use core::cell::RefCell;

use collar_app::Progress;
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
    /// Only the warm chain (`collar_app::wake::run_wake`, through
    /// `WakePlatform::feed_between_cycles`) calls this, at the top-level
    /// boundary between cycles: after a cycle has finished, the modem has been parked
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

/// The portable code proves progress through the phase watchdog alone.
impl Progress for Watchdogs {
    fn feed(&self) {
        Self::feed(self);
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
