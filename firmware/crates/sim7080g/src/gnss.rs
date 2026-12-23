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
//!
//! # Engine set-up: constellations, the stalled-XTRA recovery, and why not XTRA
//!
//! On the first GNSS start after each modem power-on, after `AT+CFUN=0`
//! (cellular RF off, which must succeed) and before `AT+CGNSPWR=1`,
//! [`Modem::start_gnss`] makes two best-effort requests. Either may be
//! refused or time out; GNSS then runs with the modem's own settings, and
//! `start_gnss` does not fail because of it. Later starts skip both (see
//! [Once per power-on](#once-per-power-on-so-warm-cycles-can-hot-start)).
//!
//! - **Constellations (`AT+CGNSMOD`).** [`Modem::configure_constellations`]
//!   asks for [`GnssConstellations::PREFERRED`]: GPS and GLONASS. The
//!   SIM7080 manual V1.02 (section 8.2.6) says that only one of GLONASS,
//!   BeiDou, Galileo and QZSS can be enabled at a time, and firmware
//!   `1951B17SIM7080` confirms it on the bench: `AT+CGNSMOD=?` answers
//!   `1,(0-1),(0-1),(0-1),(0-1)`, `AT+CGNSMOD?` answers `1,1,0,0,0`, and
//!   both `1,1,1,1,1` and `1,1,1,1,0` are refused with `+CME ERROR:
//!   operation not allowed`. Richer sets are not tried, so a modem already
//!   on GPS + GLONASS costs one read and no write. The setting is saved in
//!   the modem's NVRAM (`AUTO_SAVE_REBOOT`, which the manual says takes
//!   effect after a reboot), so it is read first and rewritten only if it
//!   tracks fewer constellations.
//! - **The stalled-XTRA check (`AT+CGNSXTRA`).**
//!   [`Modem::query_xtra_stalled`] reads the XTRA status. Only a lone
//!   `+CGNSXTRA: -2` ([`is_cgnsxtra_stalled`]), the answer firmware
//!   `1951B17SIM7080` gave after loading an XTRA file (see below), makes
//!   `start_gnss` send `AT+CGNSCOLD` right after `AT+CGNSPWR=1` succeeds.
//!   That cold start purges the engine's assistance data, and it is
//!   best-effort too: whatever it answers, `start_gnss` succeeds. `ERROR`
//!   (no file) and a validity line (valid, expired or of unknown age) send
//!   no `AT+CGNSCOLD`.
//!
//! ## Once per power-on, so warm cycles can hot start
//!
//! `+CGNSXTRA: -2` does not go away. On 2026-12-22 a traced
//! `1951B17SIM7080` (`docs/hardware-modem-upload-log.md`) still answered it
//! after an accepted `AT+CGNSCOLD`, and after an `AT+CPOWD=1` power cycle on
//! top of one. Until then `start_gnss` checked it on every start, so on that
//! modem every start was a cold start. In the capture, a warm Live cycle
//! that began 5 s after the previous one, which had a fix with 6 satellites
//! in view and an HPA of 24.7 m, spent 2,487 ms on `AT+CGNSXTRA` and
//! 1,109 ms on `AT+CGNSCOLD`. The engine then reported its default position,
//! no satellites for 36 s, and no fix in the 45 s left of the capture.
//!
//! The set-up therefore runs once per modem power-on. The first start that
//! gets `AT+CGNSPWR=1` accepted completes it, whatever `AT+CGNSCOLD`
//! answered. While `DC3` stays on, later starts send only `AT+CFUN=0` and
//! `AT+CGNSPWR=1`: nothing that discards the engine's ephemeris, almanac and
//! time. A power-off, a PWRKEY recovery or a `DC3` cycle loses them anyway,
//! so the next start prepares again. The hot-start TTFF this should give has
//! not been measured yet.
//!
//! If the one cold start failed to clear a stall, later starts do not retry
//! it. The wake cycle covers that case: only a cycle with a fix keeps the
//! modem powered (`tracker_core::policy::live_warm_decision`).
//!
//! ## Why not XTRA
//!
//! `start_gnss` does **not** send `AT+CGNSXTRA=1`, which would enable
//! Qualcomm's predicted-orbit (XTRA) assistance data. On the bench,
//! firmware `1951B17SIM7080` refused it with `+CME ERROR: operation not
//! allowed` every time, with the engine off and with it on. Loading the
//! file did worse. Each of two runs had a successful download
//! (`+HTTPTOFS: 200,34335`) and `AT+CGNSCPY` (a bare `OK` in one,
//! `+CGNSCPY: 0` in the other). After both, `AT+CGNSXTRA` reported
//! `+CGNSXTRA: -2`, even with the modem clock set by network time
//! (`AT+CLTS=1`). Outdoors, the engine then saw 0 satellites for 120 s,
//! although it decoded UTC time. The next run skipped XTRA and sent
//! `AT+CGNSCOLD`, which purges the engine's assistance data, right after
//! `AT+CGNSPWR=1`. It had a first fix in 24.0 s.
//!
//! The driver has no XTRA download. [`parse_cgnsxtra`] ([`XtraStatus`])
//! decodes the read-only status for `bench-modem-test`.
//!
//! # Settle window
//!
//! On a real SIM7080G, HPA drops quickly after the first fix (35.8 m, then
//! 22.3 m, then 15.9 m over 4 s outdoors). Once
//! [`GnssCriteria::min_consecutive_fixes`] qualifying fixes are in, a fix of
//! [`GnssCriteria::target_accuracy_m`] or better ends the acquisition at
//! once. Otherwise [`Modem::acquire_fix`] polls up to
//! [`GnssCriteria::settle_polls`] more times and returns the most accurate
//! qualifying fix it has seen.

use core::fmt;

use tracker_core::{Coordinates, FixError, MicroDegrees, TelemetryFix, UnixTime};

use crate::at::Info;
use crate::civil::{CivilDateTime, MIN_VALID_UNIX_TIME};
use crate::error::ModemError;
use crate::modem::{Modem, TransitionError};
use crate::parse;
use crate::platform::{ModemControl, Transport};
use crate::state::{Booted, GnssActive, Idle};

/// Prefix of the `AT+CGNSINF` information line.
pub const CGNSINF_PREFIX: &str = "+CGNSINF:";

/// Prefix of the `AT+CGNSMOD?` information line.
pub const CGNSMOD_PREFIX: &str = "+CGNSMOD:";

/// Prefix of the `AT+CGNSXTRA` information line.
pub const CGNSXTRA_PREFIX: &str = "+CGNSXTRA:";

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
    /// Accuracy, metres, that ends the acquisition at once once
    /// [`Self::min_consecutive_fixes`] is met. A value at or above
    /// [`Self::max_accuracy_m`] turns the settle window off.
    pub target_accuracy_m: f32,
    /// Extra polls, after [`Self::min_consecutive_fixes`] is met with no
    /// fix at [`Self::target_accuracy_m`], that look for a more accurate
    /// fix. They stay inside the `timeout_ms` of [`Modem::acquire_fix`].
    /// `0` returns at once, as before the settle window existed.
    pub settle_polls: u8,
}

impl GnssCriteria {
    /// HDOP <= 3.5, accuracy <= 50 m, >= 4 satellites, 2 consecutive fixes,
    /// one poll per second; then up to 5 more polls unless a fix is already
    /// 12 m or better.
    ///
    /// The HDOP and accuracy ceilings tolerate the 4-satellite geometry of
    /// the board's small ceramic patch. On the terrace run of a real
    /// SIM7080G (Run 5 in `research/hardware-research.md`: 4 satellites in
    /// view, HDOP 2.8, HPA 46.0, 41.2, 37.4, 34.7, 32.5, then 30.9 m, 2 s
    /// apart), every fix qualifies: the 2-fix streak ends at 41.2 m, and the
    /// settle window returns 30.9 m. The earlier ceilings (HDOP 2.5, 25 m)
    /// rejected all six, so `acquire_fix` found no fix at all. The ceilings
    /// only decide what counts as a fix; the settle window still returns the
    /// most accurate one it sees.
    ///
    /// On the outdoor run with 6 satellites in view (Run 2: HPA 35.8 m,
    /// 22.3 m, then 15.9 m, 2 s apart), the first fix now qualifies too, the
    /// 2-fix streak ends at 22.3 m, and the first settle poll brings 15.9 m.
    pub const DEFAULT: Self = Self {
        max_hdop: 3.5,
        max_accuracy_m: 50.0,
        min_satellites_used: 4,
        min_consecutive_fixes: 2,
        poll_interval_ms: 1_000,
        target_accuracy_m: 12.0,
        settle_polls: 5,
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

    /// [`Self::evaluate`], plus the accuracy the fix was judged on.
    fn qualify(&self, sample: &GnssSample) -> Result<Candidate, FixRejection> {
        let fix = self.evaluate(sample)?;
        let accuracy_m = fix.accuracy_m().ok_or(FixRejection::NoAccuracy)?;
        Ok(Candidate { fix, accuracy_m })
    }
}

impl Default for GnssCriteria {
    fn default() -> Self {
        Self::DEFAULT
    }
}

// ---------------------------------------------------------------------------
// Constellations (`AT+CGNSMOD`) and XTRA (`AT+CGNSXTRA`).
// ---------------------------------------------------------------------------

/// The constellations the GNSS engine tracks (`AT+CGNSMOD`).
///
/// GPS is always on: the SIM7080 manual allows only `1` for `<gps mode>`.
/// [`fmt::Display`] writes the argument list of `AT+CGNSMOD=`
/// (`1,<glonass>,<beidou>,<galileo>,<qzss>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GnssConstellations {
    /// GLONASS.
    pub glonass: bool,
    /// BeiDou.
    pub beidou: bool,
    /// Galileo.
    pub galileo: bool,
    /// QZSS.
    pub qzss: bool,
}

impl GnssConstellations {
    /// GPS alone.
    pub const GPS_ONLY: Self = Self {
        glonass: false,
        beidou: false,
        galileo: false,
        qzss: false,
    };

    /// GPS and GLONASS (`1,1,0,0,0`): one constellation besides GPS, the
    /// most the SIM7080 manual V1.02 allows. Firmware `1951B17SIM7080`
    /// reports it as the current setting and refuses anything richer.
    pub const GPS_GLONASS: Self = Self {
        glonass: true,
        ..Self::GPS_ONLY
    };

    /// GPS, GLONASS, BeiDou and Galileo (`1,1,1,1,0`). Refused by firmware
    /// `1951B17SIM7080` (`+CME ERROR: operation not allowed`).
    pub const ALL_BUT_QZSS: Self = Self {
        glonass: true,
        beidou: true,
        galileo: true,
        qzss: false,
    };

    /// Every L1 constellation the engine knows (`1,1,1,1,1`). Refused by
    /// firmware `1951B17SIM7080` (`+CME ERROR: operation not allowed`).
    pub const ALL: Self = Self {
        qzss: true,
        ..Self::ALL_BUT_QZSS
    };

    /// What [`Modem::configure_constellations`] asks for. Firmware
    /// `1951B17SIM7080` refuses [`Self::ALL`] and [`Self::ALL_BUT_QZSS`], so
    /// trying them would cost a refused write on every wake.
    pub const PREFERRED: Self = Self::GPS_GLONASS;

    /// Constellations tracked, GPS included (1 to 5).
    #[must_use]
    pub const fn count(self) -> u8 {
        1 + self.glonass as u8 + self.beidou as u8 + self.galileo as u8 + self.qzss as u8
    }
}

impl fmt::Display for GnssConstellations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "1,{},{},{},{}",
            u8::from(self.glonass),
            u8::from(self.beidou),
            u8::from(self.galileo),
            u8::from(self.qzss)
        )
    }
}

/// Parses `+CGNSMOD: <gps>,<glonass>,<beidou>,<galileo>,<qzss>` (the
/// `AT+CGNSMOD?` answer). `None` for anything else, including the
/// `AT+CGNSMOD=?` ranges and a line with GPS off, which
/// [`GnssConstellations`] cannot represent.
#[must_use]
pub fn parse_cgnsmod(line: &str) -> Option<GnssConstellations> {
    cgnsmod_fields(line.trim().strip_prefix(CGNSMOD_PREFIX)?)
}

/// The part of a `+CGNSMOD:` line after the prefix (also the argument list
/// of `AT+CGNSMOD=`).
pub(crate) fn cgnsmod_fields(rest: &str) -> Option<GnssConstellations> {
    let mut fields = rest.split(',').map(str::trim);
    let mut next = || match fields.next()? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    let (gps, glonass, beidou, galileo, qzss) = (next()?, next()?, next()?, next()?, next()?);
    if !gps || fields.next().is_some() {
        return None;
    }
    Some(GnssConstellations {
        glonass,
        beidou,
        galileo,
        qzss,
    })
}

/// The XTRA (assisted GNSS) file in the GNSS engine, per `AT+CGNSXTRA`.
///
/// Read by `bench-modem-test` only: the driver never enables XTRA (see the
/// module docs). Firmware `1951B17SIM7080` answered `AT+CGNSXTRA` with a
/// lone `+CGNSXTRA: -2` after `AT+CGNSCPY`. That answer is neither of the
/// manual's forms, so it maps to no variant here and [`parse_cgnsxtra`]
/// returns `None`. On that modem it meant the engine was stuck, not that
/// the file had expired. [`is_cgnsxtra_stalled`] recognises it, and
/// [`Modem::start_gnss`] answers it with `AT+CGNSCOLD`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum XtraStatus {
    /// No XTRA file: `AT+CGNSXTRA` answered `ERROR`. It was never
    /// downloaded, or never copied into the engine with `AT+CGNSCPY`.
    Missing,
    /// A file whose age the modem cannot tell: `<validDiffHours>` is
    /// negative (the manual's `-1`, "the time is invalid"), typically
    /// because the modem's clock is not set.
    AgeUnknown {
        /// How long the file is valid after its download, hours.
        validity_hours: u32,
    },
    /// A file younger than its validity.
    Valid {
        /// Hours since the file was downloaded.
        age_hours: u32,
        /// How long the file is valid after its download, hours.
        validity_hours: u32,
    },
    /// A file at least as old as its validity.
    Expired {
        /// Hours since the file was downloaded.
        age_hours: u32,
        /// How long the file is valid after its download, hours.
        validity_hours: u32,
    },
}

impl XtraStatus {
    /// Hours of validity left; `None` unless [`Self::Valid`].
    #[must_use]
    pub const fn remaining_hours(self) -> Option<u32> {
        match self {
            Self::Valid {
                age_hours,
                validity_hours,
            } => Some(validity_hours.saturating_sub(age_hours)),
            Self::Missing | Self::AgeUnknown { .. } | Self::Expired { .. } => None,
        }
    }
}

/// Parses `+CGNSXTRA: <validDiffHours>,<validDurationHours>,<time>`, the
/// answer to the execution command `AT+CGNSXTRA` when an XTRA file exists.
/// Only the first two fields are read: the manual does not give the
/// format of the download time, which may itself contain commas. `None`
/// for anything else, including the one-field `AT+CGNSXTRA?` answer and
/// the lone `+CGNSXTRA: -2` that `1951B17SIM7080` reported after
/// `AT+CGNSCPY` (see [`XtraStatus`] and [`is_cgnsxtra_stalled`]).
#[must_use]
pub fn parse_cgnsxtra(line: &str) -> Option<XtraStatus> {
    let rest = line.trim().strip_prefix(CGNSXTRA_PREFIX)?;
    let mut fields = rest.split(',').map(str::trim);
    let age = fields.next()?;
    let validity_hours = parse::u32_dec(fields.next()?)?;
    if let Some(magnitude) = age.strip_prefix('-') {
        parse::u32_dec(magnitude)?;
        return Some(XtraStatus::AgeUnknown { validity_hours });
    }
    let age_hours = parse::u32_dec(age)?;
    Some(if age_hours < validity_hours {
        XtraStatus::Valid {
            age_hours,
            validity_hours,
        }
    } else {
        XtraStatus::Expired {
            age_hours,
            validity_hours,
        }
    })
}

/// Whether `line` is the lone `+CGNSXTRA: -2` that firmware
/// `1951B17SIM7080` answered `AT+CGNSXTRA` with after `AT+CGNSCPY`. The
/// engine then saw no satellites outdoors (see the module docs).
///
/// Only that exact answer counts. A validity line, including one whose
/// age is `-2` (`+CGNSXTRA: -2,168,...`, the manual's "time is invalid"
/// form, [`XtraStatus::AgeUnknown`]), and any other lone value are not
/// the stalled state.
#[must_use]
pub fn is_cgnsxtra_stalled(line: &str) -> bool {
    line.trim()
        .strip_prefix(CGNSXTRA_PREFIX)
        .is_some_and(|rest| rest.trim() == "-2")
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

impl<T: Transport, C: ModemControl, S: Booted> Modem<T, C, S> {
    /// The constellations the GNSS engine is set to track (`AT+CGNSMOD?`).
    ///
    /// # Errors
    ///
    /// The AT error, or [`ModemError::UnexpectedResponse`] for an answer
    /// [`parse_cgnsmod`] does not accept.
    pub async fn query_constellations(&mut self) -> Result<GnssConstellations, ModemError> {
        self.query(b"AT+CGNSMOD?", CGNSMOD_PREFIX, cgnsmod_fields)
            .await
    }

    /// Whether the GNSS engine is in the stalled XTRA state: `AT+CGNSXTRA`
    /// answers the lone `+CGNSXTRA: -2` of [`is_cgnsxtra_stalled`]. `ERROR`
    /// (no file), a validity line and any other answer are `false`.
    ///
    /// Read-only. [`Modem::start_gnss`] calls it before the first
    /// `AT+CGNSPWR=1` of each modem power-on, and answers `true` with
    /// `AT+CGNSCOLD`. The cold start does not clear the answer on
    /// `1951B17SIM7080` (see the module docs).
    ///
    /// # Errors
    ///
    /// Any error other than `ERROR` / `+CME ERROR`: a timeout, a dead link.
    pub async fn query_xtra_stalled(&mut self) -> Result<bool, ModemError> {
        // The first `+CGNSXTRA:` line decides, as in `query`.
        let mut first = None;
        match self
            .exec(
                b"AT+CGNSXTRA",
                Info::Prefixed(CGNSXTRA_PREFIX),
                &mut |line| {
                    if first.is_none() {
                        first = Some(is_cgnsxtra_stalled(line));
                    }
                },
            )
            .await
        {
            Ok(()) => Ok(first == Some(true)),
            Err(error) if error.is_refusal() => Ok(false),
            Err(error) => Err(error),
        }
    }
}

impl<T: Transport, C: ModemControl> Modem<T, C, Idle> {
    /// Hands the RF front end to the GNSS engine:
    ///
    /// 1. `AT+CFUN=0` (deadline at least 10 s): cellular RF off. LTE and
    ///    GNSS share one RF front end, and the SIM7080G boots with cellular
    ///    RF on (`+CFUN: 1`) and scans for LTE at once;
    /// 2. first start since the modem was powered on only: best-effort
    ///    engine set-up, [`Self::configure_constellations`], then
    ///    [`Self::query_xtra_stalled`] (see the module docs);
    /// 3. active antenna (`BLDO2`) on;
    /// 4. `AT+CGNSPWR=1`;
    /// 5. only if step 2 found the stalled `+CGNSXTRA: -2`, a best-effort
    ///    `AT+CGNSCOLD`.
    ///
    /// A later start with the modem still powered (a warm Live cycle) is
    /// `AT+CFUN=0`, `BLDO2` on and `AT+CGNSPWR=1`: no set-up and no
    /// `AT+CGNSCOLD`, which would discard the ephemeris, almanac and time a
    /// hot start needs.
    ///
    /// Cellular RF stays off after [`Modem::stop_gnss`];
    /// [`Modem::attach_cellular`] switches it back on. The order matches
    /// `bench-modem-test`, which also sends `AT+CFUN=0` before
    /// `AT+CGNSMOD?` and `AT+CGNSXTRA`.
    ///
    /// Outdoors on a real SIM7080G with cellular RF left on, ten 90 s GNSS
    /// windows in a row gave no usable fix (nine `no fix`, one
    /// `HDOP too high`). In the same place, `bench-modem-test`, which sends
    /// `AT+CFUN=0` first, had a fix 28 s after `AT+CGNSPWR=1`.
    ///
    /// The set-up never fails the transition when the modem refuses it, or
    /// when it times out. Only a dead link ([`ModemError::Transport`],
    /// [`ModemError::PoweredDown`]) stops it, before the antenna is powered.
    /// `AT+CGNSCOLD` never fails it, whatever the error: the engine is
    /// already on, and a dead link shows up again on the next command.
    ///
    /// XTRA is otherwise left alone: no `AT+CGNSXTRA=1`, which firmware
    /// `1951B17SIM7080` refuses (`+CME ERROR: operation not allowed`), and
    /// no `AT+CGNSCPY`. Without the stalled answer (no file, or a file that
    /// is valid, expired or of unknown age) there is no `AT+CGNSCOLD`
    /// either.
    ///
    /// # Errors
    ///
    /// The modem is returned [`Idle`]. If `AT+CFUN=0` fails, neither the
    /// engine set-up nor `BLDO2` is tried (GNSS is not started with
    /// cellular RF possibly still on). If a later step fails (a dead link
    /// during the set-up, the antenna rail, `AT+CGNSPWR=1`), `BLDO2` is
    /// switched off again.
    pub async fn start_gnss(
        mut self,
    ) -> Result<Modem<T, C, GnssActive>, TransitionError<T, C, Idle>> {
        if let Err(error) = self.set_cellular_rf(false).await {
            return Err(self.fail(error));
        }
        match self.start_engine().await {
            Ok(()) => Ok(self.into_state()),
            Err(error) => {
                let _ = self.control.set_gnss_antenna_power(false).await;
                Err(self.fail(error))
            }
        }
    }

    /// Steps 2 to 5 of [`Self::start_gnss`].
    async fn start_engine(&mut self) -> Result<(), ModemError> {
        let xtra_stalled = !self.gnss_prepared && self.prepare_gnss().await?;
        self.control
            .set_gnss_antenna_power(true)
            .await
            .map_err(|_| ModemError::Control)?;
        self.exec_ok(b"AT+CGNSPWR=1").await?;
        if xtra_stalled {
            // Purges the stalled assistance data. Best effort: the engine is
            // on, so no error undoes the transition.
            let _ = self.exec_ok(b"AT+CGNSCOLD").await;
        }
        self.gnss_prepared = true;
        Ok(())
    }

    /// The best-effort set-up of [`Self::start_gnss`]: the constellations,
    /// then the stalled-XTRA check. Returns whether the engine reported the
    /// stalled `+CGNSXTRA: -2`. Fails only on a dead link.
    async fn prepare_gnss(&mut self) -> Result<bool, ModemError> {
        match self.configure_constellations().await {
            Err(error) if error.is_link_dead() => return Err(error),
            _ => {}
        }
        match self.query_xtra_stalled().await {
            Err(error) if !error.is_link_dead() => Ok(false),
            stalled => stalled,
        }
    }

    /// Sets the GNSS engine to track [`GnssConstellations::PREFERRED`], and
    /// returns the set in effect.
    ///
    /// The current setting is read first (`AT+CGNSMOD?`), and rewritten
    /// (`AT+CGNSMOD=...`) only if it tracks fewer constellations. The
    /// setting lives in the modem's NVRAM, so once it is in place, later
    /// calls only read it: on `1951B17SIM7080`, already at `1,1,0,0,0`,
    /// that is one `AT+CGNSMOD?` and no write. Only when the setting cannot
    /// be read (`ERROR`, or an answer [`parse_cgnsmod`] refuses) does every
    /// call write it.
    ///
    /// Call it while the engine is off: [`Self::start_gnss`] does, before
    /// `AT+CGNSPWR=1`. The manual says the setting takes effect after a
    /// reboot, so a change may apply only from the next modem boot.
    ///
    /// # Errors
    ///
    /// [`ModemError::CommandFailed`] if the write was refused and the
    /// current setting could not be read. Any error other than `ERROR` /
    /// `+CME ERROR` (a timeout, a dead link) is returned.
    pub async fn configure_constellations(&mut self) -> Result<GnssConstellations, ModemError> {
        let current = match self.query_constellations().await {
            Ok(current) => Some(current),
            Err(error) if error.is_refusal() || error == ModemError::UnexpectedResponse => None,
            Err(error) => return Err(error),
        };
        let wanted = GnssConstellations::PREFERRED;
        if let Some(current) = current.filter(|current| current.count() >= wanted.count()) {
            return Ok(current);
        }
        match self.exec_fmt(format_args!("AT+CGNSMOD={wanted}")).await {
            Ok(()) => Ok(wanted),
            Err(error) if error.is_refusal() => current.ok_or(ModemError::CommandFailed),
            Err(error) => Err(error),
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
        let mut sample = None;
        self.exec(b"AT+CGNSINF", Info::Prefixed(CGNSINF_PREFIX), &mut |line| {
            sample = Some(parse_cgnsinf(line))
        })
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
    /// quality gates, then settles (see the module docs), and returns the
    /// most accurate qualifying fix seen. A tie goes to the newer fix.
    ///
    /// - A fix of [`GnssCriteria::target_accuracy_m`] or better, once the
    ///   streak is complete, ends the acquisition at once, and so does a
    ///   [`GnssCriteria::settle_polls`] of `0`.
    /// - Otherwise up to `settle_polls` more polls follow. A qualifying fix
    ///   that is at least as accurate replaces the best one, and one at the
    ///   target ends the window early. A rejected, garbled or timed-out
    ///   poll uses up a settle poll but never discards the fix in hand.
    ///
    /// `timeout_ms` bounds the whole polling schedule, settle polls included
    /// (`timeout_ms / poll_interval_ms` polls, at least one). Each poll's AT
    /// round trip adds its own (short) time on top. If the schedule runs out
    /// during the settle window, the best fix is returned. Before the streak
    /// is complete, a slow or garbled poll breaks the streak but does not
    /// abort the acquisition.
    ///
    /// # Errors
    ///
    /// [`ModemError::NoFix`] with the last rejection reason, or a fatal
    /// modem error ([`ModemError::Transport`], [`ModemError::PoweredDown`])
    /// before the streak is complete. During the settle window a fatal
    /// error returns the fix already confirmed; the error shows up again on
    /// the next command ([`Self::stop_gnss`]).
    pub async fn acquire_fix(
        &mut self,
        criteria: &GnssCriteria,
        timeout_ms: u32,
    ) -> Result<TelemetryFix, ModemError> {
        let interval = criteria.poll_interval_ms.max(1);
        let polls = (timeout_ms / interval).max(1);
        let mut acquisition = Acquisition::new(criteria);
        for poll in 0..polls {
            if poll > 0 {
                self.control.delay_ms(interval).await;
            }
            let poll = match self.poll_cgnsinf().await {
                Ok(Ok(sample)) => criteria
                    .qualify(&sample)
                    .map_or_else(Poll::Rejected, Poll::Qualified),
                Ok(Err(error)) => Poll::Rejected(FixRejection::Parse(error)),
                Err(error) if error.is_link_dead() => {
                    return acquisition.confirmed().ok_or(error);
                }
                Err(_) => Poll::NoSample,
            };
            if let Some(fix) = acquisition.step(poll) {
                return Ok(fix);
            }
        }
        acquisition.confirmed().ok_or(ModemError::NoFix {
            last_rejection: acquisition.last_rejection,
        })
    }
}

// ---------------------------------------------------------------------------
// The acquisition state machine.
// ---------------------------------------------------------------------------

/// A qualifying fix and the accuracy it was judged on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate {
    fix: TelemetryFix,
    accuracy_m: f32,
}

impl Candidate {
    /// The more accurate of `self` and an older candidate; a tie goes to
    /// `self`, the newer one.
    fn or_better(self, older: Self) -> Self {
        if self.accuracy_m <= older.accuracy_m {
            self
        } else {
            older
        }
    }
}

/// What one `AT+CGNSINF` poll gave.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Poll {
    /// A fix that passes the quality gates.
    Qualified(Candidate),
    /// A sample that does not.
    Rejected(FixRejection),
    /// No sample: a slow or garbled answer.
    NoSample,
}

/// Where an acquisition stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// Waiting for [`GnssCriteria::min_consecutive_fixes`] qualifying fixes
    /// in a row.
    Streak {
        /// Qualifying fixes so far.
        fixes: u8,
        /// The most accurate of them.
        best: Option<Candidate>,
    },
    /// The streak is complete: a more accurate fix may still replace `best`.
    Settle {
        /// Polls left, at least 1.
        polls_left: u8,
        /// The fix to return.
        best: Candidate,
    },
}

/// The decisions of [`Modem::acquire_fix`], without its I/O: fed one
/// [`Poll`] at a time, it says when to stop and with which fix.
#[derive(Debug)]
struct Acquisition<'a> {
    criteria: &'a GnssCriteria,
    phase: Phase,
    /// Why the last sample before the streak was complete was rejected.
    last_rejection: Option<FixRejection>,
}

impl<'a> Acquisition<'a> {
    const NO_STREAK: Phase = Phase::Streak {
        fixes: 0,
        best: None,
    };

    const fn new(criteria: &'a GnssCriteria) -> Self {
        Self {
            criteria,
            phase: Self::NO_STREAK,
            last_rejection: None,
        }
    }

    /// Takes one poll in. `Some`: the acquisition is over, with this fix.
    fn step(&mut self, poll: Poll) -> Option<TelemetryFix> {
        // Settle polls left after this one, and the best fix so far.
        let (polls_left, best) = match (self.phase, poll) {
            (Phase::Streak { fixes, best }, Poll::Qualified(new)) => {
                let fixes = fixes.saturating_add(1);
                let best = best.map_or(new, |older| new.or_better(older));
                if fixes < self.criteria.min_consecutive_fixes {
                    self.phase = Phase::Streak {
                        fixes,
                        best: Some(best),
                    };
                    return None;
                }
                (self.criteria.settle_polls, best)
            }
            (Phase::Streak { .. }, Poll::Rejected(rejection)) => {
                self.last_rejection = Some(rejection);
                self.phase = Self::NO_STREAK;
                return None;
            }
            (Phase::Streak { .. }, Poll::NoSample) => {
                self.phase = Self::NO_STREAK;
                return None;
            }
            (Phase::Settle { polls_left, best }, Poll::Qualified(new)) => {
                (polls_left.saturating_sub(1), new.or_better(best))
            }
            (Phase::Settle { polls_left, best }, Poll::Rejected(_) | Poll::NoSample) => {
                (polls_left.saturating_sub(1), best)
            }
        };
        if polls_left == 0 || best.accuracy_m <= self.criteria.target_accuracy_m {
            return Some(best.fix);
        }
        self.phase = Phase::Settle { polls_left, best };
        None
    }

    /// The fix to return if no poll follows: the best one, once the streak
    /// is complete.
    const fn confirmed(&self) -> Option<TelemetryFix> {
        match self.phase {
            Phase::Settle { best, .. } => Some(best.fix),
            Phase::Streak { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests;
