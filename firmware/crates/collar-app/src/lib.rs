//! The collar application, without its board.
//!
//! Everything the firmware does that needs no `esp-hal` type lives here, so
//! the host runs the very code the collar runs. The board crate
//! (`boards/lilygo-t-sim7080g-s3`) supplies the peripherals through small
//! traits; `host-sim` and this crate's tests supply simulated ones.
//!
//! | Module           | What it decides                                          | What the platform supplies                 |
//! | ---------------- | -------------------------------------------------------- | ------------------------------------------ |
//! | [`provisioning`] | flash record, then build-time credentials, then none     | [`provisioning::BuildTimeEnv`]             |
//! | [`rtc_image`]    | boot, panic and sleep bookkeeping across resets          | [`rtc_image::RtcImages`]                   |
//! | [`ca_sync`]      | whether the modem needs the stored CA certificate        | a `ModemSession` and a `ConfigStore`       |
//! | [`wake`]         | one provisioned wake: CA sync, the warm Live chain, off  | [`wake::WakePlatform`]                     |
//! | [`ota`]          | download, verify and activate an update                  | [`ota::OtaSink`] ([`ota::OtaInstaller`])   |
//! | [`self_test`]    | the checks an OTA image must pass before it is confirmed | [`Progress`]                               |
//! | [`wifi_scan`]    | what may be kept and logged of a Wi-Fi scan              | the access points its radio heard          |
//!
//! Feature `self-test` adds the self-tests that run the drivers over their
//! simulators. The fleet image leaves it off.

#![no_std]
#![allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]

pub mod ca_sync;
pub mod ota;
pub mod provisioning;
pub mod rtc_image;
pub mod self_test;
pub mod wake;
pub mod wifi_scan;

/// Proof of progress: on the board, feeds the phase watchdog.
///
/// Takes `&self`, so it can be shared with the code whose progress it
/// proves. Whatever only an attended or top-level caller may do (feeding the
/// wake ceiling) is not reachable from here.
pub trait Progress {
    /// The firmware got this far.
    fn feed(&self);
}

/// No watchdog to feed (host tests).
impl Progress for () {
    fn feed(&self) {}
}

impl<P: Progress + ?Sized> Progress for &P {
    fn feed(&self) {
        (**self).feed();
    }
}
