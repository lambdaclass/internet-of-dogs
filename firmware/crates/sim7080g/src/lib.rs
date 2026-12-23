//! Async, allocation-free driver for the SIMCom SIM7080G modem
//! (LTE Cat-M / NB-IoT + GNSS) on the LILYGO T-SIM7080G-S3.
//!
//! - [`Modem`]: RF-exclusive typestate with fallible, ownership-preserving
//!   transitions, power sequencing and escalating recovery, over an AT
//!   command engine that captures interleaved URCs.
//! - [`gnss`]: the `+CGNSINF` parser, fix quality gates and acquisition.
//! - [`cellular`]: LTE-M / NB-IoT attach, signal quality, PDP context.
//! - [`cell`]: the serving cell and its neighbors (`AT+CENG?`, `AT+CPSI?`).
//! - [`http`]: HTTPS (TLS 1.2) POST and GET through the modem's `AT+SH*`
//!   client, with the response streamed in `AT+SHREAD=<offset>,<len>`
//!   chunks into a [`http::BodySink`] (or, for downloads of any size such as
//!   a firmware image, a [`http::DownloadSink`]).
//! - [`json`]: the backend telemetry JSON encoders (single fix and the
//!   `POST /api/v1/telemetry/batch` envelope), with or without the cell.
//! - [`config_json`]: the streaming extractor and strict parser of the
//!   `"config"` object the backend piggybacks on upload responses.
//! - [`session`]: [`ModemSession`], the `tracker_core::ports` adapters
//!   ([`tracker_core::ports::PositionSource`] and
//!   [`tracker_core::ports::TelemetryUplink`]) that let
//!   `tracker_core::run_wake_cycle` drive the modem directly.
//! - [`timing`]: the driver's deadlines and power-sequencing delays.
//! - [`platform`]: the traits the board implements (UART, PWRKEY, rails,
//!   delays, deadlines); [`sim`] (feature `sim`) implements them with a
//!   deterministic simulated modem.
//! - [`trace`]: UART traffic as printable log lines with the bearer token
//!   redacted (the board's `bench-at-trace` feature).
//!
//! # RF exclusivity
//!
//! The SIM7080G has a single RF front end shared by GNSS and LTE: it cannot
//! track satellites while a cellular session is up (LILYGO T-SIM7080G README,
//! hardware note 1). [`Modem`] encodes that rule in the type system. GNSS and
//! cellular are only reachable from [`state::Idle`], so a program that tries
//! to attach to the network while GNSS is running does not compile
//! (`E0599`: no such method):
//!
//! ```compile_fail,E0599
//! use sim7080g::{CellularConfig, Modem, ModemControl, Transport, state::GnssActive};
//!
//! async fn attach_while_tracking<T: Transport, C: ModemControl>(gnss: Modem<T, C, GnssActive>) {
//!     // No such method on Modem<_, _, GnssActive>.
//!     let _ = gnss.attach_cellular(&CellularConfig::new("iot")).await;
//! }
//! ```
//!
//! and neither does starting GNSS during a data session:
//!
//! ```compile_fail,E0599
//! use sim7080g::{Modem, ModemControl, Transport, state::CellularActive};
//!
//! async fn track_while_uploading<T: Transport, C: ModemControl>(
//!     cellular: Modem<T, C, CellularActive>,
//! ) {
//!     // No such method on Modem<_, _, CellularActive>.
//!     let _ = cellular.start_gnss().await;
//! }
//! ```
//!
//! The legal path goes back through `Idle`. Every transition is fallible and
//! a failure hands the modem back (in a safe state) inside a
//! [`TransitionError`], so the UART and control lines are never lost:
//!
//! ```
//! use sim7080g::state::{Idle, PoweredOff};
//! use sim7080g::{CellularConfig, GnssCriteria, Modem, ModemControl, Transport};
//!
//! async fn duty_cycle<T: Transport, C: ModemControl>(
//!     off: Modem<T, C, PoweredOff>,
//! ) -> Modem<T, C, PoweredOff> {
//!     let idle: Modem<T, C, Idle> = match off.power_on().await {
//!         Ok(idle) => idle,
//!         Err(failed) => return failed.modem, // still owns UART + control
//!     };
//!     let idle = match idle.start_gnss().await {
//!         Ok(mut gnss) => {
//!             let _fix = gnss.acquire_fix(&GnssCriteria::DEFAULT, 60_000).await;
//!             match gnss.stop_gnss().await {
//!                 Ok(idle) => idle,
//!                 Err(failed) => match failed.modem.recover_to_idle().await {
//!                     Ok((idle, _report)) => idle,
//!                     Err(failed) => return failed.modem,
//!                 },
//!             }
//!         }
//!         Err(failed) => failed.modem,
//!     };
//!     let idle = match idle.attach_cellular(&CellularConfig::new("iot.example")).await {
//!         Ok((cellular, _info)) => match cellular.detach_cellular().await {
//!             Ok(idle) => idle,
//!             Err(failed) => return failed.modem.force_power_off().await.0,
//!         },
//!         Err(failed) => failed.modem,
//!     };
//!     idle.power_off().await.0
//! }
//! ```

#![no_std]
#![allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
#![allow(
    clippy::result_large_err,
    reason = "a failed transition hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
)]

#[cfg(test)]
#[macro_use]
extern crate std;

pub(crate) mod at;
pub mod cell;
pub mod cellular;
pub mod civil;
pub mod config_json;
pub mod error;
pub mod gnss;
pub mod http;
pub mod json;
mod modem;
mod parse;
pub mod platform;
pub mod session;
#[cfg(any(test, feature = "sim"))]
pub mod sim;
pub mod state;
pub mod timing;
pub mod trace;
pub(crate) mod urc;

pub use at::{AtEngine, FinalResult, Info, LineOrigin, LineTap, Prompt, check_quoted_arg};
pub use cell::{CellInfo, CellNeighbor, CellRat, CellSignal, CellSummary, MAX_CELL_NEIGHBORS};
pub use cellular::{AttachInfo, CellularConfig, NetworkMode};
pub use civil::MIN_VALID_UNIX_TIME;
pub use config_json::{ConfigExtractor, ConfigParseError, parse_device_config_json};
/// The I/O traits behind [`Transport`], for boards that wrap their UART.
pub use embedded_io_async;
pub use error::ModemError;
pub use gnss::{FixRejection, GnssCriteria, GnssParseError, GnssSample, parse_cgnsinf};
pub use http::{
    BodySink, DownloadSink, HttpEndpoint, HttpMethod, HttpResponse, MAX_HTTP_BODY_BYTES,
    MAX_RESPONSE_SCAN_BYTES, SAFE_BATCH_BODY_BYTES, SHREAD_CHUNK_BYTES, SliceSink,
    TELEMETRY_BATCH_PATH, TELEMETRY_PATH, TlsConfig,
};
pub use json::{
    encode_telemetry_batch_json, encode_telemetry_batch_json_with_cell, encode_telemetry_json,
    encode_telemetry_json_with_cell, format_rfc3339_utc,
};
pub use modem::{Modem, RecoveryLevel, RecoveryReport, ShutdownReport, TransitionError};
pub use platform::{AsyncTimeout, ModemControl, TimedOut, Transport};
pub use session::{ModemSession, ModemSlot, SessionError, SessionSettings, with_session_rssi};
pub use urc::{HttpResult, RegistrationStatus, Urc, UrcState};
