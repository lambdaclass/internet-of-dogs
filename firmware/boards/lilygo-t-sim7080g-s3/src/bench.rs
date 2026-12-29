//! What the collar does on a bench: the idle bench mode and the `bench-*`
//! features. No provisioned wake runs any of this.
//!
//! - [`run`]: bench mode, for a collar that is not provisioned or lacks
//!   something a wake needs. A 10 s heartbeat reports uptime, the user
//!   button, the battery tier (with hysteresis) and the effective tracking
//!   mode; the provisioning console ([`console_io`]) answers on
//!   USB-Serial-JTAG in between. No modem pin is driven and the radio is
//!   never powered.
//! - `bench-deep-sleep` ([`deep_sleep_wake`]): a 5 s deep-sleep loop
//!   instead.
//! - `bench-panic-test` and `bench-wdt-test`: a press of the user button
//!   panics, or hangs, once the button is released.
//! - `bench-ota-rollback-test` ([`fail_ota_gate`]): the OTA boot gate always
//!   fails.
//! - `bench-modem-test` is `modem_diag`; `bench-wifi-scan` is `wifi_bench`;
//!   `bench-at-trace` is in [`crate::modem_hw`].

use axp2101::BatteryStatus;
use embassy_time::{Duration, Instant, Timer};
use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use esp_hal::gpio::Input;
use esp_hal::rtc_cntl::Rwdt;
use log::{error, info, warn};
use storage::console::{ConsoleAction, ProvisioningConsole};
use storage::{ConfigStore, MAX_STORED_CA_PEM_BYTES};
use tracker_core::{
    BatteryTier, RtcState, TrackingMode, classify_battery_tier_with_hysteresis, effective_mode,
};

use crate::console_io::{self, ConsoleIo, POLL_PERIOD};
use crate::flash::SharedFlash;
use crate::ota::{self, OtaBootGate};
use crate::pmu::{self, SharedPmu, battery_snapshot};
use crate::sleep::{BootReport, WakePins};
use crate::watchdog::{AttendedWatchdogs, Watchdogs};

/// Interval between two heartbeat log lines.
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(10);

/// `bench-deep-sleep`: the sleep between two bench wakes, seconds.
const BENCH_SLEEP_S: u32 = 5;

/// How long a test waits for the pressed button to be released.
#[cfg(any(feature = "bench-panic-test", feature = "bench-wdt-test"))]
const RELEASE_TIMEOUT: Duration = Duration::from_secs(10);

/// What bench mode runs on.
pub struct Bench<'a, 'd> {
    /// The user button, reported and used by the crash tests.
    pub button: &'a Input<'static>,
    /// The PMU, if it answered.
    pub pmu: Option<&'a SharedPmu>,
    /// The USB console port.
    pub io: &'a mut ConsoleIo<'d>,
    /// Both layers: bench mode runs for as long as someone is at the bench.
    pub watchdogs: AttendedWatchdogs<'a>,
    /// The console's `status` firmware line.
    pub firmware: &'a str,
    /// The battery tier to start from.
    pub tier: BatteryTier,
}

/// Heartbeat forever, radio off, with the provisioning console in between
/// (if the `config` partition is mounted).
pub async fn run<F: MultiwriteNorFlash>(
    bench: Bench<'_, '_>,
    mut store: Option<&mut ConfigStore<F>>,
) -> ! {
    let Bench {
        button,
        pmu,
        io,
        mut watchdogs,
        firmware,
        mut tier,
    } = bench;
    let requested_mode = TrackingMode::default();
    // The console's certificate buffer lives here, in the bench-mode future,
    // not inside the console.
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let mut console = ProvisioningConsole::new(&mut pem).with_firmware_info(firmware);
    if store.is_some() {
        info!("provisioning console: on the USB serial port (`espflash monitor`), type `help`");
        io.greet(&console);
    } else {
        error!("provisioning console: unavailable (the config partition is not mounted)");
    }

    let mut beat: u32 = 0;
    loop {
        beat = beat.wrapping_add(1);
        let battery = match pmu {
            Some(pmu) => pmu::read_battery(pmu).await,
            None => None,
        };
        // Unknown battery state: keep the last tier rather than guess.
        if let Some(snapshot) = battery.as_ref().and_then(battery_snapshot) {
            tier = classify_battery_tier_with_hysteresis(snapshot.level, snapshot.charging, tier);
        }
        let mode = effective_mode(requested_mode, tier);

        info!(
            "heartbeat #{beat}: uptime={}s button={} battery={} tier={:?} mode={:?}",
            Instant::now().as_secs(),
            ButtonDisplay(button),
            BatteryDisplay(battery.as_ref()),
            tier,
            mode,
        );
        wait_for_next_heartbeat(
            button,
            io,
            &mut console,
            store.as_deref_mut(),
            &mut watchdogs,
        )
        .await;
    }
}

/// Waits [`HEARTBEAT_PERIOD`], serving the console every [`POLL_PERIOD`]
/// meanwhile (`reboot` resets the chip) and feeding both watchdogs.
async fn wait_for_next_heartbeat<F: MultiwriteNorFlash>(
    button: &Input<'_>,
    io: &mut ConsoleIo<'_>,
    console: &mut ProvisioningConsole<'_>,
    mut store: Option<&mut ConfigStore<F>>,
    watchdogs: &mut AttendedWatchdogs<'_>,
) {
    let deadline = Instant::now() + HEARTBEAT_PERIOD;
    while Instant::now() < deadline {
        watchdogs.feed();
        crash_on_press(button).await;
        if let Some(store) = store.as_deref_mut()
            && io.poll(console, store).await == Some(ConsoleAction::Reboot)
        {
            console_io::reboot(watchdogs).await
        }
        Timer::after(POLL_PERIOD).await;
    }
}

/// `bench-deep-sleep`: the whole bench wake. Reads the battery once, counts
/// the wake and projects the clock over the coming sleep, as
/// `tracker_core::run_wake_cycle` would. Returns the sleep
/// ([`BENCH_SLEEP_S`]).
///
/// With `bench-panic-test`, a wake by the user button panics once the button
/// is released: three such wakes within two minutes trip the boot-loop
/// breaker.
pub async fn deep_sleep_wake(
    boot: &BootReport,
    wake_pins: &WakePins,
    pmu: Option<&SharedPmu>,
    rtc: &mut RtcState,
) -> u32 {
    #[cfg(feature = "bench-panic-test")]
    if boot.woke_by_button {
        panic_after_release(&wake_pins.button).await;
    }
    let battery = match pmu {
        Some(pmu) => pmu::read_battery(pmu).await,
        None => None,
    };
    rtc.boot_count = rtc.boot_count.wrapping_add(1);
    rtc.monotonic_secs = rtc.monotonic_secs.saturating_add(BENCH_SLEEP_S);
    info!(
        "bench deep-sleep wake #{}: reset={:?} button={} battery={} clock after sleep={}s \
         panics in window={}",
        rtc.boot_count,
        boot.record.cause,
        ButtonDisplay(&wake_pins.button),
        BatteryDisplay(battery.as_ref()),
        rtc.monotonic_secs,
        rtc.panic_count_window,
    );
    BENCH_SLEEP_S
}

// ---------------------------------------------------------------------------
// Failures on purpose
// ---------------------------------------------------------------------------

/// `bench-wdt-test` or `bench-panic-test`: hangs or panics if the user
/// button is pressed. Does nothing in any other build.
#[allow(
    clippy::unused_async,
    unused_variables,
    reason = "without either feature there is nothing to wait for"
)]
async fn crash_on_press(button: &Input<'_>) {
    #[cfg(feature = "bench-wdt-test")]
    if button.is_low() {
        hang_after_release(button).await;
    }
    #[cfg(feature = "bench-panic-test")]
    if button.is_low() {
        panic_after_release(button).await;
    }
}

/// Panics once the user button is released, to exercise the panic handler
/// and the boot-loop breaker. Gives up if it stays pressed.
#[cfg(feature = "bench-panic-test")]
#[allow(clippy::panic, reason = "the panic is what this tests")]
async fn panic_after_release(button: &Input<'_>) {
    warn!("bench-panic-test: user button pressed; panicking once it is released");
    if released(button).await {
        panic!("bench-panic-test: user button");
    }
    warn!("bench-panic-test: button still held; no panic");
}

/// Hangs the firmware in a spin loop that feeds nothing once the user button
/// is released, so the phase watchdog resets the chip within
/// [`crate::watchdog::PHASE_TIMEOUT`]. The next boot reports a `CoreMwdt0`
/// reset and counts it as `WDT_RESET`. Gives up if the button stays pressed.
#[cfg(feature = "bench-wdt-test")]
async fn hang_after_release(button: &Input<'_>) {
    warn!("bench-wdt-test: user button pressed; hanging once it is released");
    if released(button).await {
        warn!("bench-wdt-test: inducing hang to test hardware watchdog");
        loop {
            core::hint::spin_loop();
        }
    }
    warn!("bench-wdt-test: button still held; no hang");
}

/// Waits until the button is released: GPIO0 is a strapping pin, so the chip
/// must not reset while it is held low. `false` after [`RELEASE_TIMEOUT`].
#[cfg(any(feature = "bench-panic-test", feature = "bench-wdt-test"))]
async fn released(button: &Input<'_>) -> bool {
    let deadline = Instant::now() + RELEASE_TIMEOUT;
    while button.is_low() {
        if Instant::now() >= deadline {
            return false;
        }
        Timer::after(POLL_PERIOD).await;
    }
    true
}

/// `bench-ota-rollback-test`, instead of `OtaBootGate::confirm`: marks the
/// running image `Invalid`, whatever its state, and resets into the other
/// slot. Carries on if that slot has nothing to boot.
pub async fn fail_ota_gate(
    gate: &OtaBootGate,
    flash: &SharedFlash<'_>,
    watchdogs: &Watchdogs,
    ceiling: &mut Rwdt,
) {
    let Some(mut store) = gate.store(flash, watchdogs) else {
        return;
    };
    let running = gate.running();
    warn!("bench-ota-rollback-test: failing the OTA health gate on purpose");
    match store.mark_current_invalid_and_rollback(running).await {
        Ok(target) => {
            error!("OTA: image on {running} marked Invalid; rolling back to {target}");
            ota::reset(watchdogs, ceiling).await
        }
        Err(error) => warn!("bench-ota-rollback-test: no rollback possible ({error})"),
    }
}

// ---------------------------------------------------------------------------
// Log formatting
// ---------------------------------------------------------------------------

/// `Display` adapter for an optional battery status.
struct BatteryDisplay<'a>(Option<&'a BatteryStatus>);

impl core::fmt::Display for BatteryDisplay<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            None => f.write_str("unknown"),
            Some(status) if !status.battery_present => f.write_str("absent"),
            Some(status) => {
                match status.percent {
                    Some(percent) => write!(f, "{percent}%")?,
                    None => f.write_str("?%")?,
                }
                write!(f, " {:?}", status.charge_state)?;
                if status.vbus_good {
                    f.write_str(" (USB)")?;
                }
                Ok(())
            }
        }
    }
}

/// `Display` adapter for the user button level.
struct ButtonDisplay<'a, 'd>(&'a Input<'d>);

impl core::fmt::Display for ButtonDisplay<'_, '_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(if self.0.is_low() {
            "pressed"
        } else {
            "released"
        })
    }
}
