//! GNSS: the `+CGNSINF` parser, fix quality gates, and the GNSS transitions.
//!
//! `AT+CGNSINF` answers one comma-separated line. SIMCom uses two layouts,
//! and [`parse_cgnsinf`] tells them apart by the number of fields:
//!
//! - **Compact, 18 fields.** The response syntax of the SIM7080 Series AT
//!   Command Manual V1.02 (section 8.2.2), and what a real SIM7080G
//!   (`SIMCOM_SIM7080`, firmware `1951B17SIM7080`) sends.
//! - **Full, 21 fields.** The SIM808 / SIM7000 layout. The same SIM7080
//!   manual also lists it, in its parameter table (Table 8-1), so the
//!   manual contradicts itself; the silicon follows the response syntax.
//!
//! | #  | Full layout (21 fields)  | Compact layout (18 fields) | Unit / format        |
//! | -- | ------------------------ | -------------------------- | -------------------- |
//! | 0  | GNSS run status          | same                       | `0`/`1`              |
//! | 1  | fix status               | same                       | `0`/`1`              |
//! | 2  | UTC date & time          | same                       | `yyyyMMddhhmmss.sss` |
//! | 3  | latitude                 | same                       | ± decimal degrees    |
//! | 4  | longitude                | same                       | ± decimal degrees    |
//! | 5  | MSL altitude             | same                       | metres               |
//! | 6  | speed over ground        | same                       | **km/h**             |
//! | 7  | course over ground       | same                       | degrees              |
//! | 8  | fix mode                 | same                       |                      |
//! | 9  | reserved                 | same                       |                      |
//! | 10 | HDOP                     | same                       |                      |
//! | 11 | PDOP                     | same                       |                      |
//! | 12 | VDOP                     | same                       |                      |
//! | 13 | reserved                 | same                       |                      |
//! | 14 | GNSS satellites in view  | same                       |                      |
//! | 15 | GNSS satellites used     | **reserved**               |                      |
//! | 16 | GLONASS satellites       | **HPA**                    | count / **metres**   |
//! | 17 | reserved                 | **VPA**                    | - / **metres**       |
//! | 18 | C/N0 max                 | -                          | dB-Hz                |
//! | 19 | HPA                      | -                          | metres               |
//! | 20 | VPA                      | -                          | metres               |
//!
//! Field count -> layout:
//!
//! - **fewer than 16:** [`GnssParseError::TooFewFields`];
//! - **16 or 17:** no HPA. Field 16 is HPA in the compact layout but a
//!   satellite count in the full one, and a 17-field line could be either;
//! - **18:** compact: HPA from field 16, field 15 ignored (reserved);
//! - **19:** no HPA: a truncated full line, whose field 16 is a satellite
//!   count, never an accuracy;
//! - **20 or more:** full: HPA from field 19; fields after 20 are ignored.
//!
//! VPA (field 17 or 20) and C/N0 max are not decoded.
//!
//! # Observed on a real SIM7080G (`1951B17SIM7080`)
//!
//! From the outdoor run in `docs/hardware-modem-diagnostic.md`:
//!
//! - every line has 18 fields, and field 15 is always empty, so satellites
//!   used are never reported: [`GnssCriteria::evaluate`] gates on
//!   satellites in view instead;
//! - fix mode (field 8) reads `1` while searching and `0` with a fix;
//! - course over ground can be negative (`-5.4`), outside the manual's
//!   `[0,360]`;
//! - before a fix, the engine reports a coarse default position
//!   (`-38.419999,-63.580000`), HDOP `0.1`, and an HPA of about 1,004 km
//!   (`1004447.8`) that grows with every poll, far outside the manual's HPA
//!   range of `[0,9999.9]` m. `fix=0` rejects these samples
//!   ([`FixRejection::NoFix`]);
//! - over the first three fixes, HPA fell from 35.8 m to 22.3 m to 15.9 m
//!   while HDOP stayed at `1.9`. `HDOP * HDOP_TO_METRES` would have claimed
//!   9.5 m for all three, so HPA, when present, is the accuracy that counts.
//!
//! Empty fields are `None`. Every number is parsed with exact integer
//! arithmetic ([`crate::parse::fixed_point`], at most 9 integer digits);
//! coordinates go straight to microdegrees without passing through a float.

use core::fmt;

use tracker_core::{Coordinates, FixError, MicroDegrees, TelemetryFix, UnixTime};

use crate::at::Info;
use crate::civil::{CivilDateTime, MIN_VALID_UNIX_TIME};
use crate::error::ModemError;
use crate::modem::{Modem, TransitionError};
use crate::parse;
use crate::platform::{ModemControl, Transport};
use crate::state::{GnssActive, Idle};

/// Prefix of the `AT+CGNSINF` information line.
pub const CGNSINF_PREFIX: &str = "+CGNSINF:";

/// Horizontal accuracy estimate per unit of HDOP when the modem reports no
/// HPA: a typical single-frequency GNSS user equivalent range error.
pub const HDOP_TO_METRES: f32 = 5.0;

/// Fields the parser needs (indices 0..=15); later ones are optional.
const MIN_FIELDS: usize = 16;

/// Fields in the compact layout (SIM7070/SIM7080/SIM7090 response syntax).
const COMPACT_FIELDS: usize = 18;

/// Fewest fields of a full-layout line that still carries HPA (field 19).
const FULL_WITH_HPA_FIELDS: usize = 20;

/// Fields the parser stores (the full layout); later ones are counted, then
/// ignored.
const MAX_FIELDS: usize = 21;

/// Which of SIMCom's two `+CGNSINF` layouts a line uses (see the module
/// documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// 18 fields: field 15 reserved, HPA in field 16, VPA in field 17.
    Compact,
    /// 20 or more fields: satellites used in field 15, HPA in field 19.
    Full,
    /// 16, 17 or 19 fields: satellites used read from field 15 as in the
    /// full layout, but no field is trusted as HPA.
    NoHpa,
}

impl Layout {
    /// The layout of a line with `count` fields (`count >= MIN_FIELDS`).
    const fn of(count: usize) -> Self {
        if count == COMPACT_FIELDS {
            Self::Compact
        } else if count >= FULL_WITH_HPA_FIELDS {
            Self::Full
        } else {
            Self::NoHpa
        }
    }
}

/// One `+CGNSINF` report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GnssSample {
    /// The GNSS engine is running.
    pub running: bool,
    /// The receiver reports a position fix.
    pub fix: bool,
    /// UTC time of the report (validated: real calendar date, not before
    /// [`MIN_VALID_UNIX_TIME`]). Without a fix, an invalid time reads as
    /// `None` instead of an error.
    pub utc: Option<UnixTime>,
    /// Position (validated: ±90° / ±180°).
    pub coordinates: Option<Coordinates>,
    /// Altitude above mean sea level, metres.
    pub altitude_m: Option<f32>,
    /// Speed over ground, metres per second (converted from km/h).
    pub speed_mps: Option<f32>,
    /// Course over ground, degrees. A real SIM7080G also reports negative
    /// courses (`-5.4`).
    pub course_deg: Option<f32>,
    /// Fix mode, as reported. Informational only: the SIM7080 manual's
    /// parameter table gives just the range `0`/`1`/`2`, and a real SIM7080G
    /// (`1951B17SIM7080`) reports `1` while searching and `0` with a fix.
    pub fix_mode: Option<u8>,
    /// Horizontal dilution of precision.
    pub hdop: Option<f32>,
    /// Position dilution of precision.
    pub pdop: Option<f32>,
    /// Vertical dilution of precision.
    pub vdop: Option<f32>,
    /// Satellites in view (field 14, both layouts).
    pub satellites_in_view: Option<u8>,
    /// Satellites used in the solution (field 15 of the full layout). Always
    /// `None` for an 18-field line, where field 15 is reserved.
    pub satellites_used: Option<u8>,
    /// Horizontal position accuracy, metres: field 16 of an 18-field line,
    /// field 19 of a line with 20 or more fields, otherwise `None`.
    pub hpa_m: Option<f32>,
}

impl GnssSample {
    /// Horizontal accuracy: HPA when reported, otherwise
    /// `HDOP * HDOP_TO_METRES`.
    #[must_use]
    pub fn accuracy_m(&self) -> Option<f32> {
        self.hpa_m
            .or_else(|| self.hdop.map(|hdop| hdop * HDOP_TO_METRES))
    }

    /// Builds a validated [`TelemetryFix`] (position, time, altitude, speed,
    /// accuracy) without applying quality gates.
    ///
    /// # Errors
    ///
    /// The first missing or invalid ingredient.
    pub fn to_fix(&self) -> Result<TelemetryFix, FixRejection> {
        if !self.running {
            return Err(FixRejection::NotRunning);
        }
        if !self.fix {
            return Err(FixRejection::NoFix);
        }
        let coordinates = self.coordinates.ok_or(FixRejection::MissingPosition)?;
        let utc = self.utc.ok_or(FixRejection::MissingTime)?;
        let mut fix = TelemetryFix::new(coordinates, utc);
        if let Some(altitude) = self.altitude_m {
            fix = fix
                .with_altitude_m(altitude)
                .map_err(FixRejection::Invalid)?;
        }
        if let Some(speed) = self.speed_mps {
            fix = fix.with_speed_mps(speed).map_err(FixRejection::Invalid)?;
        }
        if let Some(accuracy) = self.accuracy_m() {
            fix = fix
                .with_accuracy_m(accuracy)
                .map_err(FixRejection::Invalid)?;
        }
        Ok(fix)
    }
}

/// A `+CGNSINF` line that cannot be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GnssParseError {
    /// The line does not start with `+CGNSINF:`.
    MissingPrefix,
    /// Fewer than 16 comma-separated fields.
    TooFewFields(usize),
    /// A field is not a well-formed number (names the field).
    InvalidField(&'static str),
    /// Latitude or longitude out of range.
    InvalidCoordinates(FixError),
    /// The UTC field is not a real calendar date and time.
    InvalidUtc,
    /// The UTC field is a real date before [`MIN_VALID_UNIX_TIME`]
    /// (cold-start GPS epoch or week-rollover junk).
    ImplausibleUtc,
}

impl fmt::Display for GnssParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPrefix => f.write_str("not a +CGNSINF line"),
            Self::TooFewFields(count) => write!(f, "+CGNSINF has only {count} fields"),
            Self::InvalidField(name) => write!(f, "+CGNSINF field `{name}` is malformed"),
            Self::InvalidCoordinates(error) => write!(f, "+CGNSINF position: {error}"),
            Self::InvalidUtc => f.write_str("+CGNSINF UTC is not a valid date"),
            Self::ImplausibleUtc => f.write_str("+CGNSINF UTC predates 2026"),
        }
    }
}

impl core::error::Error for GnssParseError {}

/// Why a GNSS sample did not become a fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FixRejection {
    /// The line could not be parsed.
    Parse(GnssParseError),
    /// The GNSS engine is not running.
    NotRunning,
    /// No position fix yet.
    NoFix,
    /// Fix reported without coordinates.
    MissingPosition,
    /// Fix reported without a valid UTC time.
    MissingTime,
    /// Neither HPA nor HDOP reported.
    NoAccuracy,
    /// HDOP above [`GnssCriteria::max_hdop`].
    PoorHdop,
    /// Accuracy above [`GnssCriteria::max_accuracy_m`].
    PoorAccuracy,
    /// Fewer satellites than [`GnssCriteria::min_satellites_used`].
    TooFewSatellites,
    /// The fix failed `TelemetryFix` validation.
    Invalid(FixError),
}

impl fmt::Display for FixRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(f, "{error}"),
            Self::NotRunning => f.write_str("GNSS engine not running"),
            Self::NoFix => f.write_str("no fix"),
            Self::MissingPosition => f.write_str("fix without position"),
            Self::MissingTime => f.write_str("fix without UTC time"),
            Self::NoAccuracy => f.write_str("fix without accuracy estimate"),
            Self::PoorHdop => f.write_str("HDOP too high"),
            Self::PoorAccuracy => f.write_str("accuracy too poor"),
            Self::TooFewSatellites => f.write_str("too few satellites"),
            Self::Invalid(error) => write!(f, "{error}"),
        }
    }
}

/// Quality gates a fix must pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GnssCriteria {
    /// Largest acceptable HDOP (gate skipped when HDOP is not reported).
    pub max_hdop: f32,
    /// Largest acceptable horizontal accuracy, metres. An accuracy estimate
    /// (HPA or HDOP) is required.
    pub max_accuracy_m: f32,
    /// Fewest satellites used. When the line reports no satellites used
    /// (always so in the 18-field layout of a real SIM7080G), satellites in
    /// view stand in: a receiver cannot use more satellites than it sees, so
    /// fewer in view than this means fewer used too. Gate skipped when
    /// neither is reported.
    pub min_satellites_used: u8,
    /// Consecutive qualifying samples required; the first fixes after a
    /// cold start often jump by hundreds of metres.
    pub min_consecutive_fixes: u8,
    /// Pause between `AT+CGNSINF` polls.
    pub poll_interval_ms: u32,
}

impl GnssCriteria {
    /// HDOP <= 2.5, accuracy <= 25 m, >= 4 satellites, 2 consecutive fixes,
    /// one poll per second.
    pub const DEFAULT: Self = Self {
        max_hdop: 2.5,
        max_accuracy_m: 25.0,
        min_satellites_used: 4,
        min_consecutive_fixes: 2,
        poll_interval_ms: 1_000,
    };

    /// Applies the gates and builds the fix.
    ///
    /// # Errors
    ///
    /// The first gate that failed.
    pub fn evaluate(&self, sample: &GnssSample) -> Result<TelemetryFix, FixRejection> {
        let fix = sample.to_fix()?;
        let accuracy = sample.accuracy_m().ok_or(FixRejection::NoAccuracy)?;
        if sample.hdop.is_some_and(|hdop| hdop > self.max_hdop) {
            return Err(FixRejection::PoorHdop);
        }
        if accuracy > self.max_accuracy_m {
            return Err(FixRejection::PoorAccuracy);
        }
        // Satellites used <= satellites in view, so the count in view is a
        // sound stand-in when "used" is not reported (18-field layout).
        if sample
            .satellites_used
            .or(sample.satellites_in_view)
            .is_some_and(|satellites| satellites < self.min_satellites_used)
        {
            return Err(FixRejection::TooFewSatellites);
        }
        Ok(fix)
    }
}

impl Default for GnssCriteria {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Parses a `+CGNSINF: ...` line in either SIMCom layout: compact
/// (18 fields, a real SIM7080G) or full (21 fields). The layout follows
/// from the field count; see the module documentation.
///
/// HPA is parsed like every other number, so values up to 999,999,999.99 m
/// are accepted. That ceiling is deliberate, wider than the manual's
/// `[0,9999.9]` m: before a fix a real SIM7080G reports about 1,004,447.8 m
/// (7 integer digits), and 9 digits is already 25 times the Earth's
/// circumference. A longer value is not a distance; it fails the whole line
/// with [`GnssParseError::InvalidField`], which [`Modem::acquire_fix`]
/// treats as one rejected poll, not an abort.
///
/// # Errors
///
/// [`GnssParseError`] for a malformed line or an invalid field. Empty fields
/// are not errors (`None`).
pub fn parse_cgnsinf(line: &str) -> Result<GnssSample, GnssParseError> {
    let rest = line
        .trim()
        .strip_prefix(CGNSINF_PREFIX)
        .ok_or(GnssParseError::MissingPrefix)?;
    // Every field is counted, so the layout is decided on the real count;
    // only the first `MAX_FIELDS` are kept.
    let mut fields = [""; MAX_FIELDS];
    let mut count = 0_usize;
    for field in rest.split(',') {
        if let Some(slot) = fields.get_mut(count) {
            *slot = field.trim();
        }
        count = count.saturating_add(1);
    }
    if count < MIN_FIELDS {
        return Err(GnssParseError::TooFewFields(count));
    }
    // Fields 15 to 20 are named after the full layout.
    let [
        run,
        fix,
        utc,
        lat,
        lon,
        alt,
        speed,
        course,
        mode,
        _reserved1,
        hdop,
        pdop,
        vdop,
        _reserved2,
        in_view,
        used_full,
        glonass_full,
        _reserved3_full,
        _cn0_max_full,
        hpa_full,
        _vpa_full,
    ] = fields;
    let (used, hpa) = match Layout::of(count) {
        // Field 15 is reserved; field 16 is HPA (and field 17 VPA).
        Layout::Compact => ("", glonass_full),
        Layout::Full => (used_full, hpa_full),
        Layout::NoHpa => (used_full, ""),
    };

    let coordinates = match (optional(lat), optional(lon)) {
        (None, None) => None,
        (Some(lat), Some(lon)) => {
            let latitude = microdegrees(lat, "latitude")?;
            let longitude = microdegrees(lon, "longitude")?;
            Some(
                Coordinates::new(latitude, longitude)
                    .map_err(GnssParseError::InvalidCoordinates)?,
            )
        }
        (None, Some(_)) => return Err(GnssParseError::InvalidField("latitude")),
        (Some(_), None) => return Err(GnssParseError::InvalidField("longitude")),
    };

    let speed_mps = match optional(speed) {
        None => None,
        Some(text) => {
            // km/h with 3 decimals -> m/s: milli-km/h / 3600.
            let milli_kmh = parse::fixed_point(text, 3)
                .filter(|value| *value >= 0)
                .ok_or(GnssParseError::InvalidField("speed"))?;
            Some(milli_kmh as f32 / 3_600.0)
        }
    };

    let fix = flag(fix, "fix status")?;
    // Without a fix the receiver's clock is not trustworthy (cold starts
    // report the 1980 GPS epoch): an invalid time is simply absent. With a
    // fix, a bad time is an error.
    let utc = match optional(utc) {
        None => None,
        Some(text) if fix => Some(parse_utc(text)?),
        Some(text) => parse_utc(text).ok(),
    };
    Ok(GnssSample {
        running: flag(run, "run status")?,
        fix,
        utc,
        coordinates,
        altitude_m: decimal::<3>(alt, "altitude")?,
        speed_mps,
        course_deg: decimal::<2>(course, "course")?,
        fix_mode: integer(mode, "fix mode")?,
        hdop: non_negative(decimal::<2>(hdop, "HDOP")?, "HDOP")?,
        pdop: non_negative(decimal::<2>(pdop, "PDOP")?, "PDOP")?,
        vdop: non_negative(decimal::<2>(vdop, "VDOP")?, "VDOP")?,
        satellites_in_view: integer(in_view, "satellites in view")?,
        satellites_used: integer(used, "satellites used")?,
        hpa_m: non_negative(decimal::<2>(hpa, "HPA")?, "HPA")?,
    })
}

/// Rejects negative dilution/accuracy values.
fn non_negative(value: Option<f32>, name: &'static str) -> Result<Option<f32>, GnssParseError> {
    match value {
        Some(value) if value < 0.0 => Err(GnssParseError::InvalidField(name)),
        other => Ok(other),
    }
}

fn optional(field: &str) -> Option<&str> {
    if field.is_empty() { None } else { Some(field) }
}

fn flag(field: &str, name: &'static str) -> Result<bool, GnssParseError> {
    match field {
        "" | "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(GnssParseError::InvalidField(name)),
    }
}

fn integer(field: &str, name: &'static str) -> Result<Option<u8>, GnssParseError> {
    optional(field)
        .map(|text| parse::u8_dec(text).ok_or(GnssParseError::InvalidField(name)))
        .transpose()
}

/// Parses an optional decimal field, rounded to `DIGITS` fractional digits.
///
/// `DIGITS` is a const parameter so that each instantiation divides by a
/// compile-time constant. With a run-time digit count, LLVM turns the choice
/// of divisor into a load from a two-entry float constant-pool table, which
/// the Xtensa backend of the pinned esp toolchain (Rust 1.95) cannot lower
/// ("Cannot select: XtensaISD::PCREL_WRAPPER").
fn decimal<const DIGITS: u32>(
    field: &str,
    name: &'static str,
) -> Result<Option<f32>, GnssParseError> {
    let Some(text) = optional(field) else {
        return Ok(None);
    };
    let scaled = parse::fixed_point(text, DIGITS).ok_or(GnssParseError::InvalidField(name))?;
    Ok(Some(scaled as f32 / 10_u32.pow(DIGITS) as f32))
}

fn microdegrees(text: &str, name: &'static str) -> Result<MicroDegrees, GnssParseError> {
    parse::fixed_point(text, 6)
        .and_then(|value| i32::try_from(value).ok())
        .map(MicroDegrees::new)
        .ok_or(GnssParseError::InvalidField(name))
}

/// `yyyyMMddhhmmss[.sss]`; fractional seconds are truncated.
fn parse_utc(text: &str) -> Result<UnixTime, GnssParseError> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.len() != 14
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(GnssParseError::InvalidUtc);
    }
    let civil = civil_fields(whole).ok_or(GnssParseError::InvalidUtc)?;
    let time = civil.to_unix().ok_or(GnssParseError::InvalidUtc)?;
    if time.as_secs() < MIN_VALID_UNIX_TIME {
        return Err(GnssParseError::ImplausibleUtc);
    }
    Ok(time)
}

/// Splits 14 ASCII digits into calendar fields (not yet validated).
fn civil_fields(digits: &str) -> Option<CivilDateTime> {
    let part = |range: core::ops::Range<usize>| digits.get(range).and_then(parse::u16_dec);
    let small = |range| part(range).and_then(|value| u8::try_from(value).ok());
    Some(CivilDateTime {
        year: part(0..4)?,
        month: small(4..6)?,
        day: small(6..8)?,
        hour: small(8..10)?,
        minute: small(10..12)?,
        second: small(12..14)?,
    })
}

// ---------------------------------------------------------------------------
// Transitions and acquisition.
// ---------------------------------------------------------------------------

impl<T: Transport, C: ModemControl> Modem<T, C, Idle> {
    /// Hands the RF front end to the GNSS engine:
    ///
    /// 1. `AT+CFUN=0` (deadline at least 10 s): cellular RF off. LTE and
    ///    GNSS share one RF front end, and the SIM7080G boots with cellular
    ///    RF on (`+CFUN: 1`) and scans for LTE at once;
    /// 2. active antenna (`BLDO2`) on;
    /// 3. `AT+CGNSPWR=1`.
    ///
    /// Cellular RF stays off after [`Modem::stop_gnss`];
    /// [`Modem::attach_cellular`] switches it back on.
    ///
    /// Outdoors on a real SIM7080G with cellular RF left on, ten 90 s GNSS
    /// windows in a row gave no usable fix (nine `no fix`, one
    /// `HDOP too high`). In the same place, `bench-modem-test`, which sends
    /// `AT+CFUN=0` first, had a fix 28 s after `AT+CGNSPWR=1`.
    ///
    /// # Errors
    ///
    /// The modem is returned [`Idle`]. If `AT+CFUN=0` fails, `BLDO2` is
    /// never switched on (and GNSS is not tried with cellular RF possibly
    /// still on). If a later step fails, `BLDO2` is switched off again.
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn start_gnss(
        mut self,
    ) -> Result<Modem<T, C, GnssActive>, TransitionError<T, C, Idle>> {
        if let Err(error) = self.set_cellular_rf(false).await {
            return Err(self.fail(error));
        }
        let result = match self.control.set_gnss_antenna_power(true).await {
            Ok(()) => self.exec_ok(b"AT+CGNSPWR=1").await,
            Err(_) => Err(ModemError::Control),
        };
        match result {
            Ok(()) => Ok(self.into_state()),
            Err(error) => {
                let _ = self.control.set_gnss_antenna_power(false).await;
                Err(self.fail(error))
            }
        }
    }
}

impl<T: Transport, C: ModemControl> Modem<T, C, GnssActive> {
    /// Stops the GNSS engine (`AT+CGNSPWR=0`) and frees the RF front end.
    /// Cellular RF stays off (`AT+CFUN=0`, sent by [`Modem::start_gnss`])
    /// until [`Modem::attach_cellular`] switches it back on.
    ///
    /// The active antenna (`BLDO2`) is switched off **unconditionally**, even
    /// if the modem does not answer, so it can never keep drawing ~20 mA.
    ///
    /// # Errors
    ///
    /// If the engine did not confirm the stop (or `BLDO2` could not be
    /// switched off), the modem stays in [`GnssActive`]: cellular remains
    /// unreachable at the type level until [`Self::stop_gnss`] is retried or
    /// [`Modem::recover_to_idle`] runs.
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn stop_gnss(
        mut self,
    ) -> Result<Modem<T, C, Idle>, TransitionError<T, C, GnssActive>> {
        let stopped = self.exec_ok(b"AT+CGNSPWR=0").await;
        let antenna = self.control.set_gnss_antenna_power(false).await;
        match (stopped, antenna) {
            (Ok(()), Ok(())) => Ok(self.into_state()),
            (Err(error), _) => Err(self.fail(error)),
            (Ok(()), Err(_)) => Err(self.fail(ModemError::Control)),
        }
    }

    async fn poll_cgnsinf(&mut self) -> Result<Result<GnssSample, GnssParseError>, ModemError> {
        let timeout_ms = self.config.command_timeout_ms;
        let mut sample = None;
        self.exec(
            b"AT+CGNSINF",
            timeout_ms,
            Info::Prefixed(CGNSINF_PREFIX),
            &mut |line| sample = Some(parse_cgnsinf(line)),
        )
        .await?;
        sample.ok_or(ModemError::UnexpectedResponse)
    }

    /// Polls `AT+CGNSINF` once.
    ///
    /// # Errors
    ///
    /// The AT error, or [`ModemError::NoFix`] carrying the parse error when
    /// the line is malformed.
    pub async fn read_gnss(&mut self) -> Result<GnssSample, ModemError> {
        self.poll_cgnsinf()
            .await?
            .map_err(|error| ModemError::NoFix {
                last_rejection: Some(FixRejection::Parse(error)),
            })
    }

    /// Polls `AT+CGNSINF` every [`GnssCriteria::poll_interval_ms`] until
    /// [`GnssCriteria::min_consecutive_fixes`] consecutive samples pass the
    /// quality gates, and returns the last one.
    ///
    /// `timeout_ms` bounds the polling schedule
    /// (`timeout_ms / poll_interval_ms` polls, at least one); each poll's AT
    /// round trip adds its own (short) time on top. A slow or garbled poll
    /// breaks the streak but does not abort the acquisition.
    ///
    /// # Errors
    ///
    /// [`ModemError::NoFix`] with the last rejection reason, or a fatal
    /// modem error ([`ModemError::Transport`], [`ModemError::PoweredDown`]).
    pub async fn acquire_fix(
        &mut self,
        criteria: &GnssCriteria,
        timeout_ms: u32,
    ) -> Result<TelemetryFix, ModemError> {
        let interval = criteria.poll_interval_ms.max(1);
        let polls = (timeout_ms / interval).max(1);
        let needed = criteria.min_consecutive_fixes.max(1);
        let mut streak = 0_u8;
        let mut last_rejection = None;
        for poll in 0..polls {
            if poll > 0 {
                self.control.delay_ms(interval).await;
            }
            let verdict = match self.poll_cgnsinf().await {
                Ok(Ok(sample)) => criteria.evaluate(&sample),
                Ok(Err(error)) => Err(FixRejection::Parse(error)),
                Err(error @ (ModemError::Transport | ModemError::PoweredDown)) => {
                    return Err(error);
                }
                Err(_) => {
                    streak = 0;
                    continue;
                }
            };
            match verdict {
                Ok(fix) => {
                    streak = streak.saturating_add(1);
                    if streak >= needed {
                        return Ok(fix);
                    }
                }
                Err(rejection) => {
                    streak = 0;
                    last_rejection = Some(rejection);
                }
            }
        }
        Err(ModemError::NoFix { last_rejection })
    }
}

#[cfg(test)]
mod tests;
