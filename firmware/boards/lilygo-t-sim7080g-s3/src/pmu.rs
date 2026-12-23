//! The AXP2101 PMU: bring-up, battery, modem rails and wake interrupts.
//!
//! The I2C peripheral has no bus timeout by default, so a stuck bus must not
//! stall the executor: every transaction goes through [`pmu_call`], which
//! bounds it and folds "the PMU answered with an error" and "it did not
//! answer" into one [`PmuError`].

use core::fmt;

use axp2101::{Axp2101, BatteryStatus, ControllableRail, IrqMask};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, TimeoutError};
use esp_hal::Async;
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::peripherals::{GPIO7, GPIO15, I2C0};
use log::{error, info, warn};
use tracker_core::ports::BatteryReader;
use tracker_core::{BatteryPercent, BatterySnapshot};

use crate::board;

/// The AXP2101 on I2C0.
pub type Pmu = Axp2101<I2c<'static, Async>>;

/// The PMU, shared by the battery reader and the modem rails. An async
/// mutex: the guard may be held across the I2C `.await`s, and a cancelled
/// transaction (timeout) releases it.
pub type SharedPmu = Mutex<NoopRawMutex, Pmu>;

/// Upper bound for one PMU transaction.
pub const PMU_TIMEOUT: Duration = Duration::from_millis(50);

/// Upper bound for the whole bring-up (about twenty transactions).
const INIT_TIMEOUT: Duration = Duration::from_millis(500);

type DriverError = axp2101::Error<esp_hal::i2c::master::Error>;

/// A failed PMU transaction.
#[derive(Debug)]
pub enum PmuError {
    /// The PMU answered with an error.
    Driver(DriverError),
    /// The PMU did not answer in time.
    TimedOut,
}

impl fmt::Display for PmuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Driver(error) => write!(f, "{error}"),
            Self::TimedOut => f.write_str("timed out"),
        }
    }
}

/// Runs one PMU operation for at most the given time:
/// `pmu_call!(PMU_TIMEOUT, pmu.battery_status())` is a
/// `Result<T, PmuError>`. Awaits, so only for async code.
///
/// A macro because the same `async fn` makes one more future per call: 1.7 KB
/// of flash and 264 B of static RAM in the fleet image.
macro_rules! pmu_call {
    ($timeout:expr, $call:expr) => {
        $crate::pmu::flatten(embassy_time::with_timeout($timeout, $call).await)
    };
}
#[cfg(feature = "bench-modem-test")]
pub(crate) use pmu_call;

/// The two ways a [`pmu_call`] fails, as one error.
pub fn flatten<T>(result: Result<Result<T, DriverError>, TimeoutError>) -> Result<T, PmuError> {
    match result {
        Ok(result) => result.map_err(PmuError::Driver),
        Err(TimeoutError) => Err(PmuError::TimedOut),
    }
}

/// Brings up I2C0 on the PMU pins, identifies the AXP2101 and runs the
/// board bring-up. Returns the PMU (if it answered) and whether the bring-up
/// succeeded; without it the modem rails are in an unknown state and the
/// radio must not be used.
pub async fn bring_up(
    i2c: I2C0<'static>,
    sda: GPIO15<'static>,
    scl: GPIO7<'static>,
) -> (Option<Pmu>, bool) {
    crate::check_pin_map(&sda, board::pmu::SDA, "PMU I2C SDA");
    crate::check_pin_map(&scl, board::pmu::SCL, "PMU I2C SCL");

    let bus = match I2c::new(i2c, I2cConfig::default()) {
        Ok(bus) => bus.with_sda(sda).with_scl(scl).into_async(),
        Err(error) => {
            error!("PMU I2C configuration failed: {error:?}");
            return (None, false);
        }
    };
    let mut pmu = Axp2101::new(bus);
    if let Err(error) = pmu_call!(PMU_TIMEOUT, pmu.verify_chip_id()) {
        error!("AXP2101 probe failed: {error}");
        return (None, false);
    }
    info!("AXP2101 detected (chip id {:#04x})", axp2101::CHIP_ID);
    let ready = match pmu_call!(INIT_TIMEOUT, pmu.init_t_sim7080g_s3()) {
        Ok(()) => {
            info!(
                "AXP2101 bring-up: ok (battery ADC on, level shifter on, modem and GNSS antenna \
                 off and preset, microSD off)"
            );
            true
        }
        Err(error) => {
            error!("AXP2101 bring-up failed: {error}");
            false
        }
    };
    match pmu_call!(PMU_TIMEOUT, pmu.battery_voltage_mv()) {
        Ok(Some(mv)) => info!("battery voltage ADC: {mv} mV"),
        Ok(None) => info!("battery voltage ADC: no battery"),
        Err(error) => warn!("battery voltage read failed: {error}"),
    }
    (Some(pmu), ready)
}

/// Switches one rail, logging a failure with its cause (the modem driver
/// only sees `ModemError::Control`).
///
/// # Errors
///
/// See [`PmuError`].
pub async fn set_rail(
    pmu: &SharedPmu,
    rail: ControllableRail,
    enabled: bool,
) -> Result<(), PmuError> {
    let mut pmu = pmu.lock().await;
    let result = pmu_call!(PMU_TIMEOUT, pmu.set_rail_enabled(rail, enabled));
    if let Err(error) = &result {
        let state = if enabled { "on" } else { "off" };
        error!("PMU rail {rail} {state} failed: {error}");
    }
    result
}

/// Last-resort safety net: switches the modem supply and the GNSS antenna
/// off directly on the PMU.
pub async fn cut_modem_rails(pmu: &SharedPmu) {
    for rail in [board::power::GNSS_ANTENNA_RAIL, board::power::MODEM_RAIL] {
        // Logged, and the other rail is still tried.
        let _ = set_rail(pmu, rail, false).await;
    }
}

/// Enables the sleep wake interrupts and clears what is pending.
pub async fn prepare_irq_for_sleep(pmu: &SharedPmu) {
    {
        let mut pmu = pmu.lock().await;
        let wake = IrqMask::SLEEP_WAKE_DEFAULTS;
        match pmu_call!(PMU_TIMEOUT, pmu.set_irq_enable(wake)) {
            Ok(()) => info!("PMU IRQ wake sources: {wake}"),
            Err(error) => error!("PMU IRQ enable failed: {error}"),
        }
    }
    clear_irqs(pmu, "before sleep").await;
}

/// Clears the PMU's pending interrupts (write-1-to-clear) and logs them;
/// `when` says where in the boot. A pending enabled interrupt holds the
/// `IRQ` line (GPIO6) low.
pub async fn clear_irqs(pmu: &SharedPmu, when: &str) {
    let mut pmu = pmu.lock().await;
    match pmu_call!(PMU_TIMEOUT, pmu.clear_irq_status()) {
        Ok(pending) if pending.is_empty() => info!("PMU IRQs {when}: none pending"),
        Ok(pending) => info!("PMU IRQs {when}: cleared {pending}"),
        Err(error) => error!("PMU IRQ clear {when} failed: {error}"),
    }
}

/// The battery and USB power status; `None` (logged) if the read failed.
pub async fn read_battery(pmu: &SharedPmu) -> Option<BatteryStatus> {
    let mut pmu = pmu.lock().await;
    match pmu_call!(PMU_TIMEOUT, pmu.battery_status()) {
        Ok(status) => Some(status),
        Err(error) => {
            warn!("battery status read failed: {error}");
            None
        }
    }
}

/// The policy view of a PMU reading: `None` without a battery or a fuel
/// gauge estimate. USB power counts as charging (the collar never throttles
/// on external power, even once the battery is full).
pub fn battery_snapshot(status: &BatteryStatus) -> Option<BatterySnapshot> {
    if !status.battery_present {
        return None;
    }
    let level = status.percent.and_then(BatteryPercent::new)?;
    Some(BatterySnapshot {
        level,
        charging: status.is_charging() || status.vbus_good,
    })
}

/// Read-only [`BatteryReader`] over the shared AXP2101.
pub struct PmuBattery<'a>(pub Option<&'a SharedPmu>);

/// The PMU is absent, or a read failed or timed out (already logged).
#[derive(Debug)]
pub struct PmuUnavailable;

impl BatteryReader for PmuBattery<'_> {
    type Error = PmuUnavailable;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, PmuUnavailable> {
        let pmu = self.0.ok_or(PmuUnavailable)?;
        let status = read_battery(pmu).await.ok_or(PmuUnavailable)?;
        Ok(battery_snapshot(&status))
    }
}
