//! Backend JSON codec for `POST /api/v1/telemetry`, without allocation,
//! `serde` or floating-point formatting from `core::fmt`.
//!
//! The document matches `TelemetryRequest` in
//! `backend/src/pet_tracker/domain/telemetry.gleam`:
//!
//! | Field         | JSON type | Source                                    |
//! | ------------- | --------- | ----------------------------------------- |
//! | `device_id`   | string    | canonical lowercase UUID                  |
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
//! A batch is a JSON array of such objects, each one a complete
//! `TelemetryRequest`.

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

fn write_fix(out: &mut JsonWriter<'_>, device_id: &[u8; 16], fix: &TelemetryFix) {
    let coordinates = fix.coordinates();
    out.put(b"{\"device_id\":\"");
    out.put(format_uuid(device_id).as_bytes());
    out.put(b"\",\"recorded_at\":\"");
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
    out.put(b"}");
}

/// Encodes one fix as a `TelemetryRequest` JSON object into `out`.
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

/// Encodes as many of `fixes` (in order) as fit within
/// `min(out.len(), SAFE_BATCH_BODY_BYTES)` as a JSON array of
/// `TelemetryRequest` objects. Returns `(bytes_written, fixes_packed)`.
///
/// An empty `fixes` encodes as `[]`.
///
/// # Errors
///
/// [`ModemError::BufferTooSmall`] if not even the first fix (or `[]`) fits.
pub fn encode_telemetry_batch_json(
    device_id: &[u8; 16],
    fixes: &[TelemetryFix],
    out: &mut [u8],
) -> Result<(usize, usize), ModemError> {
    let mut writer = JsonWriter::new(out, SAFE_BATCH_BODY_BYTES);
    // Reserve the closing bracket while packing.
    writer.limit = writer.limit.saturating_sub(1);
    writer.put(b"[");
    let mut packed = 0;
    for fix in fixes {
        let mark = writer.mark();
        if packed > 0 {
            writer.put(b",");
        }
        write_fix(&mut writer, device_id, fix);
        if writer.overflow {
            writer.rollback(mark);
            break;
        }
        packed += 1;
    }
    writer.limit = writer.limit.saturating_add(1);
    writer.put(b"]");
    if writer.overflow || (packed == 0 && !fixes.is_empty()) {
        return Err(ModemError::BufferTooSmall);
    }
    Ok((writer.len, packed))
}

#[cfg(test)]
mod tests;
