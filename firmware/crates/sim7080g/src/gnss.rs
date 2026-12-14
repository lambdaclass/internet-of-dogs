//! GNSS: the `+CGNSINF` parser, fix quality gates, and the GNSS transitions.
//!
//! `AT+CGNSINF` answers one comma-separated line (SIM7080 series AT manual,
//! GNSS chapter):
//!
//! | #  | Field                  | Unit / format          |
//! | -- | ---------------------- | ---------------------- |
//! | 0  | GNSS run status        | `0`/`1`                |
//! | 1  | fix status             | `0`/`1`                |
//! | 2  | UTC date & time        | `yyyyMMddhhmmss.sss`   |
//! | 3  | latitude               | ± decimal degrees      |
//! | 4  | longitude              | ± decimal degrees      |
//! | 5  | MSL altitude           | metres                 |
//! | 6  | speed over ground      | **km/h**               |
//! | 7  | course over ground     | degrees                |
//! | 8  | fix mode               | `1`/`2`/`3`            |
//! | 9  | reserved               |                        |
//! | 10 | HDOP                   |                        |
//! | 11 | PDOP                   |                        |
//! | 12 | VDOP                   |                        |
//! | 13 | reserved               |                        |
//! | 14 | GNSS satellites in view|                        |
//! | 15 | GNSS satellites used   |                        |
//! | 16 | GLONASS satellites used|                        |
//! | 17 | reserved               |                        |
//! | 18 | C/N0 max               | dB-Hz                  |
//! | 19 | HPA                    | metres                 |
//! | 20 | VPA                    | metres                 |
//!
//! Empty fields are `None`. Every number is parsed with exact integer
//! arithmetic ([`crate::parse::fixed_point`]); coordinates go straight to
//! microdegrees without passing through a float.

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

/// Fields the parser looks at; extra trailing fields are ignored.
const MAX_FIELDS: usize = 21;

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
    /// Course over ground, degrees.
    pub course_deg: Option<f32>,
    /// Fix mode (`1` none, `2` 2D, `3` 3D).
    pub fix_mode: Option<u8>,
    /// Horizontal dilution of precision.
    pub hdop: Option<f32>,
    /// Position dilution of precision.
    pub pdop: Option<f32>,
    /// Vertical dilution of precision.
    pub vdop: Option<f32>,
    /// Satellites in view.
    pub satellites_in_view: Option<u8>,
    /// Satellites used in the solution.
    pub satellites_used: Option<u8>,
    /// Horizontal position accuracy, metres.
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
    /// Fewest satellites used (gate skipped when not reported).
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
        if sample
            .satellites_used
            .is_some_and(|used| used < self.min_satellites_used)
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

/// Parses a `+CGNSINF: ...` line.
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
    let mut fields = [""; MAX_FIELDS];
    let mut count = 0;
    for (slot, field) in fields.iter_mut().zip(rest.split(',')) {
        *slot = field.trim();
        count += 1;
    }
    if count < MIN_FIELDS {
        return Err(GnssParseError::TooFewFields(count));
    }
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
        used,
        _glonass_used,
        _reserved3,
        _cn0_max,
        hpa,
        _vpa,
    ] = fields;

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
    /// Hands the RF front end to the GNSS engine: active antenna (`BLDO2`)
    /// on, then `AT+CGNSPWR=1`.
    ///
    /// # Errors
    ///
    /// `BLDO2` is switched off again and the modem is returned [`Idle`].
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn start_gnss(
        mut self,
    ) -> Result<Modem<T, C, GnssActive>, TransitionError<T, C, Idle>> {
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
