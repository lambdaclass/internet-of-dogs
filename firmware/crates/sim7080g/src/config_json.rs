//! The device configuration the backend piggybacks on upload responses.
//!
//! `POST /api/v1/telemetry` and `POST /api/v1/telemetry/batch` answer both
//! `201` and `409` with a top-level `"config"` member, the device's current
//! `DeviceConfig` (`backend/lib/internet_of_dogs/domain/device_config.ex`,
//! `to_json`):
//!
//! ```json
//! {"device_id":"6af7...","config_version":2,"tracking_mode":"live",
//!  "normal_interval_s":300,"live_interval_s":30,"eco_interval_s":900,
//!  "stationary_max_interval_s":1800,"stationary_radius_m":25,
//!  "gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}
//! ```
//!
//! A `201` batch response puts the echoed `"telemetry"` rows,
//! `"geofence_status"` and `"alerts_triggered"` **before** `"config"`, so it
//! is routinely several KiB. Two pieces handle that without allocation:
//!
//! - [`ConfigExtractor`]: a JSON lexical state machine fed chunk by chunk
//!   (e.g. from `AT+SHREAD=<offset>,<len>`). It tracks nesting depth,
//!   strings and escapes, recognises **only** a `"config"` key of the root
//!   object, and copies just that object (at most [`CONFIG_JSON_CAPACITY`]
//!   bytes). A `"config"` inside a string (an alert message, escaped quotes
//!   included) or deeper in the document can never be mistaken for it.
//! - [`parse_device_config_json`]: a strict parser for the captured object:
//!   every field required, integer types and ranges checked, unknown keys
//!   skipped (forward compatibility), and the result gated by
//!   [`DeviceConfig::validate`].
//!
//! Both are `no_std`, allocation-free, bounded in time and memory, and
//! never panic, whatever the input.

use tracker_core::config::{ConfigError, parse_uuid};
use tracker_core::{DeviceConfig, TrackingMode};

use crate::http::{BodySink, MAX_RESPONSE_SCAN_BYTES};

/// Largest `"config"` object captured. The backend's object is ~320 B.
pub const CONFIG_JSON_CAPACITY: usize = 512;

/// Deepest nesting the extractor and the parser accept.
pub const MAX_JSON_DEPTH: u8 = 32;

/// Why no configuration could be taken from a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigParseError {
    /// The root object has no `"config"` member.
    NotFound,
    /// The document (or the `"config"` object) ended early, e.g. the body
    /// was cut at [`MAX_RESPONSE_SCAN_BYTES`].
    Truncated,
    /// The `"config"` object is larger than [`CONFIG_JSON_CAPACITY`].
    TooLarge,
    /// Not well-formed JSON, the root is not an object, or it nests deeper
    /// than [`MAX_JSON_DEPTH`].
    Malformed,
    /// A key appears twice (`"config"` in the root, or a field inside it).
    DuplicateKey,
    /// A required field is absent.
    MissingField(&'static str),
    /// A field has the wrong JSON type (`"config"` itself included), or an
    /// integer field holds a fraction or an exponent.
    WrongType(&'static str),
    /// An integer field is negative or does not fit its type.
    Overflow(&'static str),
    /// `device_id` is not a canonical UUID.
    InvalidUuid,
    /// `tracking_mode` is not `normal`, `live` or `eco`.
    InvalidTrackingMode,
    /// The values fail [`DeviceConfig::validate`].
    Invalid(ConfigError),
}

impl core::fmt::Display for ConfigParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotFound => f.write_str("no top-level \"config\" member"),
            Self::Truncated => f.write_str("document ended inside \"config\""),
            Self::TooLarge => write!(f, "\"config\" object exceeds {CONFIG_JSON_CAPACITY} bytes"),
            Self::Malformed => f.write_str("malformed JSON"),
            Self::DuplicateKey => f.write_str("duplicate key"),
            Self::MissingField(name) => write!(f, "missing field `{name}`"),
            Self::WrongType(name) => write!(f, "field `{name}` has the wrong type"),
            Self::Overflow(name) => write!(f, "field `{name}` is out of its integer range"),
            Self::InvalidUuid => f.write_str("device_id is not a canonical UUID"),
            Self::InvalidTrackingMode => f.write_str("unknown tracking_mode"),
            Self::Invalid(error) => write!(f, "invalid configuration: {error}"),
        }
    }
}

impl core::error::Error for ConfigParseError {}

// ---------------------------------------------------------------------------
// Strict DeviceConfig parser.
// ---------------------------------------------------------------------------

/// The fields of the backend `DeviceConfig` JSON, in its emission order.
const FIELDS: [&str; 11] = [
    "device_id",
    "config_version",
    "tracking_mode",
    "normal_interval_s",
    "live_interval_s",
    "eco_interval_s",
    "stationary_max_interval_s",
    "stationary_radius_m",
    "gnss_timeout_warm_s",
    "gnss_timeout_cold_s",
    "max_batches_per_wake",
];

/// Parses one standalone `DeviceConfig` JSON object.
///
/// Whitespace and key order are free. Unknown keys are skipped (they must
/// still be well-formed JSON). Every known field is required exactly once;
/// integers must be plain non-negative integers within their Rust type, and
/// the result must pass [`DeviceConfig::validate`]. Trailing bytes after the
/// object (other than whitespace) are rejected.
///
/// # Errors
///
/// The first problem found (see [`ConfigParseError`]).
pub fn parse_device_config_json(json: &[u8]) -> Result<DeviceConfig, ConfigParseError> {
    let mut cursor = Cursor::new(json);
    cursor.skip_ws();
    cursor.expect(b'{')?;

    let mut seen = [false; FIELDS.len()];
    let mut config = DeviceConfig::DEFAULT;

    cursor.skip_ws();
    if cursor.peek() == Some(b'}') {
        cursor.bump();
    } else {
        loop {
            cursor.skip_ws();
            let key = cursor.string()?;
            cursor.skip_ws();
            cursor.expect(b':')?;
            cursor.skip_ws();
            match FIELDS
                .iter()
                .position(|name| !key.escaped && key.raw == name.as_bytes())
            {
                Some(index) => {
                    let slot = seen.get_mut(index).ok_or(ConfigParseError::Malformed)?;
                    if *slot {
                        return Err(ConfigParseError::DuplicateKey);
                    }
                    *slot = true;
                    cursor.field(index, &mut config)?;
                }
                None => cursor.skip_value()?,
            }
            cursor.skip_ws();
            match cursor.next() {
                Some(b',') => {}
                Some(b'}') => break,
                _ => return Err(ConfigParseError::Malformed),
            }
        }
    }
    cursor.skip_ws();
    if cursor.peek().is_some() {
        return Err(ConfigParseError::Malformed);
    }
    if let Some((name, _)) = FIELDS.iter().zip(seen).find(|(_, seen)| !seen) {
        return Err(ConfigParseError::MissingField(name));
    }
    config.validate().map_err(ConfigParseError::Invalid)?;
    Ok(config)
}

/// A string token: its raw bytes between the quotes, and whether they
/// contain an escape sequence.
struct JsonString<'a> {
    raw: &'a [u8],
    escaped: bool,
}

/// What a number token looks like.
struct JsonNumber<'a> {
    negative: bool,
    digits: &'a [u8],
    integral: bool,
}

/// Bounds-checked byte cursor.
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    const fn bump(&mut self) {
        self.pos = self.pos.saturating_add(1);
    }

    fn next(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.bump();
        Some(byte)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.bump();
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), ConfigParseError> {
        if self.next() == Some(byte) {
            Ok(())
        } else {
            Err(ConfigParseError::Malformed)
        }
    }

    fn eat_literal(&mut self, literal: &[u8]) -> Result<(), ConfigParseError> {
        for expected in literal {
            if self.next() != Some(*expected) {
                return Err(ConfigParseError::Malformed);
            }
        }
        Ok(())
    }

    /// A string token, validating escapes and rejecting raw control bytes.
    fn string(&mut self) -> Result<JsonString<'a>, ConfigParseError> {
        self.expect(b'"')?;
        let start = self.pos;
        let mut escaped = false;
        loop {
            match self.next().ok_or(ConfigParseError::Malformed)? {
                b'"' => break,
                b'\\' => {
                    escaped = true;
                    match self.next().ok_or(ConfigParseError::Malformed)? {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            for _ in 0..4 {
                                if !self.next().is_some_and(|digit| digit.is_ascii_hexdigit()) {
                                    return Err(ConfigParseError::Malformed);
                                }
                            }
                        }
                        _ => return Err(ConfigParseError::Malformed),
                    }
                }
                0x00..=0x1F => return Err(ConfigParseError::Malformed),
                _ => {}
            }
        }
        let end = self.pos.saturating_sub(1);
        let raw = self
            .bytes
            .get(start..end)
            .ok_or(ConfigParseError::Malformed)?;
        Ok(JsonString { raw, escaped })
    }

    /// A number token (RFC 8259 grammar).
    fn number(&mut self) -> Result<JsonNumber<'a>, ConfigParseError> {
        let negative = self.peek() == Some(b'-');
        if negative {
            self.bump();
        }
        let start = self.pos;
        match self.next() {
            Some(b'0') => {}
            Some(b'1'..=b'9') => {
                while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    self.bump();
                }
            }
            _ => return Err(ConfigParseError::Malformed),
        }
        let digits = self
            .bytes
            .get(start..self.pos)
            .ok_or(ConfigParseError::Malformed)?;
        let mut integral = true;
        if self.peek() == Some(b'.') {
            integral = false;
            self.bump();
            self.digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            integral = false;
            self.bump();
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.bump();
            }
            self.digits()?;
        }
        Ok(JsonNumber {
            negative,
            digits,
            integral,
        })
    }

    /// One or more ASCII digits.
    fn digits(&mut self) -> Result<(), ConfigParseError> {
        if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            return Err(ConfigParseError::Malformed);
        }
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.bump();
        }
        Ok(())
    }

    /// Skips one value of any type, iteratively (bounded nesting).
    fn skip_value(&mut self) -> Result<(), ConfigParseError> {
        let mut nesting = Nesting::default();
        loop {
            // A value starts here.
            self.skip_ws();
            match self.next().ok_or(ConfigParseError::Malformed)? {
                open @ (b'{' | b'[') => {
                    let is_object = open == b'{';
                    if !nesting.push(is_object) {
                        return Err(ConfigParseError::Malformed);
                    }
                    self.skip_ws();
                    let close = if is_object { b'}' } else { b']' };
                    if self.peek() == Some(close) {
                        self.bump();
                        nesting.pop(is_object);
                    } else {
                        if is_object {
                            self.object_key()?;
                        }
                        continue;
                    }
                }
                b'"' => {
                    self.pos = self.pos.saturating_sub(1);
                    self.string()?;
                }
                b't' => self.eat_literal(b"rue")?,
                b'f' => self.eat_literal(b"alse")?,
                b'n' => self.eat_literal(b"ull")?,
                b'-' | b'0'..=b'9' => {
                    self.pos = self.pos.saturating_sub(1);
                    self.number()?;
                }
                _ => return Err(ConfigParseError::Malformed),
            }
            // A value ended: close containers or move to the next element.
            loop {
                let Some(in_object) = nesting.top_is_object() else {
                    return Ok(());
                };
                self.skip_ws();
                match self.next() {
                    Some(b',') => {
                        if in_object {
                            self.object_key()?;
                        }
                        break;
                    }
                    Some(b'}') if nesting.pop(true) => {}
                    Some(b']') if nesting.pop(false) => {}
                    _ => return Err(ConfigParseError::Malformed),
                }
            }
        }
    }

    /// `"key" :` of an object member, leaving the cursor at the value.
    fn object_key(&mut self) -> Result<(), ConfigParseError> {
        self.skip_ws();
        self.string()?;
        self.skip_ws();
        self.expect(b':')
    }

    /// Reads field `index` of [`FIELDS`] into `config`.
    fn field(&mut self, index: usize, config: &mut DeviceConfig) -> Result<(), ConfigParseError> {
        let name = FIELDS.get(index).copied().unwrap_or("?");
        match index {
            0 => {
                let text = self.string_field(name)?;
                config.device_id = core::str::from_utf8(text)
                    .ok()
                    .and_then(parse_uuid)
                    .ok_or(ConfigParseError::InvalidUuid)?;
            }
            1 => config.config_version = self.uint(name)?,
            2 => {
                config.tracking_mode = match self.string_field(name)? {
                    b"normal" => TrackingMode::Normal,
                    b"live" => TrackingMode::Live,
                    b"eco" => TrackingMode::Eco,
                    _ => return Err(ConfigParseError::InvalidTrackingMode),
                };
            }
            3 => config.normal_interval_s = self.uint(name)?,
            4 => config.live_interval_s = self.uint(name)?,
            5 => config.eco_interval_s = self.uint(name)?,
            6 => config.stationary_max_interval_s = self.uint(name)?,
            7 => config.stationary_radius_m = self.uint(name)?,
            8 => config.gnss_timeout_warm_s = self.uint(name)?,
            9 => config.gnss_timeout_cold_s = self.uint(name)?,
            10 => config.max_batches_per_wake = self.uint(name)?,
            _ => return Err(ConfigParseError::Malformed),
        }
        Ok(())
    }

    /// A string field without escapes (the backend never escapes UUIDs or
    /// tracking modes).
    fn string_field(&mut self, name: &'static str) -> Result<&'a [u8], ConfigParseError> {
        if self.peek() != Some(b'"') {
            return Err(ConfigParseError::WrongType(name));
        }
        let text = self.string()?;
        if text.escaped {
            return Err(ConfigParseError::WrongType(name));
        }
        Ok(text.raw)
    }

    /// A non-negative integer that fits `N`.
    fn uint<N: TryFrom<u64>>(&mut self, name: &'static str) -> Result<N, ConfigParseError> {
        if !matches!(self.peek(), Some(b'-' | b'0'..=b'9')) {
            return Err(ConfigParseError::WrongType(name));
        }
        let number = self.number()?;
        if !number.integral {
            return Err(ConfigParseError::WrongType(name));
        }
        let mut value: u64 = 0;
        for digit in number.digits {
            value = value
                .checked_mul(10)
                .and_then(|value| value.checked_add(u64::from(digit.wrapping_sub(b'0'))))
                .ok_or(ConfigParseError::Overflow(name))?;
        }
        if number.negative && value != 0 {
            return Err(ConfigParseError::Overflow(name));
        }
        N::try_from(value).map_err(|_| ConfigParseError::Overflow(name))
    }
}

/// The kinds of the open JSON containers: one bit per level (set: object),
/// at most [`MAX_JSON_DEPTH`] levels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Nesting {
    objects: u32,
    depth: u8,
}

const _: () = assert!(MAX_JSON_DEPTH as u32 <= u32::BITS, "one bit per level");

impl Nesting {
    /// Opens a container; `false` when that would exceed [`MAX_JSON_DEPTH`].
    fn push(&mut self, is_object: bool) -> bool {
        if self.depth >= MAX_JSON_DEPTH {
            return false;
        }
        let bit = 1_u32 << self.depth;
        if is_object {
            self.objects |= bit;
        } else {
            self.objects &= !bit;
        }
        self.depth += 1;
        true
    }

    /// Closes the innermost container if it is of the given kind.
    fn pop(&mut self, is_object: bool) -> bool {
        if self.top_is_object() == Some(is_object) {
            self.depth -= 1;
            true
        } else {
            false
        }
    }

    /// The innermost container's kind, `None` at the top level.
    fn top_is_object(self) -> Option<bool> {
        let top = self.depth.checked_sub(1)?;
        Some(self.objects >> top & 1 == 1)
    }
}

// ---------------------------------------------------------------------------
// Streaming top-level "config" extractor.
// ---------------------------------------------------------------------------

/// The key the extractor looks for in the root object.
const CONFIG_KEY: &[u8] = b"config";

/// Where the root object's grammar stands (only depth 1 is tracked; deeper
/// levels are opaque values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Member {
    /// Just after the root `{`: a key or `}`.
    Open,
    /// After `,`: a key.
    Key,
    /// Inside a key string; `Some(n)`: so far it matches `config[..n]`.
    InKey(Option<usize>),
    /// Key read; expecting `:`.
    Colon {
        /// The key is exactly `config`.
        config: bool,
    },
    /// After `:`; the next token starts the value.
    Value {
        /// The value belongs to `config`.
        config: bool,
    },
    /// Inside or after a value; `,` or `}` follows once back at depth 1.
    InValue,
}

/// Progress of the `"config"` capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capture {
    /// Not seen yet.
    Idle,
    /// Copying the object; it ends when the depth returns to 1.
    Active,
    /// A complete object is in the buffer.
    Done,
}

/// Finds the root object's `"config"` member in a JSON document fed in
/// chunks of any size (down to one byte), using O(1) memory.
///
/// The scanner checks the document's structure (nesting and bracket kinds,
/// the root's key/value grammar, strings and escapes); scalar tokens outside
/// `"config"` are skipped without validation. The captured object is then
/// parsed strictly by [`parse_device_config_json`].
///
/// ```
/// use sim7080g::config_json::ConfigExtractor;
///
/// let body = br#"{"alerts_triggered":[{"message":"x \"config\":{}"}],
///   "config":{"device_id":"5e7a3c10-9b2d-4f61-8a07-c43e52d1960f","config_version":2,
///   "tracking_mode":"live","normal_interval_s":300,"live_interval_s":30,
///   "eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,
///   "gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}}"#;
/// let mut extractor = ConfigExtractor::new();
/// for chunk in body.chunks(7) {
///     extractor.feed(chunk);
/// }
/// let config = extractor.finish().unwrap();
/// assert_eq!(config.config_version, 2);
/// ```
#[derive(Clone, Debug)]
pub struct ConfigExtractor {
    buf: [u8; CONFIG_JSON_CAPACITY],
    len: usize,
    nesting: Nesting,
    in_string: bool,
    escaped: bool,
    started: bool,
    root_closed: bool,
    member: Member,
    capture: Capture,
    error: Option<ConfigParseError>,
    scanned: usize,
}

impl Default for ConfigExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl ConfigExtractor {
    /// An extractor that has seen nothing yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; CONFIG_JSON_CAPACITY],
            len: 0,
            nesting: Nesting {
                objects: 0,
                depth: 0,
            },
            in_string: false,
            escaped: false,
            started: false,
            root_closed: false,
            member: Member::Open,
            capture: Capture::Idle,
            error: None,
            scanned: 0,
        }
    }

    /// Bytes consumed so far (input after the root object is not counted).
    #[must_use]
    pub const fn scanned(&self) -> usize {
        self.scanned
    }

    /// `true` once the root object closed or the document proved unusable:
    /// further input cannot change the result.
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.root_closed || self.error.is_some()
    }

    /// The captured `"config"` object text, once complete.
    #[must_use]
    pub fn config_json(&self) -> Option<&[u8]> {
        match self.capture {
            Capture::Done => self.buf.get(..self.len),
            Capture::Idle | Capture::Active => None,
        }
    }

    /// Consumes the next chunk of the document. Input after the root object
    /// closes, or after an error, is ignored.
    pub fn feed(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            if self.is_finished() {
                break;
            }
            self.scanned = self.scanned.saturating_add(1);
            self.step(byte);
        }
    }

    /// The configuration found in the document.
    ///
    /// A complete `"config"` object is parsed even if the input stopped
    /// before the root closed (e.g. at [`MAX_RESPONSE_SCAN_BYTES`]).
    ///
    /// # Errors
    ///
    /// The first structural problem, [`ConfigParseError::NotFound`] if the
    /// root closed without a `"config"` member, [`ConfigParseError::Truncated`]
    /// if the input ended first, or any [`parse_device_config_json`] error.
    pub fn finish(&self) -> Result<DeviceConfig, ConfigParseError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        match self.capture {
            Capture::Done => parse_device_config_json(self.buf.get(..self.len).unwrap_or_default()),
            Capture::Active => Err(ConfigParseError::Truncated),
            Capture::Idle if self.root_closed => Err(ConfigParseError::NotFound),
            Capture::Idle => Err(ConfigParseError::Truncated),
        }
    }

    fn fail(&mut self, error: ConfigParseError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
    }

    fn record(&mut self, byte: u8) {
        if self.capture != Capture::Active {
            return;
        }
        match self.buf.get_mut(self.len) {
            Some(slot) => {
                *slot = byte;
                self.len += 1;
            }
            None => self.fail(ConfigParseError::TooLarge),
        }
    }

    fn step(&mut self, byte: u8) {
        self.record(byte);
        if self.in_string {
            self.string_byte(byte);
            return;
        }
        let depth = self.nesting.depth;
        match byte {
            b' ' | b'\t' | b'\n' | b'\r' => {}
            // Only one object may appear at the top level.
            _ if depth == 0 => {
                if byte == b'{' && !self.started && self.nesting.push(true) {
                    self.started = true;
                    self.member = Member::Open;
                } else {
                    self.fail(ConfigParseError::Malformed);
                }
            }
            b'"' => {
                self.in_string = true;
                if depth == 1 {
                    match self.member {
                        Member::Open | Member::Key => self.member = Member::InKey(Some(0)),
                        Member::Value { config } => self.begin_value(config, false),
                        _ => self.fail(ConfigParseError::Malformed),
                    }
                }
            }
            b'{' | b'[' => {
                let is_object = byte == b'{';
                if depth == 1 {
                    match self.member {
                        Member::Value { config } => self.begin_value(config, is_object),
                        _ => return self.fail(ConfigParseError::Malformed),
                    }
                }
                if !self.nesting.push(is_object) {
                    self.fail(ConfigParseError::Malformed);
                }
            }
            b'}' | b']' => {
                let is_object = byte == b'}';
                if depth == 1 && !matches!(self.member, Member::Open | Member::InValue) {
                    return self.fail(ConfigParseError::Malformed);
                }
                if !self.nesting.pop(is_object) {
                    return self.fail(ConfigParseError::Malformed);
                }
                match self.nesting.depth {
                    0 => self.root_closed = true,
                    1 if self.capture == Capture::Active => self.capture = Capture::Done,
                    _ => {}
                }
            }
            b':' if depth == 1 => match self.member {
                Member::Colon { config } => self.member = Member::Value { config },
                _ => self.fail(ConfigParseError::Malformed),
            },
            b',' if depth == 1 => match self.member {
                Member::InValue => self.member = Member::Key,
                _ => self.fail(ConfigParseError::Malformed),
            },
            // A scalar (number, `true`, `false`, `null`) at depth 1.
            _ if depth == 1 => match self.member {
                Member::Value { config } => self.begin_value(config, false),
                Member::InValue => {}
                _ => self.fail(ConfigParseError::Malformed),
            },
            _ => {}
        }
    }

    fn string_byte(&mut self, byte: u8) {
        let root_key = self.nesting.depth == 1 && matches!(self.member, Member::InKey(_));
        if self.escaped {
            self.escaped = false;
            // An escape inside a root key: never the literal `config`.
            if root_key {
                self.member = Member::InKey(None);
            }
            return;
        }
        match byte {
            b'\\' => self.escaped = true,
            b'"' => {
                self.in_string = false;
                if root_key && let Member::InKey(matched) = self.member {
                    self.member = Member::Colon {
                        config: matched == Some(CONFIG_KEY.len()),
                    };
                }
            }
            _ => {
                if root_key && let Member::InKey(matched) = self.member {
                    self.member = Member::InKey(matched.and_then(|count| {
                        (CONFIG_KEY.get(count) == Some(&byte)).then_some(count + 1)
                    }));
                }
            }
        }
    }

    /// A root member's value starts.
    fn begin_value(&mut self, config: bool, is_object: bool) {
        self.member = Member::InValue;
        if !config {
            return;
        }
        if self.capture != Capture::Idle {
            self.fail(ConfigParseError::DuplicateKey);
        } else if is_object {
            self.capture = Capture::Active;
            self.len = 0;
            self.record(b'{');
        } else {
            self.fail(ConfigParseError::WrongType("config"));
        }
    }
}

impl BodySink for ConfigExtractor {
    /// The backend piggybacks the configuration on `2xx` and `409`; other
    /// answers (`400`, `401`, `403`, `5xx` pages) are not read at all.
    fn wanted(&mut self, status: u16, content_length: usize) -> usize {
        if matches!(status, 200..=299 | 409) {
            content_length.min(MAX_RESPONSE_SCAN_BYTES)
        } else {
            0
        }
    }

    fn consume(&mut self, chunk: &[u8]) -> bool {
        self.feed(chunk);
        !self.is_finished()
    }
}

#[cfg(test)]
mod tests;
