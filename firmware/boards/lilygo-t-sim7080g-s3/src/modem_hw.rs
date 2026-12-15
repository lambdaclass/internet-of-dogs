//! The real SIM7080G wiring of the T-SIM7080G-S3.
//!
//! - [`modem_uart`]: `UART1`, RX = GPIO4 (modem TXD), TX = GPIO5 (modem
//!   RXD), 115200 baud 8N1, async. esp-hal's async UART implements
//!   `embedded-io-async` 0.7, i.e. `sim7080g::Transport`.
//! - [`BoardModemControl`]: `sim7080g::ModemControl` over
//!   - PWRKEY on GPIO41, through an inverting transistor: *asserting*
//!     PWRKEY drives the GPIO **high**; released (low) at rest;
//!   - DTR on GPIO42, held low so the modem's UART never sleeps between
//!     commands (the driver does not use `AT+CSCLK`);
//!   - the AXP2101 rails: `DC3` (modem supply) and `BLDO2` (active GNSS
//!     antenna), through the shared PMU, every transaction bounded by
//!     [`PMU_TIMEOUT`];
//!   - `embassy_time` for delays and deadlines.
//!
//! Constructing these touches only the GPIOs and the UART. Power reaches the
//! modem only when the driver's `Modem::power_on` switches `DC3` on.

use axp2101::{Axp2101, ControllableRail};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::Async;
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::i2c::master::I2c;
use esp_hal::peripherals::{GPIO4, GPIO5, GPIO41, GPIO42, UART1};
use esp_hal::uart::{Config as UartConfig, ConfigError, Uart};
use sim7080g::{AsyncTimeout, ModemControl, TimedOut};

use crate::board;

/// The AXP2101 on I2C0.
pub type Pmu = Axp2101<I2c<'static, Async>>;

/// The PMU, shared by the battery reader and the modem rails. An async
/// mutex: the guard may be held across the I2C `.await`s, and a cancelled
/// transaction (timeout) releases it.
pub type SharedPmu = Mutex<NoopRawMutex, Pmu>;

/// Upper bound for one PMU transaction. The I2C peripheral has no bus
/// timeout by default, so a stuck bus must not stall the executor.
pub const PMU_TIMEOUT: Duration = Duration::from_millis(50);

/// The modem's AT-command UART.
pub type ModemUart = Uart<'static, Async>;

/// Configures `UART1` on the modem pins.
///
/// # Errors
///
/// The UART rejected the configuration.
pub fn modem_uart(
    uart: UART1<'static>,
    rx: GPIO4<'static>,
    tx: GPIO5<'static>,
) -> Result<ModemUart, ConfigError> {
    crate::check_pin_map(&rx, board::modem::UART_RX, "modem UART RX");
    crate::check_pin_map(&tx, board::modem::UART_TX, "modem UART TX");
    let config = UartConfig::default().with_baudrate(board::modem::UART_BAUD);
    Ok(Uart::new(uart, config)?
        .with_rx(rx)
        .with_tx(tx)
        .into_async())
}

/// A failed control line.
#[derive(Debug)]
pub enum ControlError {
    /// The PMU answered with an error.
    Pmu(axp2101::Error<esp_hal::i2c::master::Error>),
    /// The PMU did not answer within [`PMU_TIMEOUT`].
    PmuTimeout,
}

impl core::fmt::Display for ControlError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Pmu(error) => write!(f, "PMU: {error}"),
            Self::PmuTimeout => f.write_str("PMU timed out"),
        }
    }
}

/// PWRKEY, DTR and the PMU rails of the SIM7080G.
pub struct BoardModemControl<'a> {
    pwrkey: Output<'static>,
    /// Held low for the whole session; kept so the pin stays driven.
    _dtr: Output<'static>,
    pmu: &'a SharedPmu,
}

impl<'a> BoardModemControl<'a> {
    /// Drives PWRKEY released (low) and DTR low (UART awake).
    pub fn new(pwrkey: GPIO41<'static>, dtr: GPIO42<'static>, pmu: &'a SharedPmu) -> Self {
        crate::check_pin_map(&pwrkey, board::modem::PWRKEY, "modem PWRKEY");
        crate::check_pin_map(&dtr, board::modem::DTR, "modem DTR");
        Self {
            pwrkey: Output::new(pwrkey, Level::Low, OutputConfig::default()),
            _dtr: Output::new(dtr, Level::Low, OutputConfig::default()),
            pmu,
        }
    }

    /// Switches one rail. A failure is logged here with its cause: the
    /// driver only sees `ModemError::Control`.
    async fn set_rail(
        &mut self,
        rail: ControllableRail,
        enabled: bool,
    ) -> Result<(), ControlError> {
        let mut pmu = self.pmu.lock().await;
        let result = match with_timeout(PMU_TIMEOUT, pmu.set_rail_enabled(rail, enabled)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(ControlError::Pmu(error)),
            Err(_) => Err(ControlError::PmuTimeout),
        };
        if let Err(error) = &result {
            log::error!(
                "modem rail {} {}: {error}",
                crate::RailName(rail),
                if enabled { "on" } else { "off" }
            );
        }
        result
    }
}

impl AsyncTimeout for BoardModemControl<'_> {
    async fn with_timeout<F: Future>(
        &mut self,
        timeout_ms: u32,
        future: F,
    ) -> Result<F::Output, TimedOut> {
        with_timeout(Duration::from_millis(u64::from(timeout_ms)), future)
            .await
            .map_err(|_| TimedOut)
    }
}

impl ModemControl for BoardModemControl<'_> {
    type Error = ControlError;

    async fn set_pwrkey(&mut self, asserted: bool) -> Result<(), ControlError> {
        self.pwrkey
            .set_level(if asserted { Level::High } else { Level::Low });
        Ok(())
    }

    async fn set_modem_power(&mut self, enabled: bool) -> Result<(), ControlError> {
        self.set_rail(board::power::MODEM_RAIL, enabled).await
    }

    async fn set_gnss_antenna_power(&mut self, enabled: bool) -> Result<(), ControlError> {
        self.set_rail(board::power::GNSS_ANTENNA_RAIL, enabled)
            .await
    }

    async fn delay_ms(&mut self, ms: u32) {
        Timer::after(Duration::from_millis(u64::from(ms))).await;
    }
}
