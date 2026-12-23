//! Power-loss-safe, wear-levelled persistence for the internet-of-dogs collar.
//!
//! Two raw data partitions declared in the board's `partitions.csv` are
//! managed with [`sequential_storage`] (CRC-protected items, page-based wear
//! levelling, automatic repair after an interrupted write or erase):
//!
//! - [`CONFIG_PARTITION_LABEL`]: [`ConfigStore`], a key/value map holding
//!   the [`tracker_core::DeviceConfig`], the runtime [`ProvisioningData`]
//!   (device identity, bearer token, backend, APN), and the backend's CA
//!   certificate in chunks ([`ca_cert`]) with a record of the copy last
//!   written into the modem ([`CaSyncState`]).
//! - [`TELEMETRY_PARTITION_LABEL`]: [`TelemetryQueue`], a FIFO ring of
//!   [`tracker_core::TelemetryFix`]es awaiting upload. It implements
//!   [`tracker_core::ports::TelemetryQueuePort`]; when full it evicts the
//!   oldest fixes, so a collar offline for weeks never wedges.
//!
//! Every item starts with a [`StoredRecordHeader`] so that a firmware update
//! (or an OTA rollback) can recognise, migrate, or safely discard records
//! written by another format instead of misinterpreting them. Payloads are
//! compact little-endian layouts ([`codec`]) and decoding re-validates every
//! field, so corrupted or foreign bytes can never produce an invalid fix or
//! configuration.
//!
//! `sim_flash::SimNorFlash` (feature `sim`) is an in-memory NOR flash with
//! ESP32-S3 geometry and power-cut injection, used by the power-loss tests, the host
//! simulator, and the board's on-target storage self-test.
//!
//! [`console::ProvisioningConsole`] is the line-oriented provisioning console
//! the board serves on USB-Serial-JTAG (and the host tests drive directly);
//! [`sha256`] identifies the stored CA certificate.
//!
//! [`ota`] is the dual-slot OTA engine over the `app0`/`app1` slots and the
//! ESP-IDF `otadata` partition: a streaming image writer with SHA-256
//! stream and flash read-back verification, and the bootloader's slot
//! selection, confirmation and rollback records.
//!
//! The crate is `#![no_std]`, allocation-free and free of `unsafe`.

#![no_std]

// Unit tests use `std` (strings, vectors, formatting); the library never does.
#[cfg(test)]
extern crate std;

pub mod ca_cert;
pub mod codec;
mod config_store;
pub mod console;
pub mod ota;
pub mod provisioning;
mod queue;
pub mod sha256;
#[cfg(any(test, feature = "sim"))]
pub mod sim_flash;

use core::fmt;
use core::ops::Range;

use embedded_storage_async::nor_flash::{NorFlash, NorFlashError, NorFlashErrorKind};
use tracker_core::{ConfigError, FixError};

pub use ca_cert::{
    CA_CHUNK_BYTES, CaCertError, CaCertMeta, CaSyncState, MAX_CA_CHUNKS, MAX_STORED_CA_PEM_BYTES,
};
pub use codec::{decode_config, decode_fix, encode_config, encode_fix};
pub use config_store::{CaSyncStatus, ConfigStore, keys as config_keys};
pub use provisioning::{
    DEVICE_TOKEN_LEN, MAX_APN_LEN, MAX_BACKEND_URL_LEN, MAX_CA_CERT_NAME_LEN, ProvisioningData,
    ProvisioningError, ProvisioningField, Redacted, decode_provisioning, encode_provisioning,
};
pub use queue::{QueueStats, TelemetryQueue};

/// Current on-flash format version. Bump on any incompatible payload change.
pub const FORMAT_VERSION: u8 = 1;

/// Magic bytes opening every record (`"PT"`, from the project's former name
/// `pet-tracker`; unchanged so records already in flash still decode).
pub const RECORD_MAGIC: [u8; 2] = *b"PT";

/// Largest payload a single record may carry.
///
/// Bounds every read driven by an on-flash length field, so a corrupted
/// header can never request an unbounded buffer.
pub const MAX_PAYLOAD_LEN: usize = 512;

/// Partition label of the configuration store (must match `partitions.csv`).
pub const CONFIG_PARTITION_LABEL: &str = "config";

/// Partition label of the telemetry queue (must match `partitions.csv`).
pub const TELEMETRY_PARTITION_LABEL: &str = "telemetry";

/// What a record contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RecordKind {
    /// Device configuration entry.
    Config = 1,
    /// Queued telemetry fix.
    Telemetry = 2,
    /// Runtime provisioning ([`ProvisioningData`]).
    Provisioning = 3,
    /// Metadata (commit record) of the stored CA certificate
    /// ([`CaCertMeta`]).
    CaCertMeta = 4,
    /// One chunk of the stored CA certificate ([`ca_cert`]).
    CaCertChunk = 5,
    /// The CA certificate last provisioned into the modem ([`CaSyncState`]).
    CaSync = 6,
}

impl RecordKind {
    /// Every kind, in code order.
    pub const ALL: [Self; 6] = [
        Self::Config,
        Self::Telemetry,
        Self::Provisioning,
        Self::CaCertMeta,
        Self::CaCertChunk,
        Self::CaSync,
    ];
}

impl TryFrom<u8> for RecordKind {
    type Error = StorageError;

    fn try_from(value: u8) -> Result<Self, StorageError> {
        match value {
            1 => Ok(Self::Config),
            2 => Ok(Self::Telemetry),
            3 => Ok(Self::Provisioning),
            4 => Ok(Self::CaCertMeta),
            5 => Ok(Self::CaCertChunk),
            6 => Ok(Self::CaSync),
            other => Err(StorageError::UnknownRecordKind(other)),
        }
    }
}

/// Fixed-size header that precedes every stored payload.
///
/// Wire layout ([`Self::ENCODED_LEN`] bytes, little-endian):
///
/// | Offset | Size | Field                       |
/// | ------ | ---- | --------------------------- |
/// | 0      | 2    | magic, [`RECORD_MAGIC`]     |
/// | 2      | 1    | format version              |
/// | 3      | 1    | [`RecordKind`]              |
/// | 4      | 2    | payload length (`u16` LE)   |
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StoredRecordHeader {
    version: u8,
    kind: RecordKind,
    payload_len: u16,
}

impl StoredRecordHeader {
    /// Encoded size in bytes.
    pub const ENCODED_LEN: usize = 6;

    /// Header for a new record in the current [`FORMAT_VERSION`].
    ///
    /// # Errors
    ///
    /// [`StorageError::PayloadTooLarge`] if `payload_len > MAX_PAYLOAD_LEN`.
    pub const fn new(kind: RecordKind, payload_len: usize) -> Result<Self, StorageError> {
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(StorageError::PayloadTooLarge {
                len: payload_len,
                max: MAX_PAYLOAD_LEN,
            });
        }
        Ok(Self {
            version: FORMAT_VERSION,
            kind,
            // Lossless: MAX_PAYLOAD_LEN fits in u16 (checked below).
            payload_len: payload_len as u16,
        })
    }

    /// Format version the record was written with.
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// What the record contains.
    #[must_use]
    pub const fn kind(&self) -> RecordKind {
        self.kind
    }

    /// Payload length in bytes.
    #[must_use]
    pub const fn payload_len(&self) -> usize {
        self.payload_len as usize
    }

    /// Serialises the header.
    #[must_use]
    pub const fn encode(&self) -> [u8; Self::ENCODED_LEN] {
        let [magic0, magic1] = RECORD_MAGIC;
        let [len0, len1] = self.payload_len.to_le_bytes();
        [magic0, magic1, self.version, self.kind as u8, len0, len1]
    }

    /// Parses a header from the start of `bytes`. Trailing bytes (the payload)
    /// are ignored.
    ///
    /// # Errors
    ///
    /// [`StorageError::Truncated`], [`StorageError::BadMagic`],
    /// [`StorageError::UnsupportedVersion`], [`StorageError::UnknownRecordKind`],
    /// or [`StorageError::PayloadTooLarge`].
    pub fn decode(bytes: &[u8]) -> Result<Self, StorageError> {
        let Some(&[magic0, magic1, version, kind, len0, len1]) =
            bytes.first_chunk::<{ Self::ENCODED_LEN }>()
        else {
            return Err(StorageError::Truncated {
                needed: Self::ENCODED_LEN,
                available: bytes.len(),
            });
        };
        if [magic0, magic1] != RECORD_MAGIC {
            return Err(StorageError::BadMagic);
        }
        if version != FORMAT_VERSION {
            return Err(StorageError::UnsupportedVersion(version));
        }
        let kind = RecordKind::try_from(kind)?;
        let payload_len = u16::from_le_bytes([len0, len1]);
        if usize::from(payload_len) > MAX_PAYLOAD_LEN {
            return Err(StorageError::PayloadTooLarge {
                len: usize::from(payload_len),
                max: MAX_PAYLOAD_LEN,
            });
        }
        Ok(Self {
            version,
            kind,
            payload_len,
        })
    }
}

const _: () = assert!(MAX_PAYLOAD_LEN <= u16::MAX as usize);

/// Storage failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StorageError {
    /// Fewer bytes than a complete header.
    Truncated {
        /// Bytes required.
        needed: usize,
        /// Bytes available.
        available: usize,
    },
    /// The record does not start with [`RECORD_MAGIC`].
    BadMagic,
    /// The record was written by an unknown format version.
    UnsupportedVersion(u8),
    /// The record kind byte is not a known [`RecordKind`].
    UnknownRecordKind(u8),
    /// The payload exceeds [`MAX_PAYLOAD_LEN`].
    PayloadTooLarge {
        /// Payload length in bytes.
        len: usize,
        /// Largest allowed payload in bytes.
        max: usize,
    },
    /// An output buffer is too small for the encoded record.
    BufferTooSmall {
        /// Bytes required.
        needed: usize,
        /// Bytes available.
        available: usize,
    },
    /// The record holds another kind of data than requested.
    UnexpectedRecordKind {
        /// Requested kind.
        expected: RecordKind,
        /// Stored kind.
        found: RecordKind,
    },
    /// The payload length does not match its header or its own layout.
    LengthMismatch {
        /// Length required.
        expected: usize,
        /// Length found.
        found: usize,
    },
    /// A payload field holds a value its layout does not allow.
    InvalidEncoding(&'static str),
    /// The stored fix fails [`tracker_core::TelemetryFix`] validation.
    InvalidFix(FixError),
    /// The stored configuration fails [`tracker_core::DeviceConfig::validate`].
    InvalidConfig(ConfigError),
    /// The provisioning record fails [`ProvisioningData::new`]'s validation.
    InvalidProvisioning(ProvisioningError),
    /// The CA certificate (or its name) is not storable.
    InvalidCaCert(CaCertError),
    /// The flash range is not usable: misaligned to erase pages, fewer than
    /// two pages, or beyond the device.
    InvalidRegion,
    /// The flash driver failed.
    Flash(NorFlashErrorKind),
    /// The flash contents are corrupted beyond `sequential-storage`'s
    /// automatic repair.
    Corrupted,
    /// No space left (the queue evicts instead; the map should never fill).
    Full,
    /// An item is larger than one flash page can hold.
    ItemTooBig,
    /// `sequential-storage` reported an internal inconsistency.
    Internal,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => {
                write!(f, "record truncated: need {needed} bytes, have {available}")
            }
            Self::BadMagic => f.write_str("record magic mismatch"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported record format version {version}")
            }
            Self::UnknownRecordKind(kind) => write!(f, "unknown record kind {kind}"),
            Self::PayloadTooLarge { len, max } => {
                write!(f, "payload of {len} bytes exceeds the {max}-byte limit")
            }
            Self::BufferTooSmall { needed, available } => {
                write!(f, "buffer too small: need {needed} bytes, have {available}")
            }
            Self::UnexpectedRecordKind { expected, found } => {
                write!(f, "expected a {expected:?} record, found {found:?}")
            }
            Self::LengthMismatch { expected, found } => {
                write!(
                    f,
                    "payload length {found} does not match the expected {expected}"
                )
            }
            Self::InvalidEncoding(what) => write!(f, "invalid encoding: {what}"),
            Self::InvalidFix(error) => write!(f, "stored fix is invalid: {error}"),
            Self::InvalidConfig(error) => write!(f, "stored configuration is invalid: {error}"),
            Self::InvalidProvisioning(error) => write!(f, "provisioning is invalid: {error}"),
            Self::InvalidCaCert(error) => write!(f, "{error}"),
            Self::InvalidRegion => f.write_str("flash region is misaligned or too small"),
            Self::Flash(kind) => write!(f, "flash driver error: {kind:?}"),
            Self::Corrupted => f.write_str("flash contents are corrupted"),
            Self::Full => f.write_str("storage is full"),
            Self::ItemTooBig => f.write_str("item does not fit in a flash page"),
            Self::Internal => f.write_str("internal storage inconsistency"),
        }
    }
}

impl core::error::Error for StorageError {}

impl From<FixError> for StorageError {
    fn from(error: FixError) -> Self {
        Self::InvalidFix(error)
    }
}

impl From<ConfigError> for StorageError {
    fn from(error: ConfigError) -> Self {
        Self::InvalidConfig(error)
    }
}

impl From<ProvisioningError> for StorageError {
    fn from(error: ProvisioningError) -> Self {
        Self::InvalidProvisioning(error)
    }
}

impl From<CaCertError> for StorageError {
    fn from(error: CaCertError) -> Self {
        Self::InvalidCaCert(error)
    }
}

impl<E: NorFlashError> From<sequential_storage::Error<E>> for StorageError {
    fn from(error: sequential_storage::Error<E>) -> Self {
        use sequential_storage::Error;
        match error {
            Error::Storage { value, .. } => Self::Flash(value.kind()),
            Error::FullStorage => Self::Full,
            Error::Corrupted { .. } => Self::Corrupted,
            Error::ItemTooBig => Self::ItemTooBig,
            // The stores always lend `MAX_RECORD_LEN`-byte scratch buffers.
            Error::BufferTooSmall(needed) => Self::BufferTooSmall {
                needed,
                available: MAX_RECORD_LEN,
            },
            // LogicBug, BufferTooBig, SerializationError and future variants.
            _ => Self::Internal,
        }
    }
}

/// `true` for `sequential-storage` errors that only an erase of the region
/// recovers from: corruption its automatic repair could not fix, an internal
/// inconsistency, or an item too large for any scratch buffer (which could
/// never be read, and so never popped).
fn needs_format<E>(error: &sequential_storage::Error<E>) -> bool {
    matches!(
        error,
        sequential_storage::Error::Corrupted { .. }
            | sequential_storage::Error::LogicBug { .. }
            | sequential_storage::Error::BufferTooSmall(_)
    )
}

/// Checks that `range` is a usable `sequential-storage` region of `flash`:
/// aligned to erase pages, at least two pages long, inside the device.
fn check_region<F: NorFlash>(flash: &F, range: &Range<u32>) -> Result<(), StorageError> {
    let page = u32::try_from(F::ERASE_SIZE).map_err(|_| StorageError::InvalidRegion)?;
    let end = usize::try_from(range.end).map_err(|_| StorageError::InvalidRegion)?;
    let aligned = page > 0 && range.start.is_multiple_of(page) && range.end.is_multiple_of(page);
    let pages = range
        .end
        .saturating_sub(range.start)
        .checked_div(page)
        .unwrap_or(0);
    if aligned && pages >= 2 && end <= flash.capacity() {
        Ok(())
    } else {
        Err(StorageError::InvalidRegion)
    }
}

/// A 4-byte-aligned scratch buffer: some flash drivers (and the simulator)
/// require word-aligned source buffers for writes.
#[derive(Clone, Copy, Debug)]
#[repr(C, align(4))]
struct AlignedBuf<const N: usize>([u8; N]);

impl<const N: usize> AlignedBuf<N> {
    const fn new() -> Self {
        Self([0; N])
    }
}

/// Largest record either store accepts: header plus [`MAX_PAYLOAD_LEN`],
/// rounded up to the 4-byte flash word. Scratch buffers use this size so a
/// record written by a newer firmware (e.g. after an OTA rollback) can still
/// be read and skipped instead of wedging the store.
const MAX_RECORD_LEN: usize =
    (StoredRecordHeader::ENCODED_LEN + MAX_PAYLOAD_LEN).next_multiple_of(4);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips() {
        for kind in RecordKind::ALL {
            for len in [0, 1, 37, MAX_PAYLOAD_LEN] {
                let header = StoredRecordHeader::new(kind, len).unwrap();
                assert_eq!(StoredRecordHeader::decode(&header.encode()), Ok(header));
                assert_eq!(header.version(), FORMAT_VERSION);
                assert_eq!(header.kind(), kind);
                assert_eq!(header.payload_len(), len);
            }
        }
    }

    #[test]
    fn wire_layout_is_stable() {
        let header = StoredRecordHeader::new(RecordKind::Telemetry, 0x0123).unwrap();
        assert_eq!(header.encode(), [b'P', b'T', FORMAT_VERSION, 2, 0x23, 0x01]);
    }

    #[test]
    fn decode_ignores_trailing_payload() {
        let header = StoredRecordHeader::new(RecordKind::Config, 3).unwrap();
        let mut record = [0xAA_u8; StoredRecordHeader::ENCODED_LEN + 3];
        record[..StoredRecordHeader::ENCODED_LEN].copy_from_slice(&header.encode());
        assert_eq!(StoredRecordHeader::decode(&record), Ok(header));
    }

    #[test]
    fn rejects_oversized_payloads() {
        assert_eq!(
            StoredRecordHeader::new(RecordKind::Telemetry, MAX_PAYLOAD_LEN + 1),
            Err(StorageError::PayloadTooLarge {
                len: MAX_PAYLOAD_LEN + 1,
                max: MAX_PAYLOAD_LEN,
            })
        );
        let mut bytes = StoredRecordHeader::new(RecordKind::Telemetry, 0)
            .unwrap()
            .encode();
        bytes[4..6].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(matches!(
            StoredRecordHeader::decode(&bytes),
            Err(StorageError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn rejects_corrupted_headers() {
        let good = StoredRecordHeader::new(RecordKind::Config, 4)
            .unwrap()
            .encode();

        assert_eq!(
            StoredRecordHeader::decode(&good[..5]),
            Err(StorageError::Truncated {
                needed: 6,
                available: 5
            })
        );
        assert!(matches!(
            StoredRecordHeader::decode(&[]),
            Err(StorageError::Truncated { .. })
        ));

        let mut bad_magic = good;
        bad_magic[0] = b'X';
        assert_eq!(
            StoredRecordHeader::decode(&bad_magic),
            Err(StorageError::BadMagic)
        );

        let mut bad_version = good;
        bad_version[2] = FORMAT_VERSION + 1;
        assert_eq!(
            StoredRecordHeader::decode(&bad_version),
            Err(StorageError::UnsupportedVersion(FORMAT_VERSION + 1))
        );

        let mut bad_kind = good;
        bad_kind[3] = 0xEE;
        assert_eq!(
            StoredRecordHeader::decode(&bad_kind),
            Err(StorageError::UnknownRecordKind(0xEE))
        );
    }

    #[test]
    fn record_kind_codes_are_stable() {
        for (kind, code) in RecordKind::ALL.into_iter().zip(1_u8..) {
            assert_eq!(kind as u8, code);
            assert_eq!(RecordKind::try_from(code), Ok(kind));
        }
        assert_eq!(
            RecordKind::try_from(7),
            Err(StorageError::UnknownRecordKind(7))
        );
    }

    #[test]
    fn erased_flash_is_not_a_record() {
        // NOR flash erases to 0xFF; an erased slot must never decode.
        assert_eq!(
            StoredRecordHeader::decode(&[0xFF; StoredRecordHeader::ENCODED_LEN]),
            Err(StorageError::BadMagic)
        );
    }
}
