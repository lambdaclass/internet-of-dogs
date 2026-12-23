//! Boot, panic and sleep bookkeeping over the two images that survive a
//! reset.
//!
//! The collar keeps two byte images in memory that outlives deep sleep and
//! every reset except a power-on ([`RtcImages`]; RTC slow memory on the
//! ESP32-S3):
//!
//! - the encoded [`RtcState`]: the controller's state;
//! - the encoded [`SleepMeta`]: the sleep the last run planned, the RTC
//!   timer when it began, and the `panic_recorded` / `deep_sleep_entered`
//!   flags.
//!
//! An image is a byte copy, not an atomic unit: a reset in the middle of a
//! store leaves a torn image. The codecs reject it (magic, version, CRC32),
//! and [`inspect_boot`] falls back to [`RtcState::DEFAULT`] / no sleep
//! record, exactly as after a power-on.
//!
//! | When                          | Call                      |
//! | ----------------------------- | ------------------------- |
//! | every boot, first thing       | [`inspect_boot`]          |
//! | in the panic handler          | [`record_panic`]          |
//! | between two warm Live cycles  | [`save_state_mid_boot`]   |
//! | right before every deep sleep | [`save_before_sleep`]     |

use core::fmt;

use log::{error, info, warn};
use tracker_core::rtc_state::{BOOT_LOOP_PANIC_THRESHOLD, BOOT_LOOP_WINDOW_S};
use tracker_core::{BootEffects, ResetCause, RtcState, RtcStateError, SleepMeta};

/// The shortest sleep armed, seconds: the timer needs a deadline the sleep
/// transition can still catch.
pub const MIN_SLEEP_S: u32 = 1;

/// The encoded [`RtcState`].
pub type StateImage = [u8; RtcState::ENCODED_LEN];
/// The encoded [`SleepMeta`].
pub type MetaImage = [u8; SleepMeta::ENCODED_LEN];

/// Where the two images live. Plain byte copies: no validation, no
/// allocation, no lock, so the panic handler can use it too.
pub trait RtcImages {
    /// Reads the state image.
    fn read_state(&self) -> StateImage;
    /// Overwrites the state image.
    fn write_state(&mut self, image: &StateImage);
    /// Reads the sleep record image.
    fn read_meta(&self) -> MetaImage;
    /// Overwrites the sleep record image.
    fn write_meta(&mut self, image: &MetaImage);
}

/// How [`load_state`] obtained the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtcLoadOutcome {
    /// The image decoded: the previous run's state.
    Restored,
    /// The image was rejected (cold-boot garbage, a torn write, another
    /// layout version) and [`RtcState::DEFAULT`] replaced it.
    Defaulted(RtcStateError),
}

impl RtcLoadOutcome {
    /// `true` for [`Self::Restored`].
    #[must_use]
    pub const fn restored(self) -> bool {
        matches!(self, Self::Restored)
    }
}

impl fmt::Display for RtcLoadOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Restored => f.write_str("restored"),
            Self::Defaulted(error) => write!(f, "defaults ({error})"),
        }
    }
}

/// Decodes the state image, falling back to [`RtcState::DEFAULT`].
pub fn load_state(images: &impl RtcImages) -> (RtcState, RtcLoadOutcome) {
    match RtcState::decode_or_default(&images.read_state()) {
        (state, None) => (state, RtcLoadOutcome::Restored),
        (state, Some(error)) => (state, RtcLoadOutcome::Defaulted(error)),
    }
}

/// Decodes the sleep record and writes it back with both flags cleared (or
/// an empty record if it did not decode), so a stale flag can never classify
/// a later reset.
fn take_sleep_meta(images: &mut impl RtcImages) -> Result<SleepMeta, RtcStateError> {
    let meta = SleepMeta::decode(&images.read_meta());
    let rest = meta.map_or(SleepMeta::EMPTY, SleepMeta::cleared);
    images.write_meta(&rest.encode());
    meta
}

/// What [`inspect_boot`] found and did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootRecord {
    /// The reset cause it was given.
    pub cause: ResetCause,
    /// The RTC timer it was given, seconds since power-up.
    pub rtc_now_s: u32,
    /// Whether the state image decoded.
    pub rtc_load: RtcLoadOutcome,
    /// The sleep record (its flags are now cleared in the image).
    pub sleep_meta: Result<SleepMeta, RtcStateError>,
    /// What [`RtcState::apply_boot`] changed.
    pub effects: BootEffects,
    /// The boot-loop breaker is open: sleep, do nothing else.
    pub boot_looping: bool,
}

impl BootRecord {
    /// Logs the record and the `state` it produced.
    pub fn log(&self, state: &RtcState) {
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

/// Reads both images, applies the boot to them ([`RtcState::apply_boot`]:
/// the clock reconciled with the RTC timer after a deep sleep, an
/// unannounced watchdog or brown-out reset counted as a fault) and writes
/// the state back at once, so a panic later in this boot builds on it.
///
/// `rtc_now_s` is the RTC timer, seconds since power-up.
pub fn inspect_boot(
    images: &mut impl RtcImages,
    cause: ResetCause,
    rtc_now_s: u32,
) -> (RtcState, BootRecord) {
    let (mut state, rtc_load) = load_state(images);
    let sleep_meta = take_sleep_meta(images);
    let effects = state.apply_boot(rtc_load.restored(), sleep_meta.ok(), cause, rtc_now_s);
    let boot_looping = state.is_boot_looping(state.monotonic_secs);
    images.write_state(&state.encode());
    let record = BootRecord {
        cause,
        rtc_now_s,
        rtc_load,
        sleep_meta,
        effects,
        boot_looping,
    };
    (state, record)
}

/// The panic handler's bookkeeping: records a crash `elapsed_boot_s`
/// seconds into this boot with `code` (see
/// [`RtcState::record_panic_at_uptime`]), and marks the coming reset as
/// announced in the sleep record, so a watchdog reset that follows a hung
/// handler is not counted twice. Returns the panics in the open boot-loop
/// window.
///
/// Uses only the codecs and the byte images: no allocation, no lock, no
/// peripheral.
pub fn record_panic(images: &mut impl RtcImages, elapsed_boot_s: u32, code: u16) -> u8 {
    let (mut state, _) = load_state(images);
    let count = state.record_panic_at_uptime(elapsed_boot_s, code);
    images.write_state(&state.encode());

    let meta = SleepMeta::decode(&images.read_meta()).unwrap_or(SleepMeta::EMPTY);
    images.write_meta(
        &SleepMeta {
            panic_recorded: true,
            deep_sleep_entered: false,
            ..meta
        }
        .encode(),
    );
    count
}

/// Saves `state` between two warm Live cycles, `uptime_s` seconds into this
/// boot, so a reset during the next cycle keeps the boot count, the
/// stationary anchor and streak, the last fix time, the backoff and the
/// counters.
///
/// The clock is saved as of the start of this boot (`monotonic_secs` minus
/// the uptime), which is what the panic handler expects: it adds its uptime
/// to the saved clock ([`record_panic`]), so a panic lands at its real time.
/// A watchdog or brown-out reset is recorded at that boot-start clock
/// instead, behind real time by up to the length of the warm chain; that can
/// only make an upload backoff or a boot-loop window last longer, never
/// expire early (as with any reset mid-wake).
pub fn save_state_mid_boot(images: &mut impl RtcImages, state: &RtcState, uptime_s: u32) {
    let at_boot = RtcState {
        monotonic_secs: state.monotonic_secs.saturating_sub(uptime_s),
        ..*state
    };
    images.write_state(&at_boot.encode());
}

/// The last bookkeeping before a deep sleep: saves `state` and a
/// [`SleepMeta::before_sleep`] record of a `sleep_s` sleep that starts at
/// `rtc_now_s` on the RTC timer. Returns the seconds to arm the timer for
/// (at least [`MIN_SLEEP_S`]).
///
/// The record keeps `sleep_s`, what the clock projection assumed: the next
/// [`inspect_boot`] measures the real sleep against it.
pub fn save_before_sleep(
    images: &mut impl RtcImages,
    state: &RtcState,
    sleep_s: u32,
    rtc_now_s: u32,
) -> u32 {
    images.write_state(&state.encode());
    images.write_meta(&SleepMeta::before_sleep(sleep_s, rtc_now_s).encode());
    sleep_s.max(MIN_SLEEP_S)
}
