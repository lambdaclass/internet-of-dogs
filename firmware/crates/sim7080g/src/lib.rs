//! Typestate model and protocol constants for the SIMCom SIM7080G modem
//! (LTE Cat-M / NB-IoT + GNSS).
//!
//! The SIM7080G has a single RF front end shared by GNSS and LTE: it cannot
//! track satellites while a cellular session is up (LILYGO T-SIM7080G README,
//! hardware note 1). [`Modem`] encodes that rule in the type system. GNSS and
//! cellular are only reachable from [`state::Idle`], so a program that tries
//! to attach to the network while GNSS is running does not compile
//! (`E0599`: no such method):
//!
//! ```compile_fail,E0599
//! use sim7080g::Modem;
//!
//! let gnss = Modem::new(()).power_on().start_gnss();
//! let _ = gnss.attach_cellular(); // no such method on Modem<_, GnssActive>
//! ```
//!
//! The legal path goes back through `Idle`:
//!
//! ```
//! use sim7080g::{Modem, state::StateKind};
//!
//! let idle = Modem::new(()).power_on().start_gnss().stop_gnss();
//! let cellular = idle.attach_cellular();
//! assert_eq!(cellular.state(), StateKind::CellularActive);
//! ```
//!
//! **Milestone 0 scope:** transitions only update the typestate. The AT
//! command layer (PWRKEY sequencing, `AT+CGNSPWR`, `AT+CNACT`, `AT+SH*`)
//! arrives in M2, at which point transitions become async and fallible.

#![no_std]

pub mod error;
pub mod http;
mod modem;
pub mod state;

pub use error::ModemError;
pub use http::{HttpMethod, MAX_HTTP_BODY_BYTES, SAFE_BATCH_BODY_BYTES};
pub use modem::Modem;
