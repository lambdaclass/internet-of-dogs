//! Hot state retained in ESP32-S3 RTC memory across deep sleep and software
//! resets, protected by a CRC32, plus the boot-loop breaker.
//!
//! RTC slow memory survives deep sleep, panics and watchdog resets, but not
//! a power cycle, and it powers up with arbitrary contents. The board copies
//! [`RtcState::encode`] into a persistent `[AtomicU8; RtcState::ENCODED_LEN]`
//! in RTC slow RAM before sleeping (and after every boot and panic) and runs
//! [`RtcState::decode`] on every boot; any error (cold boot garbage, bit rot,
//! a firmware update that changed the layout) falls back to
//! [`RtcState::DEFAULT`]. The codec is explicit little-endian with no
//! `unsafe` transmutes, so layout does not depend on the compiler.
//!
//! The boot-time bookkeeping around deep sleep (the measured sleep, the
//! reset cause, unannounced watchdog and brown-out resets) lives in
//! [`crate::boot`]; the panic-code conventions live in [`panic_code`].
//!
//! Wire layout ([`RtcState::ENCODED_LEN`] bytes, little-endian):
//!
//! | Offset | Size | Field                                         |
//! | ------ | ---- | --------------------------------------------- |
//! | 0      | 4    | magic [`RTC_STATE_MAGIC`]                     |
//! | 4      | 1    | version [`RTC_STATE_VERSION`]                 |
//! | 5      | 4    | `boot_count`                                  |
//! | 9      | 4    | `monotonic_secs`                              |
//! | 13     | 1    | `panic_count_window`                          |
//! | 14     | 4    | `panic_window_start_s`                        |
//! | 18     | 2    | `last_panic_code`                             |
//! | 20     | 1    | `last_battery_tier` (0 Normal, 1 Low, 2 Critical) |
//! | 21     | 1    | `last_fix` present (0/1)                      |
//! | 22     | 4    | `last_fix` latitude, µ° (0 when absent)       |
//! | 26     | 4    | `last_fix` longitude, µ° (0 when absent)      |
//! | 30     | 2    | `stationary_streak`                           |
//! | 32     | 2    | backoff consecutive failures                  |
//! | 34     | 4    | backoff next attempt, monotonic s             |
//! | 38     | 1    | `last_known_utc` present (0/1)                |
//! | 39     | 4    | `last_known_utc` (0 when absent)              |
//! | 43     | 4    | `dropped_malformed`                           |
//! | 47     | 4    | `dropped_queue_full`                          |
//! | 51     | 4    | `modem_hard_resets`                           |
//! | 55     | 4    | IEEE CRC32 of bytes `0..55`                   |

use core::fmt;

use crate::backoff::BackoffState;
use crate::battery::BatteryTier;
use crate::telemetry::{Coordinates, UnixTime};
use crate::wire::{ByteReader, ByteWriter, crc32_update};

/// Magic opening an encoded [`RtcState`] (`"PTRT"`: RTC state, `PT` from the
/// project's former name `pet-tracker`; unchanged for wire compatibility).
pub const RTC_STATE_MAGIC: [u8; 4] = *b"PTRT";

/// Layout version. Bump on any change to the wire layout.
pub const RTC_STATE_VERSION: u8 = 1;

/// Panics closer together than this count towards the boot-loop breaker.
pub const BOOT_LOOP_WINDOW_S: u32 = 120;

/// This many panics within [`BOOT_LOOP_WINDOW_S`] trip the breaker.
pub const BOOT_LOOP_PANIC_THRESHOLD: u8 = 3;

/// While the breaker is tripped the wake cycle touches no peripheral and
/// sleeps this long, so a crash loop cannot drain the battery in minutes.
pub const BOOT_LOOP_SLEEP_S: u32 = 900;

/// Well-known values of [`RtcState::last_panic_code`].
///
/// Codes `0..=`[`RESERVED_MAX`] are reserved for reset reasons the board
/// identifies without a source location. [`super::panic_location_code`]
/// maps every panic location into
/// [`FIRST_LOCATION_CODE`]`..=0xFFFF`, so the two ranges never collide.
pub mod panic_code {
    /// No panic or abnormal reset recorded.
    pub const NONE: u16 = 0;
    /// A panic that carried no source location.
    pub const PANIC_GENERIC: u16 = 1;
    /// A hardware watchdog reset that no panic announced.
    pub const WDT_RESET: u16 = 2;
    /// A supply brown-out reset.
    pub const BROWNOUT_RESET: u16 = 3;
    /// Last code of the reserved range.
    pub const RESERVED_MAX: u16 = 0x00FF;
    /// Smallest code [`super::panic_location_code`] returns.
    pub const FIRST_LOCATION_CODE: u16 = 0x0100;
}

/// Number of codes in `FIRST_LOCATION_CODE..=u16::MAX` (`0xFF00`).
const LOCATION_CODE_SPAN: u32 = 0x1_0000 - panic_code::FIRST_LOCATION_CODE as u32;

/// Folds a panic location (`file`, `line`) into a code in
/// [`panic_code::FIRST_LOCATION_CODE`]`..=0xFFFF`, the range that never
/// collides with the reserved reset codes.
///
/// The code is `FIRST_LOCATION_CODE + (h(file) + line) mod 0xFF00`, where
/// `h` is a 32-bit FNV-1a hash of the path folded to 16 bits. It is
/// deterministic for a given build, and two lines of the same file always
/// get different codes unless they are `0xFF00` (65 280) lines apart.
/// Locations in different files can share a code; the panic handler also
/// prints `file:line`, so the code only has to tell crashes apart in RTC
/// memory and in fleet telemetry.
#[must_use]
pub const fn panic_location_code(file: &str, line: u32) -> u16 {
    let mut hash = 0x811C_9DC5_u32;
    let mut rest = file.as_bytes();
    while let [byte, tail @ ..] = rest {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(0x0100_0193);
        rest = tail;
    }
    let file_part = (hash ^ (hash >> 16)) % LOCATION_CODE_SPAN;
    let line_part = line % LOCATION_CODE_SPAN;
    // Both parts are below the span, so the sum cannot overflow and the
    // result is at most 0x0100 + 0xFEFF = 0xFFFF.
    let offset = (file_part + line_part) % LOCATION_CODE_SPAN;
    (panic_code::FIRST_LOCATION_CODE as u32 + offset) as u16
}

/// IEEE 802.3 CRC32 (reflected polynomial `0xEDB8_8320`, init and final XOR
/// `0xFFFF_FFFF`), the same CRC as zlib, PNG and Ethernet.
#[must_use]
pub const fn crc32(bytes: &[u8]) -> u32 {
    !crc32_update(0xFFFF_FFFF, bytes)
}

/// Builds one RTC memory image: `magic`, `version`, whatever `put_fields`
/// writes, and the CRC32 of all of it.
///
/// The fields must fill exactly `N - 9` bytes; a layout mistake fails the
/// round-trip tests of the record.
pub(crate) fn encode_image<const N: usize>(
    magic: [u8; 4],
    version: u8,
    put_fields: impl FnOnce(&mut ByteWriter<'_>),
) -> [u8; N] {
    let mut out = [0_u8; N];
    if let Some((body, tail)) = out.split_last_chunk_mut::<4>() {
        let mut writer = ByteWriter::new(body);
        writer.put(&magic);
        writer.put_u8(version);
        put_fields(&mut writer);
        *tail = crc32(body).to_le_bytes();
    }
    out
}

/// Checks the frame of an image built by [`encode_image`] and parses its
/// fields with `take_fields`, which must consume all of them.
///
/// Checks, in order: magic, CRC32, version, the fields, no trailing bytes.
pub(crate) fn decode_image<const N: usize, R>(
    bytes: &[u8; N],
    magic: [u8; 4],
    version: u8,
    take_fields: impl FnOnce(&mut ByteReader<'_>) -> Result<R, RtcStateError>,
) -> Result<R, RtcStateError> {
    let field = |name| RtcStateError::InvalidField(name);
    let (body, stored_crc) = bytes.split_last_chunk::<4>().ok_or(field("length"))?;
    let mut reader = ByteReader::new(body);
    if reader.take() != Some(magic) {
        return Err(RtcStateError::BadMagic);
    }
    let stored = u32::from_le_bytes(*stored_crc);
    let computed = crc32(body);
    if stored != computed {
        return Err(RtcStateError::CrcMismatch { stored, computed });
    }
    let found = reader.u8().ok_or(field("version"))?;
    if found != version {
        return Err(RtcStateError::UnsupportedVersion(found));
    }
    let record = take_fields(&mut reader)?;
    if !reader.is_empty() {
        return Err(field("trailing bytes"));
    }
    Ok(record)
}

/// State carried from one wake to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RtcState {
    /// Wakes since the state was (re)initialised; incremented at the start
    /// of every wake cycle. Also seeds the backoff jitter.
    pub boot_count: u32,
    /// Monotonic seconds since the state was initialised, accumulating
    /// active and deep-sleep time (see [`crate::cycle::run_wake_cycle`]).
    /// Drives backoff and the boot-loop window without needing UTC.
    pub monotonic_secs: u32,
    /// Panics recorded in the current boot-loop window.
    pub panic_count_window: u8,
    /// Monotonic start of the current boot-loop window.
    pub panic_window_start_s: u32,
    /// Board-defined code of the most recent panic or reset reason.
    pub last_panic_code: u16,
    /// Battery tier chosen on the previous wake (hysteresis input).
    pub last_battery_tier: BatteryTier,
    /// Anchor of the current stationary period: the position where the pet
    /// was when it last moved (see [`crate::policy::next_stationary_state`]).
    pub last_fix: Option<Coordinates>,
    /// Consecutive fixes within the stationary radius of `last_fix`.
    pub stationary_streak: u16,
    /// Upload retry state.
    pub backoff: BackoffState,
    /// UTC time of the most recent GNSS fix.
    pub last_known_utc: Option<UnixTime>,
    /// Fixes dropped because the backend rejected them as malformed.
    pub dropped_malformed: u32,
    /// Fixes evicted from a full telemetry queue.
    pub dropped_queue_full: u32,
    /// Modem power-cycles forced by the board (maintained from M2 on).
    pub modem_hard_resets: u32,
}

impl RtcState {
    /// Size of the encoded form in bytes.
    pub const ENCODED_LEN: usize = 59;

    /// Fresh state after a cold boot or an undecodable RTC image.
    pub const DEFAULT: Self = Self {
        boot_count: 0,
        monotonic_secs: 0,
        panic_count_window: 0,
        panic_window_start_s: 0,
        last_panic_code: 0,
        last_battery_tier: BatteryTier::Normal,
        last_fix: None,
        stationary_streak: 0,
        backoff: BackoffState::IDLE,
        last_known_utc: None,
        dropped_malformed: 0,
        dropped_queue_full: 0,
        modem_hard_resets: 0,
    };

    /// Records a panic (or watchdog reset) observed at boot, at monotonic
    /// time `now_s`. Panics within [`BOOT_LOOP_WINDOW_S`] of the window start
    /// accumulate; a later one opens a new window.
    ///
    /// A panic reset skips the end-of-cycle clock update, so consecutive
    /// crash timestamps can only look closer together than they really were:
    /// detection errs on the side of tripping. The panic handler uses
    /// [`Self::record_panic_at_uptime`], which also moves the clock to the
    /// crash.
    pub fn record_panic(&mut self, now_s: u32, code: u16) {
        let in_window = self.panic_count_window > 0
            && now_s >= self.panic_window_start_s
            && now_s - self.panic_window_start_s < BOOT_LOOP_WINDOW_S;
        if in_window {
            self.panic_count_window = self.panic_count_window.saturating_add(1);
        } else {
            self.panic_count_window = 1;
            self.panic_window_start_s = now_s;
        }
        self.last_panic_code = code;
    }

    /// `true` while at least [`BOOT_LOOP_PANIC_THRESHOLD`] panics fell within
    /// the window that is still open at `now_s`.
    ///
    /// Uses the same window test as [`Self::record_panic`]: a `now_s` before
    /// the window start (the monotonic clock was reset, e.g. after a power
    /// loss) is outside the window, so a stale count cannot hold the breaker
    /// open.
    #[must_use]
    pub const fn is_boot_looping(&self, now_s: u32) -> bool {
        self.panic_count_window >= BOOT_LOOP_PANIC_THRESHOLD
            && now_s >= self.panic_window_start_s
            && now_s - self.panic_window_start_s < BOOT_LOOP_WINDOW_S
    }

    /// Records a panic that happened `uptime_s` seconds into the current
    /// boot, advances [`Self::monotonic_secs`] to it, and returns the
    /// updated [`Self::panic_count_window`].
    ///
    /// The board's panic handler applies this to the image in RTC memory and
    /// then resets. A crash reset skips the end-of-wake clock update, and
    /// the next boot checks the breaker at uptime ~0 against the restored
    /// clock. Advancing the clock to the crash keeps both on one time line:
    /// without it, a crash 5 s into every boot would open its window 5 s
    /// *after* the clock the next boot checks, so [`Self::is_boot_looping`]
    /// would never see that window as open.
    pub fn record_panic_at_uptime(&mut self, uptime_s: u32, code: u16) -> u8 {
        let now_s = self.monotonic_secs.saturating_add(uptime_s);
        self.record_panic(now_s, code);
        self.monotonic_secs = now_s;
        self.panic_count_window
    }

    /// The board's boot-time breaker: counts the wake and projects the clock
    /// [`BOOT_LOOP_SLEEP_S`] ahead, as the inert branch of
    /// [`crate::cycle::run_wake_cycle`] does, but before any peripheral is
    /// touched. Returns the sleep duration ([`BOOT_LOOP_SLEEP_S`]).
    pub fn begin_boot_loop_cooldown(&mut self) -> u32 {
        self.boot_count = self.boot_count.wrapping_add(1);
        self.monotonic_secs = self.monotonic_secs.saturating_add(BOOT_LOOP_SLEEP_S);
        BOOT_LOOP_SLEEP_S
    }

    /// Corrects [`Self::monotonic_secs`] after a deep sleep that did not
    /// last as planned.
    ///
    /// [`crate::cycle::run_wake_cycle`] ends by projecting the clock to the
    /// start of the next wake (`end + planned_sleep_s`). A wake pin can end
    /// the sleep early (button, charger, PMU interrupt), and the RTC slow
    /// clock drifts, so on a deep-sleep wake the board measures the sleep on
    /// the RTC timer and corrects the projection by the difference:
    ///
    /// - early (`actual < planned`): subtract `planned - actual`
    ///   (saturating), never going below the pre-sleep time
    ///   `monotonic_secs - planned_sleep_s`;
    /// - late (`actual > planned`): add `actual - planned` (saturating);
    /// - on time: nothing.
    ///
    /// After an early wake the clock therefore shows real time again, so an
    /// upload backoff or a boot-loop window that has not expired in real
    /// time is still in force.
    pub fn reconcile_sleep(&mut self, planned_sleep_s: u32, actual_sleep_s: u32) {
        if actual_sleep_s < planned_sleep_s {
            let pre_sleep_s = self.monotonic_secs.saturating_sub(planned_sleep_s);
            self.monotonic_secs = self
                .monotonic_secs
                .saturating_sub(planned_sleep_s - actual_sleep_s)
                .max(pre_sleep_s);
        } else {
            self.monotonic_secs = self
                .monotonic_secs
                .saturating_add(actual_sleep_s - planned_sleep_s);
        }
    }

    /// Serialises the state (see the module docs for the layout).
    #[must_use]
    pub fn encode(&self) -> [u8; Self::ENCODED_LEN] {
        encode_image(RTC_STATE_MAGIC, RTC_STATE_VERSION, |writer| {
            self.put_fields(writer);
        })
    }

    fn put_fields(&self, writer: &mut ByteWriter<'_>) {
        writer.put_u32(self.boot_count);
        writer.put_u32(self.monotonic_secs);
        writer.put_u8(self.panic_count_window);
        writer.put_u32(self.panic_window_start_s);
        writer.put_u16(self.last_panic_code);
        writer.put_u8(tier_code(self.last_battery_tier));
        match self.last_fix {
            Some(fix) => {
                writer.put_u8(1);
                writer.put_i32(fix.latitude().get());
                writer.put_i32(fix.longitude().get());
            }
            None => {
                writer.put_u8(0);
                writer.put_i32(0);
                writer.put_i32(0);
            }
        }
        writer.put_u16(self.stationary_streak);
        writer.put_u16(self.backoff.consecutive_failures());
        writer.put_u32(self.backoff.next_attempt_s());
        match self.last_known_utc {
            Some(utc) => {
                writer.put_u8(1);
                writer.put_u32(utc.as_secs());
            }
            None => {
                writer.put_u8(0);
                writer.put_u32(0);
            }
        }
        writer.put_u32(self.dropped_malformed);
        writer.put_u32(self.dropped_queue_full);
        writer.put_u32(self.modem_hard_resets);
    }

    /// Parses and validates an encoded state.
    ///
    /// # Errors
    ///
    /// [`RtcStateError::BadMagic`], [`RtcStateError::CrcMismatch`],
    /// [`RtcStateError::UnsupportedVersion`], or
    /// [`RtcStateError::InvalidField`] (a CRC-valid image whose fields are
    /// out of range: only possible with a buggy or foreign encoder).
    pub fn decode(bytes: &[u8; Self::ENCODED_LEN]) -> Result<Self, RtcStateError> {
        decode_image(bytes, RTC_STATE_MAGIC, RTC_STATE_VERSION, Self::take_fields)
    }

    fn take_fields(reader: &mut ByteReader<'_>) -> Result<Self, RtcStateError> {
        let field = |name| RtcStateError::InvalidField(name);
        let boot_count = reader.u32().ok_or(field("boot_count"))?;
        let monotonic_secs = reader.u32().ok_or(field("monotonic_secs"))?;
        let panic_count_window = reader.u8().ok_or(field("panic_count_window"))?;
        let panic_window_start_s = reader.u32().ok_or(field("panic_window_start_s"))?;
        let last_panic_code = reader.u16().ok_or(field("last_panic_code"))?;
        let last_battery_tier = reader
            .u8()
            .and_then(tier_from_code)
            .ok_or(field("last_battery_tier"))?;
        let fix_present = reader.u8().and_then(flag).ok_or(field("last_fix flag"))?;
        let latitude = reader.i32().ok_or(field("last_fix latitude"))?;
        let longitude = reader.i32().ok_or(field("last_fix longitude"))?;
        let last_fix = if fix_present {
            Some(
                Coordinates::from_microdegrees(latitude, longitude)
                    .map_err(|_| field("last_fix"))?,
            )
        } else if latitude == 0 && longitude == 0 {
            None
        } else {
            return Err(field("last_fix padding"));
        };
        let stationary_streak = reader.u16().ok_or(field("stationary_streak"))?;
        let failures = reader.u16().ok_or(field("backoff failures"))?;
        let next_attempt_s = reader.u32().ok_or(field("backoff next attempt"))?;
        let utc_present = reader
            .u8()
            .and_then(flag)
            .ok_or(field("last_known_utc flag"))?;
        let utc = reader.u32().ok_or(field("last_known_utc"))?;
        let last_known_utc = match (utc_present, utc) {
            (true, secs) => Some(UnixTime::from_secs(secs)),
            (false, 0) => None,
            (false, _) => return Err(field("last_known_utc padding")),
        };
        let dropped_malformed = reader.u32().ok_or(field("dropped_malformed"))?;
        let dropped_queue_full = reader.u32().ok_or(field("dropped_queue_full"))?;
        let modem_hard_resets = reader.u32().ok_or(field("modem_hard_resets"))?;

        Ok(Self {
            boot_count,
            monotonic_secs,
            panic_count_window,
            panic_window_start_s,
            last_panic_code,
            last_battery_tier,
            last_fix,
            stationary_streak,
            backoff: BackoffState::from_parts(failures, next_attempt_s),
            last_known_utc,
            dropped_malformed,
            dropped_queue_full,
            modem_hard_resets,
        })
    }

    /// Decodes `bytes`, falling back to [`Self::DEFAULT`] on any error.
    /// Returns the state and the error that forced the fallback, if any.
    #[must_use]
    pub fn decode_or_default(bytes: &[u8; Self::ENCODED_LEN]) -> (Self, Option<RtcStateError>) {
        match Self::decode(bytes) {
            Ok(state) => (state, None),
            Err(error) => (Self::DEFAULT, Some(error)),
        }
    }
}

impl Default for RtcState {
    fn default() -> Self {
        Self::DEFAULT
    }
}

const fn tier_code(tier: BatteryTier) -> u8 {
    match tier {
        BatteryTier::Normal => 0,
        BatteryTier::Low => 1,
        BatteryTier::Critical => 2,
    }
}

const fn tier_from_code(code: u8) -> Option<BatteryTier> {
    match code {
        0 => Some(BatteryTier::Normal),
        1 => Some(BatteryTier::Low),
        2 => Some(BatteryTier::Critical),
        _ => None,
    }
}

const fn flag(byte: u8) -> Option<bool> {
    match byte {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Reasons an RTC image is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RtcStateError {
    /// The image does not start with [`RTC_STATE_MAGIC`] (typically cold-boot
    /// garbage).
    BadMagic,
    /// The CRC32 does not match: the image is corrupted.
    CrcMismatch {
        /// CRC stored in the image.
        stored: u32,
        /// CRC computed over the image.
        computed: u32,
    },
    /// Written by a firmware with another layout version.
    UnsupportedVersion(u8),
    /// A CRC-valid image with an out-of-range field.
    InvalidField(&'static str),
}

impl fmt::Display for RtcStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => f.write_str("RTC state magic mismatch"),
            Self::CrcMismatch { stored, computed } => write!(
                f,
                "RTC state CRC mismatch (stored {stored:#010x}, computed {computed:#010x})"
            ),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported RTC state version {version}")
            }
            Self::InvalidField(field) => write!(f, "invalid RTC state field `{field}`"),
        }
    }
}

impl core::error::Error for RtcStateError {}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    fn sample() -> RtcState {
        RtcState {
            boot_count: 0x0102_0304,
            monotonic_secs: 86_400,
            panic_count_window: 2,
            panic_window_start_s: 86_000,
            last_panic_code: 0xBEEF,
            last_battery_tier: BatteryTier::Low,
            last_fix: Some(Coordinates::from_microdegrees(-34_603_700, -58_381_600).unwrap()),
            stationary_streak: 7,
            backoff: BackoffState::from_parts(3, 90_000),
            last_known_utc: Some(UnixTime::from_secs(1_767_225_600)),
            dropped_malformed: 1,
            dropped_queue_full: 2,
            modem_hard_resets: 3,
        }
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(&[0]), 0xD202_EF8D);
    }

    #[test]
    fn wire_layout_is_stable() {
        let encoded = sample().encode();
        assert_eq!(&encoded[..4], b"PTRT");
        assert_eq!(encoded[4], RTC_STATE_VERSION);
        assert_eq!(encoded[5..9], 0x0102_0304_u32.to_le_bytes());
        assert_eq!(encoded[20], 1, "Low tier");
        assert_eq!(encoded[51..55], 3_u32.to_le_bytes(), "modem_hard_resets");
        assert_eq!(
            encoded[55..],
            crc32(&encoded[..55]).to_le_bytes(),
            "CRC32 trails the 55-byte body"
        );
    }

    #[test]
    fn round_trips() {
        for state in [RtcState::DEFAULT, sample()] {
            assert_eq!(RtcState::decode(&state.encode()), Ok(state));
        }
    }

    #[test]
    fn every_single_bit_flip_is_detected() {
        let encoded = sample().encode();
        for index in 0..RtcState::ENCODED_LEN {
            for bit in 0..8 {
                let mut corrupted = encoded;
                corrupted[index] ^= 1 << bit;
                assert!(
                    RtcState::decode(&corrupted).is_err(),
                    "flip of byte {index} bit {bit} went unnoticed"
                );
            }
        }
    }

    #[test]
    fn cold_boot_garbage_falls_back_to_default() {
        for fill in [0x00, 0xFF, 0xA5] {
            let (state, error) = RtcState::decode_or_default(&[fill; RtcState::ENCODED_LEN]);
            assert_eq!(state, RtcState::DEFAULT);
            assert!(error.is_some());
        }
    }

    /// Re-signs a tampered body so that only field validation can reject it.
    fn resign(mut bytes: [u8; RtcState::ENCODED_LEN]) -> [u8; RtcState::ENCODED_LEN] {
        let crc = crc32(&bytes[..RtcState::ENCODED_LEN - 4]);
        bytes[RtcState::ENCODED_LEN - 4..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn crc_valid_but_out_of_range_fields_are_rejected() {
        let good = sample().encode();

        let mut bad_version = good;
        bad_version[4] = 2;
        assert_eq!(
            RtcState::decode(&resign(bad_version)),
            Err(RtcStateError::UnsupportedVersion(2))
        );

        let mut bad_tier = good;
        bad_tier[20] = 3;
        assert_eq!(
            RtcState::decode(&resign(bad_tier)),
            Err(RtcStateError::InvalidField("last_battery_tier"))
        );

        let mut bad_flag = good;
        bad_flag[21] = 2;
        assert!(RtcState::decode(&resign(bad_flag)).is_err());

        let mut bad_latitude = good;
        bad_latitude[22..26].copy_from_slice(&91_000_000_i32.to_le_bytes());
        assert_eq!(
            RtcState::decode(&resign(bad_latitude)),
            Err(RtcStateError::InvalidField("last_fix"))
        );

        let mut dirty_padding = RtcState::DEFAULT.encode();
        dirty_padding[39] = 1;
        assert!(RtcState::decode(&resign(dirty_padding)).is_err());
    }

    #[test]
    fn boot_loop_breaker_trips_on_three_panics_within_the_window() {
        let mut state = RtcState::DEFAULT;
        state.record_panic(1_000, 1);
        state.record_panic(1_030, 2);
        assert!(!state.is_boot_looping(1_030));
        state.record_panic(1_119, 3);
        assert_eq!(state.panic_count_window, 3);
        assert_eq!(state.last_panic_code, 3);
        assert!(state.is_boot_looping(1_119));
        // The window closes 120 s after it opened.
        assert!(!state.is_boot_looping(1_000 + BOOT_LOOP_WINDOW_S));
    }

    #[test]
    fn clock_before_window_start_is_not_a_boot_loop() {
        let mut state = RtcState::DEFAULT;
        for code in 1..=3 {
            state.record_panic(10_000, code);
        }
        assert!(state.is_boot_looping(10_000));
        // The clock restarted below the window start: the window is not open.
        assert!(!state.is_boot_looping(9_999));
        assert!(!state.is_boot_looping(0));
        // It agrees with record_panic, which opens a fresh window here.
        state.record_panic(5, 4);
        assert_eq!(state.panic_count_window, 1);
        assert_eq!(state.panic_window_start_s, 5);
        assert!(!state.is_boot_looping(5));
    }

    #[test]
    fn panics_spread_out_never_trip_the_breaker() {
        let mut state = RtcState::DEFAULT;
        for index in 0..10 {
            let now = 1_000 + index * BOOT_LOOP_WINDOW_S;
            state.record_panic(now, 9);
            assert_eq!(state.panic_count_window, 1);
            assert!(!state.is_boot_looping(now));
        }
    }

    #[test]
    fn panic_counter_saturates() {
        let mut state = RtcState::DEFAULT;
        for _ in 0..300 {
            state.record_panic(5, 0);
        }
        assert_eq!(state.panic_count_window, u8::MAX);
        assert!(state.is_boot_looping(5));
    }

    // ------------------------------------------------------------------
    // Panic codes
    // ------------------------------------------------------------------

    #[test]
    fn location_codes_never_use_the_reserved_range() {
        for file in [
            "",
            "src/main.rs",
            "src/sleep.rs",
            "/very/long/path/to/a/dependency.rs",
        ] {
            for line in [0, 1, 2, 255, 256, 0xFEFF, 0xFF00, 0xFF01, u32::MAX] {
                let code = panic_location_code(file, line);
                assert!(
                    code >= panic_code::FIRST_LOCATION_CODE,
                    "{file}:{line} -> {code:#06x}"
                );
                assert!(code > panic_code::RESERVED_MAX);
            }
        }
        for reserved in [
            panic_code::NONE,
            panic_code::PANIC_GENERIC,
            panic_code::WDT_RESET,
            panic_code::BROWNOUT_RESET,
        ] {
            assert!(reserved <= panic_code::RESERVED_MAX);
        }
    }

    #[test]
    fn location_codes_are_deterministic_and_const() {
        const AT_COMPILE_TIME: u16 = panic_location_code("src/main.rs", 42);
        assert_eq!(panic_location_code("src/main.rs", 42), AT_COMPILE_TIME);
        assert_eq!(
            panic_location_code("src/main.rs", 42),
            panic_location_code("src/main.rs", 42)
        );
    }

    #[test]
    fn location_codes_tell_lines_and_files_apart() {
        // Every line of a (huge) file gets its own code.
        let mut seen = std::collections::BTreeSet::new();
        for line in 1..=20_000 {
            assert!(seen.insert(panic_location_code("src/main.rs", line)));
        }
        // Lines exactly one span apart are the only same-file collisions.
        assert_eq!(
            panic_location_code("src/main.rs", 7),
            panic_location_code("src/main.rs", 7 + LOCATION_CODE_SPAN)
        );
        // The board's own source files at the same line differ.
        let files = [
            "src/main.rs",
            "src/sleep.rs",
            "src/panic.rs",
            "src/rtc_mem.rs",
            "src/modem_hw.rs",
            "src/flash.rs",
            "src/self_test.rs",
            "src/board.rs",
            "src/provisioning.rs",
        ];
        let codes: std::collections::BTreeSet<u16> = files
            .iter()
            .map(|file| panic_location_code(file, 100))
            .collect();
        assert_eq!(codes.len(), files.len());
    }

    // ------------------------------------------------------------------
    // Sleep reconciliation
    // ------------------------------------------------------------------

    /// A state whose last wake ended at `end` and projected `planned` s of
    /// sleep, as `run_wake_cycle` leaves it.
    fn projected(end: u32, planned: u32) -> RtcState {
        RtcState {
            monotonic_secs: end + planned,
            ..RtcState::DEFAULT
        }
    }

    #[test]
    fn reconcile_on_time_changes_nothing() {
        let mut state = projected(10_000, 300);
        state.reconcile_sleep(300, 300);
        assert_eq!(state.monotonic_secs, 10_300);
    }

    #[test]
    fn early_wake_rewinds_to_real_time() {
        // A button press 10 s into a 300 s sleep.
        let mut state = projected(10_000, 300);
        state.reconcile_sleep(300, 10);
        assert_eq!(state.monotonic_secs, 10_010);
        // Woken at once: back to the pre-sleep time, never below it.
        let mut state = projected(10_000, 300);
        state.reconcile_sleep(300, 0);
        assert_eq!(state.monotonic_secs, 10_000);
    }

    #[test]
    fn slow_clock_overrun_moves_the_clock_forward() {
        let mut state = projected(10_000, 300);
        state.reconcile_sleep(300, 312);
        assert_eq!(state.monotonic_secs, 10_312);
    }

    #[test]
    fn reconcile_saturates_at_both_ends() {
        let mut state = RtcState {
            monotonic_secs: u32::MAX - 5,
            ..RtcState::DEFAULT
        };
        state.reconcile_sleep(0, 100);
        assert_eq!(state.monotonic_secs, u32::MAX);

        // An inconsistent image (clock below the planned sleep) stays at 0.
        let mut state = RtcState {
            monotonic_secs: 100,
            ..RtcState::DEFAULT
        };
        state.reconcile_sleep(300, 250);
        assert_eq!(state.monotonic_secs, 50);
        state.reconcile_sleep(u32::MAX, 0);
        assert_eq!(state.monotonic_secs, 0);
    }

    #[test]
    fn early_wake_does_not_clear_an_active_backoff() {
        // The wake ended at 10_000 with uploads blocked until 10_120 and a
        // 300 s sleep projected; the charger woke the collar after 30 s.
        let mut state = projected(10_000, 300);
        state.backoff = BackoffState::from_parts(1, 10_120);
        assert!(
            state.backoff.is_due(state.monotonic_secs),
            "the projection alone would retry 90 s early"
        );
        state.reconcile_sleep(300, 30);
        assert!(!state.backoff.is_due(state.monotonic_secs));
        assert_eq!(state.backoff.remaining_s(state.monotonic_secs), 90);
    }

    #[test]
    fn early_wake_does_not_close_an_open_boot_loop_window() {
        let mut state = RtcState::DEFAULT;
        for uptime in [5, 5, 5] {
            state.record_panic_at_uptime(uptime, 0x0B01);
        }
        assert!(state.is_boot_looping(state.monotonic_secs));
        let window_start = state.panic_window_start_s;
        // The cooldown projects 900 s; a reset after 20 s of it is still
        // inside the 120 s window.
        let planned = state.begin_boot_loop_cooldown();
        state.reconcile_sleep(planned, 20);
        assert!(state.monotonic_secs - window_start < BOOT_LOOP_WINDOW_S);
        assert!(state.is_boot_looping(state.monotonic_secs));
    }

    // ------------------------------------------------------------------
    // Panic loops across boots
    // ------------------------------------------------------------------

    #[test]
    fn crashes_late_in_each_boot_still_trip_the_breaker() {
        // Each boot crashes 40 s in; the breaker check of the next boot
        // runs at uptime 0 against the image the panic handler saved.
        let mut state = RtcState {
            monotonic_secs: 50_000,
            ..RtcState::DEFAULT
        };
        assert_eq!(state.record_panic_at_uptime(40, 0x1234), 1);
        assert!(!state.is_boot_looping(state.monotonic_secs));
        assert_eq!(state.record_panic_at_uptime(40, 0x1234), 2);
        assert!(!state.is_boot_looping(state.monotonic_secs));
        assert_eq!(state.record_panic_at_uptime(30, 0x1234), 3);
        assert_eq!(state.monotonic_secs, 50_110);
        assert!(state.is_boot_looping(state.monotonic_secs));

        // 900 s cooldown, then the next wake is clear.
        let boots = state.boot_count;
        assert_eq!(state.begin_boot_loop_cooldown(), BOOT_LOOP_SLEEP_S);
        assert_eq!(state.boot_count, boots + 1);
        assert_eq!(state.monotonic_secs, 50_110 + BOOT_LOOP_SLEEP_S);
        assert!(!state.is_boot_looping(state.monotonic_secs));
    }

    #[test]
    fn crashes_spread_over_more_than_the_window_do_not_trip() {
        let mut state = RtcState::DEFAULT;
        for _ in 0..10 {
            assert_eq!(state.record_panic_at_uptime(BOOT_LOOP_WINDOW_S, 7), 1);
            assert!(!state.is_boot_looping(state.monotonic_secs));
        }
    }
}
