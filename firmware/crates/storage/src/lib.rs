//! Versioned on-flash record envelope shared by the configuration store and
//! the telemetry queue.
//!
//! From M1 on, records are persisted with `sequential-storage` (power-loss
//! safe, wear-levelled, CRC-protected items) in two raw data partitions
//! declared in the board's `partitions.csv`:
//!
//! - [`CONFIG_PARTITION_LABEL`]: key/value device configuration.
//! - [`TELEMETRY_PARTITION_LABEL`]: FIFO queue of fixes awaiting upload.
//!
//! Every item starts with a [`StoredRecordHeader`] so that a firmware update
//! can recognise, migrate, or safely discard records written by an older
//! format instead of misinterpreting them.

#![no_std]

use core::fmt;

/// Current on-flash format version. Bump on any incompatible payload change.
pub const FORMAT_VERSION: u8 = 1;

/// Magic bytes opening every record (`"PT"`, pet-tracker).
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
}

impl TryFrom<u8> for RecordKind {
    type Error = StorageError;

    fn try_from(value: u8) -> Result<Self, StorageError> {
        match value {
            1 => Ok(Self::Config),
            2 => Ok(Self::Telemetry),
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
        }
    }
}

impl core::error::Error for StorageError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips() {
        for kind in [RecordKind::Config, RecordKind::Telemetry] {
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
    fn erased_flash_is_not_a_record() {
        // NOR flash erases to 0xFF; an erased slot must never decode.
        assert_eq!(
            StoredRecordHeader::decode(&[0xFF; StoredRecordHeader::ENCODED_LEN]),
            Err(StorageError::BadMagic)
        );
    }
}
