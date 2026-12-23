//! Dual-slot over-the-air updates with automatic rollback (milestone 6).
//!
//! The engine is portable (`storage::ota`); this module wires its boot side
//! to the board: the `otadata`, `app0` and `app1` partitions
//! ([`crate::flash::locate`]), the slot the bootloader booted and the
//! watchdogs.
//!
//! # Boot verification gate ([`OtaBootGate`])
//!
//! 1. [`OtaBootGate::inspect`], right after the flash is mounted, reads
//!    `otadata` and logs the running slot, its sequence and state, and the
//!    fallback.
//! 2. A running image the bootloader marked `PendingVerify` (or still
//!    `New`) forces a full boot, even on a provisioned deep-sleep wake: the
//!    self-tests are among its health gates
//!    ([`OtaBootGate::awaiting_verification`]).
//! 3. After them, [`OtaBootGate::confirm`] runs
//!    `OtaDataStore::confirm_boot`: if every self-test passed, the PMU came
//!    up and the stores mounted ([`BootHealth`]), the image is marked
//!    `Valid` (`OTA: image on appX verified and marked Valid`); otherwise it
//!    is marked `Invalid` and the chip resets into the previous image. An
//!    image that hangs or
//!    crashes before the gate is never confirmed: the phase watchdog (or
//!    the panic handler) resets the chip, and the bootloader turns the
//!    unconfirmed `PendingVerify` entry into `Aborted` and boots the
//!    previous image.
//!
//! Without feature `self-test` (the fleet image) the self-tests are the pure
//! ones alone (`collar_app::self_test`): the gate then proves that this
//! toolchain's code computes right, that the PMU answers and takes its
//! configuration, and that the flash stores mount. It does not run the
//! drivers or a wake cycle over their simulators first.
//!
//! Feature `bench-ota-rollback-test` fails the gate on purpose
//! (`bench::fail_ota_gate`): the running image is marked `Invalid`
//! (whatever its state) and the chip resets into the other slot, if
//! `otadata` holds a bootable entry for it.
//!
//! Installing an update is portable: `collar_app::ota`.

use core::fmt;

use arrayvec::ArrayString;
use embassy_time::{Duration, Timer};
use esp_hal::rtc_cntl::Rwdt;
use log::{error, info, warn};
use storage::ota::{BootVerdict, OTADATA_LEN, OtaDataStore, OtaError, OtaSlot, OtaStatus};

use crate::flash::{OtaPartitions, PartitionFlash, SharedFlash};
use crate::watchdog::Watchdogs;

/// Length of the firmware line shown in the banner and the console.
const FIRMWARE_INFO_LEN: usize = 160;

/// What a new image must show before it is confirmed.
pub struct BootHealth {
    /// Every self-test this build has passed.
    pub self_tests: bool,
    /// The PMU answered and took its configuration.
    pub pmu_ready: bool,
    /// The configuration and telemetry stores mounted.
    pub stores_mounted: bool,
}

impl BootHealth {
    const fn all_ok(&self) -> bool {
        self.self_tests && self.pmu_ready && self.stores_mounted
    }
}

/// The running image's place in the OTA scheme (see the module docs).
pub struct OtaBootGate {
    partitions: OtaPartitions,
    running: OtaSlot,
    status: OtaStatus,
}

impl OtaBootGate {
    /// Reads `otadata` (nothing is written) and logs what it selects.
    /// `None` (logged) if the booted slot is unknown or `otadata` cannot be
    /// read: the gate is then skipped.
    pub async fn inspect(
        flash: &SharedFlash<'_>,
        partitions: OtaPartitions,
        watchdogs: &Watchdogs,
    ) -> Option<Self> {
        let Some(running) = partitions.booted else {
            warn!("OTA: the running image is in neither app0 nor app1; boot gate disabled");
            return None;
        };
        let status = match otadata_store(flash, &partitions, watchdogs) {
            Ok(mut store) => store.inspect().await,
            Err(error) => Err(error),
        };
        let status = match status {
            Ok(status) => status,
            Err(error) => {
                error!("OTA: otadata unreadable ({error}); boot gate disabled");
                return None;
            }
        };
        info!("OTA: running {running}; otadata: {status}");
        if status.boot_slot() != running {
            warn!(
                "OTA: otadata selects {}, but {running} is running (the bootloader fell back)",
                status.boot_slot()
            );
        }
        Some(Self {
            partitions,
            running,
            status,
        })
    }

    /// The running image is selected by `otadata` and has not confirmed
    /// itself yet (`New` or `PendingVerify`): this boot must run the
    /// health gates.
    pub fn awaiting_verification(&self) -> bool {
        self.status
            .active()
            .is_some_and(|entry| entry.slot() == self.running && entry.needs_verification())
    }

    /// The firmware line for the banner and the console `status`.
    pub fn firmware_info(&self) -> FirmwareInfo {
        let mut info = FirmwareInfo::new();
        let _ = fmt::Write::write_fmt(
            &mut info,
            format_args!(
                "v{} on {}; otadata: {}",
                env!("CARGO_PKG_VERSION"),
                self.running,
                self.status
            ),
        );
        info
    }

    /// The slot this image runs from.
    pub const fn running(&self) -> OtaSlot {
        self.running
    }

    /// The `otadata` store, to change what the next reset boots. `None`
    /// (logged) if the partition is unusable.
    pub fn store<'f, 'd>(
        &self,
        flash: &'f SharedFlash<'d>,
        watchdogs: &'f Watchdogs,
    ) -> Option<OtaDataStore<PartitionFlash<'f, 'd>>> {
        otadata_store(flash, &self.partitions, watchdogs)
            .inspect_err(|error| error!("OTA: otadata unusable ({error}); gate skipped"))
            .ok()
    }

    /// The gate (see the module docs): confirms the running image if it is
    /// healthy, or rolls it back and resets.
    pub async fn confirm(
        &self,
        flash: &SharedFlash<'_>,
        watchdogs: &Watchdogs,
        health: &BootHealth,
        ceiling: &mut Rwdt,
    ) {
        let healthy = health.all_ok();
        if self.awaiting_verification() && !healthy {
            error!(
                "OTA: health gates failed (self-tests ok={}, PMU ready={}, stores mounted={})",
                health.self_tests, health.pmu_ready, health.stores_mounted
            );
        }
        let Some(mut store) = self.store(flash, watchdogs) else {
            return;
        };
        let running = self.running();
        match store.confirm_boot(running, healthy).await {
            Ok(BootVerdict::NothingPending) => {}
            Ok(BootVerdict::MarkedValid) => {
                info!("OTA: image on {running} verified and marked Valid");
            }
            Ok(BootVerdict::RolledBack(target)) => {
                error!(
                    "OTA: image on {running} failed its health gates; marked Invalid, rolling \
                     back to {target}"
                );
                reset(watchdogs, ceiling).await;
            }
            Err(error) if healthy => error!(
                "OTA: marking {running} Valid failed ({error}); the bootloader rolls it back on \
                 the next reset"
            ),
            Err(error) => error!(
                "OTA: {running} failed its health gates, but cannot be rolled back ({error}); \
                 carrying on"
            ),
        }
    }
}

/// The `otadata` store over its partition.
fn otadata_store<'f, 'd>(
    flash: &'f SharedFlash<'d>,
    partitions: &OtaPartitions,
    watchdogs: &'f Watchdogs,
) -> Result<OtaDataStore<PartitionFlash<'f, 'd>>, OtaError> {
    OtaDataStore::new(
        PartitionFlash::new(flash, partitions.otadata, watchdogs),
        0..OTADATA_LEN,
    )
}

/// An intentional reset into the other image: the watchdogs are disabled
/// first and the log gets a moment to drain.
pub async fn reset(watchdogs: &Watchdogs, ceiling: &mut Rwdt) -> ! {
    Timer::after(Duration::from_millis(100)).await;
    watchdogs.disable_before_reset(ceiling);
    esp_hal::system::software_reset()
}

/// A short, fixed-capacity text line, truncated if longer (an
/// [`ArrayString`] alone would drop the whole piece that does not fit).
pub struct FirmwareInfo(ArrayString<FIRMWARE_INFO_LEN>);

impl FirmwareInfo {
    /// An empty line.
    pub const fn new() -> Self {
        Self(ArrayString::new_const())
    }

    /// The line without OTA information (no usable OTA partitions).
    pub fn without_ota() -> Self {
        let mut info = Self::new();
        let _ = fmt::Write::write_fmt(
            &mut info,
            format_args!(
                "v{}; OTA unavailable (no usable otadata/app0/app1)",
                env!("CARGO_PKG_VERSION")
            ),
        );
        info
    }

    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Write for FirmwareInfo {
    /// Keeps what fits and drops the rest; never fails.
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            // One ASCII character per byte, so the cut is at a byte count.
            let char = if byte.is_ascii() { byte.into() } else { '?' };
            if self.0.try_push(char).is_err() {
                break;
            }
        }
        Ok(())
    }
}
