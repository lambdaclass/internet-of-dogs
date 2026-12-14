//! X-Powers AXP2101 power-management IC, as wired on the LILYGO
//! T-SIM7080G-S3.
//!
//! Register addresses and bit layouts follow the AXP2101 datasheet as
//! implemented by XPowersLib (`src/REG/AXP2101Constants.h`), the library used
//! by LILYGO's reference firmware.
//!
//! # Power-safety model
//!
//! | Rail    | Load on this board                          | Policy                        |
//! | ------- | ------------------------------------------- | ----------------------------- |
//! | `DC1`   | ESP32-S3 core supply (3.3 V)                | **not representable**         |
//! | `BLDO1` | ESP32-S3 ↔ SIM7080G UART level shifter      | never disabled, pinned 3.3 V  |
//! | `DC3`   | SIM7080G main supply (3.0 V)                | voltage limited to 2.7–3.4 V  |
//! | `BLDO2` | Active GNSS antenna (3.3 V)                 | free                          |
//! | `ALDO3` | microSD card                                | free (off by default)         |
//!
//! Switching DC1 off or changing its voltage browns out the MCU running this
//! code, so the crate has no `Dc1` rail variant and no DC1 voltage register.
//! DC1's enable bit shares register `0x80` with DC3; [`rail::rail_enable_value`]
//! computes read-modify-write values that change exactly one rail bit.
//!
//! # Driver
//!
//! [`driver::Axp2101`] reads chip ID, battery status and battery voltage,
//! and performs **guarded** writes: TS-pin disable, rail enable/disable, DC3
//! and LDO voltages, and the [`Axp2101::init_t_sim7080g_s3`] bring-up
//! sequence. Every write is a read-modify-write through one function that
//! refuses to change DC1's enable bit, and policy violations (disabling
//! BLDO1, an LDO voltage for DC3, retuning BLDO1) are rejected before any
//! I2C traffic. The `sim` feature adds `sim::SimPmu`, an in-memory register
//! file that logs writes and flags DC1 violations.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod battery;
pub mod driver;
pub mod rail;
pub mod register;
#[cfg(any(test, feature = "sim"))]
pub mod sim;

pub use battery::{BatteryStatus, ChargeState, decode_battery_voltage_mv};
pub use driver::{Axp2101, Error};
pub use rail::{ControllableRail, Dc3VoltageMv, LdoVoltageMv, RailError};
pub use register::Register;

/// 7-bit I2C address of the AXP2101.
pub const I2C_ADDR: u8 = 0x34;

/// Value of [`Register::ChipId`] on a genuine AXP2101.
pub const CHIP_ID: u8 = 0x4A;
