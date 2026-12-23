//! Self-tests: the portable code, checked on the machine that runs it.
//!
//! Each test is a plain function returning what it measured or the first
//! expectation that failed. The host runs every one of them as a `#[test]`
//! (`tests/self_test.rs`); the collar runs them at boot through [`run`], so
//! the real toolchain's output is exercised on the real CPU, and an OTA
//! image awaiting verification is confirmed only if they pass.
//!
//! - [`pure`]: codecs, clock arithmetic, parsers. Always compiled, takes
//!   milliseconds, links nothing the firmware does not already use.
//! - `simulated` (feature `self-test`): the drivers, the wake cycle, the
//!   provisioning console and the OTA lifecycle over the in-memory modem,
//!   PMU and flash. It links every simulator into the image, so only bench
//!   and qualification builds enable it.
//!
//! No self-test touches real hardware: no modem pin, no PMU register, no SPI
//! flash, no RTC memory.

pub mod pure;
#[cfg(feature = "self-test")]
pub mod simulated;

use core::fmt;

use log::{error, info};

use crate::Progress;

/// Runs self-tests one after another: logs each result, proves progress in
/// between and remembers whether every one passed.
pub struct Runner<'a, P> {
    progress: &'a P,
    all_passed: bool,
}

impl<'a, P: Progress> Runner<'a, P> {
    /// A runner with nothing failed yet.
    pub const fn new(progress: &'a P) -> Self {
        Self {
            progress,
            all_passed: true,
        }
    }

    /// Records the result of the self-test `name`.
    pub fn check(&mut self, name: &str, result: Result<(), &'static str>) {
        match result {
            Ok(()) => info!("{name} self-test: ok"),
            Err(reason) => self.fail(name, reason),
        }
        self.progress.feed();
    }

    /// As [`Self::check`], for a self-test that reports what it measured.
    pub fn check_with(&mut self, name: &str, result: Result<impl fmt::Display, &'static str>) {
        match result {
            Ok(detail) => info!("{name} self-test: ok ({detail})"),
            Err(reason) => self.fail(name, reason),
        }
        self.progress.feed();
    }

    fn fail(&mut self, name: &str, reason: &str) {
        error!("{name} self-test: {reason}");
        self.all_passed = false;
    }

    /// Whether every self-test so far passed.
    #[must_use]
    pub const fn all_passed(&self) -> bool {
        self.all_passed
    }
}

/// Runs and logs every self-test this build has. Returns whether all of them
/// passed (an OTA image awaiting verification is confirmed only then).
pub async fn run(progress: &impl Progress) -> bool {
    let mut runner = Runner::new(progress);
    pure::run(&mut runner);
    #[cfg(feature = "self-test")]
    simulated::run(&mut runner).await;
    let scope = if cfg!(feature = "self-test") {
        "pure and simulated"
    } else {
        "pure only"
    };
    if runner.all_passed() {
        info!("self-tests ({scope}): all passed");
    } else {
        error!("self-tests ({scope}): at least one FAILED");
    }
    runner.all_passed()
}
