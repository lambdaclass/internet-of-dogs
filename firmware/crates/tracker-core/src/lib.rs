//! Portable, hardware-agnostic core of the internet-of-dogs collar firmware.
//!
//! The crate is `#![no_std]`, allocation-free and free of `unsafe`. It holds
//! the domain model and the decision logic shared by the ESP32-S3 board
//! firmware and the host simulator:
//!
//! - [`telemetry`]: validated GNSS fixes, shaped after the backend
//!   `POST /api/v1/telemetry` payload.
//! - [`battery`]: validated state of charge and the power-saving tier policy,
//!   with hysteresis.
//! - [`config`]: the validated, backend-tunable [`DeviceConfig`].
//! - [`backoff`]: upload outcomes and the jittered exponential backoff.
//! - [`policy`]: movement detection, the adaptive duty cycle, and whether a
//!   Live collar keeps its modem warm between cycles
//!   ([`live_warm_decision`]).
//! - [`rtc_state`]: CRC32-protected state retained across deep sleep, the
//!   boot-loop breaker, sleep reconciliation and the panic-code conventions.
//! - [`boot`]: the boot path around deep sleep: the [`SleepMeta`] record,
//!   [`ResetCause`], and [`RtcState::apply_boot`].
//! - [`cycle`]: tracking modes and the wake-cycle controller
//!   ([`run_wake_cycle`]).
//! - [`ports`]: traits through which the core reaches hardware.
//! - [`wire`]: bounds-checked little-endian cursors and the CRC-32 of the
//!   binary layouts.
//! - `sim` (feature `sim`): in-memory ports for tests and simulators.

#![no_std]

pub mod backoff;
pub mod battery;
pub mod boot;
pub mod config;
pub mod cycle;
pub mod policy;
pub mod ports;
pub mod rtc_state;
#[cfg(any(test, feature = "sim"))]
pub mod sim;
pub mod telemetry;
pub mod wire;

pub use backoff::{BackoffPolicy, BackoffState, UploadOutcome};
pub use battery::{
    BatteryPercent, BatterySnapshot, BatteryTier, classify_battery_tier,
    classify_battery_tier_with_hysteresis,
};
pub use boot::{BootEffects, ResetCause, SleepMeta};
pub use config::{ConfigError, DeviceConfig, format_uuid, parse_uuid};
pub use cycle::{TrackingMode, WakePorts, WakeSummary, effective_mode, run_wake_cycle};
pub use policy::{
    LiveWarmDecision, MAX_LIVE_WARM_CYCLES, MIN_LIVE_WARM_WAIT_S, live_warm_decision,
};
pub use rtc_state::{RtcState, RtcStateError, panic_code, panic_location_code};
pub use telemetry::{Coordinates, FixError, MicroDegrees, TelemetryFix, UnixTime};
