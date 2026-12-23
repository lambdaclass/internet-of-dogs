//! Installing an over-the-air update.
//!
//! [`apply_ota_from_modem`] is the whole flow, over any [`OtaSink`]:
//!
//! 1. [`OtaSink::prepare`]: refused while the running image is still
//!    awaiting verification (`OtaDataStore::check_update_allowed`), because
//!    the slot an update overwrites then holds the image a rollback boots.
//!    Nothing is downloaded.
//! 2. The image is downloaded with `ModemSession::http_get_stream`, every
//!    block straight into [`OtaSink::write_block`].
//! 3. The HTTP status and the length are checked.
//! 4. [`OtaSink::verify`]: the SHA-256 of the stream, and again of a full
//!    read-back from flash.
//! 5. [`OtaSink::activate`]: only then does the next reset boot it, pending
//!    verification.
//!
//! [`OtaInstaller`] is the sink over a real slot: a `storage::ota`
//! [`OtaWriter`] and [`OtaDataStore`], on whatever flash the caller has. Its
//! constructor refuses the running slot before any flash access. It proves
//! progress ([`Progress`]) per block, before the read-back and before the
//! activation.
//!
//! The backend has no firmware endpoint yet, so no production path calls
//! this: the self-test (`self_test::simulated::session_http_get`) and
//! `host-sim` run it over the simulated modem and RAM flash.

use core::fmt;
use core::ops::Range;

use embedded_storage_async::nor_flash::NorFlash;
use log::info;
use sim7080g::{DownloadSink, ModemControl, ModemSession, SessionError, Transport};
use storage::ota::{OtaDataStore, OtaError, OtaSlot, OtaWriter, OtaWrittenImage};
use storage::sha256::DIGEST_LEN;

use crate::Progress;

/// Where [`apply_ota_from_modem`] installs an image: one app slot that is
/// not running, and the record that activates it.
pub trait OtaSink {
    /// The slot written.
    fn slot(&self) -> OtaSlot;

    /// Checks that an update may overwrite the slot now. Returns its
    /// capacity, bytes.
    ///
    /// # Errors
    ///
    /// [`OtaError::RunningUnconfirmed`], or the flash error.
    async fn prepare(&mut self) -> Result<u32, OtaError>;

    /// Appends one block of the image.
    ///
    /// # Errors
    ///
    /// The image is refused, or the flash failed. The download stops.
    async fn write_block(&mut self, block: &[u8]) -> Result<(), OtaError>;

    /// Checks the whole image against `expected_sha256`, as received and as
    /// read back from flash.
    ///
    /// # Errors
    ///
    /// The slot must not be activated.
    async fn verify(
        &mut self,
        expected_sha256: &[u8; DIGEST_LEN],
    ) -> Result<OtaWrittenImage, OtaError>;

    /// Makes the next reset boot the slot. Returns its `ota_seq`.
    ///
    /// # Errors
    ///
    /// The flash error; the running image stays selected.
    async fn activate(&mut self) -> Result<u32, OtaError>;
}

/// What an [`OtaInstaller`] writes: the inactive slot's flash and range, the
/// `otadata` store, and the slot running now.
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

/// The [`OtaSink`] over a dual-slot flash (see the module docs).
pub struct OtaInstaller<A, D, P> {
    writer: OtaWriter<A>,
    otadata: OtaDataStore<D>,
    running: OtaSlot,
    progress: P,
}

impl<A: NorFlash, D: NorFlash, P: Progress> OtaInstaller<A, D, P> {
    /// An installer for the slot `target.running` is not. No flash access.
    ///
    /// # Errors
    ///
    /// As [`OtaWriter::new`].
    pub fn new(target: OtaTarget<A, D>, progress: P) -> Result<Self, OtaError> {
        let OtaTarget {
            app_flash,
            app_range,
            otadata,
            running,
        } = target;
        Ok(Self {
            writer: OtaWriter::new(app_flash, app_range, running, running.other())?,
            otadata,
            running,
            progress,
        })
    }

    /// The app flash, to inject faults between two steps of an install.
    pub const fn app_flash_mut(&mut self) -> &mut A {
        self.writer.flash_mut()
    }
}

impl<A: NorFlash, D: NorFlash, P: Progress> OtaSink for OtaInstaller<A, D, P> {
    fn slot(&self) -> OtaSlot {
        self.running.other()
    }

    async fn prepare(&mut self) -> Result<u32, OtaError> {
        self.otadata.check_update_allowed(self.running).await?;
        Ok(self.writer.capacity())
    }

    async fn write_block(&mut self, block: &[u8]) -> Result<(), OtaError> {
        self.progress.feed();
        self.writer.write_chunk(block).await
    }

    async fn verify(
        &mut self,
        expected_sha256: &[u8; DIGEST_LEN],
    ) -> Result<OtaWrittenImage, OtaError> {
        self.progress.feed();
        self.writer.finish_and_verify(expected_sha256).await
    }

    async fn activate(&mut self) -> Result<u32, OtaError> {
        self.progress.feed();
        self.otadata.select_next_slot(self.running.other()).await
    }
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

/// The modem's side of the download: every block of a `200` answer straight
/// into the sink. A sink error stops the download and is kept.
struct Download<'s, S> {
    sink: &'s mut S,
    error: Option<OtaError>,
}

impl<S: OtaSink> DownloadSink for Download<'_, S> {
    fn begin(&mut self, status: u16, content_length: usize) -> usize {
        if status == 200 { content_length } else { 0 }
    }

    async fn write_block(&mut self, block: &[u8]) -> bool {
        match self.sink.write_block(block).await {
            Ok(()) => true,
            Err(error) => {
                self.error = Some(error);
                false
            }
        }
    }
}

/// Downloads `path` into `sink`, verifies it (stream and read-back SHA-256
/// against `expected_sha256`) and activates it (see the module docs).
/// Nothing is activated unless every check passed.
///
/// # Errors
///
/// See [`OtaApplyError`].
pub async fn apply_ota_from_modem<T, C, S>(
    session: &ModemSession<'_, T, C>,
    path: &str,
    expected_sha256: &[u8; DIGEST_LEN],
    sink: &mut S,
) -> Result<OtaInstalled, OtaApplyError>
where
    T: Transport,
    C: ModemControl,
    S: OtaSink,
{
    let slot = sink.slot();
    let capacity = sink.prepare().await.map_err(OtaApplyError::Ota)?;
    let capacity = usize::try_from(capacity).unwrap_or(usize::MAX);
    info!("OTA: downloading {path} into {slot} (up to {capacity} B)");
    let mut download = Download {
        sink: &mut *sink,
        error: None,
    };
    let response = session.http_get_stream(path, capacity, &mut download).await;
    if let Some(error) = download.error {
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
    let image = sink
        .verify(expected_sha256)
        .await
        .map_err(OtaApplyError::Ota)?;
    let seq = sink.activate().await.map_err(OtaApplyError::Ota)?;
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
