//! Compact binary records for [`TelemetryFix`] and [`DeviceConfig`].
//!
//! Each record is a [`StoredRecordHeader`] followed by a little-endian
//! payload. Decoding is strict: the header kind and length must match, every
//! byte must be accounted for, reserved bits must be clear, and the result is
//! rebuilt through the validating `tracker-core` constructors. Corrupted or
//! foreign bytes therefore yield a typed [`StorageError`], never a panic and
//! never an invalid value, and every successfully decoded record re-encodes
//! to exactly the same bytes (the encoding is canonical).
//!
//! # Telemetry payload (13 to 28 bytes)
//!
//! | Size | Field                                             |
//! | ---- | ------------------------------------------------- |
//! | 4    | latitude, µ° (`i32`)                              |
//! | 4    | longitude, µ° (`i32`)                             |
//! | 4    | `recorded_at`, Unix seconds (`u32`)               |
//! | 1    | presence flags, see [`fix_flags`]                 |
//! | 0/4  | `altitude_m` (`f32`), if flagged                  |
//! | 0/4  | `accuracy_m` (`f32`), if flagged                  |
//! | 0/4  | `speed_mps` (`f32`), if flagged                   |
//! | 0/1  | `battery_pct` (`u8`, `0..=100`), if flagged        |
//! | 0/2  | `signal_rssi` dBm (`i16`), if flagged             |
//!
//! A full fix record is 34 bytes; with `sequential-storage`'s 8-byte item
//! header and word padding it takes 44 bytes of flash, so one 4 KiB page
//! holds 92 fixes and the 1 MiB `telemetry` partition about 23 500.
//!
//! # Configuration payload (44 bytes)
//!
//! | Size | Field                                      |
//! | ---- | ------------------------------------------ |
//! | 1    | tracking mode (0 Normal, 1 Live, 2 Eco)    |
//! | 4    | `normal_interval_s`                        |
//! | 4    | `live_interval_s`                          |
//! | 4    | `eco_interval_s`                           |
//! | 4    | `stationary_max_interval_s`                |
//! | 2    | `stationary_radius_m`                      |
//! | 2    | `gnss_timeout_warm_s`                      |
//! | 2    | `gnss_timeout_cold_s`                      |
//! | 1    | `max_batches_per_wake`                     |
//! | 4    | `config_version`                           |
//! | 16   | `device_id`                                |

use tracker_core::wire::{ByteReader, ByteWriter};
use tracker_core::{
    BatteryPercent, Coordinates, DeviceConfig, MicroDegrees, TelemetryFix, TrackingMode, UnixTime,
};

use crate::{RecordKind, StorageError, StoredRecordHeader};

/// Presence flags of the optional telemetry fields. Bits 5..=7 are reserved
/// and must be zero.
pub mod fix_flags {
    /// `altitude_m` follows.
    pub const ALTITUDE: u8 = 1 << 0;
    /// `accuracy_m` follows.
    pub const ACCURACY: u8 = 1 << 1;
    /// `speed_mps` follows.
    pub const SPEED: u8 = 1 << 2;
    /// `battery_pct` follows.
    pub const BATTERY: u8 = 1 << 3;
    /// `signal_rssi` follows.
    pub const RSSI: u8 = 1 << 4;
    /// Every defined flag.
    pub const ALL: u8 = ALTITUDE | ACCURACY | SPEED | BATTERY | RSSI;
}

/// Payload bytes of a fix with no optional field.
const FIX_FIXED_LEN: usize = 13;

/// Largest telemetry payload (every optional field present).
pub const FIX_PAYLOAD_MAX_LEN: usize = FIX_FIXED_LEN + 3 * 4 + 1 + 2;

/// Largest telemetry record (header plus payload).
pub const FIX_RECORD_MAX_LEN: usize = StoredRecordHeader::ENCODED_LEN + FIX_PAYLOAD_MAX_LEN;

/// Configuration payload length.
pub const CONFIG_PAYLOAD_LEN: usize = 44;

/// Configuration record length (header plus payload).
pub const CONFIG_RECORD_LEN: usize = StoredRecordHeader::ENCODED_LEN + CONFIG_PAYLOAD_LEN;

const _: () = assert!(FIX_PAYLOAD_MAX_LEN == 28);
const _: () = assert!(FIX_RECORD_MAX_LEN <= 40);
const _: () = assert!(CONFIG_PAYLOAD_LEN <= crate::MAX_PAYLOAD_LEN);

/// Telemetry payload length implied by a flag byte.
const fn fix_payload_len(flags: u8) -> usize {
    let mut len = FIX_FIXED_LEN;
    if flags & fix_flags::ALTITUDE != 0 {
        len += 4;
    }
    if flags & fix_flags::ACCURACY != 0 {
        len += 4;
    }
    if flags & fix_flags::SPEED != 0 {
        len += 4;
    }
    if flags & fix_flags::BATTERY != 0 {
        len += 1;
    }
    if flags & fix_flags::RSSI != 0 {
        len += 2;
    }
    len
}

fn fix_flags_of(fix: &TelemetryFix) -> u8 {
    let mut flags = 0;
    for (present, flag) in [
        (fix.altitude_m().is_some(), fix_flags::ALTITUDE),
        (fix.accuracy_m().is_some(), fix_flags::ACCURACY),
        (fix.speed_mps().is_some(), fix_flags::SPEED),
        (fix.battery().is_some(), fix_flags::BATTERY),
        (fix.signal_rssi_dbm().is_some(), fix_flags::RSSI),
    ] {
        if present {
            flags |= flag;
        }
    }
    flags
}

/// Starts a record: checks the output size and writes the header.
pub(crate) fn begin_record<'a>(
    kind: RecordKind,
    payload_len: usize,
    out: &'a mut [u8],
) -> Result<(ByteWriter<'a>, usize), StorageError> {
    let header = StoredRecordHeader::new(kind, payload_len)?;
    let total = StoredRecordHeader::ENCODED_LEN + payload_len;
    if out.len() < total {
        return Err(StorageError::BufferTooSmall {
            needed: total,
            available: out.len(),
        });
    }
    let mut writer = ByteWriter::new(out);
    writer.put(&header.encode());
    Ok((writer, total))
}

/// Ends a record: confirms the writer produced exactly `total` bytes.
pub(crate) fn end_record(writer: ByteWriter<'_>, total: usize) -> Result<usize, StorageError> {
    match writer.finish() {
        Some(written) if written == total => Ok(written),
        Some(written) => Err(StorageError::LengthMismatch {
            expected: total,
            found: written,
        }),
        None => Err(StorageError::BufferTooSmall {
            needed: total,
            available: 0,
        }),
    }
}

/// Splits a record into its validated header's payload, checking kind and
/// exact length.
pub(crate) fn open_record(bytes: &[u8], kind: RecordKind) -> Result<&[u8], StorageError> {
    let header = StoredRecordHeader::decode(bytes)?;
    if header.kind() != kind {
        return Err(StorageError::UnexpectedRecordKind {
            expected: kind,
            found: header.kind(),
        });
    }
    let payload = bytes
        .get(StoredRecordHeader::ENCODED_LEN..)
        .unwrap_or_default();
    if payload.len() != header.payload_len() {
        return Err(StorageError::LengthMismatch {
            expected: header.payload_len(),
            found: payload.len(),
        });
    }
    Ok(payload)
}

/// A reader over a payload with variable-length fields (the fixed-layout
/// records use [`ByteReader`]). Every read is bounds-checked.
pub(crate) struct Cursor<'a> {
    rest: &'a [u8],
}

impl<'a> Cursor<'a> {
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    /// The next `len` bytes, or `None` if fewer remain.
    pub(crate) fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.rest.split_at_checked(len)?;
        self.rest = rest;
        Some(head)
    }

    /// The next `N` bytes as an array.
    pub(crate) fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.rest.split_first_chunk::<N>()?;
        self.rest = rest;
        Some(*head)
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[byte]| byte)
    }

    pub(crate) fn u16(&mut self) -> Option<u16> {
        self.array::<2>().map(u16::from_le_bytes)
    }

    pub(crate) const fn remaining(&self) -> usize {
        self.rest.len()
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }
}

/// Encodes `fix` as a telemetry record into `out`. Returns the record length
/// (at most [`FIX_RECORD_MAX_LEN`]).
///
/// # Errors
///
/// [`StorageError::BufferTooSmall`] if `out` cannot hold the record.
pub fn encode_fix(fix: &TelemetryFix, out: &mut [u8]) -> Result<usize, StorageError> {
    let flags = fix_flags_of(fix);
    let (mut writer, total) = begin_record(RecordKind::Telemetry, fix_payload_len(flags), out)?;
    let coordinates = fix.coordinates();
    writer.put_i32(coordinates.latitude().get());
    writer.put_i32(coordinates.longitude().get());
    writer.put_u32(fix.recorded_at().as_secs());
    writer.put_u8(flags);
    if let Some(altitude) = fix.altitude_m() {
        writer.put_f32(altitude);
    }
    if let Some(accuracy) = fix.accuracy_m() {
        writer.put_f32(accuracy);
    }
    if let Some(speed) = fix.speed_mps() {
        writer.put_f32(speed);
    }
    if let Some(battery) = fix.battery() {
        writer.put_u8(battery.get());
    }
    if let Some(rssi) = fix.signal_rssi_dbm() {
        writer.put_i16(rssi);
    }
    end_record(writer, total)
}

/// Decodes a telemetry record produced by [`encode_fix`].
///
/// # Errors
///
/// Header errors, [`StorageError::UnexpectedRecordKind`],
/// [`StorageError::LengthMismatch`], [`StorageError::InvalidEncoding`]
/// (reserved flag bits, battery above 100 %), or
/// [`StorageError::InvalidFix`] (coordinates out of range, non-finite or
/// negative measurements).
pub fn decode_fix(bytes: &[u8]) -> Result<TelemetryFix, StorageError> {
    let payload = open_record(bytes, RecordKind::Telemetry)?;
    let flags = payload
        .get(FIX_FIXED_LEN - 1)
        .copied()
        .ok_or(StorageError::LengthMismatch {
            expected: FIX_FIXED_LEN,
            found: payload.len(),
        })?;
    if flags & !fix_flags::ALL != 0 {
        return Err(StorageError::InvalidEncoding(
            "reserved telemetry flag bits are set",
        ));
    }
    let expected = fix_payload_len(flags);
    if payload.len() != expected {
        return Err(StorageError::LengthMismatch {
            expected,
            found: payload.len(),
        });
    }

    // Lengths are verified above, so the reads below cannot run short; the
    // error is still mapped rather than unwrapped.
    let short = StorageError::LengthMismatch {
        expected,
        found: payload.len(),
    };
    let mut reader = ByteReader::new(payload);
    let latitude = reader.i32().ok_or(short)?;
    let longitude = reader.i32().ok_or(short)?;
    let recorded_at = reader.u32().ok_or(short)?;
    let _flags = reader.u8().ok_or(short)?;

    let coordinates = Coordinates::new(MicroDegrees::new(latitude), MicroDegrees::new(longitude))?;
    let mut fix = TelemetryFix::new(coordinates, UnixTime::from_secs(recorded_at));
    if flags & fix_flags::ALTITUDE != 0 {
        fix = fix.with_altitude_m(reader.f32().ok_or(short)?)?;
    }
    if flags & fix_flags::ACCURACY != 0 {
        fix = fix.with_accuracy_m(reader.f32().ok_or(short)?)?;
    }
    if flags & fix_flags::SPEED != 0 {
        fix = fix.with_speed_mps(reader.f32().ok_or(short)?)?;
    }
    if flags & fix_flags::BATTERY != 0 {
        let raw = reader.u8().ok_or(short)?;
        let battery = BatteryPercent::new(raw).ok_or(StorageError::InvalidEncoding(
            "battery percentage above 100",
        ))?;
        fix = fix.with_battery(battery);
    }
    if flags & fix_flags::RSSI != 0 {
        fix = fix.with_signal_rssi_dbm(reader.i16().ok_or(short)?);
    }
    if reader.is_empty() {
        Ok(fix)
    } else {
        Err(short)
    }
}

const fn mode_code(mode: TrackingMode) -> u8 {
    match mode {
        TrackingMode::Normal => 0,
        TrackingMode::Live => 1,
        TrackingMode::Eco => 2,
    }
}

const fn mode_from_code(code: u8) -> Option<TrackingMode> {
    match code {
        0 => Some(TrackingMode::Normal),
        1 => Some(TrackingMode::Live),
        2 => Some(TrackingMode::Eco),
        _ => None,
    }
}

/// Encodes `config` as a configuration record into `out`. Returns the record
/// length ([`CONFIG_RECORD_LEN`]).
///
/// The configuration is validated first, so an invalid one is never
/// persisted.
///
/// # Errors
///
/// [`StorageError::InvalidConfig`] or [`StorageError::BufferTooSmall`].
pub fn encode_config(config: &DeviceConfig, out: &mut [u8]) -> Result<usize, StorageError> {
    config.validate()?;
    let (mut writer, total) = begin_record(RecordKind::Config, CONFIG_PAYLOAD_LEN, out)?;
    writer.put_u8(mode_code(config.tracking_mode));
    writer.put_u32(config.normal_interval_s);
    writer.put_u32(config.live_interval_s);
    writer.put_u32(config.eco_interval_s);
    writer.put_u32(config.stationary_max_interval_s);
    writer.put_u16(config.stationary_radius_m);
    writer.put_u16(config.gnss_timeout_warm_s);
    writer.put_u16(config.gnss_timeout_cold_s);
    writer.put_u8(config.max_batches_per_wake);
    writer.put_u32(config.config_version);
    writer.put(&config.device_id);
    end_record(writer, total)
}

/// Decodes a configuration record produced by [`encode_config`] and
/// validates it.
///
/// # Errors
///
/// Header errors, [`StorageError::UnexpectedRecordKind`],
/// [`StorageError::LengthMismatch`], [`StorageError::InvalidEncoding`]
/// (unknown tracking mode), or [`StorageError::InvalidConfig`].
pub fn decode_config(bytes: &[u8]) -> Result<DeviceConfig, StorageError> {
    let payload = open_record(bytes, RecordKind::Config)?;
    let short = StorageError::LengthMismatch {
        expected: CONFIG_PAYLOAD_LEN,
        found: payload.len(),
    };
    if payload.len() != CONFIG_PAYLOAD_LEN {
        return Err(short);
    }
    let mut reader = ByteReader::new(payload);
    let tracking_mode = reader.u8().ok_or(short).and_then(|code| {
        mode_from_code(code).ok_or(StorageError::InvalidEncoding("tracking mode"))
    })?;
    let config = DeviceConfig {
        tracking_mode,
        normal_interval_s: reader.u32().ok_or(short)?,
        live_interval_s: reader.u32().ok_or(short)?,
        eco_interval_s: reader.u32().ok_or(short)?,
        stationary_max_interval_s: reader.u32().ok_or(short)?,
        stationary_radius_m: reader.u16().ok_or(short)?,
        gnss_timeout_warm_s: reader.u16().ok_or(short)?,
        gnss_timeout_cold_s: reader.u16().ok_or(short)?,
        max_batches_per_wake: reader.u8().ok_or(short)?,
        config_version: reader.u32().ok_or(short)?,
        device_id: reader.take::<16>().ok_or(short)?,
    };
    if !reader.is_empty() {
        return Err(short);
    }
    config.validate()?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FORMAT_VERSION, MAX_PAYLOAD_LEN};
    use tracker_core::FixError;

    fn full_fix() -> TelemetryFix {
        let coordinates = Coordinates::new(
            MicroDegrees::new(-34_603_700),
            MicroDegrees::new(-58_381_600),
        )
        .unwrap();
        TelemetryFix::new(coordinates, UnixTime::from_secs(1_767_225_600))
            .with_altitude_m(25.5)
            .and_then(|fix| fix.with_accuracy_m(4.0))
            .and_then(|fix| fix.with_speed_mps(1.25))
            .unwrap()
            .with_battery(BatteryPercent::new(87).unwrap())
            .with_signal_rssi_dbm(-85)
    }

    fn minimal_fix() -> TelemetryFix {
        TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(0))
    }

    fn encoded(fix: &TelemetryFix) -> ([u8; FIX_RECORD_MAX_LEN], usize) {
        let mut buf = [0_u8; FIX_RECORD_MAX_LEN];
        let len = encode_fix(fix, &mut buf).unwrap();
        (buf, len)
    }

    #[test]
    fn fix_round_trips_with_and_without_optional_fields() {
        for fix in [full_fix(), minimal_fix()] {
            let (buf, len) = encoded(&fix);
            assert_eq!(decode_fix(&buf[..len]), Ok(fix));
        }
        assert_eq!(encoded(&full_fix()).1, FIX_RECORD_MAX_LEN);
        assert_eq!(
            encoded(&minimal_fix()).1,
            StoredRecordHeader::ENCODED_LEN + 13
        );
    }

    #[test]
    fn fix_wire_layout_is_stable() {
        let (buf, len) = encoded(&full_fix());
        let expected: [u8; 34] = [
            b'P',
            b'T',
            FORMAT_VERSION,
            2,
            28,
            0, // header: telemetry, 28-byte payload
            0x4C,
            0xFD,
            0xEF,
            0xFD, // latitude  -34 603 700
            0xE0,
            0x2A,
            0x85,
            0xFC, // longitude -58 381 600
            0x00,
            0xB9,
            0x55,
            0x69, // recorded_at 1 767 225 600
            0x1F, // every optional field present
            0x00,
            0x00,
            0xCC,
            0x41, // altitude 25.5
            0x00,
            0x00,
            0x80,
            0x40, // accuracy 4.0
            0x00,
            0x00,
            0xA0,
            0x3F, // speed 1.25
            87,   // battery
            0xAB,
            0xFF, // rssi -85
        ];
        assert_eq!(&buf[..len], &expected);
    }

    #[test]
    fn fix_encoding_needs_room() {
        let mut small = [0_u8; 20];
        assert_eq!(
            encode_fix(&full_fix(), &mut small),
            Err(StorageError::BufferTooSmall {
                needed: 34,
                available: 20
            })
        );
    }

    #[test]
    fn fix_decoding_rejects_inconsistent_records() {
        let (good, len) = encoded(&full_fix());
        let good = &good[..len];

        // Truncated and extended.
        assert!(matches!(
            decode_fix(&good[..len - 1]),
            Err(StorageError::LengthMismatch { .. })
        ));
        let mut extended = good.to_vec();
        extended.push(0);
        assert!(matches!(
            decode_fix(&extended),
            Err(StorageError::LengthMismatch { .. })
        ));

        // Wrong kind.
        let mut config_kind = good.to_vec();
        config_kind[3] = RecordKind::Config as u8;
        assert!(matches!(
            decode_fix(&config_kind),
            Err(StorageError::UnexpectedRecordKind { .. })
        ));

        // Reserved flag bit.
        let mut reserved = good.to_vec();
        reserved[18] |= 0x80;
        assert_eq!(
            decode_fix(&reserved),
            Err(StorageError::InvalidEncoding(
                "reserved telemetry flag bits are set"
            ))
        );

        // A flag without its field (header length still says 28).
        let mut missing = good.to_vec();
        missing[18] = fix_flags::ALL & !fix_flags::RSSI;
        assert!(matches!(
            decode_fix(&missing),
            Err(StorageError::LengthMismatch { .. })
        ));
    }

    #[test]
    fn fix_decoding_revalidates_every_field() {
        let (good, len) = encoded(&full_fix());

        let mut bad_latitude = good;
        bad_latitude[6..10].copy_from_slice(&90_000_001_i32.to_le_bytes());
        assert_eq!(
            decode_fix(&bad_latitude[..len]),
            Err(StorageError::InvalidFix(FixError::LatitudeOutOfRange))
        );

        let mut nan_altitude = good;
        nan_altitude[19..23].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(
            decode_fix(&nan_altitude[..len]),
            Err(StorageError::InvalidFix(FixError::InvalidAltitude))
        );

        let mut negative_speed = good;
        negative_speed[27..31].copy_from_slice(&(-1.0_f32).to_le_bytes());
        assert_eq!(
            decode_fix(&negative_speed[..len]),
            Err(StorageError::InvalidFix(FixError::InvalidSpeed))
        );

        let mut battery_overflow = good;
        battery_overflow[31] = 101;
        assert_eq!(
            decode_fix(&battery_overflow[..len]),
            Err(StorageError::InvalidEncoding(
                "battery percentage above 100"
            ))
        );
    }

    #[test]
    fn erased_flash_never_decodes() {
        assert_eq!(decode_fix(&[0xFF; 40]), Err(StorageError::BadMagic));
        assert_eq!(decode_config(&[0xFF; 50]), Err(StorageError::BadMagic));
        assert!(decode_fix(&[]).is_err());
    }

    fn sample_config() -> DeviceConfig {
        DeviceConfig {
            tracking_mode: TrackingMode::Eco,
            normal_interval_s: 600,
            live_interval_s: 20,
            eco_interval_s: 3600,
            stationary_max_interval_s: 7200,
            stationary_radius_m: 40,
            gnss_timeout_warm_s: 30,
            gnss_timeout_cold_s: 120,
            max_batches_per_wake: 4,
            config_version: 42,
            device_id: *b"0123456789abcdef",
        }
    }

    #[test]
    fn config_round_trips() {
        for config in [DeviceConfig::DEFAULT, sample_config()] {
            let mut buf = [0_u8; CONFIG_RECORD_LEN];
            assert_eq!(encode_config(&config, &mut buf), Ok(CONFIG_RECORD_LEN));
            assert_eq!(decode_config(&buf), Ok(config));
        }
    }

    #[test]
    fn config_wire_layout_is_stable() {
        let mut buf = [0_u8; CONFIG_RECORD_LEN];
        encode_config(&sample_config(), &mut buf).unwrap();
        assert_eq!(buf[..6], [b'P', b'T', FORMAT_VERSION, 1, 44, 0]);
        assert_eq!(buf[6], 2, "Eco");
        assert_eq!(buf[7..11], 600_u32.to_le_bytes());
        assert_eq!(buf[29], 4, "max_batches_per_wake");
        assert_eq!(buf[30..34], 42_u32.to_le_bytes());
        assert_eq!(&buf[34..], b"0123456789abcdef");
    }

    #[test]
    fn invalid_configs_are_neither_written_nor_read() {
        let mut invalid = sample_config();
        invalid.live_interval_s = 1;
        let mut buf = [0_u8; CONFIG_RECORD_LEN];
        assert!(matches!(
            encode_config(&invalid, &mut buf),
            Err(StorageError::InvalidConfig(_))
        ));

        encode_config(&sample_config(), &mut buf).unwrap();
        let mut tampered = buf;
        tampered[11..15].copy_from_slice(&1_u32.to_le_bytes()); // live interval
        assert!(matches!(
            decode_config(&tampered),
            Err(StorageError::InvalidConfig(_))
        ));

        let mut bad_mode = buf;
        bad_mode[6] = 3;
        assert_eq!(
            decode_config(&bad_mode),
            Err(StorageError::InvalidEncoding("tracking mode"))
        );

        let mut telemetry_kind = buf;
        telemetry_kind[3] = RecordKind::Telemetry as u8;
        assert!(matches!(
            decode_config(&telemetry_kind),
            Err(StorageError::UnexpectedRecordKind { .. })
        ));
    }

    #[test]
    fn records_fit_the_envelope() {
        const { assert!(CONFIG_PAYLOAD_LEN <= MAX_PAYLOAD_LEN) };
        assert_eq!(CONFIG_RECORD_LEN, 50);
        assert_eq!(FIX_RECORD_MAX_LEN, 34);
    }
}
