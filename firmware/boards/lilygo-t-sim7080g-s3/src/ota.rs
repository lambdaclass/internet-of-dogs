//! Dual-slot over-the-air updates with automatic rollback (milestone 6).
//!
//! The engine is portable (`storage::ota`); this module wires it to the
//! board: the `otadata`, `app0` and `app1` partitions ([`flash::locate`]),
//! the slot the bootloader booted, the modem download and the watchdogs.
//!
//! # Boot verification gate ([`OtaBootGate`])
//!
//! 1. [`OtaBootGate::inspect`], right after the flash is mounted, reads
//!    `otadata` and logs the running slot, its sequence and state, and the
//!    fallback.
//! 2. A running image the bootloader marked `PendingVerify` (or still
//!    `New`) forces a full boot, even on a provisioned deep-sleep wake: the
//!    self-tests and the wake-cycle dry run are its health gates
//!    ([`OtaBootGate::awaiting_verification`]).
//! 3. After them, [`OtaBootGate::confirm`] runs
//!    `OtaDataStore::confirm_boot`: if every self-test passed, the PMU came
//!    up and the stores mounted, the image is marked `Valid` (`OTA: image
//!    on appX verified and marked Valid`); otherwise it is marked `Invalid`
//!    and the chip resets into the previous image. An image that hangs or
//!    crashes before the gate is never confirmed: the phase watchdog (or
//!    the panic handler) resets the chip, and the bootloader turns the
//!    unconfirmed `PendingVerify` entry into `Aborted` and boots the
//!    previous image.
//!
//! Feature `bench-ota-rollback-test` fails the gate on purpose: the running
//! image is marked `Invalid` (whatever its state) and the chip resets into
//! the other slot, if `otadata` holds a bootable entry for it.
//!
//! # Installing an update ([`apply_ota_from_modem`])
//!
//! Refused while the running image is still awaiting verification
//! (`OtaDataStore::check_update_allowed`): the slot an update overwrites
//! then holds the image a rollback boots. Otherwise the image is
//! downloaded with `ModemSession::http_get_stream` straight
//! into an [`OtaWriter`] on the slot that is not running ([`OtaSink`],
//! which feeds the phase watchdog per 512-byte block), checked against its
//! SHA-256 on the stream and again on a full read-back from flash, and only
//! then activated with `OtaDataStore::select_next_slot` (which rewrites the
//! inactive `otadata` copy only). The next reset boots it, pending
//! verification.
//!
//! The backend has no firmware endpoint yet, so no production path calls
//! it: the on-target self-test (`self_test::session_http_get`) runs it over
//! the simulated modem and RAM flash.

use core::fmt;
use core::ops::Range;

use embassy_time::{Duration, Timer};
use embedded_storage_async::nor_flash::NorFlash;
use esp_hal::rtc_cntl::Rwdt;
use log::{error, info, warn};
use sim7080g::{DownloadSink, ModemControl, ModemSession, SessionError, Transport};
use storage::ota::{
    BootVerdict, OTADATA_LEN, OtaDataStore, OtaError, OtaSlot, OtaStatus, OtaWriter,
};
use storage::sha256::DIGEST_LEN;

use crate::flash::{OtaPartitions, PartitionFlash, SharedFlash};
use crate::watchdog::Watchdogs;

/// Length of the firmware line shown in the banner and the console.
const FIRMWARE_INFO_LEN: usize = 160;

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

    /// The gate (see the module docs): confirms the running image if
    /// `healthy`, or rolls it back and resets. With
    /// `bench-ota-rollback-test`, always rolls back if it can.
    pub async fn confirm(
        &self,
        flash: &SharedFlash<'_>,
        watchdogs: &Watchdogs,
        healthy: bool,
        ceiling: &mut Rwdt,
    ) {
        let mut store = match otadata_store(flash, &self.partitions, watchdogs) {
            Ok(store) => store,
            Err(error) => {
                error!("OTA: otadata unusable ({error}); gate skipped");
                return;
            }
        };
        let running = self.running;
        if cfg!(feature = "bench-ota-rollback-test") {
            warn!("bench-ota-rollback-test: failing the OTA health gate on purpose");
            match store.mark_current_invalid_and_rollback(running).await {
                Ok(target) => {
                    error!("OTA: image on {running} marked Invalid; rolling back to {target}");
                    reset(watchdogs, ceiling).await;
                }
                Err(error) => warn!("bench-ota-rollback-test: no rollback possible ({error})"),
            }
            return;
        }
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
async fn reset(watchdogs: &Watchdogs, ceiling: &mut Rwdt) -> ! {
    Timer::after(Duration::from_millis(100)).await;
    watchdogs.disable_before_reset(ceiling);
    esp_hal::system::software_reset()
}

/// A short, fixed-capacity text line (truncated if longer).
pub struct FirmwareInfo {
    buf: [u8; FIRMWARE_INFO_LEN],
    len: usize,
}

impl FirmwareInfo {
    /// An empty line.
    pub const fn new() -> Self {
        Self {
            buf: [0; FIRMWARE_INFO_LEN],
            len: 0,
        }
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

    /// The text (ASCII: every writer is).
    pub fn as_str(&self) -> &str {
        self.buf
            .get(..self.len)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or("")
    }
}

impl fmt::Write for FirmwareInfo {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for &byte in text.as_bytes() {
            let Some(slot) = self.buf.get_mut(self.len) else {
                break;
            };
            // Keep it ASCII so a truncation never splits a character.
            *slot = if byte.is_ascii() { byte } else { b'?' };
            self.len += 1;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Installing an update
// ---------------------------------------------------------------------------

/// Where [`apply_ota_from_modem`] installs: the inactive slot's flash and
/// range, the `otadata` store, and the slot running now.
pub struct OtaTarget<A, D> {
    /// Flash holding the slot that is **not** running.
    pub app_flash: A,
    /// The inactive slot's range in `app_flash`.
    pub app_range: Range<u32>,
    /// The `otadata` partition.
    pub otadata: OtaDataStore<D>,
    /// The slot the collar runs from (never written).
    pub running: OtaSlot,
}

/// A verified, activated image: the next reset boots it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtaInstalled {
    /// The slot written and activated.
    pub slot: OtaSlot,
    /// Image length, bytes.
    pub len: u32,
    /// Its new `ota_seq`.
    pub seq: u32,
}

/// Why [`apply_ota_from_modem`] installed nothing (`otadata` untouched).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OtaApplyError {
    /// The download failed (the modem is back to `Idle` or parked off).
    Session(SessionError),
    /// The backend answered something other than `200`.
    Status(u16),
    /// The body ended early.
    Incomplete {
        /// Bytes received.
        got: usize,
        /// Bytes announced.
        of: u32,
    },
    /// The image was refused or failed its verification.
    Ota(OtaError),
}

impl fmt::Display for OtaApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session(error) => write!(f, "download failed: {error}"),
            Self::Status(status) => write!(f, "backend answered HTTP {status}"),
            Self::Incomplete { got, of } => write!(f, "download ended at {got} of {of} B"),
            Self::Ota(error) => write!(f, "{error}"),
        }
    }
}

/// The download sink: every block straight into the writer, feeding the
/// phase watchdog per block. A writer error stops the download and is
/// kept.
struct OtaSink<'w, 'g, F> {
    writer: &'w mut OtaWriter<F>,
    watchdogs: &'g Watchdogs,
    error: Option<OtaError>,
}

impl<F: NorFlash> DownloadSink for OtaSink<'_, '_, F> {
    fn begin(&mut self, status: u16, content_length: usize) -> usize {
        if status == 200 { content_length } else { 0 }
    }

    async fn write_block(&mut self, block: &[u8]) -> bool {
        self.watchdogs.feed();
        match self.writer.write_chunk(block).await {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }
}

/// Downloads `path` into the slot that is not running, verifies it (stream
/// and read-back SHA-256 against `expected_sha256`) and activates it (see
/// the module docs). Refused before any download while the running image
/// is unconfirmed (`OtaError::RunningUnconfirmed`). Nothing is activated
/// unless every check passed.
///
/// # Errors
///
/// See [`OtaApplyError`].
pub async fn apply_ota_from_modem<T, C, A, D>(
    session: &ModemSession<'_, T, C>,
    path: &str,
    expected_sha256: &[u8; DIGEST_LEN],
    target: OtaTarget<A, D>,
    watchdogs: &Watchdogs,
) -> Result<OtaInstalled, OtaApplyError>
where
    T: Transport,
    C: ModemControl,
    A: NorFlash,
    D: NorFlash,
{
    let OtaTarget {
        app_flash,
        app_range,
        mut otadata,
        running,
    } = target;
    let slot = running.other();
    let mut writer =
        OtaWriter::new(app_flash, app_range, running, slot).map_err(OtaApplyError::Ota)?;
    // `slot` holds the rollback image until the running one is confirmed.
    otadata
        .check_update_allowed(running)
        .await
        .map_err(OtaApplyError::Ota)?;
    let capacity = usize::try_from(writer.capacity()).unwrap_or(usize::MAX);
    info!("OTA: downloading {path} into {slot} (up to {capacity} B)");
    let mut sink = OtaSink {
        writer: &mut writer,
        watchdogs,
        error: None,
    };
    let response = session.http_get_stream(path, capacity, &mut sink).await;
    if let Some(error) = sink.error {
        return Err(OtaApplyError::Ota(error));
    }
    let response = response.map_err(OtaApplyError::Session)?;
    if response.status != 200 {
        return Err(OtaApplyError::Status(response.status));
    }
    if usize::try_from(response.content_length).ok() != Some(response.body_len) {
        return Err(OtaApplyError::Incomplete {
            got: response.body_len,
            of: response.content_length,
        });
    }
    watchdogs.feed();
    let image = writer
        .finish_and_verify(expected_sha256)
        .await
        .map_err(OtaApplyError::Ota)?;
    watchdogs.feed();
    let seq = otadata
        .select_next_slot(slot)
        .await
        .map_err(OtaApplyError::Ota)?;
    info!(
        "OTA: {} B verified (stream and read-back SHA-256) in {slot}, activated as seq {seq}",
        image.len
    );
    Ok(OtaInstalled {
        slot,
        len: image.len,
        seq,
    })
}
