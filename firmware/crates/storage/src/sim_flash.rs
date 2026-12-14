//! In-memory NOR flash with ESP32-S3 geometry and power-cut injection.
//!
//! [`SimNorFlash`] models the physics `sequential-storage` relies on:
//!
//! - 4 KiB erase sectors ([`SECTOR_SIZE`]); erase sets every byte to `0xFF`.
//! - 4-byte program granularity ([`WORD_SIZE`]): offsets, lengths and source
//!   buffers must be word-aligned.
//! - Configurable read granularity `READ_SIZE`: 1 (the default, `esp-storage`
//!   with its `bytewise-read` feature) or 4 (`esp-storage`'s default). The
//!   `sequential-storage` word, and so the on-flash layout, is 4 bytes
//!   either way, but page-state detection reads `READ_SIZE` bytes, so the
//!   power-loss tests run against both.
//! - Programming can only clear bits (`cell &= data`). Attempts to raise a
//!   `0` bit back to `1` are not applied (like real NOR) and are counted in
//!   [`FlashStats::zero_to_one_bits`], so tests can prove the storage layer
//!   never relies on them. Rewriting a word is allowed
//!   ([`MultiwriteNorFlash`]), as on the ESP32-S3's SPI NOR.
//! - Out-of-bounds and misaligned accesses are rejected.
//!
//! [`SimNorFlash::fail_after_ops`] cuts the power during the n-th following
//! write or erase. The interrupted operation is applied according to a
//! [`Tear`] (nothing, a byte prefix, or everything), then every access fails
//! with [`SimFlashError::PowerLoss`] until [`SimNorFlash::restore_power`],
//! which models the reboot. Torn operations apply a prefix because that is
//! the failure model `sequential-storage` is designed and fuzzed against.
//!
//! It is `no_std` and allocation-free (the image is a `[u8; SIZE]`), so the
//! board can also run the storage stack on target against RAM.

use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};

/// Erase sector size of the ESP32-S3's SPI NOR flash.
pub const SECTOR_SIZE: usize = 4096;

/// Program granularity (and required alignment) of the simulated flash.
pub const WORD_SIZE: usize = 4;

/// How much of the operation interrupted by a power cut reaches the cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tear {
    /// Power failed before the operation started: nothing changes.
    Before,
    /// Power failed halfway: the first half of the bytes (rounded down) were
    /// programmed or erased, the rest are untouched.
    Midway,
    /// Power failed right after the operation completed, before the driver
    /// could report success.
    After,
}

impl Tear {
    /// Every variant, for exhaustive fault-injection loops.
    pub const ALL: [Self; 3] = [Self::Before, Self::Midway, Self::After];

    const fn applied_len(self, len: usize) -> usize {
        match self {
            Self::Before => 0,
            Self::Midway => len / 2,
            Self::After => len,
        }
    }
}

/// Simulated flash errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimFlashError {
    /// Offset, length or source buffer is not aligned.
    NotAligned,
    /// The access exceeds the device.
    OutOfBounds,
    /// The power was cut; see [`SimNorFlash::restore_power`].
    PowerLoss,
}

impl NorFlashError for SimFlashError {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            Self::NotAligned => NorFlashErrorKind::NotAligned,
            Self::OutOfBounds => NorFlashErrorKind::OutOfBounds,
            Self::PowerLoss => NorFlashErrorKind::Other,
        }
    }
}

/// Operation counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FlashStats {
    /// Read calls.
    pub reads: u32,
    /// Write calls (including rejected and interrupted ones).
    pub writes: u32,
    /// Erase calls (including rejected and interrupted ones).
    pub erases: u32,
    /// Bytes programmed.
    pub bytes_written: u32,
    /// Bits a write tried to raise from 0 to 1 without an erase (ignored).
    pub zero_to_one_bits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PowerCut {
    /// Mutating operations left until the cut; the cut hits when it reaches 1.
    countdown: u32,
    tear: Tear,
}

/// In-memory NOR flash of `SIZE` bytes (a multiple of [`SECTOR_SIZE`]) read
/// in `READ_SIZE`-byte units (1 or 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimNorFlash<const SIZE: usize, const READ_SIZE: usize = 1> {
    cells: [u8; SIZE],
    stats: FlashStats,
    cut: Option<PowerCut>,
    powered: bool,
}

impl<const SIZE: usize, const READ_SIZE: usize> Default for SimNorFlash<SIZE, READ_SIZE> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SIZE: usize, const READ_SIZE: usize> SimNorFlash<SIZE, READ_SIZE> {
    const GEOMETRY_OK: () = assert!(
        SIZE > 0
            && SIZE.is_multiple_of(SECTOR_SIZE)
            && SIZE <= u32::MAX as usize
            && (READ_SIZE == 1 || READ_SIZE == WORD_SIZE),
        "SimNorFlash: size must be a non-zero multiple of the 4 KiB sector, read size 1 or 4"
    );

    /// A fully erased device.
    #[must_use]
    pub const fn new() -> Self {
        let () = Self::GEOMETRY_OK;
        Self {
            cells: [0xFF; SIZE],
            stats: FlashStats {
                reads: 0,
                writes: 0,
                erases: 0,
                bytes_written: 0,
                zero_to_one_bits: 0,
            },
            cut: None,
            powered: true,
        }
    }

    /// The raw cell contents.
    #[must_use]
    pub const fn image(&self) -> &[u8; SIZE] {
        &self.cells
    }

    /// Mutable raw cell contents, for tests that inject bit rot directly.
    pub const fn image_mut(&mut self) -> &mut [u8; SIZE] {
        &mut self.cells
    }

    /// Operation counters.
    #[must_use]
    pub const fn stats(&self) -> FlashStats {
        self.stats
    }

    /// Writes plus erases so far (the operations a power cut can interrupt).
    #[must_use]
    pub const fn mutating_ops(&self) -> u32 {
        self.stats.writes.saturating_add(self.stats.erases)
    }

    /// Arms a power cut during the `n`-th following write or erase (`n = 1`:
    /// the very next one; `0` is treated as `1`), torn as `tear`.
    pub fn fail_after_ops(&mut self, n: u32, tear: Tear) {
        self.cut = Some(PowerCut {
            countdown: n.max(1),
            tear,
        });
    }

    /// Disarms a pending power cut without triggering it.
    pub fn disarm(&mut self) {
        self.cut = None;
    }

    /// `false` after a power cut, until [`Self::restore_power`].
    #[must_use]
    pub const fn is_powered(&self) -> bool {
        self.powered
    }

    /// Reboot: powers the device back up (cell contents are kept, any armed
    /// cut is cleared).
    pub fn restore_power(&mut self) {
        self.powered = true;
        self.cut = None;
    }

    /// Counts a mutating operation; returns the tear if this one is cut.
    fn tick(&mut self) -> Option<Tear> {
        let cut = self.cut.as_mut()?;
        if cut.countdown <= 1 {
            let tear = cut.tear;
            self.cut = None;
            self.powered = false;
            Some(tear)
        } else {
            cut.countdown -= 1;
            None
        }
    }

    fn range(offset: u32, len: usize) -> Result<core::ops::Range<usize>, SimFlashError> {
        let start = usize::try_from(offset).map_err(|_| SimFlashError::OutOfBounds)?;
        let end = start.checked_add(len).ok_or(SimFlashError::OutOfBounds)?;
        if end > SIZE {
            return Err(SimFlashError::OutOfBounds);
        }
        Ok(start..end)
    }

    fn program(&mut self, offset: usize, data: &[u8]) {
        let Some(cells) = self
            .cells
            .get_mut(offset..offset.saturating_add(data.len()))
        else {
            return;
        };
        for (cell, byte) in cells.iter_mut().zip(data) {
            let raised = !*cell & *byte;
            self.stats.zero_to_one_bits = self
                .stats
                .zero_to_one_bits
                .saturating_add(raised.count_ones());
            *cell &= *byte;
        }
        self.stats.bytes_written = self
            .stats
            .bytes_written
            .saturating_add(u32::try_from(data.len()).unwrap_or(u32::MAX));
    }
}

impl<const SIZE: usize, const READ_SIZE: usize> ErrorType for SimNorFlash<SIZE, READ_SIZE> {
    type Error = SimFlashError;
}

impl<const SIZE: usize, const READ_SIZE: usize> ReadNorFlash for SimNorFlash<SIZE, READ_SIZE> {
    const READ_SIZE: usize = READ_SIZE;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.stats.reads = self.stats.reads.saturating_add(1);
        if !self.powered {
            return Err(SimFlashError::PowerLoss);
        }
        let range = Self::range(offset, bytes.len())?;
        if !range.start.is_multiple_of(READ_SIZE) || !bytes.len().is_multiple_of(READ_SIZE) {
            return Err(SimFlashError::NotAligned);
        }
        let cells = self.cells.get(range).ok_or(SimFlashError::OutOfBounds)?;
        bytes.copy_from_slice(cells);
        Ok(())
    }

    fn capacity(&self) -> usize {
        SIZE
    }
}

impl<const SIZE: usize, const READ_SIZE: usize> NorFlash for SimNorFlash<SIZE, READ_SIZE> {
    const WRITE_SIZE: usize = WORD_SIZE;
    const ERASE_SIZE: usize = SECTOR_SIZE;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.stats.erases = self.stats.erases.saturating_add(1);
        if !self.powered {
            return Err(SimFlashError::PowerLoss);
        }
        if from > to {
            return Err(SimFlashError::OutOfBounds);
        }
        let range = Self::range(from, usize::try_from(to - from).unwrap_or(usize::MAX))?;
        if !range.start.is_multiple_of(SECTOR_SIZE) || !range.end.is_multiple_of(SECTOR_SIZE) {
            return Err(SimFlashError::NotAligned);
        }
        let (len, result) = match self.tick() {
            Some(tear) => (tear.applied_len(range.len()), Err(SimFlashError::PowerLoss)),
            None => (range.len(), Ok(())),
        };
        if let Some(cells) = self
            .cells
            .get_mut(range.start..range.start.saturating_add(len))
        {
            cells.fill(0xFF);
        }
        result
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.stats.writes = self.stats.writes.saturating_add(1);
        if !self.powered {
            return Err(SimFlashError::PowerLoss);
        }
        let range = Self::range(offset, bytes.len())?;
        let source_aligned = (bytes.as_ptr() as usize).is_multiple_of(WORD_SIZE);
        if !range.start.is_multiple_of(WORD_SIZE)
            || !bytes.len().is_multiple_of(WORD_SIZE)
            || !source_aligned
        {
            return Err(SimFlashError::NotAligned);
        }
        let (len, result) = match self.tick() {
            Some(tear) => (tear.applied_len(bytes.len()), Err(SimFlashError::PowerLoss)),
            None => (bytes.len(), Ok(())),
        };
        self.program(range.start, bytes.get(..len).unwrap_or_default());
        result
    }
}

impl<const SIZE: usize, const READ_SIZE: usize> MultiwriteNorFlash
    for SimNorFlash<SIZE, READ_SIZE>
{
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;

    use super::*;

    type Flash = SimNorFlash<{ 2 * SECTOR_SIZE }>;

    #[repr(align(4))]
    struct Aligned<const N: usize>([u8; N]);

    #[test]
    fn erase_sets_ones_and_write_only_clears_bits() {
        let mut flash = Flash::new();
        block_on(async {
            assert!(flash.image().iter().all(|&byte| byte == 0xFF));
            flash
                .write(0, &Aligned([0x0F, 0xF0, 0x00, 0xFF]).0)
                .await
                .unwrap();
            assert_eq!(&flash.image()[..4], &[0x0F, 0xF0, 0x00, 0xFF]);
            assert_eq!(flash.stats().zero_to_one_bits, 0);

            // Rewriting clears more bits; raising bits is ignored and counted.
            flash
                .write(0, &Aligned([0xFF, 0x30, 0xFF, 0x0F]).0)
                .await
                .unwrap();
            assert_eq!(&flash.image()[..4], &[0x0F, 0x30, 0x00, 0x0F]);
            assert_eq!(flash.stats().zero_to_one_bits, 4 + 8);

            flash.erase(0, 4096).await.unwrap();
            assert!(flash.image()[..4096].iter().all(|&byte| byte == 0xFF));
        });
    }

    #[test]
    fn alignment_and_bounds_are_enforced() {
        let mut flash = Flash::new();
        let word = Aligned([0_u8; 8]);
        block_on(async {
            assert_eq!(
                flash.write(2, &word.0[..4]).await,
                Err(SimFlashError::NotAligned)
            );
            assert_eq!(
                flash.write(0, &word.0[..3]).await,
                Err(SimFlashError::NotAligned)
            );
            assert_eq!(
                flash.write(0, &word.0[1..5]).await,
                Err(SimFlashError::NotAligned)
            );
            assert_eq!(
                flash.write(8192, &word.0[..4]).await,
                Err(SimFlashError::OutOfBounds)
            );
            assert_eq!(flash.erase(0, 100).await, Err(SimFlashError::NotAligned));
            assert_eq!(flash.erase(4096, 0).await, Err(SimFlashError::OutOfBounds));
            assert_eq!(
                flash.erase(0, 3 * 4096).await,
                Err(SimFlashError::OutOfBounds)
            );
            let mut buf = [0_u8; 2];
            assert_eq!(
                flash.read(8191, &mut buf).await,
                Err(SimFlashError::OutOfBounds)
            );
            assert_eq!(flash.read(8190, &mut buf).await, Ok(()));
        });
        assert!(flash.image().iter().all(|&byte| byte == 0xFF));

        let mut word_reads = SimNorFlash::<{ 2 * SECTOR_SIZE }, 4>::new();
        block_on(async {
            let mut buf = [0_u8; 4];
            assert_eq!(
                word_reads.read(2, &mut buf).await,
                Err(SimFlashError::NotAligned)
            );
            assert_eq!(
                word_reads.read(0, &mut buf[..2]).await,
                Err(SimFlashError::NotAligned)
            );
            assert_eq!(word_reads.read(4, &mut buf).await, Ok(()));
        });
    }

    #[test]
    fn power_cut_tears_the_nth_operation_and_blocks_access() {
        for (tear, programmed) in [(Tear::Before, 0), (Tear::Midway, 4), (Tear::After, 8)] {
            let mut flash = Flash::new();
            let data = Aligned([0_u8; 8]);
            flash.fail_after_ops(2, tear);
            block_on(async {
                flash.write(0, &data.0[..4]).await.unwrap(); // op 1: fine
                assert_eq!(
                    flash.write(16, &data.0).await,
                    Err(SimFlashError::PowerLoss)
                );
                assert!(!flash.is_powered());
                let mut buf = [0_u8; 1];
                assert_eq!(flash.read(0, &mut buf).await, Err(SimFlashError::PowerLoss));
                assert_eq!(flash.erase(0, 4096).await, Err(SimFlashError::PowerLoss));
            });
            let zeroed = flash.image()[16..24]
                .iter()
                .filter(|&&byte| byte == 0)
                .count();
            assert_eq!(zeroed, programmed, "{tear:?}");
            flash.restore_power();
            assert!(flash.is_powered());
            assert_eq!(flash.mutating_ops(), 3);
        }
    }

    #[test]
    fn torn_erase_leaves_a_prefix_erased() {
        let mut flash = Flash::new();
        flash.image_mut().fill(0);
        flash.fail_after_ops(1, Tear::Midway);
        block_on(async {
            assert_eq!(flash.erase(0, 4096).await, Err(SimFlashError::PowerLoss));
        });
        assert!(flash.image()[..2048].iter().all(|&byte| byte == 0xFF));
        assert!(flash.image()[2048..].iter().all(|&byte| byte == 0));
    }
}
