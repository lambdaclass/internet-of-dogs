//! The two images that survive deep sleep, in RTC slow memory.
//!
//! - `RTC_STATE_BYTES`: the encoded [`RtcState`] ([`RtcState::ENCODED_LEN`]
//!   bytes, magic + version + CRC32).
//! - `SLEEP_META_BYTES`: the encoded [`SleepMeta`] ([`SleepMeta::ENCODED_LEN`]
//!   bytes): the sleep the last run planned, the RTC timer when it began,
//!   and the `panic_recorded` / `deep_sleep_entered` flags.
//!
//! Both are `#[esp_hal::ram(unstable(rtc_slow, persistent))]` statics: the
//! linker places them in `.rtc_slow.persistent` (`NOLOAD`), so the startup
//! code neither zeroes nor initialises them, and their content survives deep
//! sleep and every reset except a power-on (or a brown-out deep enough to
//! lose the RTC domain). They are arrays of `portable_atomic::AtomicU8`
//! (`Persistable`, valid for any bit pattern) rather than a `static mut`, so
//! no `unsafe` is needed to read or write them; `Relaxed` loads and stores
//! suffice because only one core touches them, with no concurrent writer.
//!
//! An image is a byte copy, not an atomic unit: a reset in the middle of a
//! store leaves a torn image. The codecs reject it (magic, version, CRC32),
//! and the boot path falls back to [`RtcState::DEFAULT`] / no metadata,
//! exactly as after a power-on.

use portable_atomic::{AtomicU8, Ordering};
use tracker_core::{RtcState, RtcStateError, SleepMeta};

/// The encoded [`RtcState`].
#[esp_hal::ram(unstable(rtc_slow, persistent))]
static RTC_STATE_BYTES: [AtomicU8; RtcState::ENCODED_LEN] =
    [const { AtomicU8::new(0) }; RtcState::ENCODED_LEN];

/// The encoded [`SleepMeta`].
#[esp_hal::ram(unstable(rtc_slow, persistent))]
static SLEEP_META_BYTES: [AtomicU8; SleepMeta::ENCODED_LEN] =
    [const { AtomicU8::new(0) }; SleepMeta::ENCODED_LEN];

/// How [`load_rtc_state`] obtained the state.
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
    pub const fn restored(self) -> bool {
        matches!(self, Self::Restored)
    }
}

impl core::fmt::Display for RtcLoadOutcome {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Restored => f.write_str("restored"),
            Self::Defaulted(error) => write!(f, "defaults ({error})"),
        }
    }
}

fn read<const N: usize>(cells: &[AtomicU8; N]) -> [u8; N] {
    let mut bytes = [0_u8; N];
    for (byte, cell) in bytes.iter_mut().zip(cells) {
        *byte = cell.load(Ordering::Relaxed);
    }
    bytes
}

fn write<const N: usize>(cells: &[AtomicU8; N], bytes: &[u8; N]) {
    for (cell, byte) in cells.iter().zip(bytes) {
        cell.store(*byte, Ordering::Relaxed);
    }
}

/// Decodes the [`RtcState`] image, falling back to [`RtcState::DEFAULT`].
pub fn load_rtc_state() -> (RtcState, RtcLoadOutcome) {
    match RtcState::decode_or_default(&read(&RTC_STATE_BYTES)) {
        (state, None) => (state, RtcLoadOutcome::Restored),
        (state, Some(error)) => (state, RtcLoadOutcome::Defaulted(error)),
    }
}

/// Stores `state` as the [`RtcState`] image.
pub fn save_rtc_state(state: &RtcState) {
    write(&RTC_STATE_BYTES, &state.encode());
}

/// Decodes the [`SleepMeta`] image and writes it back with both flags
/// cleared (or an empty record if it did not decode), so a stale flag can
/// never classify a later reset.
pub fn take_sleep_meta() -> Result<SleepMeta, RtcStateError> {
    let meta = SleepMeta::decode(&read(&SLEEP_META_BYTES));
    let rest = meta.map_or(SleepMeta::EMPTY, SleepMeta::cleared);
    write(&SLEEP_META_BYTES, &rest.encode());
    meta
}

/// Stores `meta` as the [`SleepMeta`] image.
pub fn save_sleep_meta(meta: &SleepMeta) {
    write(&SLEEP_META_BYTES, &meta.encode());
}

/// The panic handler's bookkeeping: records a crash `elapsed_boot_s`
/// seconds into this boot with `code` (see
/// [`RtcState::record_panic_at_uptime`]), and marks the coming reset as
/// announced in the [`SleepMeta`] image, so a watchdog reset that follows a
/// hung handler is not counted twice. Returns the panics in the open
/// boot-loop window.
///
/// Uses only the codecs and the byte arrays: no allocation, no lock, no
/// peripheral.
pub fn record_panic_in_rtc(elapsed_boot_s: u32, code: u16) -> u8 {
    let (mut state, _) = load_rtc_state();
    let count = state.record_panic_at_uptime(elapsed_boot_s, code);
    save_rtc_state(&state);

    let meta = SleepMeta::decode(&read(&SLEEP_META_BYTES)).unwrap_or(SleepMeta::EMPTY);
    save_sleep_meta(&SleepMeta {
        panic_recorded: true,
        deep_sleep_entered: false,
        ..meta
    });
    count
}
