//! A sampling stack high-water monitor.
//!
//! The stack grows downwards on the ESP32-S3. [`StackMonitor::init`], at the
//! very start of `main`, records the address of a local variable as the
//! top; [`StackMonitor::sample`], at every phase-watchdog feed, records the
//! address of a fresh local in a non-inlined frame, keeping the lowest one.
//! The difference is the deepest stack use observed, with no `unsafe`, no
//! stack painting and no linker symbols.
//!
//! It is a lower bound of the true peak, and it covers the synchronous
//! frames of the main task's polls only: the locals of `async fn`s live in
//! the task's future, in static memory. See `firmware/README.md` ("Stack
//! high-water mark").

use core::sync::atomic::{AtomicUsize, Ordering};

use log::info;

/// Address of the first sample (the top), `0` before [`StackMonitor::init`].
static TOP: AtomicUsize = AtomicUsize::new(0);

/// Lowest address sampled so far.
static LOWEST: AtomicUsize = AtomicUsize::new(usize::MAX);

/// The stack high-water monitor (see the module docs).
pub struct StackMonitor;

impl StackMonitor {
    /// Records the current depth as the top. Call first thing in `main`.
    pub fn init() {
        let here = current_stack_address();
        TOP.store(here, Ordering::Relaxed);
        LOWEST.store(here, Ordering::Relaxed);
    }

    /// Records the current depth if it is the deepest so far.
    pub fn sample() {
        let here = current_stack_address();
        if here < LOWEST.load(Ordering::Relaxed) {
            LOWEST.store(here, Ordering::Relaxed);
        }
    }

    /// Deepest stack use observed since [`Self::init`], bytes (`0` before
    /// it).
    pub fn high_water_bytes() -> usize {
        match TOP.load(Ordering::Relaxed) {
            0 => 0,
            top => top.saturating_sub(LOWEST.load(Ordering::Relaxed)),
        }
    }

    /// Takes a last sample and logs the high-water mark.
    pub fn log() {
        Self::sample();
        info!("stack high-water observed: {} B", Self::high_water_bytes());
    }
}

/// The address of a local in a frame of its own: the current stack depth.
#[inline(never)]
fn current_stack_address() -> usize {
    let marker = 0_u8;
    core::hint::black_box(core::ptr::from_ref(&marker)).addr()
}
