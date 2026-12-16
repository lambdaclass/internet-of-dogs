//! The provisioning console (`storage::console::ProvisioningConsole`) on
//! the ESP32-S3's built-in USB-Serial-JTAG: the same USB-C port and serial
//! device `espflash monitor` and the log use.
//!
//! - **Bench mode** (no usable credentials, or a precondition of the radio
//!   failed): [`ConsoleIo::poll`] runs every [`POLL_PERIOD`] between the
//!   heartbeat lines, for as long as the collar is on.
//! - **Maintenance window** ([`maintenance_window`]): on a provisioned collar,
//!   only after a wake by the user button with USB power present, before
//!   the radio is used. It closes after [`MAINTENANCE_IDLE_TIMEOUT`] without
//!   input, and the wake continues.
//!
//! Both end in [`esp_hal::system::software_reset`] on `reboot`, or once the
//! window closes after a successful `save`/`wipe`, so the new provisioning is
//! resolved from scratch (a software reset is not counted as a crash). Both
//! run for as long as someone is typing, so they feed both watchdog layers
//! on every poll ([`AttendedWatchdogs`]), and [`reboot`] disables them
//! before the reset.
//!
//! `status` also shows the firmware line (version, OTA slot and `otadata`
//! state) the board hands the console; the console only prints it.
//!
//! # Never blocks the collar
//!
//! esp-hal's blocking `write`/`flush_tx` wait forever when no host reads the
//! port (cable unplugged, or no terminal open). The console writes with the
//! non-blocking FIFO calls instead and gives up on a reply after
//! [`TX_STALL_TIMEOUT`]; once stalled, output is dropped (never blocked on)
//! until input arrives again, which proves a host is attached. Input is
//! drained without blocking.
//!
//! The console never echoes input, and replies never contain the token (see
//! `storage::console`).

use core::fmt;

use embassy_time::{Duration, Instant, Timer};
use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use esp_hal::Blocking;
use esp_hal::peripherals::USB_DEVICE;
use esp_hal::usb::usb_serial_jtag::{UsbSerialJtag, UsbSerialJtagRx, UsbSerialJtagTx};
use log::{info, warn};
use storage::ConfigStore;
use storage::console::{ConsoleAction, ProvisioningConsole};

use crate::watchdog::AttendedWatchdogs;

/// How often bench mode and the maintenance window drain the RX FIFO.
pub const POLL_PERIOD: Duration = Duration::from_millis(20);

/// The maintenance window closes after this long without input.
pub const MAINTENANCE_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Longest wait for room in the TX FIFO before the host is presumed gone.
const TX_STALL_TIMEOUT: esp_hal::time::Duration = esp_hal::time::Duration::from_millis(100);

/// Bytes drained from the RX FIFO per [`ConsoleIo::poll`] round (the FIFO
/// is 64 bytes; anything left is read on the next round).
const RX_CHUNK: usize = 64;

/// The USB-Serial-JTAG port, split, with the TX stall state.
pub struct ConsoleIo<'d> {
    rx: UsbSerialJtagRx<'d, Blocking>,
    tx: UsbSerialJtagTx<'d, Blocking>,
    stalled: bool,
}

impl<'d> ConsoleIo<'d> {
    /// Takes the USB-Serial-JTAG peripheral. The bootloader and
    /// `esp-println` have already enabled it; this does not reset it, so
    /// the host connection and the log carry on.
    pub fn new(usb: USB_DEVICE<'d>) -> Self {
        let (rx, tx) = UsbSerialJtag::new(usb).split();
        Self {
            rx,
            tx,
            stalled: false,
        }
    }

    /// Drains whatever input arrived (never blocks), feeds it to `console`
    /// and writes its replies. Returns `None` if nothing arrived.
    pub async fn poll<F: MultiwriteNorFlash>(
        &mut self,
        console: &mut ProvisioningConsole<'_>,
        store: &mut ConfigStore<F>,
    ) -> Option<ConsoleAction> {
        let mut action = None;
        let mut input = [0_u8; RX_CHUNK];
        loop {
            let len = self.rx.drain_rx_fifo(&mut input);
            let Some(bytes) = input.get(..len).filter(|bytes| !bytes.is_empty()) else {
                break;
            };
            // Someone typed: a host is reading again.
            self.stalled = false;
            let mut out = ConsoleOut(self);
            let fed = console.feed(bytes, store, &mut out).await;
            if fed == ConsoleAction::Reboot {
                return Some(ConsoleAction::Reboot);
            }
            action = Some(fed);
            if len < input.len() {
                break;
            }
        }
        action
    }

    /// Writes the console greeting (dropped if no host is reading).
    pub fn greet(&mut self, console: &ProvisioningConsole<'_>) {
        console.greet(&mut ConsoleOut(self));
    }

    /// Writes one byte, waiting at most [`TX_STALL_TIMEOUT`] for room.
    fn write_byte(&mut self, byte: u8) -> bool {
        if self.stalled {
            return false;
        }
        let start = esp_hal::time::Instant::now();
        while self.tx.write_byte_nb(byte).is_err() {
            if start.elapsed() > TX_STALL_TIMEOUT {
                self.stalled = true;
                return false;
            }
        }
        true
    }

    /// Hands the FIFO to the host without waiting for it to be read.
    fn flush(&mut self) {
        if !self.stalled {
            let _ = self.tx.flush_tx_nb();
        }
    }
}

/// [`fmt::Write`] over the TX FIFO; drops output while the port is stalled.
struct ConsoleOut<'a, 'd>(&'a mut ConsoleIo<'d>);

impl fmt::Write for ConsoleOut<'_, '_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if !self.0.write_byte(byte) {
                break;
            }
        }
        self.0.flush();
        // Never an error: a lost reply must not abort the command.
        Ok(())
    }
}

/// How a maintenance window ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowOutcome {
    /// [`MAINTENANCE_IDLE_TIMEOUT`] passed without input and nothing was
    /// changed: carry on with the wake.
    Idle,
    /// `reboot` was entered, or the window closed after a change: reset so
    /// the new provisioning is resolved from scratch.
    Reboot,
}

/// The provisioned collar's maintenance window: serves the console until
/// [`MAINTENANCE_IDLE_TIMEOUT`] passes without input or `reboot` is
/// entered. `pem` is the console's certificate capture buffer; `firmware`
/// its `status` firmware line.
pub async fn maintenance_window<F: MultiwriteNorFlash>(
    io: &mut ConsoleIo<'_>,
    store: &mut ConfigStore<F>,
    pem: &mut [u8; storage::MAX_STORED_CA_PEM_BYTES],
    watchdogs: &mut AttendedWatchdogs<'_>,
    firmware: &str,
) -> WindowOutcome {
    info!(
        "maintenance window: provisioning console on USB for {} s of inactivity",
        MAINTENANCE_IDLE_TIMEOUT.as_secs()
    );
    let mut console = ProvisioningConsole::new(pem).with_firmware_info(firmware);
    io.greet(&console);
    let mut last_input = Instant::now();
    loop {
        watchdogs.feed();
        match io.poll(&mut console, store).await {
            Some(ConsoleAction::Reboot) => return WindowOutcome::Reboot,
            Some(ConsoleAction::Continue) => last_input = Instant::now(),
            None => {}
        }
        if last_input.elapsed() >= MAINTENANCE_IDLE_TIMEOUT {
            break;
        }
        Timer::after(POLL_PERIOD).await;
    }
    if console.changed() {
        warn!("maintenance window closed after a change: rebooting to apply it");
        WindowOutcome::Reboot
    } else {
        info!("maintenance window closed (no input): continuing the wake");
        WindowOutcome::Idle
    }
}

/// Resets the chip after giving the last reply and log line a moment to
/// reach the host, with both watchdogs disabled first.
pub async fn reboot(watchdogs: &mut AttendedWatchdogs<'_>) -> ! {
    info!("console: rebooting");
    Timer::after(Duration::from_millis(100)).await;
    watchdogs.disable_before_reset();
    esp_hal::system::software_reset()
}
