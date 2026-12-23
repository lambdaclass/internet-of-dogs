//! The two images that survive deep sleep, in RTC slow memory.
//!
//! [`RtcMemory`] is where `collar_app::rtc_image` keeps the encoded
//! [`RtcState`] and [`SleepMeta`]; what is written when, and how a torn
//! image is handled, is documented there.
//!
//! Both are `#[esp_hal::ram(unstable(rtc_slow, persistent))]` statics: the
//! linker places them in `.rtc_slow.persistent` (`NOLOAD`), so the startup
//! code neither zeroes nor initialises them, and their content survives deep
//! sleep and every reset except a power-on (or a brown-out deep enough to
//! lose the RTC domain). They are arrays of `portable_atomic::AtomicU8`
//! (`Persistable`, valid for any bit pattern) rather than a `static mut`, so
//! no `unsafe` is needed to read or write them; `Relaxed` loads and stores
//! suffice because only one core touches them, with no concurrent writer.

use collar_app::rtc_image::{MetaImage, RtcImages, StateImage};
use portable_atomic::{AtomicU8, Ordering};
use tracker_core::{RtcState, SleepMeta};

/// The encoded [`RtcState`].
#[esp_hal::ram(unstable(rtc_slow, persistent))]
static RTC_STATE_BYTES: [AtomicU8; RtcState::ENCODED_LEN] =
    [const { AtomicU8::new(0) }; RtcState::ENCODED_LEN];

/// The encoded [`SleepMeta`].
#[esp_hal::ram(unstable(rtc_slow, persistent))]
static SLEEP_META_BYTES: [AtomicU8; SleepMeta::ENCODED_LEN] =
    [const { AtomicU8::new(0) }; SleepMeta::ENCODED_LEN];

/// The images in RTC slow memory. A handle: every value is the same memory,
/// so the panic handler can make its own.
pub struct RtcMemory;

impl RtcImages for RtcMemory {
    fn read_state(&self) -> StateImage {
        read(&RTC_STATE_BYTES)
    }

    fn write_state(&mut self, image: &StateImage) {
        write(&RTC_STATE_BYTES, image);
    }

    fn read_meta(&self) -> MetaImage {
        read(&SLEEP_META_BYTES)
    }

    fn write_meta(&mut self, image: &MetaImage) {
        write(&SLEEP_META_BYTES, image);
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
