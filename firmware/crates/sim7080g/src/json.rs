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
//! - [`encode_telemetry_json_with_cell`] and
//!   [`encode_telemetry_batch_json_with_cell`]: the same bodies with the
//!   optional top-level `"cell"` last (`protocol/README.md`, section 3.3).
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
//!
//! A `"cell"` takes its bytes ([`MAX_CELL_JSON_LEN`] at most) from the same
//! budget before the fixes are packed, so the counts above hold only without
//! one. The oldest fix has priority over it: if they do not fit together,
//! trailing neighbors go first, then the whole cell. Within 960 B that never
//! happens.

use core::fmt::{self, Write as _};

use tracker_core::config::format_uuid;
use tracker_core::{TelemetryFix, UnixTime};

use crate::cell::{CellInfo, CellNeighbor, CellSignal};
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
    let mut out = [0; RFC3339_LEN];
    // Always fits: every `UnixTime` has a four-digit year.
    let _ = write!(
        JsonWriter::new(&mut out, RFC3339_LEN),
        "{}",
        CivilDateTime::from_unix(time)
    );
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
    // `MicroDegrees` displays as decimal degrees with exactly 6 decimals.
    let _ = write!(
        out,
        "\"recorded_at\":\"{}\",\"latitude\":{},\"longitude\":{}",
        CivilDateTime::from_unix(fix.recorded_at()),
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

/// A complete single-upload `TelemetryRequest` (point plus `device_id`, and
/// the cell if any).
fn write_fix(
    out: &mut JsonWriter<'_>,
    device_id: &[u8; 16],
    fix: &TelemetryFix,
    cell: Option<CellMember<'_>>,
) {
    out.put(b"{\"device_id\":\"");
    out.put(format_uuid(device_id).as_bytes());
    out.put(b"\",");
    write_point_fields(out, fix);
    write_cell_member(out, cell);
    out.put(b"}");
}

/// A cell as one encoding attempt writes it.
#[derive(Clone, Copy)]
struct CellMember<'a> {
    cell: &'a CellInfo,
    /// The first neighbors of `cell` that are kept.
    neighbors: &'a [CellNeighbor],
}

/// Runs `encode` with the whole cell, then with one trailing neighbor less
/// at a time, then without the cell, until the document fits.
fn with_trimmed_cell<R>(
    cell: Option<&CellInfo>,
    mut encode: impl FnMut(Option<CellMember<'_>>) -> Result<R, ModemError>,
) -> Result<R, ModemError> {
    if let Some(cell) = cell {
        let mut neighbors = cell.neighbors();
        loop {
            match encode(Some(CellMember { cell, neighbors })) {
                Err(ModemError::BufferTooSmall) => {}
                done => return done,
            }
            match neighbors.split_last() {
                Some((_, rest)) => neighbors = rest,
                None => break,
            }
        }
    }
    encode(None)
}

fn write_optional_integer(out: &mut JsonWriter<'_>, key: &str, value: Option<impl fmt::Display>) {
    if let Some(value) = value {
        let _ = write!(out, ",\"{key}\":{value}");
    }
}

fn write_signal(out: &mut JsonWriter<'_>, signal: &CellSignal) {
    write_optional_integer(out, "rsrp", signal.rsrp());
    write_optional_integer(out, "rsrq", signal.rsrq());
    write_optional_integer(out, "rssi", signal.rssi());
    write_optional_integer(out, "sinr", signal.sinr());
}

/// Writes `,"cell":{...}`, the last member of a request; nothing for `None`.
fn write_cell_member(out: &mut JsonWriter<'_>, member: Option<CellMember<'_>>) {
    let Some(CellMember { cell, neighbors }) = member else {
        return;
    };
    let _ = write!(
        out,
        ",\"cell\":{{\"rat\":\"{}\",\"mcc\":{},\"mnc\":{},\"tac\":{},\"cell_id\":{}",
        cell.rat().name(),
        cell.mcc(),
        cell.mnc(),
        cell.tac(),
        cell.cell_id()
    );
    write_optional_integer(out, "pci", cell.pci());
    write_optional_integer(out, "earfcn", cell.earfcn());
    write_signal(out, cell.signal());
    if !neighbors.is_empty() {
        out.put(b",\"neighbors\":[");
        for (index, neighbor) in neighbors.iter().enumerate() {
            if index > 0 {
                out.put(b",");
            }
            let _ = write!(
                out,
                "{{\"earfcn\":{},\"pci\":{}",
                neighbor.earfcn(),
                neighbor.pci()
            );
            write_signal(out, neighbor.signal());
            out.put(b"}");
        }
        out.put(b"]");
    }
    out.put(b"}");
}

/// Encodes one fix as a `TelemetryRequest` JSON object (with `device_id`)
/// into `out`, the body of `POST /api/v1/telemetry`.
///
/// # Errors
///
/// [`ModemError::BufferTooSmall`] if the document does not fit `out`. It
/// always fits [`SAFE_BATCH_BODY_BYTES`].
pub fn encode_telemetry_json(
    device_id: &[u8; 16],
    fix: &TelemetryFix,
    out: &mut [u8],
) -> Result<usize, ModemError> {
    encode_single(device_id, fix, None, out)
}

/// As [`encode_telemetry_json`], with the serving cell last in the object.
/// `cell` loses neighbors, then goes altogether, before the fix does not fit.
///
/// # Errors
///
/// As [`encode_telemetry_json`]: the fix alone does not fit `out`.
pub fn encode_telemetry_json_with_cell(
    device_id: &[u8; 16],
    fix: &TelemetryFix,
    cell: Option<&CellInfo>,
    out: &mut [u8],
) -> Result<usize, ModemError> {
    with_trimmed_cell(cell, |cell| encode_single(device_id, fix, cell, out))
}

fn encode_single(
    device_id: &[u8; 16],
    fix: &TelemetryFix,
    cell: Option<CellMember<'_>>,
    out: &mut [u8],
) -> Result<usize, ModemError> {
    let mut writer = JsonWriter::new(out, SAFE_BATCH_BODY_BYTES);
    write_fix(&mut writer, device_id, fix, cell);
    if writer.overflow {
        return Err(ModemError::BufferTooSmall);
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

/// Longest value of `"cell"`: every field at its widest and six neighbors.
/// Checked by a unit test.
pub const MAX_CELL_JSON_LEN: usize = 601;

/// Points of [`MAX_POINT_JSON_LEN`] that always fit one batch body: any
/// valid fixes up to this count are packed completely.
pub const GUARANTEED_BATCH_FIXES: usize =
    (SAFE_BATCH_BODY_BYTES - BATCH_ENVELOPE_LEN + 1) / (MAX_POINT_JSON_LEN + 1);

/// Upper bound of the points one batch body can carry (all of them
/// [`MIN_POINT_JSON_LEN`]).
pub const MAX_BATCH_FIXES: usize =
    (SAFE_BATCH_BODY_BYTES - BATCH_ENVELOPE_LEN + 1) / (MIN_POINT_JSON_LEN + 1);

// A single-upload body is one point plus `"device_id":"<36-char uuid>",`.
const _: () =
    assert!(MAX_POINT_JSON_LEN + "\"device_id\":\"\",".len() + 36 <= SAFE_BATCH_BODY_BYTES);
// The widest cell leaves room for the widest point, in either body.
const _: () = assert!(
    BATCH_ENVELOPE_LEN + MAX_POINT_JSON_LEN + ",\"cell\":".len() + MAX_CELL_JSON_LEN
        <= SAFE_BATCH_BODY_BYTES
);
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
    encode_batch(device_id, fixes, None, out)
}

/// As [`encode_telemetry_batch_json`], with the serving cell in the envelope
/// after `points`: `{"device_id":"<uuid>","points":[...],"cell":{...}}`.
///
/// The cell's bytes are reserved before the fixes are packed. If the first
/// fix does not fit next to it, the cell loses its last neighbors, then goes
/// altogether.
///
/// # Errors
///
/// As [`encode_telemetry_batch_json`].
pub fn encode_telemetry_batch_json_with_cell(
    device_id: &[u8; 16],
    fixes: &[TelemetryFix],
    cell: Option<&CellInfo>,
    out: &mut [u8],
) -> Result<(usize, usize), ModemError> {
    with_trimmed_cell(cell, |cell| encode_batch(device_id, fixes, cell, out))
}

fn encode_batch(
    device_id: &[u8; 16],
    fixes: &[TelemetryFix],
    cell: Option<CellMember<'_>>,
    out: &mut [u8],
) -> Result<(usize, usize), ModemError> {
    if fixes.is_empty() {
        return Err(ModemError::InvalidArgument("fixes"));
    }
    let mut writer = JsonWriter::new(out, SAFE_BATCH_BODY_BYTES);
    // Measure the cell by writing it where the envelope then goes.
    write_cell_member(&mut writer, cell);
    if writer.overflow {
        return Err(ModemError::BufferTooSmall);
    }
    // Reserve it and the closing `]}` while packing.
    let reserved = writer.len + 2;
    writer.rollback(0);
    let limit = writer.limit;
    writer.limit = limit.saturating_sub(reserved);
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
    writer.limit = limit;
    writer.put(b"]");
    write_cell_member(&mut writer, cell);
    writer.put(b"}");
    if writer.overflow || packed == 0 {
        return Err(ModemError::BufferTooSmall);
    }
    Ok((writer.len, packed))
}

#[cfg(test)]
mod tests;
