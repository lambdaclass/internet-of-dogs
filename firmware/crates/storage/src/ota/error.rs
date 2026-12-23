//! Why an OTA operation failed.

use core::fmt;

use embedded_storage_async::nor_flash::{NorFlashError, NorFlashErrorKind};

use super::{ESP_IMAGE_MAGIC, OtaSlot};

/// Which SHA-256 comparison failed in
/// [`OtaWriter::finish_and_verify`](super::OtaWriter::finish_and_verify).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DigestCheck {
    /// The bytes received differ from the expected image.
    Stream,
    /// The bytes read back from flash differ from the expected image.
    Readback,
}

/// Why an OTA operation failed. Nothing was activated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OtaError {
    /// The flash driver failed.
    Flash(NorFlashErrorKind),
    /// The flash range or geometry is unusable: `otadata` must be exactly
    /// two 4 KiB sectors; an app slot must be non-empty, erase-aligned and
    /// inside the device; [`OTA_WRITE_BLOCK`](super::OTA_WRITE_BLOCK) must be
    /// a multiple of the write size and divide the erase size.
    InvalidRegion,
    /// The update targets the slot the collar is running from. Checked
    /// before any flash access.
    TargetIsRunning(OtaSlot),
    /// The running image has not confirmed itself yet (`New` or
    /// `PendingVerify`): the other slot still holds the image a rollback
    /// boots, so no update may overwrite it
    /// ([`OtaDataStore::check_update_allowed`](super::OtaDataStore::check_update_allowed);
    /// ESP-IDF's `esp_ota_begin` refuses the same with
    /// `ESP_ERR_OTA_ROLLBACK_INVALID_STATE`).
    RunningUnconfirmed(OtaSlot),
    /// The image does not start with [`ESP_IMAGE_MAGIC`] (the first byte
    /// received).
    BadImageMagic(u8),
    /// The image does not fit the slot.
    ImageTooLarge {
        /// Slot capacity, bytes.
        capacity: u32,
    },
    /// [`OtaWriter::finish_and_verify`](super::OtaWriter::finish_and_verify)
    /// without a single byte written.
    EmptyImage,
    /// The SHA-256 does not match the expected digest.
    DigestMismatch(DigestCheck),
    /// The writer failed earlier (or was already finished); start over.
    WriterFailed,
    /// No slot to roll back to: the other `otadata` copy does not hold a
    /// bootable entry for the other slot (and the bootloader's `app0`
    /// fallback would boot the running image again).
    NoRollbackTarget,
    /// The `otadata` entry the bootloader selects is not the running slot
    /// (the bootloader fell back to another image), so it is left alone.
    SlotMismatch {
        /// The slot `otadata` selects.
        selected: OtaSlot,
        /// The slot the collar runs from.
        running: OtaSlot,
    },
    /// No higher `ota_seq` is available (`0xFFFF_FFFF` is reserved).
    SequenceExhausted,
}

impl fmt::Display for OtaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Flash(kind) => write!(f, "flash error: {kind:?}"),
            Self::InvalidRegion => f.write_str("unusable flash region or geometry"),
            Self::TargetIsRunning(slot) => write!(f, "refusing to overwrite the running {slot}"),
            Self::RunningUnconfirmed(slot) => write!(
                f,
                "the running {slot} is not confirmed yet; refusing to overwrite the rollback image"
            ),
            Self::BadImageMagic(byte) => write!(
                f,
                "not an ESP app image (first byte {byte:#04x}, expected {ESP_IMAGE_MAGIC:#04x})"
            ),
            Self::ImageTooLarge { capacity } => {
                write!(f, "image larger than the {capacity}-byte slot")
            }
            Self::EmptyImage => f.write_str("empty image"),
            Self::DigestMismatch(DigestCheck::Stream) => {
                f.write_str("SHA-256 of the downloaded image does not match")
            }
            Self::DigestMismatch(DigestCheck::Readback) => {
                f.write_str("SHA-256 of the image read back from flash does not match")
            }
            Self::WriterFailed => f.write_str("the OTA writer already failed or finished"),
            Self::NoRollbackTarget => f.write_str("no bootable previous image to roll back to"),
            Self::SlotMismatch { selected, running } => write!(
                f,
                "otadata selects {selected}, but the collar runs from {running}"
            ),
            Self::SequenceExhausted => f.write_str("OTA sequence numbers exhausted"),
        }
    }
}

impl core::error::Error for OtaError {}

pub(super) fn flash_error<E: NorFlashError>(error: E) -> OtaError {
    OtaError::Flash(error.kind())
}
