//! The backend's CA certificate, stored in chunks in the `config` partition.
//!
//! An `https://` backend needs its CA certificate in the SIM7080G file
//! system (`/customer/<name>`, written by `Modem::provision_ca_cert`). The
//! collar keeps its own copy in flash so that it can (re-)provision the modem
//! itself: after a modem swap, a firmware update, or a certificate rotation.
//!
//! A PEM certificate (at most [`MAX_STORED_CA_PEM_BYTES`]) does not fit in
//! one record ([`crate::MAX_PAYLOAD_LEN`] is 512 bytes, which keeps the
//! store's scratch buffer small), so [`crate::ConfigStore::save_ca_cert`]
//! splits it into up to [`MAX_CA_CHUNKS`] records of [`CA_CHUNK_BYTES`],
//! then commits a [`CaCertMeta`] record (name, length, chunk count, SHA-256)
//! **last**. Loading re-assembles the chunks and checks the length and the
//! hash, so a torn or rotten certificate is reported, never handed to the
//! modem.
//!
//! [`CaSyncState`] records which certificate (name and hash) was last
//! written into the modem successfully; a mismatch with the stored
//! [`CaCertMeta`] means the next wake has to provision it
//! ([`crate::ConfigStore::ca_needs_modem_sync`]).
//!
//! # Record payloads
//!
//! | Record          | Layout                                                              |
//! | --------------- | ------------------------------------------------------------------- |
//! | [`CaCertMeta`]  | name length (1), name, total length (`u16` LE), chunk count (1), SHA-256 (32) |
//! | [`CaSyncState`] | name length (1), name, SHA-256 (32)                                 |
//! | chunk           | chunk index (1), 1 to [`CA_CHUNK_BYTES`] PEM bytes                  |

use core::fmt;

use crate::codec::{Cursor, begin_record, end_record, open_record};
use crate::provisioning::{MAX_CA_CERT_NAME_LEN, validate_ca_cert_name};
use crate::sha256::{DIGEST_LEN, sha256};
use crate::{RecordKind, StorageError, StoredRecordHeader};

/// Largest CA certificate the store keeps, bytes of PEM. A single RSA-4096
/// root is about 2 KiB; ECDSA roots (e.g. ISRG Root X2) well under 1 KiB.
pub const MAX_STORED_CA_PEM_BYTES: usize = 3072;

/// PEM bytes per chunk record.
pub const CA_CHUNK_BYTES: usize = 384;

/// Most chunk records of one certificate.
pub const MAX_CA_CHUNKS: usize = 8;

/// First line of a PEM certificate.
pub const PEM_BEGIN: &str = "-----BEGIN CERTIFICATE-----";

/// Last line of a PEM certificate.
pub const PEM_END: &str = "-----END CERTIFICATE-----";

const _: () = assert!(CA_CHUNK_BYTES * MAX_CA_CHUNKS == MAX_STORED_CA_PEM_BYTES);
const _: () = assert!(MAX_STORED_CA_PEM_BYTES <= u16::MAX as usize);

/// Largest [`CaCertMeta`] payload.
const META_PAYLOAD_MAX_LEN: usize = 1 + MAX_CA_CERT_NAME_LEN + 2 + 1 + DIGEST_LEN;
/// Largest [`CaCertMeta`] record.
pub const CA_META_RECORD_MAX_LEN: usize = StoredRecordHeader::ENCODED_LEN + META_PAYLOAD_MAX_LEN;

/// Largest [`CaSyncState`] payload.
const SYNC_PAYLOAD_MAX_LEN: usize = 1 + MAX_CA_CERT_NAME_LEN + DIGEST_LEN;
/// Largest [`CaSyncState`] record.
pub const CA_SYNC_RECORD_MAX_LEN: usize = StoredRecordHeader::ENCODED_LEN + SYNC_PAYLOAD_MAX_LEN;

/// Largest chunk record.
pub const CA_CHUNK_RECORD_MAX_LEN: usize = StoredRecordHeader::ENCODED_LEN + 1 + CA_CHUNK_BYTES;

const _: () =
    assert!(CA_CHUNK_RECORD_MAX_LEN <= StoredRecordHeader::ENCODED_LEN + crate::MAX_PAYLOAD_LEN);

/// Why a certificate was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaCertError {
    /// The file name breaks [`validate_ca_cert_name`].
    InvalidName,
    /// No certificate bytes.
    Empty,
    /// Larger than [`MAX_STORED_CA_PEM_BYTES`].
    TooLarge {
        /// Certificate length in bytes.
        len: usize,
        /// Largest accepted length.
        max: usize,
    },
    /// Not PEM text: a byte other than printable ASCII, CR, LF or tab.
    NotText,
    /// [`PEM_BEGIN`] followed by [`PEM_END`] not found.
    MissingMarkers,
}

impl fmt::Display for CaCertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => write!(
                f,
                "CA certificate name must be 1 to {MAX_CA_CERT_NAME_LEN} ASCII letters, digits, \
                 `.`, `_` or `-`"
            ),
            Self::Empty => f.write_str("CA certificate is empty"),
            Self::TooLarge { len, max } => {
                write!(
                    f,
                    "CA certificate of {len} bytes exceeds the {max}-byte limit"
                )
            }
            Self::NotText => f.write_str("CA certificate is not PEM text (ASCII)"),
            Self::MissingMarkers => write!(f, "CA certificate lacks `{PEM_BEGIN}` ... `{PEM_END}`"),
        }
    }
}

impl core::error::Error for CaCertError {}

/// Checks that `pem` is a storable PEM certificate: 1 to
/// [`MAX_STORED_CA_PEM_BYTES`] bytes of ASCII text holding [`PEM_BEGIN`]
/// and, after it, [`PEM_END`].
///
/// # Errors
///
/// The first [`CaCertError`] found.
pub fn validate_pem(pem: &[u8]) -> Result<(), CaCertError> {
    if pem.is_empty() {
        return Err(CaCertError::Empty);
    }
    if pem.len() > MAX_STORED_CA_PEM_BYTES {
        return Err(CaCertError::TooLarge {
            len: pem.len(),
            max: MAX_STORED_CA_PEM_BYTES,
        });
    }
    if !pem
        .iter()
        .all(|byte| matches!(byte, 0x20..=0x7E | b'\r' | b'\n' | b'\t'))
    {
        return Err(CaCertError::NotText);
    }
    let begin = find(pem, PEM_BEGIN.as_bytes()).ok_or(CaCertError::MissingMarkers)?;
    let after_begin = pem
        .get(begin + PEM_BEGIN.len()..)
        .ok_or(CaCertError::MissingMarkers)?;
    find(after_begin, PEM_END.as_bytes()).ok_or(CaCertError::MissingMarkers)?;
    Ok(())
}

/// Index of the first occurrence of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Lower-case hex rendering of bytes.
#[derive(Clone, Copy)]
pub struct Hex<'a>(pub &'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A validated file name in a fixed buffer.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CertName {
    bytes: [u8; MAX_CA_CERT_NAME_LEN],
    len: u8,
}

impl CertName {
    fn new(name: &str) -> Result<Self, CaCertError> {
        validate_ca_cert_name(name).map_err(|_| CaCertError::InvalidName)?;
        let mut bytes = [0_u8; MAX_CA_CERT_NAME_LEN];
        if let Some(slot) = bytes.get_mut(..name.len()) {
            slot.copy_from_slice(name.as_bytes());
        }
        Ok(Self {
            bytes,
            len: u8::try_from(name.len()).map_err(|_| CaCertError::InvalidName)?,
        })
    }

    fn as_str(&self) -> &str {
        self.bytes
            .get(..usize::from(self.len))
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or_default()
    }
}

/// What [`crate::ConfigStore::save_ca_cert`] committed: the certificate's
/// file name, length, chunk count and SHA-256.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaCertMeta {
    name: CertName,
    total_len: u16,
    chunk_count: u8,
    sha256: [u8; DIGEST_LEN],
}

impl CaCertMeta {
    /// The metadata of `pem` stored as `name`, after validating both.
    ///
    /// # Errors
    ///
    /// [`CaCertError`] for a bad name ([`validate_ca_cert_name`]) or
    /// certificate ([`validate_pem`]).
    pub fn for_pem(name: &str, pem: &[u8]) -> Result<Self, CaCertError> {
        let name = CertName::new(name)?;
        validate_pem(pem)?;
        let total_len = u16::try_from(pem.len()).map_err(|_| CaCertError::TooLarge {
            len: pem.len(),
            max: MAX_STORED_CA_PEM_BYTES,
        })?;
        Ok(Self {
            name,
            total_len,
            chunk_count: chunk_count_for(pem.len()),
            sha256: sha256(pem),
        })
    }

    /// The certificate's file name in the modem's `/customer/` directory.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    /// Certificate length, bytes.
    #[must_use]
    pub const fn total_len(&self) -> usize {
        self.total_len as usize
    }

    /// Number of chunk records.
    #[must_use]
    pub const fn chunk_count(&self) -> u8 {
        self.chunk_count
    }

    /// SHA-256 of the certificate.
    #[must_use]
    pub const fn sha256(&self) -> &[u8; DIGEST_LEN] {
        &self.sha256
    }

    /// The first 4 bytes of the hash (8 hex digits), for logs.
    #[must_use]
    pub fn short_hash(&self) -> Hex<'_> {
        Hex(self.sha256.first_chunk::<4>().map_or(&[], |head| head))
    }

    /// Expected length of chunk `index` (`0` past the last chunk).
    #[must_use]
    pub fn chunk_len(&self, index: u8) -> usize {
        let start = usize::from(index) * CA_CHUNK_BYTES;
        self.total_len().saturating_sub(start).min(CA_CHUNK_BYTES)
    }
}

impl fmt::Debug for CaCertMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CaCertMeta")
            .field("name", &self.name())
            .field("total_len", &self.total_len)
            .field("chunk_count", &self.chunk_count)
            .field("sha256", &Hex(&self.sha256))
            .finish()
    }
}

impl fmt::Display for CaCertMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({} B in {} chunk(s), sha256 {})",
            self.name(),
            self.total_len,
            self.chunk_count,
            self.short_hash()
        )
    }
}

/// Number of chunks for a `len`-byte certificate.
fn chunk_count_for(len: usize) -> u8 {
    u8::try_from(len.div_ceil(CA_CHUNK_BYTES)).unwrap_or(u8::MAX)
}

/// The certificate last written into the modem's `/customer/` directory.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CaSyncState {
    name: CertName,
    sha256: [u8; DIGEST_LEN],
}

impl CaSyncState {
    /// The sync record for a certificate just provisioned into the modem.
    #[must_use]
    pub const fn from_meta(meta: &CaCertMeta) -> Self {
        Self {
            name: meta.name,
            sha256: meta.sha256,
        }
    }

    /// File name in the modem.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    /// SHA-256 of the certificate in the modem.
    #[must_use]
    pub const fn sha256(&self) -> &[u8; DIGEST_LEN] {
        &self.sha256
    }

    /// `true` if the modem holds exactly `meta`'s certificate.
    #[must_use]
    pub fn matches(&self, meta: &CaCertMeta) -> bool {
        self.name == meta.name && self.sha256 == meta.sha256
    }
}

impl fmt::Debug for CaSyncState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CaSyncState")
            .field("name", &self.name())
            .field("sha256", &Hex(&self.sha256))
            .finish()
    }
}

impl fmt::Display for CaSyncState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} (sha256 {})",
            self.name(),
            Hex(self.sha256.first_chunk::<4>().map_or(&[], |head| head))
        )
    }
}

/// Encodes a [`CaCertMeta`] record into `out`; returns its length.
///
/// # Errors
///
/// [`StorageError::BufferTooSmall`].
pub fn encode_ca_meta(meta: &CaCertMeta, out: &mut [u8]) -> Result<usize, StorageError> {
    let name = meta.name().as_bytes();
    let (mut writer, total) = begin_record(
        RecordKind::CaCertMeta,
        1 + name.len() + 2 + 1 + DIGEST_LEN,
        out,
    )?;
    writer.put_u8(meta.name.len);
    writer.put(name);
    writer.put_u16(meta.total_len);
    writer.put_u8(meta.chunk_count);
    writer.put(&meta.sha256);
    end_record(writer, total)
}

/// Decodes a [`CaCertMeta`] record and re-validates it (name rules, length
/// within limits, chunk count consistent with the length).
///
/// # Errors
///
/// Header and length errors, [`StorageError::InvalidEncoding`] or
/// [`StorageError::InvalidCaCert`].
pub fn decode_ca_meta(bytes: &[u8]) -> Result<CaCertMeta, StorageError> {
    let payload = open_record(bytes, RecordKind::CaCertMeta)?;
    let short = StorageError::LengthMismatch {
        expected: META_PAYLOAD_MAX_LEN,
        found: payload.len(),
    };
    let mut cursor = Cursor::new(payload);
    let name = read_name(&mut cursor, short)?;
    let total_len = cursor.u16().ok_or(short)?;
    let chunk_count = cursor.u8().ok_or(short)?;
    let sha256 = cursor.array::<DIGEST_LEN>().ok_or(short)?;
    if !cursor.is_empty() {
        return Err(short);
    }
    if total_len == 0 || usize::from(total_len) > MAX_STORED_CA_PEM_BYTES {
        return Err(StorageError::InvalidEncoding("CA certificate length"));
    }
    if chunk_count != chunk_count_for(usize::from(total_len)) {
        return Err(StorageError::InvalidEncoding("CA certificate chunk count"));
    }
    Ok(CaCertMeta {
        name,
        total_len,
        chunk_count,
        sha256,
    })
}

/// Encodes a [`CaSyncState`] record into `out`; returns its length.
///
/// # Errors
///
/// [`StorageError::BufferTooSmall`].
pub fn encode_ca_sync(sync: &CaSyncState, out: &mut [u8]) -> Result<usize, StorageError> {
    let name = sync.name().as_bytes();
    let (mut writer, total) = begin_record(RecordKind::CaSync, 1 + name.len() + DIGEST_LEN, out)?;
    writer.put_u8(sync.name.len);
    writer.put(name);
    writer.put(&sync.sha256);
    end_record(writer, total)
}

/// Decodes a [`CaSyncState`] record and re-validates its name.
///
/// # Errors
///
/// Header and length errors, [`StorageError::InvalidEncoding`] or
/// [`StorageError::InvalidCaCert`].
pub fn decode_ca_sync(bytes: &[u8]) -> Result<CaSyncState, StorageError> {
    let payload = open_record(bytes, RecordKind::CaSync)?;
    let short = StorageError::LengthMismatch {
        expected: SYNC_PAYLOAD_MAX_LEN,
        found: payload.len(),
    };
    let mut cursor = Cursor::new(payload);
    let name = read_name(&mut cursor, short)?;
    let sha256 = cursor.array::<DIGEST_LEN>().ok_or(short)?;
    if !cursor.is_empty() {
        return Err(short);
    }
    Ok(CaSyncState { name, sha256 })
}

fn read_name(cursor: &mut Cursor<'_>, short: StorageError) -> Result<CertName, StorageError> {
    let len = cursor.u8().ok_or(short)?;
    let raw = cursor.bytes(usize::from(len)).ok_or(short)?;
    let text =
        core::str::from_utf8(raw).map_err(|_| StorageError::InvalidEncoding("non-ASCII text"))?;
    CertName::new(text).map_err(StorageError::InvalidCaCert)
}

/// Encodes chunk `index` (`data`: 1 to [`CA_CHUNK_BYTES`] bytes) into
/// `out`; returns the record length.
///
/// # Errors
///
/// [`StorageError::InvalidEncoding`] for an out-of-range index or length,
/// [`StorageError::BufferTooSmall`].
pub fn encode_ca_chunk(index: u8, data: &[u8], out: &mut [u8]) -> Result<usize, StorageError> {
    check_chunk(index, data.len())?;
    let (mut writer, total) = begin_record(RecordKind::CaCertChunk, 1 + data.len(), out)?;
    writer.put_u8(index);
    writer.put(data);
    end_record(writer, total)
}

/// Decodes a chunk record into its index and bytes.
///
/// # Errors
///
/// Header errors, [`StorageError::InvalidEncoding`] for an out-of-range
/// index or length.
pub fn decode_ca_chunk(bytes: &[u8]) -> Result<(u8, &[u8]), StorageError> {
    let payload = open_record(bytes, RecordKind::CaCertChunk)?;
    let (&index, data) = payload
        .split_first()
        .ok_or(StorageError::InvalidEncoding("empty CA chunk"))?;
    check_chunk(index, data.len())?;
    Ok((index, data))
}

fn check_chunk(index: u8, len: usize) -> Result<(), StorageError> {
    if usize::from(index) >= MAX_CA_CHUNKS {
        return Err(StorageError::InvalidEncoding("CA chunk index"));
    }
    if len == 0 || len > CA_CHUNK_BYTES {
        return Err(StorageError::InvalidEncoding("CA chunk length"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::vec::Vec;

    use super::*;

    const PEM: &[u8] =
        b"-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUZ\n-----END CERTIFICATE-----\n";

    fn pem_of_len(len: usize) -> Vec<u8> {
        let mut pem = Vec::from(&b"-----BEGIN CERTIFICATE-----\n"[..]);
        let end = b"\n-----END CERTIFICATE-----\n";
        while pem.len() + end.len() < len {
            pem.push(if pem.len() % 65 == 64 { b'\n' } else { b'A' });
        }
        pem.extend_from_slice(end);
        pem
    }

    #[test]
    fn pem_validation() {
        assert_eq!(validate_pem(PEM), Ok(()));
        assert_eq!(validate_pem(b""), Err(CaCertError::Empty));
        assert_eq!(validate_pem(b"hello"), Err(CaCertError::MissingMarkers));
        assert_eq!(
            validate_pem(b"-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\n"),
            Err(CaCertError::MissingMarkers),
            "markers out of order"
        );
        let mut binary = PEM.to_vec();
        binary[30] = 0;
        assert_eq!(validate_pem(&binary), Err(CaCertError::NotText));
        let mut utf8 = PEM.to_vec();
        utf8.splice(30..30, "\u{e9}".bytes());
        assert_eq!(validate_pem(&utf8), Err(CaCertError::NotText));
        let max = pem_of_len(MAX_STORED_CA_PEM_BYTES);
        assert_eq!(max.len(), MAX_STORED_CA_PEM_BYTES);
        assert_eq!(validate_pem(&max), Ok(()));
        let over = pem_of_len(MAX_STORED_CA_PEM_BYTES + 1);
        assert_eq!(
            validate_pem(&over),
            Err(CaCertError::TooLarge {
                len: MAX_STORED_CA_PEM_BYTES + 1,
                max: MAX_STORED_CA_PEM_BYTES
            })
        );
    }

    #[test]
    fn meta_describes_the_chunks() {
        for (len, chunks) in [
            (PEM.len(), 1),
            (384, 1),
            (385, 2),
            (2048, 6),
            (MAX_STORED_CA_PEM_BYTES, 8),
        ] {
            let pem = if len == PEM.len() {
                PEM.to_vec()
            } else {
                pem_of_len(len)
            };
            let meta = CaCertMeta::for_pem("ca.pem", &pem).unwrap();
            assert_eq!(meta.total_len(), len);
            assert_eq!(meta.chunk_count(), chunks);
            assert_eq!(meta.sha256(), &sha256(&pem));
            let sum: usize = (0..=MAX_CA_CHUNKS as u8).map(|i| meta.chunk_len(i)).sum();
            assert_eq!(sum, len);
            assert_eq!(meta.chunk_len(chunks), 0);
        }
        assert_eq!(
            CaCertMeta::for_pem("ca/x.pem", PEM),
            Err(CaCertError::InvalidName)
        );
        assert_eq!(CaCertMeta::for_pem("", PEM), Err(CaCertError::InvalidName));
        assert_eq!(
            CaCertMeta::for_pem("ca.pem", b"x"),
            Err(CaCertError::MissingMarkers)
        );
    }

    #[test]
    fn records_round_trip_and_reject_tampering() {
        let meta = CaCertMeta::for_pem("isrg-root-x1.pem", &pem_of_len(1900)).unwrap();
        let mut buf = [0_u8; CA_META_RECORD_MAX_LEN];
        let len = encode_ca_meta(&meta, &mut buf).unwrap();
        assert_eq!(decode_ca_meta(&buf[..len]), Ok(meta));
        assert_eq!(buf[3], RecordKind::CaCertMeta as u8);

        let mut bad_count = buf;
        bad_count[len - 33] = 2; // chunk count byte
        assert_eq!(
            decode_ca_meta(&bad_count[..len]),
            Err(StorageError::InvalidEncoding("CA certificate chunk count"))
        );
        let mut bad_len = buf;
        let at = len - 35;
        bad_len[at..at + 2].copy_from_slice(&0_u16.to_le_bytes());
        assert_eq!(
            decode_ca_meta(&bad_len[..len]),
            Err(StorageError::InvalidEncoding("CA certificate length"))
        );
        let mut bad_name = buf;
        bad_name[7] = b'/';
        assert_eq!(
            decode_ca_meta(&bad_name[..len]),
            Err(StorageError::InvalidCaCert(CaCertError::InvalidName))
        );

        let sync = CaSyncState::from_meta(&meta);
        assert!(sync.matches(&meta));
        let mut buf = [0_u8; CA_SYNC_RECORD_MAX_LEN];
        let len = encode_ca_sync(&sync, &mut buf).unwrap();
        assert_eq!(decode_ca_sync(&buf[..len]), Ok(sync));
        let other = CaCertMeta::for_pem("isrg-root-x1.pem", PEM).unwrap();
        assert!(!sync.matches(&other), "same name, other hash");
        let renamed = CaCertMeta::for_pem("other.pem", &pem_of_len(1900)).unwrap();
        assert!(!sync.matches(&renamed), "same hash, other name");

        let mut buf = [0_u8; CA_CHUNK_RECORD_MAX_LEN];
        let len = encode_ca_chunk(7, &[b'Q'; CA_CHUNK_BYTES], &mut buf).unwrap();
        assert_eq!(len, CA_CHUNK_RECORD_MAX_LEN);
        let (index, data) = decode_ca_chunk(&buf[..len]).unwrap();
        assert_eq!((index, data.len()), (7, CA_CHUNK_BYTES));
        assert!(encode_ca_chunk(8, b"x", &mut buf).is_err());
        assert!(encode_ca_chunk(0, b"", &mut buf).is_err());
        assert!(encode_ca_chunk(0, &[0; CA_CHUNK_BYTES + 1], &mut buf).is_err());
        let mut bad_index = buf;
        bad_index[6] = 9;
        assert_eq!(
            decode_ca_chunk(&bad_index[..len]),
            Err(StorageError::InvalidEncoding("CA chunk index"))
        );
    }

    #[test]
    fn display_shows_name_length_and_short_hash() {
        let meta = CaCertMeta::for_pem("ca.pem", PEM).unwrap();
        let hex = format!("{}", Hex(meta.sha256()));
        assert_eq!(hex.len(), 64);
        let shown = format!("{meta}");
        assert!(shown.starts_with("ca.pem ("), "{shown}");
        assert!(
            shown.contains(&hex[..8]) && !shown.contains(&hex[..9]),
            "{shown}"
        );
        assert!(format!("{meta:?}").contains(&hex));
        let sync = CaSyncState::from_meta(&meta);
        assert!(format!("{sync}").contains(&hex[..8]));
    }
}
