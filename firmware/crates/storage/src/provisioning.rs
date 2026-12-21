//! The collar's identity and backend, provisioned at runtime.
//!
//! [`ProvisioningData`] is what a collar needs to talk to its backend: the
//! device UUID, its `ptk_` bearer token, the backend URL, the APN and the
//! name of the CA certificate file in the modem. It is stored in the
//! `config` partition ([`crate::ConfigStore::save_provisioning`]), written
//! either by `host-sim provision` into a `config.bin` image flashed with
//! `espflash write-bin`, or by the USB-Serial-JTAG console
//! ([`crate::console`]).
//!
//! Every value is validated when it is built ([`ProvisioningData::new`]) and
//! again when it is decoded from flash ([`decode_provisioning`]), with the
//! same rules the SIM7080G driver applies (`sim7080g::HttpEndpoint::validate`
//! and `CellularConfig`), so a stored record can always be handed to the
//! modem.
//!
//! # The token is a secret
//!
//! Neither `Debug` nor `Display` of [`ProvisioningData`], nor any
//! [`ProvisioningError`], ever contains the token: it is rendered as
//! [`Redacted`] (`<redacted, 68 chars>`). The other fields are printed (an
//! operator needs to check them), so they are refused if they look like a
//! token ([`ProvisioningError::TokenLike`]): a token pasted into the wrong
//! field can never be echoed back.
//!
//! # Record payload (variable, at most [`PROVISIONING_PAYLOAD_MAX_LEN`] bytes)
//!
//! | Size | Field                                   |
//! | ---- | --------------------------------------- |
//! | 16   | `device_id` (RFC 9562 byte order)       |
//! | 68   | `device_token` (ASCII)                  |
//! | 1    | `backend_url` length                    |
//! | n    | `backend_url` (ASCII)                   |
//! | 1    | `apn` length (0: network-assigned)      |
//! | n    | `apn` (ASCII)                           |
//! | 1    | `ca_cert_name` length (0: none)         |
//! | n    | `ca_cert_name` (ASCII)                  |

use core::fmt;

use tracker_core::format_uuid;

use crate::codec::{Cursor, begin_record, end_record, open_record};
use crate::{RecordKind, StorageError, StoredRecordHeader};

/// Length of a device token: [`DEVICE_TOKEN_PREFIX`] plus 64 lowercase hex
/// digits.
pub const DEVICE_TOKEN_LEN: usize = 68;

/// Prefix of every device token.
pub const DEVICE_TOKEN_PREFIX: &str = "ptk_";

/// Longest backend URL (`scheme://host[:port]`), the SIM7080G driver's
/// `sim7080g::http::MAX_URL_LEN`.
pub const MAX_BACKEND_URL_LEN: usize = 128;

/// Bytes reserved for the APN in [`ProvisioningData`].
pub const MAX_APN_LEN: usize = 64;

/// Longest APN accepted: `sim7080g::cellular::MAX_APN_LEN`, one byte less
/// than the field, so every stored APN is accepted by the modem driver.
pub const MAX_APN_TEXT_LEN: usize = 63;

/// Longest CA certificate file name, `sim7080g::http::MAX_CERT_NAME_LEN`.
pub const MAX_CA_CERT_NAME_LEN: usize = 32;

/// Largest provisioning payload.
pub const PROVISIONING_PAYLOAD_MAX_LEN: usize =
    16 + DEVICE_TOKEN_LEN + 1 + MAX_BACKEND_URL_LEN + 1 + MAX_APN_LEN + 1 + MAX_CA_CERT_NAME_LEN;

/// Largest provisioning record (header plus payload).
pub const PROVISIONING_RECORD_MAX_LEN: usize =
    StoredRecordHeader::ENCODED_LEN + PROVISIONING_PAYLOAD_MAX_LEN;

const _: () = assert!(PROVISIONING_PAYLOAD_MAX_LEN <= crate::MAX_PAYLOAD_LEN);
const _: () = assert!(MAX_APN_TEXT_LEN < MAX_APN_LEN);
const _: () = assert!(MAX_BACKEND_URL_LEN <= u8::MAX as usize);

/// A field of [`ProvisioningData`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProvisioningField {
    /// The device UUID.
    DeviceId,
    /// The bearer token.
    DeviceToken,
    /// The backend URL.
    BackendUrl,
    /// The access point name.
    Apn,
    /// The CA certificate file name.
    CaCertName,
}

impl ProvisioningField {
    /// The field name as used in logs, the console and `host-sim`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DeviceId => "device_id",
            Self::DeviceToken => "device_token",
            Self::BackendUrl => "backend_url",
            Self::Apn => "apn",
            Self::CaCertName => "ca_cert_name",
        }
    }
}

impl fmt::Display for ProvisioningField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why a provisioning value was refused. Names the field and the rule,
/// never the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProvisioningError {
    /// A required field is not set (the CA certificate name is required with
    /// an `https://` backend).
    Missing(ProvisioningField),
    /// The field breaks its format rule (see [`Self`]'s `Display`).
    Invalid(ProvisioningField),
    /// A printed field contains something that looks like a device token
    /// (`ptk_`, or 64 hex digits in a row). Refused so that a token pasted
    /// into the wrong field is never echoed or logged. Checked before the
    /// field's format rules, so the error says what happened.
    TokenLike(ProvisioningField),
}

impl fmt::Display for ProvisioningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(ProvisioningField::CaCertName) => {
                f.write_str("ca_cert_name is required with an https:// backend_url")
            }
            Self::Missing(field) => write!(f, "{field} is required"),
            Self::Invalid(ProvisioningField::DeviceId) => {
                f.write_str("device_id must be a canonical, non-nil UUID")
            }
            Self::Invalid(ProvisioningField::DeviceToken) => {
                f.write_str("device_token must be `ptk_` + 64 lowercase hex digits")
            }
            Self::Invalid(ProvisioningField::BackendUrl) => write!(
                f,
                "backend_url must be `https://host[:port]` or `http://host[:port]`: printable \
                 ASCII without quotes or backslashes, no path, at most {MAX_BACKEND_URL_LEN} bytes"
            ),
            Self::Invalid(ProvisioningField::Apn) => write!(
                f,
                "apn must be printable ASCII without spaces, quotes or backslashes, at most \
                 {MAX_APN_TEXT_LEN} bytes"
            ),
            Self::Invalid(ProvisioningField::CaCertName) => write!(
                f,
                "ca_cert_name must be 1 to {MAX_CA_CERT_NAME_LEN} ASCII letters, digits, `.`, \
                 `_` or `-`"
            ),
            Self::TokenLike(field) => write!(
                f,
                "{field} looks like a device token; tokens are only accepted as device_token"
            ),
        }
    }
}

impl core::error::Error for ProvisioningError {}

/// Renders a secret as `<redacted, N chars>`, in both `Display` and
/// `Debug`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Redacted(pub usize);

impl fmt::Display for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<redacted, {} chars>", self.0)
    }
}

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// `true` if `token` has the backend's device token format:
/// [`DEVICE_TOKEN_PREFIX`] + 64 lowercase hex digits.
#[must_use]
pub fn is_device_token(token: &str) -> bool {
    token.len() == DEVICE_TOKEN_LEN
        && token.strip_prefix(DEVICE_TOKEN_PREFIX).is_some_and(|hex| {
            hex.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

/// `true` if `value` contains `ptk_` (any case) or 64 hex digits in a row.
///
/// No legitimate URL, APN or file name does: DNS labels are at most 63
/// bytes long.
#[must_use]
pub fn looks_like_token(value: &str) -> bool {
    let bytes = value.as_bytes();
    let prefix = DEVICE_TOKEN_PREFIX.as_bytes();
    if bytes
        .windows(prefix.len())
        .any(|window| window.eq_ignore_ascii_case(prefix))
    {
        return true;
    }
    let mut run = 0_usize;
    for byte in bytes {
        run = if byte.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run >= DEVICE_TOKEN_LEN - DEVICE_TOKEN_PREFIX.len() {
            return true;
        }
    }
    false
}

/// Printable ASCII other than `"` and `\` (the modem's AT quoting).
const fn is_quotable(byte: u8) -> bool {
    matches!(byte, 0x20..=0x7E) && byte != b'"' && byte != b'\\'
}

/// Checks a backend URL with the rules of `sim7080g::HttpEndpoint::validate`:
/// at most [`MAX_BACKEND_URL_LEN`] bytes of printable ASCII without `"` or
/// `\`, scheme `https` or `http`, and a non-empty authority without `/`,
/// `?`, `#`, `@` or spaces. First of all, it must not look like a token.
///
/// # Errors
///
/// [`ProvisioningError::Invalid`] or [`ProvisioningError::TokenLike`] for
/// [`ProvisioningField::BackendUrl`].
pub fn validate_backend_url(url: &str) -> Result<(), ProvisioningError> {
    if looks_like_token(url) {
        return Err(ProvisioningError::TokenLike(ProvisioningField::BackendUrl));
    }
    let invalid = ProvisioningError::Invalid(ProvisioningField::BackendUrl);
    if url.len() > MAX_BACKEND_URL_LEN || !url.bytes().all(is_quotable) {
        return Err(invalid);
    }
    let authority = match url.split_once("://") {
        Some(("https" | "http", authority)) => authority,
        _ => return Err(invalid),
    };
    if authority.is_empty()
        || authority
            .bytes()
            .any(|byte| matches!(byte, b'/' | b'?' | b'#' | b'@' | b' '))
    {
        return Err(invalid);
    }
    Ok(())
}

/// Checks an APN: at most [`MAX_APN_TEXT_LEN`] bytes of printable ASCII
/// without spaces, `"` or `\`; empty means network-assigned.
///
/// # Errors
///
/// [`ProvisioningError::Invalid`] or [`ProvisioningError::TokenLike`] for
/// [`ProvisioningField::Apn`].
pub fn validate_apn(apn: &str) -> Result<(), ProvisioningError> {
    if looks_like_token(apn) {
        return Err(ProvisioningError::TokenLike(ProvisioningField::Apn));
    }
    if apn.len() > MAX_APN_TEXT_LEN || !apn.bytes().all(|byte| is_quotable(byte) && byte != b' ') {
        return Err(ProvisioningError::Invalid(ProvisioningField::Apn));
    }
    Ok(())
}

/// Checks a CA certificate file name with the rules of
/// `sim7080g::http::check_file_name`: 1 to [`MAX_CA_CERT_NAME_LEN`] ASCII
/// letters, digits, `.`, `_` or `-`.
///
/// # Errors
///
/// [`ProvisioningError::Invalid`] or [`ProvisioningError::TokenLike`] for
/// [`ProvisioningField::CaCertName`].
pub fn validate_ca_cert_name(name: &str) -> Result<(), ProvisioningError> {
    if looks_like_token(name) {
        return Err(ProvisioningError::TokenLike(ProvisioningField::CaCertName));
    }
    let safe = !name.is_empty()
        && name.len() <= MAX_CA_CERT_NAME_LEN
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if !safe {
        return Err(ProvisioningError::Invalid(ProvisioningField::CaCertName));
    }
    Ok(())
}

/// Copies `text` into the start of a zeroed `N`-byte field.
fn field<const N: usize>(text: &str) -> ([u8; N], u8) {
    let mut out = [0_u8; N];
    let len = text.len().min(N);
    if let (Some(dst), Some(src)) = (out.get_mut(..len), text.as_bytes().get(..len)) {
        dst.copy_from_slice(src);
    }
    (out, u8::try_from(len).unwrap_or(u8::MAX))
}

/// The text in the first `len` bytes of `field` (always ASCII: validated
/// on construction and on decode).
fn text(field: &[u8], len: u8) -> &str {
    field
        .get(..usize::from(len))
        .and_then(|bytes| core::str::from_utf8(bytes).ok())
        .unwrap_or_default()
}

/// A validated collar identity and backend. See the module docs.
///
/// Unused bytes of every field are zero, so equal records compare (and
/// encode) equal.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProvisioningData {
    device_id: [u8; 16],
    device_token: [u8; DEVICE_TOKEN_LEN],
    backend_url: [u8; MAX_BACKEND_URL_LEN],
    backend_url_len: u8,
    apn: [u8; MAX_APN_LEN],
    apn_len: u8,
    ca_cert_name: [u8; MAX_CA_CERT_NAME_LEN],
    ca_cert_name_len: u8,
}

impl ProvisioningData {
    /// Validates and assembles a record.
    ///
    /// - `device_id`: non-nil.
    /// - `device_token`: [`is_device_token`].
    /// - `backend_url`: [`validate_backend_url`].
    /// - `apn`: [`validate_apn`]; empty means network-assigned.
    /// - `ca_cert_name`: [`validate_ca_cert_name`]; required with
    ///   `https://`, may be empty with `http://`.
    ///
    /// # Errors
    ///
    /// The first [`ProvisioningError`], in the order above.
    pub fn new(
        device_id: [u8; 16],
        device_token: &str,
        backend_url: &str,
        apn: &str,
        ca_cert_name: &str,
    ) -> Result<Self, ProvisioningError> {
        if device_id == [0; 16] {
            return Err(ProvisioningError::Invalid(ProvisioningField::DeviceId));
        }
        if !is_device_token(device_token) {
            return Err(ProvisioningError::Invalid(ProvisioningField::DeviceToken));
        }
        validate_backend_url(backend_url)?;
        validate_apn(apn)?;
        if ca_cert_name.is_empty() {
            if backend_url.starts_with("https://") {
                return Err(ProvisioningError::Missing(ProvisioningField::CaCertName));
            }
        } else {
            validate_ca_cert_name(ca_cert_name)?;
        }

        let (device_token, _) = field::<DEVICE_TOKEN_LEN>(device_token);
        let (backend_url, backend_url_len) = field::<MAX_BACKEND_URL_LEN>(backend_url);
        let (apn, apn_len) = field::<MAX_APN_LEN>(apn);
        let (ca_cert_name, ca_cert_name_len) = field::<MAX_CA_CERT_NAME_LEN>(ca_cert_name);
        Ok(Self {
            device_id,
            device_token,
            backend_url,
            backend_url_len,
            apn,
            apn_len,
            ca_cert_name,
            ca_cert_name_len,
        })
    }

    /// The device UUID (RFC 9562 byte order).
    #[must_use]
    pub const fn device_id(&self) -> [u8; 16] {
        self.device_id
    }

    /// The bearer token. A secret: never log it.
    #[must_use]
    pub fn device_token(&self) -> &str {
        text(&self.device_token, DEVICE_TOKEN_LEN as u8)
    }

    /// The backend base URL.
    #[must_use]
    pub fn backend_url(&self) -> &str {
        text(&self.backend_url, self.backend_url_len)
    }

    /// The APN; empty means network-assigned.
    #[must_use]
    pub fn apn(&self) -> &str {
        text(&self.apn, self.apn_len)
    }

    /// The CA certificate file name in the modem's `/customer/` directory;
    /// empty if none (plain `http://` only).
    #[must_use]
    pub fn ca_cert_name(&self) -> &str {
        text(&self.ca_cert_name, self.ca_cert_name_len)
    }

    /// `true` for an `https://` backend (TLS 1.2 with [`Self::ca_cert_name`]).
    #[must_use]
    pub fn is_https(&self) -> bool {
        self.backend_url().starts_with("https://")
    }

    /// The token rendered for logs: `<redacted, 68 chars>`.
    #[must_use]
    pub const fn redacted_token(&self) -> Redacted {
        Redacted(DEVICE_TOKEN_LEN)
    }
}

const _: () = assert!(DEVICE_TOKEN_LEN <= u8::MAX as usize);

impl fmt::Debug for ProvisioningData {
    /// Never prints the token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProvisioningData")
            .field("device_id", &format_uuid(&self.device_id).as_str())
            .field("device_token", &self.redacted_token())
            .field("backend_url", &self.backend_url())
            .field("apn", &self.apn())
            .field("ca_cert_name", &self.ca_cert_name())
            .finish()
    }
}

impl fmt::Display for ProvisioningData {
    /// One line for logs; never prints the token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "device {}, backend {} ",
            format_uuid(&self.device_id),
            self.backend_url()
        )?;
        if self.is_https() {
            write!(f, "(TLS 1.2, CA {})", self.ca_cert_name())?;
        } else {
            f.write_str("(plain HTTP: development only)")?;
        }
        if self.apn().is_empty() {
            f.write_str(", APN network-assigned")?;
        } else {
            write!(f, ", APN {}", self.apn())?;
        }
        write!(f, ", token {}", self.redacted_token())
    }
}

/// Encodes `data` as a provisioning record into `out`. Returns the record
/// length (at most [`PROVISIONING_RECORD_MAX_LEN`]).
///
/// # Errors
///
/// [`StorageError::BufferTooSmall`] if `out` cannot hold the record.
pub fn encode_provisioning(data: &ProvisioningData, out: &mut [u8]) -> Result<usize, StorageError> {
    let url = data.backend_url().as_bytes();
    let apn = data.apn().as_bytes();
    let ca = data.ca_cert_name().as_bytes();
    let payload_len = 16 + DEVICE_TOKEN_LEN + 3 + url.len() + apn.len() + ca.len();
    let (mut writer, total) = begin_record(RecordKind::Provisioning, payload_len, out)?;
    writer.put(&data.device_id);
    writer.put(&data.device_token);
    for value in [url, apn, ca] {
        writer.put_u8(u8::try_from(value.len()).unwrap_or(u8::MAX));
        writer.put(value);
    }
    end_record(writer, total)
}

/// Decodes a provisioning record produced by [`encode_provisioning`] and
/// re-validates every field ([`ProvisioningData::new`]).
///
/// # Errors
///
/// Header errors, [`StorageError::UnexpectedRecordKind`],
/// [`StorageError::LengthMismatch`] (truncated, or trailing bytes),
/// [`StorageError::InvalidEncoding`] (a field that is not ASCII), or
/// [`StorageError::InvalidProvisioning`].
pub fn decode_provisioning(bytes: &[u8]) -> Result<ProvisioningData, StorageError> {
    let payload = open_record(bytes, RecordKind::Provisioning)?;
    let short = StorageError::LengthMismatch {
        expected: PROVISIONING_PAYLOAD_MAX_LEN,
        found: payload.len(),
    };
    let mut cursor = Cursor::new(payload);
    let device_id = cursor.array::<16>().ok_or(short)?;
    let token = cursor.bytes(DEVICE_TOKEN_LEN).ok_or(short)?;
    let mut strings = [""; 3];
    for slot in &mut strings {
        let len = cursor.u8().ok_or(short)?;
        let raw = cursor.bytes(usize::from(len)).ok_or(short)?;
        *slot = ascii(raw)?;
    }
    if !cursor.is_empty() {
        return Err(StorageError::LengthMismatch {
            expected: payload.len() - cursor.remaining(),
            found: payload.len(),
        });
    }
    let [url, apn, ca] = strings;
    ProvisioningData::new(device_id, ascii(token)?, url, apn, ca)
        .map_err(StorageError::InvalidProvisioning)
}

/// `bytes` as text if it is ASCII.
fn ascii(bytes: &[u8]) -> Result<&str, StorageError> {
    if bytes.is_ascii() {
        core::str::from_utf8(bytes).map_err(|_| StorageError::InvalidEncoding("non-ASCII text"))
    } else {
        Err(StorageError::InvalidEncoding("non-ASCII text"))
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::ToOwned;
    use std::format;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    const ID: [u8; 16] = [
        0x5e, 0x7a, 0x3c, 0x10, 0x9b, 0x2d, 0x4f, 0x61, 0x8a, 0x07, 0xc4, 0x3e, 0x52, 0xd1, 0x96,
        0x0f,
    ];
    const TOKEN: &str = "ptk_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const TOKEN_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sample() -> ProvisioningData {
        ProvisioningData::new(
            ID,
            TOKEN,
            "https://api.internet-of-dogs.example:8443",
            "iot.1nce.net",
            "isrg-root-x1.pem",
        )
        .unwrap()
    }

    fn encoded(data: &ProvisioningData) -> ([u8; PROVISIONING_RECORD_MAX_LEN], usize) {
        let mut buf = [0_u8; PROVISIONING_RECORD_MAX_LEN];
        let len = encode_provisioning(data, &mut buf).unwrap();
        (buf, len)
    }

    #[test]
    fn accessors_return_what_was_validated() {
        let data = sample();
        assert_eq!(data.device_id(), ID);
        assert_eq!(data.device_token(), TOKEN);
        assert_eq!(
            data.backend_url(),
            "https://api.internet-of-dogs.example:8443"
        );
        assert_eq!(data.apn(), "iot.1nce.net");
        assert_eq!(data.ca_cert_name(), "isrg-root-x1.pem");
        assert!(data.is_https());

        let plain = ProvisioningData::new(ID, TOKEN, "http://10.0.0.2:8080", "", "").unwrap();
        assert!(!plain.is_https());
        assert_eq!((plain.apn(), plain.ca_cert_name()), ("", ""));
    }

    #[test]
    fn round_trips_and_is_canonical() {
        for data in [
            sample(),
            ProvisioningData::new(ID, TOKEN, "http://h", "", "").unwrap(),
            ProvisioningData::new(
                ID,
                TOKEN,
                &format!("https://{}", "x".repeat(MAX_BACKEND_URL_LEN - 8)),
                &"b".repeat(MAX_APN_TEXT_LEN),
                &"c".repeat(MAX_CA_CERT_NAME_LEN),
            )
            .unwrap(),
        ] {
            let (buf, len) = encoded(&data);
            assert_eq!(decode_provisioning(&buf[..len]), Ok(data));
            let (again, again_len) = encoded(&decode_provisioning(&buf[..len]).unwrap());
            assert_eq!(&again[..again_len], &buf[..len]);
        }
    }

    #[test]
    fn wire_layout_is_stable() {
        let data = ProvisioningData::new(ID, TOKEN, "http://h:1", "ap", "").unwrap();
        let (buf, len) = encoded(&data);
        let payload = 16 + 68 + 1 + 10 + 1 + 2 + 1;
        assert_eq!(len, 6 + payload);
        assert_eq!(
            buf[..6],
            [b'P', b'T', crate::FORMAT_VERSION, 3, payload as u8, 0]
        );
        assert_eq!(buf[6..22], ID);
        assert_eq!(&buf[22..90], TOKEN.as_bytes());
        assert_eq!(buf[90], 10);
        assert_eq!(&buf[91..101], b"http://h:1");
        assert_eq!(buf[101..104], [2, b'a', b'p']);
        assert_eq!(buf[104], 0);
    }

    #[test]
    fn decoding_rejects_trailing_truncated_and_tampered_records() {
        let (good, len) = encoded(&sample());
        let good = &good[..len];

        let mut extended = good.to_vec();
        extended.push(0);
        extended[4] += 1; // the header length covers the extra byte
        assert!(matches!(
            decode_provisioning(&extended),
            Err(StorageError::LengthMismatch { .. })
        ));
        let mut truncated = good[..len - 1].to_vec();
        truncated[4] -= 1;
        assert!(matches!(
            decode_provisioning(&truncated),
            Err(StorageError::LengthMismatch { .. })
        ));

        let mut bad_token = good.to_vec();
        bad_token[30] = b'G';
        assert_eq!(
            decode_provisioning(&bad_token),
            Err(StorageError::InvalidProvisioning(
                ProvisioningError::Invalid(ProvisioningField::DeviceToken)
            ))
        );

        let mut non_ascii = good.to_vec();
        non_ascii[95] = 0xC3;
        assert_eq!(
            decode_provisioning(&non_ascii),
            Err(StorageError::InvalidEncoding("non-ASCII text"))
        );

        let mut bad_url = good.to_vec();
        bad_url[91..96].copy_from_slice(b"ftp:/");
        assert_eq!(
            decode_provisioning(&bad_url),
            Err(StorageError::InvalidProvisioning(
                ProvisioningError::Invalid(ProvisioningField::BackendUrl)
            ))
        );

        let ca_start = len - "isrg-root-x1.pem".len();
        let mut bad_ca = good.to_vec();
        bad_ca[ca_start] = b'/';
        assert_eq!(
            decode_provisioning(&bad_ca),
            Err(StorageError::InvalidProvisioning(
                ProvisioningError::Invalid(ProvisioningField::CaCertName)
            ))
        );

        let mut nil = good.to_vec();
        nil[6..22].fill(0);
        assert_eq!(
            decode_provisioning(&nil),
            Err(StorageError::InvalidProvisioning(
                ProvisioningError::Invalid(ProvisioningField::DeviceId)
            ))
        );

        let mut config_kind = good.to_vec();
        config_kind[3] = RecordKind::Config as u8;
        assert!(matches!(
            decode_provisioning(&config_kind),
            Err(StorageError::UnexpectedRecordKind { .. })
        ));
        assert_eq!(
            decode_provisioning(&[0xFF; 64]),
            Err(StorageError::BadMagic)
        );
    }

    #[test]
    fn validation_rules() {
        use ProvisioningError::{Invalid, Missing, TokenLike};
        use ProvisioningField::*;
        let new = ProvisioningData::new;
        let url = "https://api.example";

        assert_eq!(
            new([0; 16], TOKEN, url, "", "ca.pem"),
            Err(Invalid(DeviceId))
        );
        let tokens: Vec<String> = vec![
            String::new(),
            "ptk_".to_owned(),
            TOKEN[..67].to_owned(),
            format!("{TOKEN}0"),
            TOKEN.replace("ptk_", "PTK_"),
            TOKEN.replace('a', "A"),
            TOKEN.replace('f', "g"),
        ];
        for token in &tokens {
            assert_eq!(new(ID, token, url, "", "ca.pem"), Err(Invalid(DeviceToken)));
        }
        let urls: Vec<String> = vec![
            "api.example".to_owned(),
            "ftp://api.example".to_owned(),
            "https://".to_owned(),
            "https://api.example/path".to_owned(),
            "https://user@api.example".to_owned(),
            "https://api example".to_owned(),
            "https://api.example?x".to_owned(),
            "https://api.example#x".to_owned(),
            "https://api.\"example".to_owned(),
            "https://api.\\example".to_owned(),
            "https://api.\nexample".to_owned(),
            format!("https://{}", "x".repeat(MAX_BACKEND_URL_LEN)),
        ];
        for bad in &urls {
            assert_eq!(
                new(ID, TOKEN, bad, "", "ca.pem"),
                Err(Invalid(BackendUrl)),
                "{bad:?}"
            );
        }
        let apns: Vec<String> = vec![
            "a b".to_owned(),
            "a\"b".to_owned(),
            "a\\b".to_owned(),
            "\u{e9}".to_owned(),
            "x".repeat(MAX_APN_TEXT_LEN + 1),
        ];
        for bad in &apns {
            assert_eq!(
                new(ID, TOKEN, url, bad, "ca.pem"),
                Err(Invalid(Apn)),
                "{bad:?}"
            );
        }
        let names: Vec<String> = vec![
            "a/b".to_owned(),
            "a b".to_owned(),
            "..\\x".to_owned(),
            "c".repeat(MAX_CA_CERT_NAME_LEN + 1),
        ];
        for bad in &names {
            assert_eq!(
                new(ID, TOKEN, url, "", bad),
                Err(Invalid(CaCertName)),
                "{bad:?}"
            );
        }
        assert_eq!(new(ID, TOKEN, url, "", ""), Err(Missing(CaCertName)));
        assert!(new(ID, TOKEN, "http://api.example", "", "").is_ok());
        assert!(new(ID, TOKEN, "http://api.example", "", "ca.pem").is_ok());

        // A token in a printed field is refused, whatever the field.
        let hex_host = format!("https://{TOKEN_HEX}.example");
        assert_eq!(
            new(ID, TOKEN, &hex_host, "", "ca.pem"),
            Err(TokenLike(BackendUrl))
        );
        assert_eq!(
            new(ID, TOKEN, "https://ptk_x.example", "", "ca.pem"),
            Err(TokenLike(BackendUrl))
        );
        assert_eq!(
            new(ID, TOKEN, url, "ptk_apn", "ca.pem"),
            Err(TokenLike(Apn))
        );
        // Checked before the format rules, so the message says what
        // happened even when the token also breaks them.
        assert_eq!(new(ID, TOKEN, url, TOKEN, "ca.pem"), Err(TokenLike(Apn)));
        assert_eq!(new(ID, TOKEN, url, "", TOKEN), Err(TokenLike(CaCertName)));
        let long_url = format!("https://api.example/{TOKEN}");
        assert_eq!(
            new(ID, TOKEN, &long_url, "", "ca.pem"),
            Err(TokenLike(BackendUrl))
        );
        assert_eq!(
            new(ID, TOKEN, url, "", "PTK_ca.pem"),
            Err(TokenLike(CaCertName))
        );
        // 63 hex digits (a DNS label's maximum) are fine.
        let label_63 = format!("https://{}.example", &TOKEN_HEX[..63]);
        assert!(new(ID, TOKEN, &label_63, "", "c").is_ok());
    }

    #[test]
    fn debug_display_and_errors_never_contain_the_token() {
        let data = sample();
        let mut rendered = String::new();
        rendered += &format!("{data:?}\n{data:#?}\n{data}\n");
        for error in [
            ProvisioningError::Missing(ProvisioningField::DeviceToken),
            ProvisioningError::Invalid(ProvisioningField::DeviceToken),
            ProvisioningError::TokenLike(ProvisioningField::BackendUrl),
            ProvisioningError::Missing(ProvisioningField::CaCertName),
        ] {
            rendered += &format!("{error} {error:?}\n");
        }
        for bad in [TOKEN, &TOKEN[..60], "ptk_ZZ"] {
            if let Err(error) = ProvisioningData::new(ID, bad, "https://x", "", "ca.pem") {
                rendered += &format!("{error} {error:?}\n");
            }
        }
        assert!(!rendered.contains(TOKEN), "{rendered}");
        assert!(!rendered.contains(TOKEN_HEX), "{rendered}");
        assert!(rendered.contains("<redacted, 68 chars>"));
        assert!(rendered.contains("5e7a3c10-9b2d-4f61-8a07-c43e52d1960f"));
        assert!(rendered.contains("(TLS 1.2, CA isrg-root-x1.pem)"));
        assert_eq!(format!("{}", Redacted(5)), "<redacted, 5 chars>");
        assert_eq!(format!("{:?}", Redacted(5)), "<redacted, 5 chars>");
    }
}
