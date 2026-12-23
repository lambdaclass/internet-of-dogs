//! Validated GNSS fixes, shaped after the backend `POST /api/v1/telemetry`
//! payload (`backend/lib/internet_of_dogs/domain/telemetry.ex`).
//!
//! | Backend field  | Firmware representation                         |
//! | -------------- | ----------------------------------------------- |
//! | `latitude`     | [`Coordinates::latitude`] ([`MicroDegrees`])    |
//! | `longitude`    | [`Coordinates::longitude`] ([`MicroDegrees`])   |
//! | `recorded_at`  | [`TelemetryFix::recorded_at`] ([`UnixTime`])    |
//! | `altitude_m`   | [`TelemetryFix::altitude_m`]                    |
//! | `accuracy_m`   | [`TelemetryFix::accuracy_m`]                    |
//! | `speed_mps`    | [`TelemetryFix::speed_mps`]                     |
//! | `battery_pct`  | [`TelemetryFix::battery`]                       |
//! | `signal_rssi`  | [`TelemetryFix::signal_rssi_dbm`]               |
//!
//! Every constructor enforces the same invariants as the backend validator,
//! so a fix that exists on the device is a fix the backend will accept.

use core::fmt;

use crate::battery::BatteryPercent;

/// Largest latitude magnitude, in microdegrees.
const MAX_LATITUDE_MICRODEG: u32 = 90_000_000;
/// Largest longitude magnitude, in microdegrees.
const MAX_LONGITUDE_MICRODEG: u32 = 180_000_000;

/// A signed angle in millionths of a degree (1 µ° ≈ 0.11 m of latitude).
///
/// Fixed point keeps the full precision reported by the SIM7080G GNSS engine
/// (six decimal places) without `f64` soft-float on the ESP32-S3, whose FPU is
/// single precision, and it cannot hold NaN or infinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MicroDegrees(i32);

impl MicroDegrees {
    /// Wraps a raw microdegree value.
    #[must_use]
    pub const fn new(microdegrees: i32) -> Self {
        Self(microdegrees)
    }

    /// The raw microdegree value.
    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }
}

impl fmt::Display for MicroDegrees {
    /// Formats as decimal degrees with six fractional digits, e.g. `-34.603700`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let magnitude = self.0.unsigned_abs();
        write!(
            f,
            "{sign}{}.{:06}",
            magnitude / 1_000_000,
            magnitude % 1_000_000
        )
    }
}

/// A WGS84 position with validated latitude and longitude.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Coordinates {
    latitude: MicroDegrees,
    longitude: MicroDegrees,
}

impl Coordinates {
    /// 0° N, 0° E. Useful as an inert placeholder in fixed-size buffers.
    pub const ORIGIN: Self = Self {
        latitude: MicroDegrees(0),
        longitude: MicroDegrees(0),
    };

    /// Validates latitude within ±90° and longitude within ±180°.
    ///
    /// # Errors
    ///
    /// [`FixError::LatitudeOutOfRange`] or [`FixError::LongitudeOutOfRange`].
    pub const fn new(latitude: MicroDegrees, longitude: MicroDegrees) -> Result<Self, FixError> {
        if latitude.0.unsigned_abs() > MAX_LATITUDE_MICRODEG {
            return Err(FixError::LatitudeOutOfRange);
        }
        if longitude.0.unsigned_abs() > MAX_LONGITUDE_MICRODEG {
            return Err(FixError::LongitudeOutOfRange);
        }
        Ok(Self {
            latitude,
            longitude,
        })
    }

    /// [`Self::new`] from raw microdegrees.
    ///
    /// # Errors
    ///
    /// Same as [`Self::new`].
    pub const fn from_microdegrees(latitude: i32, longitude: i32) -> Result<Self, FixError> {
        Self::new(MicroDegrees(latitude), MicroDegrees(longitude))
    }

    /// Latitude, positive north.
    #[must_use]
    pub const fn latitude(&self) -> MicroDegrees {
        self.latitude
    }

    /// Longitude, positive east.
    #[must_use]
    pub const fn longitude(&self) -> MicroDegrees {
        self.longitude
    }
}

/// UTC time as whole seconds since the Unix epoch.
///
/// `u32` covers 1970 through 2106, halves the flash footprint of every queued
/// fix compared to `u64`, and cannot represent pre-epoch garbage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnixTime(u32);

impl UnixTime {
    /// Wraps seconds since 1970-01-01T00:00:00Z.
    #[must_use]
    pub const fn from_secs(seconds: u32) -> Self {
        Self(seconds)
    }

    /// Seconds since 1970-01-01T00:00:00Z.
    #[must_use]
    pub const fn as_secs(self) -> u32 {
        self.0
    }
}

/// Reasons a GNSS fix is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FixError {
    /// Latitude outside ±90°.
    LatitudeOutOfRange,
    /// Longitude outside ±180°.
    LongitudeOutOfRange,
    /// Altitude is NaN or infinite.
    InvalidAltitude,
    /// Accuracy is negative, NaN or infinite.
    InvalidAccuracy,
    /// Speed is negative, NaN or infinite.
    InvalidSpeed,
}

impl fmt::Display for FixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LatitudeOutOfRange => "latitude must be between -90 and 90 degrees",
            Self::LongitudeOutOfRange => "longitude must be between -180 and 180 degrees",
            Self::InvalidAltitude => "altitude must be a finite number",
            Self::InvalidAccuracy => "accuracy must be a finite number >= 0",
            Self::InvalidSpeed => "speed must be a finite number >= 0",
        })
    }
}

impl core::error::Error for FixError {}

/// One validated position report.
///
/// Built with [`TelemetryFix::new`] and the `with_*` methods; each fallible
/// setter validates its input so an invalid fix cannot be constructed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TelemetryFix {
    coordinates: Coordinates,
    recorded_at: UnixTime,
    altitude_m: Option<f32>,
    accuracy_m: Option<f32>,
    speed_mps: Option<f32>,
    battery: Option<BatteryPercent>,
    signal_rssi_dbm: Option<i16>,
}

impl TelemetryFix {
    /// Inert value that fills batch buffers before they are overwritten.
    pub const PLACEHOLDER: Self = Self::new(Coordinates::ORIGIN, UnixTime::from_secs(0));

    /// A fix with only the mandatory fields set.
    #[must_use]
    pub const fn new(coordinates: Coordinates, recorded_at: UnixTime) -> Self {
        Self {
            coordinates,
            recorded_at,
            altitude_m: None,
            accuracy_m: None,
            speed_mps: None,
            battery: None,
            signal_rssi_dbm: None,
        }
    }

    /// Sets the altitude above mean sea level, in metres.
    ///
    /// # Errors
    ///
    /// [`FixError::InvalidAltitude`] if `altitude_m` is NaN or infinite.
    pub fn with_altitude_m(mut self, altitude_m: f32) -> Result<Self, FixError> {
        if !altitude_m.is_finite() {
            return Err(FixError::InvalidAltitude);
        }
        self.altitude_m = Some(altitude_m);
        Ok(self)
    }

    /// Sets the estimated horizontal accuracy, in metres.
    ///
    /// # Errors
    ///
    /// [`FixError::InvalidAccuracy`] if `accuracy_m` is negative, NaN or infinite.
    pub fn with_accuracy_m(mut self, accuracy_m: f32) -> Result<Self, FixError> {
        if !is_finite_non_negative(accuracy_m) {
            return Err(FixError::InvalidAccuracy);
        }
        self.accuracy_m = Some(accuracy_m);
        Ok(self)
    }

    /// Sets the speed over ground, in metres per second.
    ///
    /// # Errors
    ///
    /// [`FixError::InvalidSpeed`] if `speed_mps` is negative, NaN or infinite.
    pub fn with_speed_mps(mut self, speed_mps: f32) -> Result<Self, FixError> {
        if !is_finite_non_negative(speed_mps) {
            return Err(FixError::InvalidSpeed);
        }
        self.speed_mps = Some(speed_mps);
        Ok(self)
    }

    /// Attaches the battery state of charge sampled with this fix.
    #[must_use]
    pub const fn with_battery(mut self, battery: BatteryPercent) -> Self {
        self.battery = Some(battery);
        self
    }

    /// Attaches the cellular signal strength, in dBm.
    #[must_use]
    pub const fn with_signal_rssi_dbm(mut self, rssi_dbm: i16) -> Self {
        self.signal_rssi_dbm = Some(rssi_dbm);
        self
    }

    /// Position of the fix.
    #[must_use]
    pub const fn coordinates(&self) -> Coordinates {
        self.coordinates
    }

    /// UTC time at which the fix was taken.
    #[must_use]
    pub const fn recorded_at(&self) -> UnixTime {
        self.recorded_at
    }

    /// Altitude above mean sea level, in metres.
    #[must_use]
    pub const fn altitude_m(&self) -> Option<f32> {
        self.altitude_m
    }

    /// Estimated horizontal accuracy, in metres.
    #[must_use]
    pub const fn accuracy_m(&self) -> Option<f32> {
        self.accuracy_m
    }

    /// Speed over ground, in metres per second.
    #[must_use]
    pub const fn speed_mps(&self) -> Option<f32> {
        self.speed_mps
    }

    /// Battery state of charge when the fix was taken.
    #[must_use]
    pub const fn battery(&self) -> Option<BatteryPercent> {
        self.battery
    }

    /// Cellular signal strength, in dBm.
    #[must_use]
    pub const fn signal_rssi_dbm(&self) -> Option<i16> {
        self.signal_rssi_dbm
    }
}

fn is_finite_non_negative(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::ToString;

    use super::*;

    fn deg(microdegrees: i32) -> MicroDegrees {
        MicroDegrees::new(microdegrees)
    }

    fn buenos_aires() -> Coordinates {
        Coordinates::from_microdegrees(-34_603_700, -58_381_600).unwrap()
    }

    #[test]
    fn coordinates_accept_the_full_valid_range() {
        for (lat, lon) in [
            (90_000_000, 180_000_000),
            (-90_000_000, -180_000_000),
            (0, 0),
        ] {
            assert!(Coordinates::from_microdegrees(lat, lon).is_ok());
        }
    }

    #[test]
    fn coordinates_reject_out_of_range_values() {
        assert_eq!(
            Coordinates::from_microdegrees(90_000_001, 0),
            Err(FixError::LatitudeOutOfRange)
        );
        assert_eq!(
            Coordinates::from_microdegrees(i32::MIN, 0),
            Err(FixError::LatitudeOutOfRange)
        );
        assert_eq!(
            Coordinates::from_microdegrees(0, -180_000_001),
            Err(FixError::LongitudeOutOfRange)
        );
    }

    #[test]
    fn microdegrees_format_as_decimal_degrees() {
        assert_eq!(deg(-34_603_700).to_string(), "-34.603700");
        assert_eq!(deg(58_381_600).to_string(), "58.381600");
        assert_eq!(deg(-5).to_string(), "-0.000005");
        assert_eq!(deg(0).to_string(), "0.000000");
        assert_eq!(deg(i32::MIN).to_string(), "-2147.483648");
    }

    #[test]
    fn fix_builder_sets_every_optional_field() {
        let fix = TelemetryFix::new(buenos_aires(), UnixTime::from_secs(1_767_225_600))
            .with_altitude_m(25.5)
            .and_then(|fix| fix.with_accuracy_m(4.0))
            .and_then(|fix| fix.with_speed_mps(1.2))
            .unwrap()
            .with_battery(BatteryPercent::new(87).unwrap())
            .with_signal_rssi_dbm(-85);

        assert_eq!(fix.coordinates(), buenos_aires());
        assert_eq!(fix.recorded_at().as_secs(), 1_767_225_600);
        assert_eq!(fix.altitude_m(), Some(25.5));
        assert_eq!(fix.accuracy_m(), Some(4.0));
        assert_eq!(fix.speed_mps(), Some(1.2));
        assert_eq!(fix.battery().map(BatteryPercent::get), Some(87));
        assert_eq!(fix.signal_rssi_dbm(), Some(-85));
    }

    #[test]
    fn fix_rejects_values_the_backend_would_reject() {
        let fix = TelemetryFix::new(buenos_aires(), UnixTime::from_secs(0));
        assert_eq!(
            fix.with_altitude_m(f32::NAN),
            Err(FixError::InvalidAltitude)
        );
        assert_eq!(
            fix.with_altitude_m(f32::INFINITY),
            Err(FixError::InvalidAltitude)
        );
        assert_eq!(fix.with_accuracy_m(-0.1), Err(FixError::InvalidAccuracy));
        assert_eq!(
            fix.with_accuracy_m(f32::NAN),
            Err(FixError::InvalidAccuracy)
        );
        assert_eq!(fix.with_speed_mps(-1.0), Err(FixError::InvalidSpeed));
        assert_eq!(
            fix.with_speed_mps(f32::INFINITY),
            Err(FixError::InvalidSpeed)
        );
        // Negative altitude is legal (below sea level); zero speed and accuracy are legal.
        assert!(fix.with_altitude_m(-10.0).is_ok());
        assert!(fix.with_speed_mps(0.0).is_ok());
        assert!(fix.with_accuracy_m(0.0).is_ok());
    }
}
