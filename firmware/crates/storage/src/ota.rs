//! Dual-slot over-the-air updates in the ESP-IDF layout, with automatic
//! rollback.
//!
//! The board's `partitions.csv` declares two app slots, `app0` (`ota_0`) and
//! `app1` (`ota_1`), and the 8 KiB `otadata` partition that tells the
//! ESP-IDF second-stage bootloader which one to boot. This module is the
//! portable engine over both, generic over any `embedded-storage-async`
//! [`NorFlash`] (the board's partition windows on target, [`SimNorFlash`] on
//! the host and in the on-target self-test):
//!
//! - [`OtaWriter`] streams a new image into the **inactive** slot: it
//!   refuses to touch the running slot, checks the ESP image magic
//!   ([`ESP_IMAGE_MAGIC`]), erases each sector right before its first byte
//!   is programmed, hashes the stream with [`Sha256`], and on
//!   [`OtaWriter::finish_and_verify`] compares the digest and then reads the
//!   whole image back from flash and hashes it again, so no bit that did not
//!   reach the flash intact can ever be activated.
//! - [`OtaDataStore`] reads and writes `otadata` exactly as the ESP-IDF
//!   bootloader does ([`OtaSelectEntry`], [`otadata_crc32`]):
//!   [`OtaDataStore::select_next_slot`] activates a verified image by
//!   writing **only** the inactive copy, [`OtaDataStore::mark_current_valid`]
//!   confirms a booted image, and
//!   [`OtaDataStore::mark_current_invalid_and_rollback`] rejects it so the
//!   bootloader boots the previous one.
//!
//! # `otadata` format (ESP-IDF `esp_ota_select_entry_t`)
//!
//! Two copies, one per 4 KiB sector (offsets `0x0000` and `0x1000`), each a
//! 32-byte little-endian entry:
//!
//! | Bytes    | Field                                                    |
//! | -------- | -------------------------------------------------------- |
//! | `0..4`   | `ota_seq` (`0xFFFF_FFFF`: erased)                        |
//! | `4..24`  | `seq_label` (unused by the bootloader; written `0xFF`)   |
//! | `24..28` | `ota_state` ([`OtaImageState`])                          |
//! | `28..32` | `crc`: [`otadata_crc32`] of the `ota_seq` bytes **only** |
//!
//! The bootloader boots slot `(ota_seq - 1) % 2` of the valid entry with the
//! highest `ota_seq`, ignoring entries whose CRC does not match or whose
//! state is `Invalid` or `Aborted`. With both copies erased (a fresh flash)
//! it boots `app0`. Built with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`, it
//! also turns a `New` entry into `PendingVerify` when it boots it, and a
//! `PendingVerify` entry into `Aborted` on the next boot (the image never
//! confirmed itself), which rolls back automatically.
//! [`OtaDataStore::simulate_bootloader_boot`] models exactly that.
//!
//! # Power loss
//!
//! Every `otadata` change rewrites a single copy (erase, then one 32-byte
//! write); the other copy is never touched in the same operation. A cut at
//! any point leaves the rewritten copy either intact, erased, or torn (its
//! CRC no longer matches), and the bootloader then falls back to the other
//! copy, or to `app0`. `tests/ota_power_loss.rs` replays a cut at every
//! write and erase of every operation and checks that the simulated
//! bootloader always selects a slot holding a complete, verified image.
//!
//! The module is `no_std`, allocation-free and free of `unsafe`: entries are
//! encoded and decoded field by field, never transmuted.

use core::fmt;
use core::ops::Range;

use embedded_storage_async::nor_flash::{NorFlash, NorFlashError, NorFlashErrorKind};

use crate::AlignedBuf;
use crate::sha256::{DIGEST_LEN, Sha256};

/// Partition label of the OTA data partition (must match `partitions.csv`).
pub const OTADATA_PARTITION_LABEL: &str = "otadata";

/// Partition label of app slot 0, `ota_0` (must match `partitions.csv`).
pub const APP0_PARTITION_LABEL: &str = "app0";

/// Partition label of app slot 1, `ota_1` (must match `partitions.csv`).
pub const APP1_PARTITION_LABEL: &str = "app1";

/// Size of the `otadata` partition: two copies, one per sector.
pub const OTADATA_LEN: u32 = 0x2000;

/// Size of one `otadata` copy's sector (the flash erase unit).
pub const OTADATA_SECTOR_LEN: u32 = 0x1000;

/// Encoded size of an [`OtaSelectEntry`].
pub const OTA_SELECT_ENTRY_LEN: usize = 32;

/// First byte of every ESP32-family app image (`esp_image_header_t::magic`).
pub const ESP_IMAGE_MAGIC: u8 = 0xE9;

/// Bytes [`OtaWriter`] programs per flash write (one NOR page).
pub const OTA_WRITE_BLOCK: usize = 256;

/// Bytes [`OtaWriter::finish_and_verify`] reads back per flash read.
pub const OTA_READBACK_CHUNK: usize = 256;

/// `ota_seq` of an erased entry.
const UNINITIALIZED_SEQ: u32 = u32::MAX;

/// Reflected CRC-32 polynomial (`0x04C1_1DB7` bit-reversed).
const CRC32_POLY_REFLECTED: u32 = 0xEDB8_8320;

/// The CRC the ESP-IDF bootloader stores in an [`OtaSelectEntry`]: CRC-32
/// of the four little-endian `ota_seq` bytes with ESP-IDF's
/// `ALGO_CRC32_NORMAL` parameters (reflected polynomial `0xEDB8_8320`,
/// **initial value 0**, final XOR `0xFFFF_FFFF`; i.e. the ROM's
/// `esp_rom_crc32_le(UINT32_MAX, ..)`). Note the initial value: it is not
/// the IEEE CRC-32 (which starts from `0xFFFF_FFFF`).
///
/// ```
/// use storage::ota::otadata_crc32;
///
/// // The vectors of esp-bootloader-esp-idf 0.6.0 (`ota.rs` tests).
/// assert_eq!(otadata_crc32(1), 0x4743_989A);
/// assert_eq!(otadata_crc32(2), 0x55F6_3774);
/// assert_eq!(otadata_crc32(3), 0xED4A_5011);
/// ```
#[must_use]
pub fn otadata_crc32(ota_seq: u32) -> u32 {
    let mut crc: u32 = 0;
    for byte in ota_seq.to_le_bytes() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 0 {
                crc >> 1
            } else {
                (crc >> 1) ^ CRC32_POLY_REFLECTED
            };
        }
    }
    !crc
}

// ---------------------------------------------------------------------------
// Slots, states, entries
// ---------------------------------------------------------------------------

/// One of the two OTA app slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OtaSlot {
    /// `app0`, subtype `ota_0` (what a fresh `espflash flash` boots).
    App0,
    /// `app1`, subtype `ota_1`.
    App1,
}

impl OtaSlot {
    /// Both slots, in index order.
    pub const ALL: [Self; 2] = [Self::App0, Self::App1];

    /// The other slot.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::App0 => Self::App1,
            Self::App1 => Self::App0,
        }
    }

    /// The OTA app number: 0 for `app0`, 1 for `app1`.
    #[must_use]
    pub const fn index(self) -> u8 {
        match self {
            Self::App0 => 0,
            Self::App1 => 1,
        }
    }

    /// The partition label (`"app0"` / `"app1"`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::App0 => APP0_PARTITION_LABEL,
            Self::App1 => APP1_PARTITION_LABEL,
        }
    }

    /// The slot the bootloader maps `ota_seq` to with two OTA slots:
    /// `(ota_seq - 1) % 2` (with the bootloader's unsigned wrap for 0).
    #[must_use]
    pub const fn from_seq(seq: u32) -> Self {
        if seq.wrapping_sub(1).is_multiple_of(2) {
            Self::App0
        } else {
            Self::App1
        }
    }
}

impl fmt::Display for OtaSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.label())
    }
}

/// The `ota_state` of an [`OtaSelectEntry`] (ESP-IDF `esp_ota_img_states_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum OtaImageState {
    /// Activated, never booted. The bootloader turns it into
    /// [`Self::PendingVerify`] when it boots it.
    New = 0x0,
    /// Booted once and not yet confirmed. The bootloader turns it into
    /// [`Self::Aborted`] on the next boot (automatic rollback) unless the
    /// image marks itself [`Self::Valid`] or [`Self::Invalid`] first.
    PendingVerify = 0x1,
    /// Confirmed working by the image itself.
    Valid = 0x2,
    /// Rejected by the image itself; never booted again.
    Invalid = 0x3,
    /// Never confirmed; never booted again.
    Aborted = 0x4,
    /// No state recorded (an erased state word); bootable.
    Undefined = 0xFFFF_FFFF,
}

impl OtaImageState {
    /// Decodes a raw `ota_state` word; `None` for a value ESP-IDF does not
    /// define.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0x0 => Some(Self::New),
            0x1 => Some(Self::PendingVerify),
            0x2 => Some(Self::Valid),
            0x3 => Some(Self::Invalid),
            0x4 => Some(Self::Aborted),
            0xFFFF_FFFF => Some(Self::Undefined),
            _ => None,
        }
    }

    /// The raw `ota_state` word.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self as u32
    }

    /// The bootloader may boot an entry in this state: anything but
    /// [`Self::Invalid`] and [`Self::Aborted`].
    #[must_use]
    pub const fn is_bootable(self) -> bool {
        !matches!(self, Self::Invalid | Self::Aborted)
    }

    /// The image has not confirmed itself yet: [`Self::New`] or
    /// [`Self::PendingVerify`].
    #[must_use]
    pub const fn needs_verification(self) -> bool {
        matches!(self, Self::New | Self::PendingVerify)
    }
}

impl fmt::Display for OtaImageState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::New => "New",
            Self::PendingVerify => "PendingVerify",
            Self::Valid => "Valid",
            Self::Invalid => "Invalid",
            Self::Aborted => "Aborted",
            Self::Undefined => "Undefined",
        })
    }
}

/// One `otadata` copy (ESP-IDF `esp_ota_select_entry_t`, 32 bytes; see the
/// module docs for the layout).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OtaSelectEntry {
    /// OTA sequence number; the highest valid one is booted.
    pub ota_seq: u32,
    /// Unused by the bootloader.
    pub seq_label: [u8; 20],
    /// Raw [`OtaImageState`] word (kept raw: a corrupted value must be
    /// judged the way the bootloader judges it).
    pub ota_state: u32,
    /// [`otadata_crc32`] of `ota_seq`.
    pub crc: u32,
}

impl OtaSelectEntry {
    /// An erased entry (all `0xFF`).
    pub const ERASED: Self = Self {
        ota_seq: UNINITIALIZED_SEQ,
        seq_label: [0xFF; 20],
        ota_state: UNINITIALIZED_SEQ,
        crc: UNINITIALIZED_SEQ,
    };

    /// A well-formed entry: `seq_label` left erased, the CRC computed.
    #[must_use]
    pub fn new(ota_seq: u32, state: OtaImageState) -> Self {
        Self {
            ota_seq,
            seq_label: [0xFF; 20],
            ota_state: state.raw(),
            crc: otadata_crc32(ota_seq),
        }
    }

    /// The 32 on-flash bytes.
    #[must_use]
    pub fn encode(&self) -> [u8; OTA_SELECT_ENTRY_LEN] {
        let mut bytes = [0_u8; OTA_SELECT_ENTRY_LEN];
        let (seq, rest) = bytes.split_at_mut(4);
        let (label, rest) = rest.split_at_mut(20);
        let (state, crc) = rest.split_at_mut(4);
        seq.copy_from_slice(&self.ota_seq.to_le_bytes());
        label.copy_from_slice(&self.seq_label);
        state.copy_from_slice(&self.ota_state.to_le_bytes());
        crc.copy_from_slice(&self.crc.to_le_bytes());
        bytes
    }

    /// Parses 32 on-flash bytes. Never fails: validity is judged separately
    /// ([`Self::is_valid`], [`Self::is_bootable`]).
    #[must_use]
    pub fn decode(bytes: &[u8; OTA_SELECT_ENTRY_LEN]) -> Self {
        let (seq, rest) = bytes.split_at(4);
        let (label, rest) = rest.split_at(20);
        let (state, crc) = rest.split_at(4);
        let word = |field: &[u8]| {
            let mut word = [0_u8; 4];
            word.copy_from_slice(field);
            u32::from_le_bytes(word)
        };
        let mut seq_label = [0_u8; 20];
        seq_label.copy_from_slice(label);
        Self {
            ota_seq: word(seq),
            seq_label,
            ota_state: word(state),
            crc: word(crc),
        }
    }

    /// `ota_seq` is erased (`0xFFFF_FFFF`).
    #[must_use]
    pub const fn is_uninitialized(&self) -> bool {
        self.ota_seq == UNINITIALIZED_SEQ
    }

    /// Structurally valid: a set `ota_seq` with a matching CRC. Says nothing
    /// about the state (see [`Self::is_bootable`]).
    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.is_uninitialized() && self.crc == otadata_crc32(self.ota_seq)
    }

    /// The decoded state, `None` for a value ESP-IDF does not define.
    #[must_use]
    pub const fn state(&self) -> Option<OtaImageState> {
        OtaImageState::from_raw(self.ota_state)
    }

    /// ESP-IDF's `bootloader_common_ota_select_invalid`: erased, or marked
    /// `Invalid` / `Aborted`. (It does not look at the CRC.)
    #[must_use]
    const fn is_marked_unbootable(&self) -> bool {
        self.is_uninitialized()
            || self.ota_state == OtaImageState::Invalid.raw()
            || self.ota_state == OtaImageState::Aborted.raw()
    }

    /// The bootloader may select this entry (ESP-IDF's
    /// `bootloader_common_ota_select_valid`): valid, and not marked
    /// `Invalid` or `Aborted`. An undefined state value counts as bootable,
    /// as in the bootloader.
    #[must_use]
    pub fn is_bootable(&self) -> bool {
        self.is_valid() && !self.is_marked_unbootable()
    }

    /// The state is [`OtaImageState::New`] or [`OtaImageState::PendingVerify`].
    #[must_use]
    pub fn needs_verification(&self) -> bool {
        self.state().is_some_and(OtaImageState::needs_verification)
    }

    /// The slot this entry selects.
    #[must_use]
    pub const fn slot(&self) -> OtaSlot {
        OtaSlot::from_seq(self.ota_seq)
    }

    /// The same sequence in another state (CRC unchanged: it covers only
    /// the sequence).
    #[must_use]
    pub fn with_state(&self, state: OtaImageState) -> Self {
        Self::new(self.ota_seq, state)
    }
}

impl fmt::Display for OtaSelectEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_uninitialized() {
            return f.write_str("erased");
        }
        write!(f, "seq {} -> {}, ", self.ota_seq, self.slot())?;
        match self.state() {
            Some(state) => write!(f, "{state}")?,
            None => write!(f, "state {:#x}", self.ota_state)?,
        }
        if !self.is_valid() {
            f.write_str(" (CRC mismatch)")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Which SHA-256 comparison failed in [`OtaWriter::finish_and_verify`].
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
    /// inside the device; [`OTA_WRITE_BLOCK`] must be a multiple of the
    /// write size and divide the erase size.
    InvalidRegion,
    /// The update targets the slot the collar is running from. Checked
    /// before any flash access.
    TargetIsRunning(OtaSlot),
    /// The running image has not confirmed itself yet (`New` or
    /// `PendingVerify`): the other slot still holds the image a rollback
    /// boots, so no update may overwrite it
    /// ([`OtaDataStore::check_update_allowed`]; ESP-IDF's `esp_ota_begin`
    /// refuses the same with `ESP_ERR_OTA_ROLLBACK_INVALID_STATE`).
    RunningUnconfirmed(OtaSlot),
    /// The image does not start with [`ESP_IMAGE_MAGIC`] (the first byte
    /// received).
    BadImageMagic(u8),
    /// The image does not fit the slot.
    ImageTooLarge {
        /// Slot capacity, bytes.
        capacity: u32,
    },
    /// [`OtaWriter::finish_and_verify`] without a single byte written.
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

fn flash_error<E: NorFlashError>(error: E) -> OtaError {
    OtaError::Flash(error.kind())
}

// ---------------------------------------------------------------------------
// otadata
// ---------------------------------------------------------------------------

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

/// What [`OtaDataStore::simulate_bootloader_boot`] boots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BootSelection {
    /// The slot booted.
    pub slot: OtaSlot,
    /// The selected entry after the bootloader's own update (`New` becomes
    /// `PendingVerify`); `None` when it fell back to `app0` without one.
    pub entry: Option<OtaSelectEntry>,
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
    async fn write_entry(&mut self, sector: u8, entry: &OtaSelectEntry) -> Result<(), OtaError> {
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
    /// an [`OtaWriter`] is written. Writes nothing.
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
    /// Call it only after [`OtaWriter::finish_and_verify`] succeeded for
    /// `target`.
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

    /// Host-side model of the ESP-IDF second-stage bootloader (v5,
    /// `bootloader_utility_get_selected_boot_partition` built with
    /// `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`, no factory partition, two
    /// OTA slots, both images loadable), including its writes:
    ///
    /// 1. every `PendingVerify` copy becomes `Aborted` (it never confirmed);
    /// 2. if both copies are erased, `Invalid` or `Aborted`, it boots
    ///    `app0`, and if both are erased or fail their CRC it records
    ///    `ota_seq = 1`, `Valid` in the first copy (`set_actual_ota_seq`);
    /// 3. otherwise it boots the bootable entry with the highest `ota_seq`
    ///    (a `New` one becomes `PendingVerify`), or `app0` if none is
    ///    bootable.
    ///
    /// Used by the tests, `host-sim` and the board's OTA self-tests, which run
    /// on RAM flash. The real boot is the bootloader's own.
    ///
    /// # Errors
    ///
    /// [`OtaError::Flash`].
    pub async fn simulate_bootloader_boot(&mut self) -> Result<BootSelection, OtaError> {
        let mut entries = self.read_entries().await?;
        for (sector, entry) in (0_u8..).zip(entries.iter_mut()) {
            if entry.ota_state == OtaImageState::PendingVerify.raw() {
                *entry = OtaSelectEntry {
                    ota_state: OtaImageState::Aborted.raw(),
                    ..*entry
                };
                self.write_entry(sector, entry).await?;
            }
        }

        if entries.iter().all(OtaSelectEntry::is_marked_unbootable) {
            let initial = entries
                .iter()
                .all(|entry| entry.is_uninitialized() || !entry.is_valid());
            if !initial {
                return Ok(BootSelection {
                    slot: OtaSlot::App0,
                    entry: None,
                });
            }
            let entry = OtaSelectEntry::new(1, OtaImageState::Valid);
            self.write_entry(0, &entry).await?;
            return Ok(BootSelection {
                slot: OtaSlot::App0,
                entry: Some(entry),
            });
        }

        let Some((sector, mut entry)) = active_index(&entries)
            .and_then(|index| entries.get(usize::from(index)).map(|entry| (index, *entry)))
        else {
            // "ota data partition invalid and no factory, will try all
            // partitions": app0 boots, nothing is written.
            return Ok(BootSelection {
                slot: OtaSlot::App0,
                entry: None,
            });
        };
        if entry.ota_state == OtaImageState::New.raw() {
            entry = OtaSelectEntry {
                ota_state: OtaImageState::PendingVerify.raw(),
                ..entry
            };
            self.write_entry(sector, &entry).await?;
        }
        Ok(BootSelection {
            slot: entry.slot(),
            entry: Some(entry),
        })
    }
}

/// The index of the copy the bootloader selects (ESP-IDF
/// `bootloader_common_get_active_otadata`): the bootable one with the
/// highest `ota_seq`. On a tie the **second** copy wins, as in ESP-IDF's
/// `bootloader_common_select_otadata` (`s[0].ota_seq > s[1].ota_seq ? 0 :
/// 1`) and esp-bootloader-esp-idf's `current_slot`.
fn active_index(entries: &[OtaSelectEntry; 2]) -> Option<u8> {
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
fn next_seq_for(highest: u32, target: OtaSlot) -> Option<u32> {
    let next = highest.checked_add(1)?;
    let seq = if OtaSlot::from_seq(next) == target {
        next
    } else {
        next.checked_add(1)?
    };
    (seq != UNINITIALIZED_SEQ).then_some(seq)
}

// ---------------------------------------------------------------------------
// Image writer
// ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests;
