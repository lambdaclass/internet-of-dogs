//! Hardware and timing abstractions.
//!
//! The driver never names a HAL or an executor. The board implements these
//! traits on the ESP32-S3 (esp-hal UART, GPIO 41, AXP2101 rails,
//! `embassy_time`); host tests and the on-target self-test implement them
//! with the deterministic simulator in [`crate::sim`] (feature `sim`), which
//! runs on virtual time with zero wall-clock sleeps.

use core::future::Future;

use embedded_io_async::{Read, Write};

/// The AT command UART: any `embedded-io-async` 0.7 byte stream.
///
/// esp-hal 1.2.3 implements `embedded_io_async_07::{Read, Write}` for
/// `Uart<'_, Async>`, so the board passes its UART directly (the board crate
/// asserts this at compile time).
pub trait Transport: Read + Write {}

impl<T: Read + Write + ?Sized> Transport for T {}

/// A wait was cut short by its deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TimedOut;

/// Runs a future under a deadline.
///
/// On the ESP32-S3 this wraps `embassy_time::with_timeout`. On the host the
/// simulator resolves it deterministically: the simulated modem answers
/// synchronously, so a future that is still pending after being polled is
/// waiting for bytes that will never come, and times out at once while the
/// virtual clock advances by `timeout_ms`.
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait AsyncTimeout {
    /// Polls `future` until it completes or `timeout_ms` elapses. A future
    /// that times out is dropped (cancelled).
    ///
    /// # Errors
    ///
    /// [`TimedOut`] when the deadline passes first.
    async fn with_timeout<F: Future>(
        &mut self,
        timeout_ms: u32,
        future: F,
    ) -> Result<F::Output, TimedOut>;
}

/// Power and antenna control lines of the modem, plus a delay source.
///
/// On the T-SIM7080G-S3 this is GPIO 41 (PWRKEY, through an inverting
/// transistor: *asserting* PWRKEY drives GPIO 41 **high**), AXP2101 `DC3`
/// (modem main supply) and AXP2101 `BLDO2` (active GNSS antenna).
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait ModemControl: AsyncTimeout {
    /// Failure of a control line (GPIO or PMU I2C).
    type Error: core::fmt::Debug;

    /// Asserts (`true`) or releases (`false`) the modem's PWRKEY input.
    ///
    /// # Errors
    ///
    /// The control line failed.
    async fn set_pwrkey(&mut self, asserted: bool) -> Result<(), Self::Error>;

    /// Switches the modem main supply (AXP2101 `DC3`).
    ///
    /// # Errors
    ///
    /// The PMU write failed.
    async fn set_modem_power(&mut self, enabled: bool) -> Result<(), Self::Error>;

    /// Switches the active GNSS antenna supply (AXP2101 `BLDO2`).
    ///
    /// # Errors
    ///
    /// The PMU write failed.
    async fn set_gnss_antenna_power(&mut self, enabled: bool) -> Result<(), Self::Error>;

    /// Waits `ms` milliseconds.
    async fn delay_ms(&mut self, ms: u32);
}
