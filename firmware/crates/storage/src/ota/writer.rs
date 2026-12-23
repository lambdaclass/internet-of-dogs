//! The image writer: streams a new image into the inactive app slot and
//! verifies it.

use core::ops::Range;

use embedded_storage_async::nor_flash::NorFlash;

use super::error::flash_error;
use super::{DigestCheck, OtaError, OtaSlot};
use crate::AlignedBuf;
use crate::sha256::{DIGEST_LEN, Sha256};

/// First byte of every ESP32-family app image (`esp_image_header_t::magic`).
pub const ESP_IMAGE_MAGIC: u8 = 0xE9;

/// Bytes [`OtaWriter`] programs per flash write (one NOR page).
pub const OTA_WRITE_BLOCK: usize = 256;

/// Bytes [`OtaWriter::finish_and_verify`] reads back per flash read.
pub const OTA_READBACK_CHUNK: usize = 256;

/// A verified image in the inactive slot ([`OtaWriter::finish_and_verify`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OtaWrittenImage {
    /// The slot written.
    pub slot: OtaSlot,
    /// Image length, bytes.
    pub len: u32,
    /// Its SHA-256 (verified on the stream and on the flash read-back).
    pub sha256: [u8; DIGEST_LEN],
}

/// Streams an image into the inactive app slot (see the module docs).
#[derive(Debug)]
pub struct OtaWriter<F> {
    flash: F,
    range: Range<u32>,
    target: OtaSlot,
    block: AlignedBuf<OTA_WRITE_BLOCK>,
    block_len: usize,
    /// Image bytes received.
    received: u32,
    /// Bytes programmed from the slot start.
    programmed: u32,
    /// Bytes erased from the slot start.
    erased: u32,
    hasher: Sha256,
    /// Set by a failure (and by a successful finish): no further writes.
    closed: bool,
}

impl<F: NorFlash> OtaWriter<F> {
    /// A writer for slot `target` occupying `range` of `flash`, while the
    /// collar runs from `running`. Touches no flash.
    ///
    /// # Errors
    ///
    /// [`OtaError::TargetIsRunning`] if `target == running` (checked
    /// first); [`OtaError::InvalidRegion`] for an empty, misaligned or
    /// out-of-device range or an unsupported geometry.
    pub fn new(
        flash: F,
        range: Range<u32>,
        running: OtaSlot,
        target: OtaSlot,
    ) -> Result<Self, OtaError> {
        if target == running {
            return Err(OtaError::TargetIsRunning(running));
        }
        let erase = u32::try_from(F::ERASE_SIZE).map_err(|_| OtaError::InvalidRegion)?;
        let end = usize::try_from(range.end).map_err(|_| OtaError::InvalidRegion)?;
        let geometry_ok = erase > 0
            && F::WRITE_SIZE > 0
            && OTA_WRITE_BLOCK.is_multiple_of(F::WRITE_SIZE)
            && F::ERASE_SIZE.is_multiple_of(OTA_WRITE_BLOCK)
            && F::READ_SIZE > 0
            && OTA_READBACK_CHUNK.is_multiple_of(F::READ_SIZE);
        let range_ok = range.start < range.end
            && range.start.is_multiple_of(erase)
            && range.end.is_multiple_of(erase)
            && end <= flash.capacity();
        if !(geometry_ok && range_ok) {
            return Err(OtaError::InvalidRegion);
        }
        Ok(Self {
            flash,
            range,
            target,
            block: AlignedBuf::new(),
            block_len: 0,
            received: 0,
            programmed: 0,
            erased: 0,
            hasher: Sha256::new(),
            closed: false,
        })
    }

    /// The slot being written.
    #[must_use]
    pub const fn target(&self) -> OtaSlot {
        self.target
    }

    /// Image bytes accepted so far.
    #[must_use]
    pub const fn received(&self) -> u32 {
        self.received
    }

    /// Slot capacity, bytes.
    #[must_use]
    pub const fn capacity(&self) -> u32 {
        self.range.end.saturating_sub(self.range.start)
    }

    /// The flash, for tests and fault injection.
    pub const fn flash_mut(&mut self) -> &mut F {
        &mut self.flash
    }

    /// Gives the flash back.
    pub fn into_flash(self) -> F {
        self.flash
    }

    /// Appends `data` to the image: the first byte must be
    /// [`ESP_IMAGE_MAGIC`]; each full [`OTA_WRITE_BLOCK`] is programmed at
    /// once, erasing its sector first if it is the sector's first block.
    ///
    /// # Errors
    ///
    /// [`OtaError::BadImageMagic`], [`OtaError::ImageTooLarge`] (nothing of
    /// `data` accepted), [`OtaError::Flash`], or [`OtaError::WriterFailed`]
    /// after an earlier failure. Any error closes the writer.
    pub async fn write_chunk(&mut self, data: &[u8]) -> Result<(), OtaError> {
        if self.closed {
            return Err(OtaError::WriterFailed);
        }
        let result = self.append(data).await;
        if result.is_err() {
            self.closed = true;
        }
        result
    }

    async fn append(&mut self, data: &[u8]) -> Result<(), OtaError> {
        let Some(&first) = data.first() else {
            return Ok(());
        };
        if self.received == 0 && first != ESP_IMAGE_MAGIC {
            return Err(OtaError::BadImageMagic(first));
        }
        let capacity = self.capacity();
        let total = u32::try_from(data.len())
            .ok()
            .and_then(|len| self.received.checked_add(len))
            .filter(|&total| total <= capacity)
            .ok_or(OtaError::ImageTooLarge { capacity })?;
        self.hasher.update(data);
        self.received = total;

        let mut rest = data;
        while !rest.is_empty() {
            let free = OTA_WRITE_BLOCK.saturating_sub(self.block_len);
            let (now, later) = rest.split_at(free.min(rest.len()));
            let end = self.block_len.saturating_add(now.len());
            self.block
                .0
                .get_mut(self.block_len..end)
                .ok_or(OtaError::WriterFailed)?
                .copy_from_slice(now);
            self.block_len = end;
            rest = later;
            if self.block_len == OTA_WRITE_BLOCK {
                self.program_block(OTA_WRITE_BLOCK).await?;
            }
        }
        Ok(())
    }

    /// Programs the first `len` bytes of the block buffer (a multiple of
    /// the write size) at the next offset, erasing sectors first as needed.
    async fn program_block(&mut self, len: usize) -> Result<(), OtaError> {
        let len_u32 = u32::try_from(len).map_err(|_| OtaError::WriterFailed)?;
        let end = self
            .programmed
            .checked_add(len_u32)
            .filter(|&end| end <= self.capacity())
            .ok_or(OtaError::ImageTooLarge {
                capacity: self.capacity(),
            })?;
        let erase = u32::try_from(F::ERASE_SIZE).map_err(|_| OtaError::InvalidRegion)?;
        while self.erased < end {
            let from = self.range.start.saturating_add(self.erased);
            let to = from.checked_add(erase).ok_or(OtaError::InvalidRegion)?;
            self.flash.erase(from, to).await.map_err(flash_error)?;
            self.erased = self.erased.saturating_add(erase);
        }
        let bytes = self.block.0.get(..len).ok_or(OtaError::WriterFailed)?;
        let offset = self.range.start.saturating_add(self.programmed);
        self.flash.write(offset, bytes).await.map_err(flash_error)?;
        self.programmed = end;
        self.block_len = 0;
        Ok(())
    }

    /// Ends the image: programs the trailing partial block (padded with
    /// `0xFF` to the write size; the padding is not part of the image or
    /// its digest), compares the streamed SHA-256 with `expected_sha256`,
    /// then reads the image back from flash in [`OTA_READBACK_CHUNK`]-byte
    /// pieces and compares again. Closes the writer.
    ///
    /// # Errors
    ///
    /// [`OtaError::EmptyImage`], [`OtaError::DigestMismatch`] (with the
    /// failing [`DigestCheck`]), [`OtaError::Flash`], or
    /// [`OtaError::WriterFailed`]. The slot must not be activated then.
    pub async fn finish_and_verify(
        &mut self,
        expected_sha256: &[u8; DIGEST_LEN],
    ) -> Result<OtaWrittenImage, OtaError> {
        if self.closed {
            return Err(OtaError::WriterFailed);
        }
        self.closed = true;
        if self.received == 0 {
            return Err(OtaError::EmptyImage);
        }
        if self.block_len > 0 {
            let padded = self.block_len.next_multiple_of(F::WRITE_SIZE);
            self.block
                .0
                .get_mut(self.block_len..padded)
                .ok_or(OtaError::WriterFailed)?
                .fill(0xFF);
            self.program_block(padded).await?;
        }
        let streamed = core::mem::take(&mut self.hasher).finalize();
        if streamed != *expected_sha256 {
            return Err(OtaError::DigestMismatch(DigestCheck::Stream));
        }
        if self.read_back_digest().await? != *expected_sha256 {
            return Err(OtaError::DigestMismatch(DigestCheck::Readback));
        }
        Ok(OtaWrittenImage {
            slot: self.target,
            len: self.received,
            sha256: streamed,
        })
    }

    /// SHA-256 of the first `received` bytes of the slot, read from flash.
    async fn read_back_digest(&mut self) -> Result<[u8; DIGEST_LEN], OtaError> {
        let mut hasher = Sha256::new();
        let mut buf = AlignedBuf::<OTA_READBACK_CHUNK>::new();
        let mut done: u32 = 0;
        while done < self.received {
            let left = usize::try_from(self.received.saturating_sub(done))
                .map_err(|_| OtaError::WriterFailed)?;
            let take = left.min(OTA_READBACK_CHUNK);
            let read_len = take.next_multiple_of(F::READ_SIZE);
            let offset = self.range.start.saturating_add(done);
            let chunk = buf.0.get_mut(..read_len).ok_or(OtaError::WriterFailed)?;
            self.flash.read(offset, chunk).await.map_err(flash_error)?;
            hasher.update(chunk.get(..take).ok_or(OtaError::WriterFailed)?);
            done = done.saturating_add(u32::try_from(take).map_err(|_| OtaError::WriterFailed)?);
        }
        Ok(hasher.finalize())
    }
}
