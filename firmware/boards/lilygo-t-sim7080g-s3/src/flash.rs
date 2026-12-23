//! The real SPI NOR flash behind the durable stores.
//!
//! [`locate`] reads the ESP-IDF partition table (MD5-validated by
//! `esp-bootloader-esp-idf`) and finds the raw data partitions labelled
//! [`storage::CONFIG_PARTITION_LABEL`] and
//! [`storage::TELEMETRY_PARTITION_LABEL`] (see `partitions.csv`), plus the
//! dual-slot OTA layout ([`OtaPartitions`]: `otadata`, `app0`, `app1`) and
//! the slot the bootloader booted. Every entry is matched on its raw type
//! and subtype bytes: `PartitionEntry::partition_type` panics on a subtype
//! `esp-bootloader-esp-idf` does not know (such as an application-defined
//! one, `0x40` to `0xFE`).
//! [`PartitionFlash`] is a bounds-checked window onto one of them,
//! implementing the async `embedded-storage` NOR traits that
//! [`storage::ConfigStore`] and [`storage::TelemetryQueue`] are generic over.
//! Addresses are relative to the partition start, so the stores use
//! `0..partition_len` exactly as they use the RAM flash in the self-tests and
//! on the host.
//!
//! Both partitions share one [`FlashStorage`] in a [`RefCell`]. Every
//! operation borrows it only for the duration of one blocking ROM call (no
//! borrow is held across an `.await`), so the stores can be used in any
//! interleaving; a reentrant access reports [`PartitionError::Busy`] instead
//! of panicking.
//!
//! The ROM flash routines are blocking: an erase stalls the executor for one
//! sector erase (tens of milliseconds). The collar runs a single task, so
//! nothing else waits on it. Every operation feeds the phase watchdog
//! afterwards ([`Watchdogs::feed`]): formatting the 1 MiB telemetry
//! partition erases 256 sectors back to back, far longer than one watchdog
//! period, but each erase proves progress.

use core::cell::RefCell;
use core::fmt;

use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use esp_bootloader_esp_idf::partitions::{
    self, AppPartitionSubType, DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionTable,
    RawPartitionType,
};
use esp_storage::{FlashStorage, FlashStorageError};
use storage::ota::{
    APP0_PARTITION_LABEL, APP1_PARTITION_LABEL, OTADATA_LEN, OTADATA_PARTITION_LABEL, OtaSlot,
};

use crate::watchdog::Watchdogs;

/// The SPI flash, shared by the partition windows.
pub type SharedFlash<'d> = RefCell<FlashStorage<'d>>;

/// Flash sector (erase unit) size.
const SECTOR_SIZE: u32 = FlashStorage::SECTOR_SIZE;

/// One partition's location on the flash chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// Absolute flash address of the first byte.
    pub offset: u32,
    /// Length in bytes (a non-zero multiple of the sector size).
    pub len: u32,
}

/// The partitions the firmware uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardPartitions {
    /// [`storage::CONFIG_PARTITION_LABEL`]: the configuration store.
    pub config: Region,
    /// [`storage::TELEMETRY_PARTITION_LABEL`]: the telemetry queue.
    pub telemetry: Region,
    /// The dual-slot OTA layout; `None` (logged) if the table lacks it or
    /// it is unusable, which disables updates but nothing else.
    pub ota: Option<OtaPartitions>,
}

/// The dual-slot OTA layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtaPartitions {
    /// `otadata` (`data/ota`, exactly [`OTADATA_LEN`] bytes).
    pub otadata: Region,
    /// `app0` (`app/ota_0`).
    pub app0: Region,
    /// `app1` (`app/ota_1`).
    pub app1: Region,
    /// The slot the bootloader booted (the partition mapped at the start
    /// of the instruction cache), if it is one of the two.
    pub booted: Option<OtaSlot>,
}

/// Why the data partitions could not be located.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountError {
    /// The flash is already borrowed (a bug in the caller).
    Busy,
    /// The partition table is unreadable or fails its MD5 check.
    Table(partitions::Error),
    /// No partition carries this label.
    Missing(&'static str),
    /// The partition does not have the expected type and subtype.
    WrongType(&'static str),
    /// The partition is (effectively) encrypted or read-only; the stores
    /// and the OTA writer need plain read-write access.
    NotWritable(&'static str),
    /// The partition is empty or not sector-aligned (or, for `otadata`, not
    /// exactly two sectors).
    Misaligned(&'static str),
}

impl fmt::Display for MountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("flash already in use"),
            Self::Table(error) => write!(f, "partition table: {error}"),
            Self::Missing(label) => write!(f, "no `{label}` partition"),
            Self::WrongType(label) => write!(f, "`{label}` has the wrong partition type"),
            Self::NotWritable(label) => write!(f, "`{label}` is encrypted or read-only"),
            Self::Misaligned(label) => write!(f, "`{label}` is empty, misaligned or mis-sized"),
        }
    }
}

/// Reads the partition table and locates the `config` and `telemetry`
/// partitions, and the OTA layout if it is usable (otherwise logs why).
///
/// # Errors
///
/// See [`MountError`] (for the data partitions only).
pub fn locate(flash: &SharedFlash<'_>) -> Result<BoardPartitions, MountError> {
    let mut flash = flash.try_borrow_mut().map_err(|_| MountError::Busy)?;
    let mut buffer = [0_u8; PARTITION_TABLE_MAX_LEN];
    let table =
        partitions::read_partition_table(&mut flash, &mut buffer).map_err(MountError::Table)?;
    let ota = match locate_ota(&table) {
        Ok(ota) => Some(ota),
        Err(error) => {
            log::warn!("OTA partitions: {error}; over-the-air updates disabled");
            None
        }
    };
    Ok(BoardPartitions {
        config: find(&table, storage::CONFIG_PARTITION_LABEL, DATA_UNDEFINED)?,
        telemetry: find(&table, storage::TELEMETRY_PARTITION_LABEL, DATA_UNDEFINED)?,
        ota,
    })
}

/// `(raw type, raw subtype)` of a partition.
type RawKind = (u8, u8);

const DATA_UNDEFINED: RawKind = (
    RawPartitionType::Data as u8,
    DataPartitionSubType::Undefined as u8,
);
const DATA_OTA: RawKind = (
    RawPartitionType::Data as u8,
    DataPartitionSubType::Ota as u8,
);
const APP_OTA0: RawKind = (RawPartitionType::App as u8, AppPartitionSubType::Ota0 as u8);
const APP_OTA1: RawKind = (RawPartitionType::App as u8, AppPartitionSubType::Ota1 as u8);

/// Locates `otadata`, `app0` and `app1`, and which of the two is booted.
fn locate_ota(table: &PartitionTable<'_>) -> Result<OtaPartitions, MountError> {
    let otadata = find(table, OTADATA_PARTITION_LABEL, DATA_OTA)?;
    if otadata.len != OTADATA_LEN {
        return Err(MountError::Misaligned(OTADATA_PARTITION_LABEL));
    }
    let app0 = find(table, APP0_PARTITION_LABEL, APP_OTA0)?;
    let app1 = find(table, APP1_PARTITION_LABEL, APP_OTA1)?;
    // Matched by offset: the entry `booted_partition` returns carries no
    // type information this code would trust more.
    let booted_offset = table
        .booted_partition()
        .ok()
        .flatten()
        .map(|entry| entry.offset());
    let booted = [(OtaSlot::App0, app0), (OtaSlot::App1, app1)]
        .into_iter()
        .find(|(_, region)| Some(region.offset) == booted_offset)
        .map(|(slot, _)| slot);
    Ok(OtaPartitions {
        otadata,
        app0,
        app1,
        booted,
    })
}

/// Finds and checks one partition by label and raw type bytes.
fn find(
    table: &PartitionTable<'_>,
    label: &'static str,
    (raw_type, raw_subtype): RawKind,
) -> Result<Region, MountError> {
    let entry = table
        .iter()
        .find(|entry| entry.label_as_str() == label)
        .ok_or(MountError::Missing(label))?;
    if entry.raw_type() != raw_type || entry.raw_subtype() != raw_subtype {
        return Err(MountError::WrongType(label));
    }
    // With flash encryption on, app partitions are encrypted whatever their
    // flag says; the OTA writer only does plain writes.
    let encrypted = entry.is_encrypted()
        || (raw_type == RawPartitionType::App as u8 && esp_storage::flash_encryption());
    if encrypted || entry.is_read_only() {
        return Err(MountError::NotWritable(label));
    }
    let region = Region {
        offset: entry.offset(),
        len: entry.len(),
    };
    if region.len == 0
        || !region.offset.is_multiple_of(SECTOR_SIZE)
        || !region.len.is_multiple_of(SECTOR_SIZE)
    {
        return Err(MountError::Misaligned(label));
    }
    Ok(region)
}

/// A failed partition access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionError {
    /// The access does not fit inside the partition.
    OutOfBounds,
    /// The flash is borrowed by another access (reentrancy bug).
    Busy,
    /// The ROM flash routine failed (alignment, I/O, timeout...).
    Flash(FlashStorageError),
}

impl NorFlashError for PartitionError {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            Self::OutOfBounds | Self::Flash(FlashStorageError::OutOfBounds) => {
                NorFlashErrorKind::OutOfBounds
            }
            Self::Flash(FlashStorageError::NotAligned) => NorFlashErrorKind::NotAligned,
            Self::Busy | Self::Flash(_) => NorFlashErrorKind::Other,
        }
    }
}

/// A window onto one partition of the shared flash. Offsets are relative
/// to the partition start; nothing outside the partition can be touched.
pub struct PartitionFlash<'f, 'd> {
    flash: &'f SharedFlash<'d>,
    region: Region,
    watchdogs: &'f Watchdogs,
}

impl<'f, 'd> PartitionFlash<'f, 'd> {
    /// A window onto `region` (from [`locate`]); every operation feeds
    /// `watchdogs`' phase watchdog.
    pub const fn new(flash: &'f SharedFlash<'d>, region: Region, watchdogs: &'f Watchdogs) -> Self {
        Self {
            flash,
            region,
            watchdogs,
        }
    }

    /// The range the stores should use: the whole partition.
    pub const fn store_range(&self) -> core::ops::Range<u32> {
        0..self.region.len
    }

    /// Absolute address of `offset..offset + len`, if it fits.
    fn address(&self, offset: u32, len: usize) -> Result<u32, PartitionError> {
        let len = u32::try_from(len).map_err(|_| PartitionError::OutOfBounds)?;
        let end = offset.checked_add(len).ok_or(PartitionError::OutOfBounds)?;
        if end > self.region.len {
            return Err(PartitionError::OutOfBounds);
        }
        self.region
            .offset
            .checked_add(offset)
            .ok_or(PartitionError::OutOfBounds)
    }

    /// Runs one blocking flash operation with the flash borrowed, then
    /// feeds the phase watchdog.
    fn with_flash<R>(
        &self,
        op: impl FnOnce(&mut FlashStorage<'d>) -> Result<R, FlashStorageError>,
    ) -> Result<R, PartitionError> {
        let result = match self.flash.try_borrow_mut() {
            Ok(mut flash) => op(&mut flash).map_err(PartitionError::Flash),
            Err(_) => Err(PartitionError::Busy),
        };
        self.watchdogs.feed();
        result
    }
}

impl ErrorType for PartitionFlash<'_, '_> {
    type Error = PartitionError;
}

impl ReadNorFlash for PartitionFlash<'_, '_> {
    const READ_SIZE: usize = FlashStorage::READ_SIZE;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), PartitionError> {
        let address = self.address(offset, bytes.len())?;
        self.with_flash(|flash| flash.read_nor(address, bytes))
    }

    fn capacity(&self) -> usize {
        usize::try_from(self.region.len).unwrap_or(0)
    }
}

impl NorFlash for PartitionFlash<'_, '_> {
    const WRITE_SIZE: usize = FlashStorage::WRITE_SIZE;
    const ERASE_SIZE: usize = FlashStorage::ERASE_SIZE;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), PartitionError> {
        let len = to.checked_sub(from).ok_or(PartitionError::OutOfBounds)?;
        let start = self.address(from, usize::try_from(len).unwrap_or(usize::MAX))?;
        let end = start.checked_add(len).ok_or(PartitionError::OutOfBounds)?;
        self.with_flash(|flash| flash.erase(start, end))
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), PartitionError> {
        let address = self.address(offset, bytes.len())?;
        self.with_flash(|flash| flash.write_nor(address, bytes))
    }
}

/// NOR flash: programming only clears bits, so a word may be written again
/// as long as no bit goes from 0 to 1 (what `sequential-storage` relies on
/// to mark items consumed).
impl MultiwriteNorFlash for PartitionFlash<'_, '_> {}
