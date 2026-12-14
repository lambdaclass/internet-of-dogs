//! Portable, hardware-agnostic core of the pet-tracker collar firmware.
//!
//! The crate is `#![no_std]`, allocation-free and free of `unsafe`. It holds the
//! domain model shared by the ESP32-S3 board firmware and the host simulator:
//!
//! - [`battery`]: validated state of charge and the power-saving tier policy.
//! - [`cycle`]: tracking modes, battery protection, and wake-cycle actions.
//! - [`telemetry`]: validated GNSS fixes, shaped after the backend
//!   `POST /api/v1/telemetry` payload.
//! - [`ports`]: traits through which the core reaches hardware.
//! - [`error`]: the top-level firmware error taxonomy.

#![no_std]

pub mod battery;
pub mod cycle;
pub mod error;
pub mod ports;
pub mod telemetry;

pub use battery::{BatteryPercent, BatteryTier, classify_battery_tier};
pub use cycle::{CycleAction, TrackingMode, effective_mode};
pub use error::FirmwareError;
pub use telemetry::{Coordinates, FixError, MicroDegrees, TelemetryFix, UnixTime};
