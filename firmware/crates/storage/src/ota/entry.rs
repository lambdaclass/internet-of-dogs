//! One `otadata` copy: the app slots, the image states and the 32-byte
//! select entry with its CRC.

use core::fmt;

use tracker_core::wire::crc32_update;

/// Partition label of app slot 0, `ota_0` (must match `partitions.csv`).
pub const APP0_PARTITION_LABEL: &str = "app0";

/// Partition label of app slot 1, `ota_1` (must match `partitions.csv`).
pub const APP1_PARTITION_LABEL: &str = "app1";

/// Encoded size of an [`OtaSelectEntry`].
pub const OTA_SELECT_ENTRY_LEN: usize = 32;

/// `ota_seq` of an erased entry.
pub(super) const UNINITIALIZED_SEQ: u32 = u32::MAX;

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
    !crc32_update(0, &ota_seq.to_le_bytes())
}

/// One of the two OTA app slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OtaSlot {
    /// `app0`, subtype `ota_0` (what a fresh `espflash flash` boots).
    App0,
    /// `app1`, subtype `ota_1`.
    App1,
}

impl OtaSlot {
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
    pub(super) const fn is_marked_unbootable(&self) -> bool {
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
