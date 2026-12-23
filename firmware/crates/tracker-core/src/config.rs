//! Validated, fixed-size device configuration.
//!
//! [`DeviceConfig`] is the backend-tunable part of the firmware's behaviour.
//! It is persisted by the `storage` crate (`ConfigStore`) and may be replaced
//! by a newer version piggybacked on an upload response
//! ([`crate::ports::UplinkResponse::config_update`]). Every consumer gates it
//! through [`DeviceConfig::validate`]; [`DeviceConfig::DEFAULT`] is valid by
//! construction (checked by a unit test).

use core::fmt;
use core::ops::RangeInclusive;

use crate::cycle::TrackingMode;

/// Inclusive bounds of every configuration field. Dependent fields also
/// carry the cross-field rules listed on [`DeviceConfig::validate`].
pub mod bounds {
    use core::ops::RangeInclusive;

    /// [`super::DeviceConfig::normal_interval_s`].
    pub const NORMAL_INTERVAL_S: RangeInclusive<u32> = 60..=3600;
    /// [`super::DeviceConfig::live_interval_s`].
    pub const LIVE_INTERVAL_S: RangeInclusive<u32> = 15..=300;
    /// [`super::DeviceConfig::eco_interval_s`].
    pub const ECO_INTERVAL_S: RangeInclusive<u32> = 300..=7200;
    /// [`super::DeviceConfig::stationary_max_interval_s`]; additionally
    /// `>= normal_interval_s`.
    pub const STATIONARY_MAX_INTERVAL_S: RangeInclusive<u32> = 60..=7200;
    /// [`super::DeviceConfig::stationary_radius_m`].
    pub const STATIONARY_RADIUS_M: RangeInclusive<u16> = 5..=500;
    /// [`super::DeviceConfig::gnss_timeout_warm_s`].
    pub const GNSS_TIMEOUT_WARM_S: RangeInclusive<u16> = 10..=300;
    /// [`super::DeviceConfig::gnss_timeout_cold_s`]; additionally
    /// `>= gnss_timeout_warm_s`.
    pub const GNSS_TIMEOUT_COLD_S: RangeInclusive<u16> = 10..=300;
    /// [`super::DeviceConfig::max_batches_per_wake`].
    pub const MAX_BATCHES_PER_WAKE: RangeInclusive<u8> = 1..=32;
}

/// Backend-tunable firmware settings.
///
/// Plain data with public fields: construct or edit freely, then gate with
/// [`Self::validate`] before use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceConfig {
    /// User-selected tracking mode (battery protection may downgrade it).
    pub tracking_mode: TrackingMode,
    /// Wake interval in [`TrackingMode::Normal`], seconds.
    pub normal_interval_s: u32,
    /// Wake interval in [`TrackingMode::Live`], seconds.
    pub live_interval_s: u32,
    /// Wake interval in [`TrackingMode::Eco`], seconds.
    pub eco_interval_s: u32,
    /// Ceiling of the stationary stretch of the Normal interval, seconds.
    pub stationary_max_interval_s: u32,
    /// A fix within this distance of the stationary anchor counts as "not
    /// moved", metres.
    pub stationary_radius_m: u16,
    /// GNSS timeout when a previous fix exists (warm/hot start), seconds.
    pub gnss_timeout_warm_s: u16,
    /// GNSS timeout without a previous fix (cold start), seconds.
    pub gnss_timeout_cold_s: u16,
    /// Upload requests allowed per wake (bounds modem-on time).
    pub max_batches_per_wake: u8,
    /// Monotonic version assigned by the backend; updates must increase it.
    pub config_version: u32,
    /// Device UUID (RFC 9562 byte order). All zeroes: not provisioned.
    pub device_id: [u8; 16],
}

impl DeviceConfig {
    /// Factory defaults. Valid by construction.
    ///
    /// `gnss_timeout_warm_s` is 75 s (45 s until the first field walk): a
    /// wake from deep sleep, with the modem supply `DC3` cut, took the
    /// SIM7080G about 33 to 48 s to a fix, so 45 s timed out whole wakes.
    /// It must match `protocol/vectors/device_config.json` and the backend
    /// (`DeviceConfig.default/1`, migration `011`).
    pub const DEFAULT: Self = Self {
        tracking_mode: TrackingMode::Normal,
        normal_interval_s: 300,
        live_interval_s: 30,
        eco_interval_s: 900,
        stationary_max_interval_s: 1800,
        stationary_radius_m: 25,
        gnss_timeout_warm_s: 75,
        gnss_timeout_cold_s: 90,
        max_batches_per_wake: 8,
        config_version: 0,
        device_id: [0; 16],
    };

    /// Checks every field bound plus the cross-field rules:
    ///
    /// - `live_interval_s <= normal_interval_s <= eco_interval_s`
    /// - `normal_interval_s <= stationary_max_interval_s`
    /// - `gnss_timeout_warm_s <= gnss_timeout_cold_s`
    ///
    /// # Errors
    ///
    /// [`ConfigError::OutOfRange`] naming the first offending field and the
    /// bounds it had to satisfy (cross-field rules are folded into them).
    pub fn validate(&self) -> Result<(), ConfigError> {
        use bounds::*;

        check(
            ConfigField::LiveIntervalS,
            self.live_interval_s,
            LIVE_INTERVAL_S,
        )?;
        check(
            ConfigField::NormalIntervalS,
            self.normal_interval_s,
            at_least(self.live_interval_s, NORMAL_INTERVAL_S),
        )?;
        check(
            ConfigField::EcoIntervalS,
            self.eco_interval_s,
            at_least(self.normal_interval_s, ECO_INTERVAL_S),
        )?;
        check(
            ConfigField::StationaryMaxIntervalS,
            self.stationary_max_interval_s,
            at_least(self.normal_interval_s, STATIONARY_MAX_INTERVAL_S),
        )?;
        check(
            ConfigField::StationaryRadiusM,
            self.stationary_radius_m,
            STATIONARY_RADIUS_M,
        )?;
        check(
            ConfigField::GnssTimeoutWarmS,
            self.gnss_timeout_warm_s,
            GNSS_TIMEOUT_WARM_S,
        )?;
        check(
            ConfigField::GnssTimeoutColdS,
            self.gnss_timeout_cold_s,
            at_least(self.gnss_timeout_warm_s, GNSS_TIMEOUT_COLD_S),
        )?;
        check(
            ConfigField::MaxBatchesPerWake,
            self.max_batches_per_wake,
            MAX_BATCHES_PER_WAKE,
        )
    }

    /// `self` if it passes [`Self::validate`], otherwise [`Self::DEFAULT`].
    #[must_use]
    pub fn validated_or_default(&self) -> &Self {
        if self.validate().is_ok() {
            self
        } else {
            &Self::DEFAULT
        }
    }

    /// Decides whether `candidate` (e.g. pushed by the backend) may replace
    /// `self`: it must be valid, target this device, and be strictly newer.
    ///
    /// # Errors
    ///
    /// The validation error, [`ConfigError::DeviceIdMismatch`], or
    /// [`ConfigError::StaleVersion`].
    pub fn check_update(&self, candidate: &Self) -> Result<(), ConfigError> {
        candidate.validate()?;
        if candidate.device_id != self.device_id {
            return Err(ConfigError::DeviceIdMismatch);
        }
        if candidate.config_version <= self.config_version {
            return Err(ConfigError::StaleVersion {
                current: self.config_version,
                offered: candidate.config_version,
            });
        }
        Ok(())
    }

    /// `true` once a non-nil device UUID has been provisioned.
    #[must_use]
    pub fn is_provisioned(&self) -> bool {
        self.device_id != [0; 16]
    }

    /// The device UUID as canonical text.
    #[must_use]
    pub fn device_uuid(&self) -> UuidText {
        format_uuid(&self.device_id)
    }
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `bounds` with its lower end raised to `floor` (a cross-field rule).
fn at_least<T: Copy + Ord>(floor: T, bounds: RangeInclusive<T>) -> RangeInclusive<T> {
    floor.max(*bounds.start())..=*bounds.end()
}

/// Checks one field; the error names it with the bounds it had to satisfy.
fn check<T: Copy + Ord + Into<u32>>(
    field: ConfigField,
    value: T,
    bounds: RangeInclusive<T>,
) -> Result<(), ConfigError> {
    if bounds.contains(&value) {
        return Ok(());
    }
    let (min, max) = bounds.into_inner();
    Err(ConfigError::OutOfRange {
        field,
        value: value.into(),
        min: min.into(),
        max: max.into(),
    })
}

/// A [`DeviceConfig`] field, for error reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigField {
    /// [`DeviceConfig::normal_interval_s`]
    NormalIntervalS,
    /// [`DeviceConfig::live_interval_s`]
    LiveIntervalS,
    /// [`DeviceConfig::eco_interval_s`]
    EcoIntervalS,
    /// [`DeviceConfig::stationary_max_interval_s`]
    StationaryMaxIntervalS,
    /// [`DeviceConfig::stationary_radius_m`]
    StationaryRadiusM,
    /// [`DeviceConfig::gnss_timeout_warm_s`]
    GnssTimeoutWarmS,
    /// [`DeviceConfig::gnss_timeout_cold_s`]
    GnssTimeoutColdS,
    /// [`DeviceConfig::max_batches_per_wake`]
    MaxBatchesPerWake,
}

impl ConfigField {
    /// The Rust field name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::NormalIntervalS => "normal_interval_s",
            Self::LiveIntervalS => "live_interval_s",
            Self::EcoIntervalS => "eco_interval_s",
            Self::StationaryMaxIntervalS => "stationary_max_interval_s",
            Self::StationaryRadiusM => "stationary_radius_m",
            Self::GnssTimeoutWarmS => "gnss_timeout_warm_s",
            Self::GnssTimeoutColdS => "gnss_timeout_cold_s",
            Self::MaxBatchesPerWake => "max_batches_per_wake",
        }
    }
}

/// Reasons a configuration is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConfigError {
    /// A field is outside its (possibly cross-field) bounds.
    OutOfRange {
        /// Offending field.
        field: ConfigField,
        /// Its value.
        value: u32,
        /// Smallest allowed value.
        min: u32,
        /// Largest allowed value.
        max: u32,
    },
    /// An update is not newer than the active configuration.
    StaleVersion {
        /// Active version.
        current: u32,
        /// Offered version.
        offered: u32,
    },
    /// An update targets a different device.
    DeviceIdMismatch,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange {
                field,
                value,
                min,
                max,
            } => write!(f, "{} = {value} is outside {min}..={max}", field.name()),
            Self::StaleVersion { current, offered } => write!(
                f,
                "configuration version {offered} is not newer than {current}"
            ),
            Self::DeviceIdMismatch => f.write_str("configuration targets another device"),
        }
    }
}

impl core::error::Error for ConfigError {}

/// Canonical UUID text: 36 lowercase ASCII characters,
/// `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UuidText([u8; 36]);

impl UuidText {
    /// The text as ASCII bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 36] {
        &self.0
    }

    /// The text as `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Only ASCII hex digits and '-' are ever stored, so this cannot fail.
        core::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl fmt::Display for UuidText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl fmt::Debug for UuidText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

/// Formats 16 raw UUID bytes as canonical lowercase hyphenated text
/// (8-4-4-4-12), without allocating.
#[must_use]
pub fn format_uuid(id: &[u8; 16]) -> UuidText {
    const fn hex_digit(nibble: u8) -> u8 {
        match nibble & 0x0F {
            digit @ 0..=9 => b'0' + digit,
            letter => b'a' + (letter - 10),
        }
    }

    let mut digits = id
        .iter()
        .flat_map(|byte| [hex_digit(byte >> 4), hex_digit(*byte)]);
    let mut text = [b'-'; 36];
    for (position, slot) in text.iter_mut().enumerate() {
        if !matches!(position, 8 | 13 | 18 | 23) {
            *slot = digits.next().unwrap_or(b'0');
        }
    }
    UuidText(text)
}

/// Parses canonical hyphenated UUID text (8-4-4-4-12 hex digits, either
/// case) into its 16 raw bytes; the inverse of [`format_uuid`]. Braces,
/// `urn:uuid:` prefixes and unhyphenated forms are rejected.
#[must_use]
pub fn parse_uuid(text: &str) -> Option<[u8; 16]> {
    const fn hex_value(digit: u8) -> Option<u8> {
        match digit {
            b'0'..=b'9' => Some(digit - b'0'),
            b'a'..=b'f' => Some(digit - b'a' + 10),
            b'A'..=b'F' => Some(digit - b'A' + 10),
            _ => None,
        }
    }

    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    let mut nibbles = [0_u8; 32];
    let mut count = 0;
    for (position, byte) in bytes.iter().enumerate() {
        if matches!(position, 8 | 13 | 18 | 23) {
            if *byte != b'-' {
                return None;
            }
            continue;
        }
        *nibbles.get_mut(count)? = hex_value(*byte)?;
        count += 1;
    }
    let mut id = [0_u8; 16];
    let (pairs, _) = nibbles.as_chunks::<2>();
    for (slot, [high, low]) in id.iter_mut().zip(pairs) {
        *slot = (high << 4) | low;
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::ToString;

    use super::*;

    #[test]
    fn default_is_valid() {
        assert_eq!(DeviceConfig::DEFAULT.validate(), Ok(()));
        assert_eq!(DeviceConfig::default(), DeviceConfig::DEFAULT);
        assert!(!DeviceConfig::DEFAULT.is_provisioned());
    }

    #[test]
    fn static_bounds_are_enforced() {
        let mut config = DeviceConfig::DEFAULT;
        config.live_interval_s = 14;
        assert_eq!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::LiveIntervalS,
                value: 14,
                min: 15,
                max: 300
            })
        );

        let mut config = DeviceConfig::DEFAULT;
        config.stationary_radius_m = 501;
        assert!(matches!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::StationaryRadiusM,
                ..
            })
        ));

        let mut config = DeviceConfig::DEFAULT;
        config.max_batches_per_wake = 0;
        assert!(matches!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::MaxBatchesPerWake,
                ..
            })
        ));
    }

    #[test]
    fn cross_field_rules_are_enforced() {
        // live <= normal
        let mut config = DeviceConfig::DEFAULT;
        config.live_interval_s = 120;
        config.normal_interval_s = 90;
        assert_eq!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::NormalIntervalS,
                value: 90,
                min: 120,
                max: 3600
            })
        );

        // normal <= eco
        let mut config = DeviceConfig::DEFAULT;
        config.normal_interval_s = 1200;
        config.eco_interval_s = 600;
        assert!(matches!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::EcoIntervalS,
                min: 1200,
                ..
            })
        ));

        // normal <= stationary_max
        let mut config = DeviceConfig::DEFAULT;
        config.stationary_max_interval_s = 299;
        assert!(matches!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::StationaryMaxIntervalS,
                min: 300,
                ..
            })
        ));

        // warm <= cold
        let mut config = DeviceConfig::DEFAULT;
        config.gnss_timeout_warm_s = 120;
        config.gnss_timeout_cold_s = 60;
        assert!(matches!(
            config.validate(),
            Err(ConfigError::OutOfRange {
                field: ConfigField::GnssTimeoutColdS,
                min: 120,
                ..
            })
        ));

        // Equal values are allowed everywhere.
        let mut config = DeviceConfig::DEFAULT;
        config.live_interval_s = 300;
        config.normal_interval_s = 300;
        config.eco_interval_s = 300;
        config.stationary_max_interval_s = 300;
        config.gnss_timeout_warm_s = 90;
        config.gnss_timeout_cold_s = 90;
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn updates_must_be_valid_newer_and_for_this_device() {
        let mut current = DeviceConfig::DEFAULT;
        current.device_id = [7; 16];
        current.config_version = 4;

        let mut update = current;
        update.config_version = 5;
        update.tracking_mode = TrackingMode::Live;
        assert_eq!(current.check_update(&update), Ok(()));

        let mut stale = update;
        stale.config_version = 4;
        assert_eq!(
            current.check_update(&stale),
            Err(ConfigError::StaleVersion {
                current: 4,
                offered: 4
            })
        );

        let mut foreign = update;
        foreign.device_id = [8; 16];
        assert_eq!(
            current.check_update(&foreign),
            Err(ConfigError::DeviceIdMismatch)
        );

        let mut invalid = update;
        invalid.normal_interval_s = 1;
        assert!(matches!(
            current.check_update(&invalid),
            Err(ConfigError::OutOfRange { .. })
        ));
    }

    #[test]
    fn uuid_formats_canonically() {
        let id = [
            0x12, 0x3e, 0x45, 0x67, 0xe8, 0x9b, 0x12, 0xd3, 0xa4, 0x56, 0x42, 0x66, 0x14, 0x17,
            0x40, 0x00,
        ];
        let text = format_uuid(&id);
        assert_eq!(text.as_str(), "123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(text.to_string(), "123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(
            format_uuid(&[0xFF; 16]).as_str(),
            "ffffffff-ffff-ffff-ffff-ffffffffffff"
        );
        assert_eq!(
            DeviceConfig::DEFAULT.device_uuid().as_str(),
            "00000000-0000-0000-0000-000000000000"
        );
    }

    #[test]
    fn uuid_text_round_trips() {
        let id = [
            0x5e, 0x7a, 0x3c, 0x10, 0x9b, 0x2d, 0x4f, 0x61, 0x8a, 0x07, 0xc4, 0x3e, 0x52, 0xd1,
            0x96, 0x0f,
        ];
        let text = format_uuid(&id);
        assert_eq!(parse_uuid(text.as_str()), Some(id));
        assert_eq!(
            parse_uuid("5E7A3C10-9B2D-4F61-8A07-C43E52D1960F"),
            Some(id),
            "upper case is accepted"
        );
        assert_eq!(
            parse_uuid("00000000-0000-0000-0000-000000000000"),
            Some([0; 16])
        );
        for bad in [
            "",
            "5e7a3c10-9b2d-4f61-8a07-c43e52d1960",
            "5e7a3c10-9b2d-4f61-8a07-c43e52d1960f0",
            "5e7a3c109b2d4f618a07c43e52d1960f",
            "{5e7a3c10-9b2d-4f61-8a07-c43e52d1960f}",
            "5e7a3c10-9b2d-4f61-8a07_c43e52d1960f",
            "5e7a3c10-9b2d-4f61-8a07-c43e52d1960g",
            "5e7a3c1-09b2d-4f61-8a07-c43e52d1960f",
            "5e7a3c10-9b2d-4f61-8a07-c43e52d1960\u{e9}",
        ] {
            assert_eq!(parse_uuid(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn errors_render_field_names() {
        let error = ConfigError::OutOfRange {
            field: ConfigField::EcoIntervalS,
            value: 1,
            min: 300,
            max: 7200,
        };
        assert_eq!(
            error.to_string(),
            "eco_interval_s = 1 is outside 300..=7200"
        );
    }
}
