//! The `otadata` partition: which slot boots, and how a new image is
//! activated, confirmed or rejected.

use core::fmt;
use core::ops::Range;

use embedded_storage_async::nor_flash::NorFlash;

use super::entry::UNINITIALIZED_SEQ;
use super::error::flash_error;
use super::{OTA_SELECT_ENTRY_LEN, OtaError, OtaImageState, OtaSelectEntry, OtaSlot};
use crate::AlignedBuf;

/// Partition label of the OTA data partition (must match `partitions.csv`).
pub const OTADATA_PARTITION_LABEL: &str = "otadata";

/// Size of the `otadata` partition: two copies, one per sector.
pub const OTADATA_LEN: u32 = 0x2000;

/// Size of one `otadata` copy's sector (the flash erase unit).
pub const OTADATA_SECTOR_LEN: u32 = 0x1000;

/// What `otadata` selects (see [`OtaDataStore::inspect`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OtaStatus {
    /// Both copies erased (a fresh flash): the bootloader boots `app0`.
    Uninitialized,
    /// Not erased, but no copy is bootable (CRC mismatches, `Invalid` or
    /// `Aborted` entries): the bootloader falls back to `app0`.
    NoBootableEntry,
    /// The copy the bootloader selects.
    Active {
        /// The sector holding it (0 or 1).
        sector: u8,
        /// The entry.
        entry: OtaSelectEntry,
        /// The other copy, if it is bootable: what a rollback boots.
        fallback: Option<OtaSelectEntry>,
    },
}

impl OtaStatus {
    /// The slot the bootloader boots (`app0` without an active entry).
    #[must_use]
    pub const fn boot_slot(&self) -> OtaSlot {
        match self {
            Self::Active { entry, .. } => entry.slot(),
            Self::Uninitialized | Self::NoBootableEntry => OtaSlot::App0,
        }
    }

    /// The active entry, if any.
    #[must_use]
    pub const fn active(&self) -> Option<&OtaSelectEntry> {
        match self {
            Self::Active { entry, .. } => Some(entry),
            Self::Uninitialized | Self::NoBootableEntry => None,
        }
    }

    /// The active entry is `New` or `PendingVerify`.
    #[must_use]
    pub fn needs_verification(&self) -> bool {
        self.active()
            .is_some_and(OtaSelectEntry::needs_verification)
    }
}

impl fmt::Display for OtaStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Uninitialized => f.write_str("otadata erased (boots app0)"),
            Self::NoBootableEntry => f.write_str("no bootable otadata entry (boots app0)"),
            Self::Active {
                sector,
                entry,
                fallback,
            } => {
                write!(f, "{entry} in copy {sector}")?;
                match fallback {
                    Some(fallback) => write!(f, "; fallback {fallback}"),
                    None => f.write_str("; no fallback entry"),
                }
            }
        }
    }
}

/// What [`OtaDataStore::confirm_boot`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BootVerdict {
    /// The running image is not awaiting verification: nothing written.
    NothingPending,
    /// The running image was confirmed `Valid`.
    MarkedValid,
    /// The running image was marked `Invalid`; after a reset the
    /// bootloader boots this slot.
    RolledBack(OtaSlot),
}

/// The `otadata` partition over a [`NorFlash`] (see the module docs).
#[derive(Debug)]
pub struct OtaDataStore<F> {
    flash: F,
    start: u32,
}

impl<F: NorFlash> OtaDataStore<F> {
    /// The store over `range` of `flash`.
    ///
    /// # Errors
    ///
    /// [`OtaError::InvalidRegion`] unless `range` is exactly
    /// [`OTADATA_LEN`] bytes on a [`OTADATA_SECTOR_LEN`] boundary inside the
    /// device, the erase size is [`OTADATA_SECTOR_LEN`], and a 32-byte entry
    /// is a whole number of write and read units.
    pub fn new(flash: F, range: Range<u32>) -> Result<Self, OtaError> {
        let end = usize::try_from(range.end).map_err(|_| OtaError::InvalidRegion)?;
        let geometry_ok = usize::try_from(OTADATA_SECTOR_LEN).ok() == Some(F::ERASE_SIZE)
            && F::WRITE_SIZE > 0
            && OTA_SELECT_ENTRY_LEN.is_multiple_of(F::WRITE_SIZE)
            && F::READ_SIZE > 0
            && OTA_SELECT_ENTRY_LEN.is_multiple_of(F::READ_SIZE);
        let range_ok = range.end.checked_sub(range.start) == Some(OTADATA_LEN)
            && range.start.is_multiple_of(OTADATA_SECTOR_LEN)
            && end <= flash.capacity();
        if geometry_ok && range_ok {
            Ok(Self {
                flash,
                start: range.start,
            })
        } else {
            Err(OtaError::InvalidRegion)
        }
    }

    /// The flash, for tests and fault injection.
    pub const fn flash_mut(&mut self) -> &mut F {
        &mut self.flash
    }

    /// Gives the flash back.
    pub fn into_flash(self) -> F {
        self.flash
    }

    fn sector_start(&self, sector: u8) -> u32 {
        self.start
            .saturating_add(u32::from(sector).saturating_mul(OTADATA_SECTOR_LEN))
    }

    /// Reads both copies, undecided.
    ///
    /// # Errors
    ///
    /// [`OtaError::Flash`].
    pub async fn read_entries(&mut self) -> Result<[OtaSelectEntry; 2], OtaError> {
        let mut entries = [OtaSelectEntry::ERASED; 2];
        for (sector, entry) in (0_u8..).zip(entries.iter_mut()) {
            let mut buf = AlignedBuf::<OTA_SELECT_ENTRY_LEN>::new();
            let offset = self.sector_start(sector);
            self.flash
                .read(offset, &mut buf.0)
                .await
                .map_err(flash_error)?;
            *entry = OtaSelectEntry::decode(&buf.0);
        }
        Ok(entries)
    }

    /// Rewrites one copy: erases its sector, then writes the 32-byte entry.
    pub(super) async fn write_entry(
        &mut self,
        sector: u8,
        entry: &OtaSelectEntry,
    ) -> Result<(), OtaError> {
        let start = self.sector_start(sector);
        let end = start
            .checked_add(OTADATA_SECTOR_LEN)
            .ok_or(OtaError::InvalidRegion)?;
        self.flash.erase(start, end).await.map_err(flash_error)?;
        let buf = AlignedBuf(entry.encode());
        self.flash.write(start, &buf.0).await.map_err(flash_error)
    }

    /// Reads `otadata` and decides it the way the bootloader does: the
    /// active entry (the bootable one with the highest `ota_seq`; the second
    /// copy wins a tie), the other copy if it is bootable, or why there is
    /// none. Writes nothing.
    ///
    /// # Errors
    ///
    /// [`OtaError::Flash`].
    pub async fn inspect(&mut self) -> Result<OtaStatus, OtaError> {
        let entries = self.read_entries().await?;
        Ok(status_of(&entries))
    }

    /// May the collar, running from `running`, download an update now? Not
    /// while `otadata` selects `running` and it is still `New` or
    /// `PendingVerify`: the other slot, the one the update would overwrite,
    /// holds the image a rollback boots. Call it before the first byte of
    /// an [`OtaWriter`](super::OtaWriter) is written. Writes nothing.
    ///
    /// # Errors
    ///
    /// [`OtaError::RunningUnconfirmed`]; [`OtaError::Flash`].
    pub async fn check_update_allowed(&mut self, running: OtaSlot) -> Result<(), OtaError> {
        let unconfirmed = self
            .inspect()
            .await?
            .active()
            .is_some_and(|entry| entry.slot() == running && entry.needs_verification());
        if unconfirmed {
            Err(OtaError::RunningUnconfirmed(running))
        } else {
            Ok(())
        }
    }

    /// Activates `target` for the next boot: writes an entry with the next
    /// `ota_seq` above every valid one that maps to `target`, in state
    /// [`OtaImageState::New`], into the copy that is **not** active (the
    /// first copy if none is). The active copy is not touched, so a power
    /// cut leaves the current selection in place. Returns the sequence.
    ///
    /// Call it only after
    /// [`OtaWriter::finish_and_verify`](super::OtaWriter::finish_and_verify)
    /// succeeded for `target`.
    ///
    /// # Errors
    ///
    /// [`OtaError::Flash`] or [`OtaError::SequenceExhausted`].
    pub async fn select_next_slot(&mut self, target: OtaSlot) -> Result<u32, OtaError> {
        let entries = self.read_entries().await?;
        let highest = entries
            .iter()
            .filter(|entry| entry.is_valid())
            .map(|entry| entry.ota_seq)
            .max()
            .unwrap_or(0);
        let seq = next_seq_for(highest, target).ok_or(OtaError::SequenceExhausted)?;
        let sector = match active_index(&entries) {
            Some(active) => 1 - active,
            None => 0,
        };
        self.write_entry(sector, &OtaSelectEntry::new(seq, OtaImageState::New))
            .await?;
        Ok(seq)
    }

    /// Confirms the running image: if the active entry selects `running`
    /// and is `New` or `PendingVerify`, rewrites it as
    /// [`OtaImageState::Valid`] and returns `true`. Returns `false` without
    /// writing if it is already confirmed (or `Undefined`), or if `otadata`
    /// has no active entry (`app0` booted by the bootloader's fallback).
    ///
    /// # Errors
    ///
    /// [`OtaError::SlotMismatch`] (nothing written) if the active entry
    /// selects the other slot; [`OtaError::Flash`].
    pub async fn mark_current_valid(&mut self, running: OtaSlot) -> Result<bool, OtaError> {
        let OtaStatus::Active { sector, entry, .. } = self.inspect().await? else {
            return Ok(false);
        };
        if entry.slot() != running {
            return Err(OtaError::SlotMismatch {
                selected: entry.slot(),
                running,
            });
        }
        if !entry.needs_verification() {
            return Ok(false);
        }
        self.write_entry(sector, &entry.with_state(OtaImageState::Valid))
            .await?;
        Ok(true)
    }

    /// Rejects the running image: marks the active entry
    /// [`OtaImageState::Invalid`] so the bootloader boots the other slot
    /// from the next reset on, and returns that slot.
    ///
    /// Refused unless the rollback is certain to boot `running.other()`:
    /// the other copy holds a bootable entry for it, or (running `app1`)
    /// the other copy holds no bootable entry at all, in which case the
    /// bootloader falls back to `app0`.
    ///
    /// # Errors
    ///
    /// [`OtaError::NoRollbackTarget`] or [`OtaError::SlotMismatch`]
    /// (nothing written); [`OtaError::Flash`].
    pub async fn mark_current_invalid_and_rollback(
        &mut self,
        running: OtaSlot,
    ) -> Result<OtaSlot, OtaError> {
        let OtaStatus::Active {
            sector,
            entry,
            fallback,
        } = self.inspect().await?
        else {
            // `app0` booted by the bootloader's own fallback: nothing older.
            return Err(OtaError::NoRollbackTarget);
        };
        if entry.slot() != running {
            return Err(OtaError::SlotMismatch {
                selected: entry.slot(),
                running,
            });
        }
        let target = running.other();
        let reachable = match fallback {
            Some(fallback) => fallback.slot() == target,
            None => target == OtaSlot::App0,
        };
        if !reachable {
            return Err(OtaError::NoRollbackTarget);
        }
        self.write_entry(sector, &entry.with_state(OtaImageState::Invalid))
            .await?;
        Ok(target)
    }

    /// The boot verification gate: if the running image is awaiting
    /// verification, confirms it when `healthy`
    /// ([`Self::mark_current_valid`]) or rejects it otherwise
    /// ([`Self::mark_current_invalid_and_rollback`]; the caller then
    /// resets). Anything else is left alone.
    ///
    /// # Errors
    ///
    /// As the two calls above.
    pub async fn confirm_boot(
        &mut self,
        running: OtaSlot,
        healthy: bool,
    ) -> Result<BootVerdict, OtaError> {
        let pending = self
            .inspect()
            .await?
            .active()
            .is_some_and(|entry| entry.slot() == running && entry.needs_verification());
        if !pending {
            return Ok(BootVerdict::NothingPending);
        }
        if healthy {
            self.mark_current_valid(running).await?;
            Ok(BootVerdict::MarkedValid)
        } else {
            self.mark_current_invalid_and_rollback(running)
                .await
                .map(BootVerdict::RolledBack)
        }
    }
}

/// The index of the copy the bootloader selects (ESP-IDF
/// `bootloader_common_get_active_otadata`): the bootable one with the
/// highest `ota_seq`. On a tie the **second** copy wins, as in ESP-IDF's
/// `bootloader_common_select_otadata` (`s[0].ota_seq > s[1].ota_seq ? 0 :
/// 1`) and esp-bootloader-esp-idf's `current_slot`.
pub(super) fn active_index(entries: &[OtaSelectEntry; 2]) -> Option<u8> {
    let [first, second] = entries;
    match (first.is_bootable(), second.is_bootable()) {
        (true, true) if first.ota_seq > second.ota_seq => Some(0),
        (true, true) | (false, true) => Some(1),
        (true, false) => Some(0),
        (false, false) => None,
    }
}

fn status_of(entries: &[OtaSelectEntry; 2]) -> OtaStatus {
    if entries.iter().all(OtaSelectEntry::is_uninitialized) {
        return OtaStatus::Uninitialized;
    }
    let Some(sector) = active_index(entries) else {
        return OtaStatus::NoBootableEntry;
    };
    let pick = |index: u8| entries.get(usize::from(index)).copied();
    match pick(sector) {
        Some(entry) => OtaStatus::Active {
            sector,
            entry,
            fallback: pick(1 - sector).filter(OtaSelectEntry::is_bootable),
        },
        None => OtaStatus::NoBootableEntry,
    }
}

/// The smallest `ota_seq` above `highest` that maps to `target`, if any is
/// left below the reserved `0xFFFF_FFFF`.
pub(super) fn next_seq_for(highest: u32, target: OtaSlot) -> Option<u32> {
    let next = highest.checked_add(1)?;
    let seq = if OtaSlot::from_seq(next) == target {
        next
    } else {
        next.checked_add(1)?
    };
    (seq != UNINITIALIZED_SEQ).then_some(seq)
}
