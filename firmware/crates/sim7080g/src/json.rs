//! Backend JSON codec for `POST /api/v1/telemetry` and
//! `POST /api/v1/telemetry/batch`, without allocation, `serde` or
//! floating-point formatting from `core::fmt`.
//!
//! A point matches the per-point fields of `TelemetryRequest` in
//! `backend/lib/internet_of_dogs/domain/telemetry.ex` (`decode_point/2`):
//!
//! | Field         | JSON type | Source                                    |
//! | ------------- | --------- | ----------------------------------------- |
//! | `recorded_at` | string    | RFC 3339 UTC, `YYYY-MM-DDTHH:MM:SSZ`      |
//! | `latitude`    | number    | microdegrees, exactly 6 decimals          |
//! | `longitude`   | number    | microdegrees, exactly 6 decimals          |
//! | `altitude_m`  | number    | optional, 2 decimals max                  |
//! | `accuracy_m`  | number    | optional, >= 0, 2 decimals max            |
//! | `speed_mps`   | number    | optional, >= 0, 2 decimals max            |
//! | `battery_pct` | integer   | optional, `0..=100`                       |
//! | `signal_rssi` | integer   | optional, dBm                             |
//!
//! Absent optional fields are omitted (the backend decodes absent and `null`
//! alike). `NaN` and infinities cannot occur (`TelemetryFix` rejects them),
//! and an optional measurement whose magnitude is at least 10^7 is omitted
//! rather than failing the fix, so one corrupt value can never wedge the
//! upload queue.
//!
//! - [`encode_telemetry_json`]: one point plus `"device_id"` in the same
//!   object, the single-upload body.
//! - [`encode_telemetry_batch_json`]: the batch body of
//!   `backend/lib/internet_of_dogs/domain/telemetry_batch.ex`, with the device
//!   named **once** in the envelope (`decode_request/1` hands it to every
//!   `decode_point/2`):
//!
//!   ```text
//!   {"device_id":"<uuid>","points":[{"recorded_at":...},{...}]}
//!   ```
//!
//! # Batch capacity
//!
//! Within [`SAFE_BATCH_BODY_BYTES`] (960 B) the 64-byte envelope
//! ([`BATCH_ENVELOPE_LEN`]) leaves room for
//! [`GUARANTEED_BATCH_FIXES`] (4) points of the worst-case size
//! ([`MAX_POINT_JSON_LEN`], every field at its widest), 5 typical fully
//! populated GNSS fixes (~170 B each), and at most [`MAX_BATCH_FIXES`] (11)
//! minimal ones ([`MIN_POINT_JSON_LEN`]). The encoder packs as many fixes as
//! fit and reports how many it took, so callers upload exactly those.

use core::fmt::{self, Write as _};

use tracker_core::config::format_uuid;
use tracker_core::{TelemetryFix, UnixTime};

use crate::civil::CivilDateTime;
use crate::error::ModemError;
use crate::http::SAFE_BATCH_BODY_BYTES;

/// Length of [`format_rfc3339_utc`] output.
pub const RFC3339_LEN: usize = 20;

/// Optional measurements at or above this magnitude are omitted.
const MAX_MEASUREMENT_MAGNITUDE: f32 = 1.0e7;

/// Formats `time` as `YYYY-MM-DDTHH:MM:SSZ`.
#[must_use]
pub fn format_rfc3339_utc(time: UnixTime) -> [u8; RFC3339_LEN] {
    let civil = CivilDateTime::from_unix(time);
    let mut out = *b"0000-00-00T00:00:00Z";
    let fields: [(usize, u16, usize); 6] = [
        (0, civil.year, 4),
        (5, civil.month.into(), 2),
        (8, civil.day.into(), 2),
        (11, civil.hour.into(), 2),
        (14, civil.minute.into(), 2),
        (17, civil.second.into(), 2),
    ];
    for (start, value, width) in fields {
        let mut value = value;
        for index in (start..start + width).rev() {
            if let Some(slot) = out.get_mut(index) {
                // `value % 10` is a single digit.
                *slot = b'0' + (value % 10) as u8;
            }
            value /= 10;
        }
    }
    out
}

/// Byte sink bounded by `limit`, with rollback marks.
struct JsonWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
    limit: usize,
    overflow: bool,
}

impl<'a> JsonWriter<'a> {
    fn new(buf: &'a mut [u8], limit: usize) -> Self {
        let limit = limit.min(buf.len());
        Self {
            buf,
            len: 0,
            limit,
            overflow: false,
        }
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        let Some(end) = self
            .len
            .checked_add(bytes.len())
            .filter(|end| *end <= self.limit)
        else {
            self.overflow = true;
            return;
        };
        match self.buf.get_mut(self.len..end) {
            Some(dst) => {
                dst.copy_from_slice(bytes);
                self.len = end;
            }
            None => self.overflow = true,
        }
    }

    const fn mark(&self) -> usize {
        self.len
    }

    const fn rollback(&mut self, mark: usize) {
        self.len = mark;
        self.overflow = false;
    }
}

impl fmt::Write for JsonWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.put(text.as_bytes());
        if self.overflow {
            Err(fmt::Error)
        } else {
            Ok(())
        }
    }
}

/// Writes `value` rounded to 2 decimals, trailing zeros trimmed but at least
/// one decimal kept (`25.5`, `4.0`, `1.25`, `-0.07`). `None` if the value is
/// not finite or too large to be meaningful.
fn write_measurement(out: &mut JsonWriter<'_>, value: f32) -> Option<()> {
    if !value.is_finite()
        || value >= MAX_MEASUREMENT_MAGNITUDE
        || value <= -MAX_MEASUREMENT_MAGNITUDE
    {
        return None;
    }
    // f64 (exact widening of the f32) keeps every hundredth of a value
    // below 10^7; f32 alone runs out of mantissa above ~10^5.
    let scaled = f64::from(value) * 100.0;
    // Round half away from zero on the magnitude (`as` truncates toward
    // zero; |scaled| < 1e9). Rounding `abs()` instead of adding a
    // sign-dependent +-0.5 avoids a select between two float constants,
    // which the pinned Xtensa backend cannot lower (see `gnss::decimal`).
    let magnitude = (scaled.abs() + 0.5) as u64;
    // A value that rounds to zero is written without a sign (no `-0.0`).
    let sign = if scaled < 0.0 && magnitude != 0 {
        "-"
    } else {
        ""
    };
    let whole = magnitude / 100;
    let fraction = magnitude % 100;
    let written = if fraction.is_multiple_of(10) {
        write!(out, "{sign}{whole}.{}", fraction / 10)
    } else {
        write!(out, "{sign}{whole}.{fraction:02}")
    };
    written.ok()
}

fn write_optional_measurement(out: &mut JsonWriter<'_>, key: &str, value: Option<f32>) {
    let Some(value) = value else {
        return;
    };
    let mark = out.mark();
    out.put(b",\"");
    out.put(key.as_bytes());
    out.put(b"\":");
    if write_measurement(out, value).is_none() && !out.overflow {
        // Unrepresentable: omit the field entirely.
        out.rollback(mark);
    }
}

/// Writes the per-point fields of `fix` (no braces, no `device_id`),
/// starting with `"recorded_at"`.
fn write_point_fields(out: &mut JsonWriter<'_>, fix: &TelemetryFix) {
    let coordinates = fix.coordinates();
    out.put(b"\"recorded_at\":\"");
    out.put(&format_rfc3339_utc(fix.recorded_at()));
    // `MicroDegrees` displays as decimal degrees with exactly 6 decimals.
    let _ = write!(
        out,
        "\",\"latitude\":{},\"longitude\":{}",
        coordinates.latitude(),
        coordinates.longitude()
    );
    write_optional_measurement(out, "altitude_m", fix.altitude_m());
    write_optional_measurement(out, "accuracy_m", fix.accuracy_m());
    write_optional_measurement(out, "speed_mps", fix.speed_mps());
    if let Some(battery) = fix.battery() {
        let _ = write!(out, ",\"battery_pct\":{}", battery.get());
    }
    if let Some(rssi) = fix.signal_rssi_dbm() {
        let _ = write!(out, ",\"signal_rssi\":{rssi}");
    }
}

/// One element of the batch `points` array.
fn write_point(out: &mut JsonWriter<'_>, fix: &TelemetryFix) {
    out.put(b"{");
    write_point_fields(out, fix);
    out.put(b"}");
}

/// A complete single-upload `TelemetryRequest` (point plus `device_id`).
fn write_fix(out: &mut JsonWriter<'_>, device_id: &[u8; 16], fix: &TelemetryFix) {
    out.put(b"{\"device_id\":\"");
    out.put(format_uuid(device_id).as_bytes());
    out.put(b"\",");
    write_point_fields(out, fix);
    out.put(b"}");
}

/// Encodes one fix as a `TelemetryRequest` JSON object (with `device_id`)
/// into `out`, the body of `POST /api/v1/telemetry`.
///
/// # Errors
///
/// [`ModemError::BodyTooLarge`] if the document would exceed
/// [`SAFE_BATCH_BODY_BYTES`], [`ModemError::BufferTooSmall`] if it does not
/// fit `out`.
pub fn encode_telemetry_json(
    device_id: &[u8; 16],
    fix: &TelemetryFix,
    out: &mut [u8],
) -> Result<usize, ModemError> {
    let capacity = out.len();
    let mut writer = JsonWriter::new(out, SAFE_BATCH_BODY_BYTES);
    write_fix(&mut writer, device_id, fix);
    if writer.overflow {
        return Err(if capacity < SAFE_BATCH_BODY_BYTES {
            ModemError::BufferTooSmall
        } else {
            ModemError::BodyTooLarge {
                len: SAFE_BATCH_BODY_BYTES + 1,
                max: SAFE_BATCH_BODY_BYTES,
            }
        });
    }
    Ok(writer.len)
}

/// Bytes of the batch envelope around the points:
/// `{"device_id":"<36-char uuid>","points":[` plus the closing `]}`.
pub const BATCH_ENVELOPE_LEN: usize = 64;

/// Longest encoded point: every optional field present at its widest
/// (`latitude` -90.000000, `longitude` -180.000000, an 11-character
/// altitude such as `-1048575.88`, 10-character accuracy and speed,
/// `battery_pct` 100, `signal_rssi` -32768). Checked by a unit test.
pub const MAX_POINT_JSON_LEN: usize = 195;

/// Shortest encoded point: no optional field, both coordinates
/// `0.000000`. Checked by a unit test.
pub const MIN_POINT_JSON_LEN: usize = 79;

/// Points of [`MAX_POINT_JSON_LEN`] that always fit one batch body: any
/// valid fixes up to this count are packed completely.
pub const GUARANTEED_BATCH_FIXES: usize =
    (SAFE_BATCH_BODY_BYTES - BATCH_ENVELOPE_LEN + 1) / (MAX_POINT_JSON_LEN + 1);

/// Upper bound of the points one batch body can carry (all of them
/// [`MIN_POINT_JSON_LEN`]).
pub const MAX_BATCH_FIXES: usize =
    (SAFE_BATCH_BODY_BYTES - BATCH_ENVELOPE_LEN + 1) / (MIN_POINT_JSON_LEN + 1);

const _: () = assert!(GUARANTEED_BATCH_FIXES == 4);
const _: () = assert!(MAX_BATCH_FIXES == 11);

/// Encodes as many of `fixes` (in order) as fit within
/// `min(out.len(), SAFE_BATCH_BODY_BYTES)` as the
/// `POST /api/v1/telemetry/batch` body
/// `{"device_id":"<uuid>","points":[...]}`. Returns
/// `(bytes_written, fixes_packed)`; upload exactly the first
/// `fixes_packed` fixes.
///
/// # Errors
///
/// [`ModemError::InvalidArgument`]`("fixes")` for an empty slice (the
/// backend rejects batches without points with `400`), or
/// [`ModemError::BufferTooSmall`] if not even the first fix fits.
pub fn encode_telemetry_batch_json(
    device_id: &[u8; 16],
    fixes: &[TelemetryFix],
    out: &mut [u8],
) -> Result<(usize, usize), ModemError> {
    if fixes.is_empty() {
        return Err(ModemError::InvalidArgument("fixes"));
    }
    let mut writer = JsonWriter::new(out, SAFE_BATCH_BODY_BYTES);
    // Reserve the closing `]}` while packing.
    writer.limit = writer.limit.saturating_sub(2);
    writer.put(b"{\"device_id\":\"");
    writer.put(format_uuid(device_id).as_bytes());
    writer.put(b"\",\"points\":[");
    let mut packed = 0;
    for fix in fixes {
        let mark = writer.mark();
        if packed > 0 {
            writer.put(b",");
        }
        write_point(&mut writer, fix);
        if writer.overflow {
            writer.rollback(mark);
            break;
        }
        packed += 1;
    }
    writer.limit = writer.limit.saturating_add(2);
    writer.put(b"]}");
    if writer.overflow || packed == 0 {
        return Err(ModemError::BufferTooSmall);
    }
    Ok((writer.len, packed))
}

#[cfg(test)]
mod tests;
