//! The firmware's panic handler.
//!
//! The firmware is written not to panic (Clippy denies the panic family),
//! so a panic is a bug or a broken invariant in a dependency. The handler:
//!
//! 1. Enters at most once. A panic inside the handler (while formatting,
//!    say) resets at once instead of recursing.
//! 2. Reduces the panic location to a code with
//!    [`tracker_core::panic_location_code`] (`>= 0x0100`; reserved codes
//!    below, [`tracker_core::panic_code`]); [`panic_code::PANIC_GENERIC`]
//!    without a location.
//! 3. Records it in the RTC slow-memory state
//!    ([`collar_app::rtc_image::record_panic`]): the panic count of the boot-loop
//!    window, the code, the clock advanced to the crash, and the
//!    `panic_recorded` flag. This comes **before** any output, so a hang in
//!    the console cannot lose the record.
//! 4. Prints the message, the code and the backtrace (program counters for
//!    `addr2line`) on the console.
//! 5. Resets the chip ([`software_reset`]). The next boot reads the record;
//!    after [`tracker_core::rtc_state::BOOT_LOOP_PANIC_THRESHOLD`] crashes
//!    within [`tracker_core::rtc_state::BOOT_LOOP_WINDOW_S`] it parks the
//!    collar in a timer-only deep sleep instead of crashing again (see
//!    `sleep::enter_boot_loop_sleep`).
//!
//! It replaces `esp-backtrace`'s handler (feature `panic-handler` off), and
//! uses that crate only to capture the backtrace.
//!
//! A handler that hangs in step 4 (a console that never drains, say) is
//! still reset: the phase watchdog ([`crate::watchdog`], armed at boot) is
//! not fed in here and resets the chip within 45 s. The record of step 3 is
//! safe either way, and the next boot counts the panic once (the watchdog
//! reset that follows a recorded panic is not counted again).

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

use collar_app::rtc_image::record_panic;
use esp_backtrace::Backtrace;
use esp_hal::system::software_reset;
use esp_hal::time::Instant;
use esp_println::println;
use tracker_core::{panic_code, panic_location_code};

use crate::rtc_mem::RtcMemory;

/// Set by the first entry into [`panic`].
static PANICKING: AtomicBool = AtomicBool::new(false);

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    if PANICKING.swap(true, Ordering::Relaxed) {
        // A panic while handling a panic: the first one is already
        // recorded (or recording it is what failed). Reset.
        software_reset();
    }

    let code = info
        .location()
        .map_or(panic_code::PANIC_GENERIC, |location| {
            panic_location_code(location.file(), location.line())
        });
    let elapsed_boot_s =
        u32::try_from(Instant::now().duration_since_epoch().as_secs()).unwrap_or(u32::MAX);
    let in_window = record_panic(&mut RtcMemory, elapsed_boot_s, code);

    println!();
    println!("====================== PANIC ======================");
    println!("{info}");
    println!(
        "panic code {code:#06x} recorded in RTC memory at {elapsed_boot_s} s of uptime \
         ({in_window} panic(s) in the boot-loop window)"
    );
    println!("backtrace:");
    for frame in Backtrace::capture().frames() {
        println!("0x{:x}", frame.program_counter());
    }
    println!("resetting");

    software_reset()
}
