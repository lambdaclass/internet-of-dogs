//! Guarded model of the power rails this firmware is allowed to control.
//!
//! Every function here is pure: it computes the register value to write from
//! the value just read. The I/O lives in the driver, so the safety rules are
//! unit-tested on the host.

use core::fmt;

use crate::bits::{
    ADC_TS_ENABLE, ALDO3_ENABLE, BLDO1_ENABLE, BLDO2_ENABLE, DC3_ENABLE, DC3_VOLTAGE_CODE_MASK,
    LDO_VOLTAGE_CODE_MASK, TS_PIN_EXTERNAL_INPUT, TS_PIN_FUNCTION_MASK,
};
use crate::register::Register;

pub use crate::bits::DC1_ENABLE_MASK;

/// A rail the firmware may switch or adjust. There is intentionally no DC1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControllableRail {
    /// SIM7080G main supply.
    Dc3,
    /// SIM7080G (1.8 V) side of the ESP32-S3 ↔ SIM7080G UART level shifter.
    /// Must stay on, at [`LdoVoltageMv::LEVEL_SHIFTER`].
    Bldo1,
    /// Active GNSS antenna supply.
    Bldo2,
    /// microSD card supply.
    Aldo3,
}

impl ControllableRail {
    /// Every controllable rail.
    pub const ALL: [Self; 4] = [Self::Dc3, Self::Bldo1, Self::Bldo2, Self::Aldo3];

    /// What this rail powers on the T-SIM7080G-S3.
    #[must_use]
    pub const fn load(self) -> &'static str {
        match self {
            Self::Dc3 => "SIM7080G main supply",
            Self::Bldo1 => "ESP32-S3 <-> SIM7080G UART level shifter",
            Self::Bldo2 => "active GNSS antenna",
            Self::Aldo3 => "microSD card",
        }
    }

    /// Register holding this rail's enable bit.
    #[must_use]
    pub const fn enable_register(self) -> Register {
        match self {
            Self::Dc3 => Register::DcdcEnable,
            Self::Bldo1 | Self::Bldo2 | Self::Aldo3 => Register::LdoEnable0,
        }
    }

    /// This rail's single bit within [`Self::enable_register`].
    #[must_use]
    pub const fn enable_mask(self) -> u8 {
        match self {
            Self::Dc3 => DC3_ENABLE,
            Self::Bldo1 => BLDO1_ENABLE,
            Self::Bldo2 => BLDO2_ENABLE,
            Self::Aldo3 => ALDO3_ENABLE,
        }
    }

    /// Register holding this rail's output voltage code.
    #[must_use]
    pub const fn voltage_register(self) -> Register {
        match self {
            Self::Dc3 => Register::Dc3Voltage,
            Self::Bldo1 => Register::Bldo1Voltage,
            Self::Bldo2 => Register::Bldo2Voltage,
            Self::Aldo3 => Register::Aldo3Voltage,
        }
    }

    /// Whether firmware may switch this rail off. BLDO1 feeds the UART level
    /// shifter; without it the ESP32-S3 and the modem cannot communicate.
    #[must_use]
    pub const fn may_disable(self) -> bool {
        !matches!(self, Self::Bldo1)
    }

    /// Whether this rail is an LDO (voltage set with [`LdoVoltageMv`]).
    #[must_use]
    pub const fn is_ldo(self) -> bool {
        !matches!(self, Self::Dc3)
    }

    /// Checks that `voltage` may be applied to this rail: it must be an LDO,
    /// and BLDO1 is pinned at [`LdoVoltageMv::LEVEL_SHIFTER`] (1800 mV).
    /// BLDO1 feeds the modem side of the UART level shifter, which must
    /// match the SIM7080G's 1.8 V I/O domain: a lower voltage would disable
    /// the shifter as surely as switching it off, and 3.3 V would put the
    /// modem-side UART lines outside that domain.
    ///
    /// # Errors
    ///
    /// [`RailError::NotAnLdo`] or [`RailError::Protected`].
    pub const fn check_ldo_voltage(self, voltage: LdoVoltageMv) -> Result<(), RailError> {
        if !self.is_ldo() {
            Err(RailError::NotAnLdo(self))
        } else if matches!(self, Self::Bldo1)
            && voltage.millivolts() != LdoVoltageMv::LEVEL_SHIFTER.millivolts()
        {
            Err(RailError::Protected(self))
        } else {
            Ok(())
        }
    }
}

/// The datasheet name, e.g. `DC3`.
impl fmt::Display for ControllableRail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Dc3 => "DC3",
            Self::Bldo1 => "BLDO1",
            Self::Bldo2 => "BLDO2",
            Self::Aldo3 => "ALDO3",
        })
    }
}

// DC3 shares its enable register with DC1; their bits must never coincide.
const _: () = assert!(ControllableRail::Dc3.enable_mask() & DC1_ENABLE_MASK == 0);

/// Computes the new enable-register value that switches `rail` on or off.
///
/// Only `rail`'s own bit changes; every other bit of `current`, including
/// DC1's enable bit, is preserved.
///
/// # Errors
///
/// [`RailError::Protected`] when asked to disable a rail that must stay on.
pub const fn rail_enable_value(
    current: u8,
    rail: ControllableRail,
    enable: bool,
) -> Result<u8, RailError> {
    let mask = rail.enable_mask();
    if enable {
        Ok(current | mask)
    } else if rail.may_disable() {
        Ok(current & !mask)
    } else {
        Err(RailError::Protected(rail))
    }
}

/// DC3 output voltage for the SIM7080G, in millivolts.
///
/// Limited to the modem's supply window (2700–3400 mV) on the 100 mV grid of
/// DC3's high range (1600–3400 mV, codes 88–106).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Dc3VoltageMv(u16);

impl Dc3VoltageMv {
    /// Lowest allowed DC3 voltage.
    pub const MIN_MV: u16 = 2700;
    /// Highest allowed DC3 voltage.
    pub const MAX_MV: u16 = 3400;
    /// Voltage step in DC3's high range.
    pub const STEP_MV: u16 = 100;
    /// Nominal SIM7080G supply used by LILYGO's reference firmware.
    pub const SIM7080G_NOMINAL: Self = Self(3000);

    /// Validates `millivolts` against the SIM7080G window and the 100 mV grid.
    ///
    /// # Errors
    ///
    /// [`RailError::VoltageOutOfRange`] or [`RailError::VoltageOffStep`].
    pub const fn new(millivolts: u16) -> Result<Self, RailError> {
        if millivolts < Self::MIN_MV || millivolts > Self::MAX_MV {
            Err(RailError::VoltageOutOfRange {
                millivolts,
                min: Self::MIN_MV,
                max: Self::MAX_MV,
            })
        } else if !millivolts.is_multiple_of(Self::STEP_MV) {
            Err(RailError::VoltageOffStep {
                millivolts,
                step: Self::STEP_MV,
            })
        } else {
            Ok(Self(millivolts))
        }
    }

    /// The voltage in millivolts.
    #[must_use]
    pub const fn millivolts(self) -> u16 {
        self.0
    }

    /// The 7-bit DC3 voltage code: `88 + (mV - 1600) / 100`.
    #[must_use]
    pub const fn code(self) -> u8 {
        // In range by construction: 2700..=3400 maps to 99..=106.
        (88 + (self.0 - 1600) / 100) as u8
    }

    /// New [`Register::Dc3Voltage`] value; preserves reserved bit 7.
    #[must_use]
    pub const fn register_value(self, current: u8) -> u8 {
        (current & !DC3_VOLTAGE_CODE_MASK) | self.code()
    }
}

const _: () = assert!(Dc3VoltageMv::SIM7080G_NOMINAL.0 >= Dc3VoltageMv::MIN_MV);
const _: () = assert!(Dc3VoltageMv::SIM7080G_NOMINAL.0 <= Dc3VoltageMv::MAX_MV);

/// ALDO/BLDO output voltage in millivolts: 500–3500 mV in 100 mV steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LdoVoltageMv(u16);

impl LdoVoltageMv {
    /// Lowest LDO output voltage.
    pub const MIN_MV: u16 = 500;
    /// Highest LDO output voltage.
    pub const MAX_MV: u16 = 3500;
    /// LDO voltage step.
    pub const STEP_MV: u16 = 100;
    /// GNSS antenna supply (BLDO2) used by LILYGO's reference firmware.
    pub const GNSS_ANTENNA: Self = Self(3300);
    /// UART level shifter supply (BLDO1): the SIM7080G's 1.8 V I/O voltage,
    /// on the modem side of the shifter (the ESP32-S3 side runs at 3.3 V).
    /// Confirmed on a LILYGO T-SIM7080G-S3 by register readback
    /// (`0x96 = 0x0d`, LDO code 13): firmware never writes `0x96`, so this
    /// is the value the PMU holds at power-on.
    pub const LEVEL_SHIFTER: Self = Self(1800);

    /// Validates `millivolts` against the LDO range and 100 mV grid.
    ///
    /// # Errors
    ///
    /// [`RailError::VoltageOutOfRange`] or [`RailError::VoltageOffStep`].
    pub const fn new(millivolts: u16) -> Result<Self, RailError> {
        if millivolts < Self::MIN_MV || millivolts > Self::MAX_MV {
            Err(RailError::VoltageOutOfRange {
                millivolts,
                min: Self::MIN_MV,
                max: Self::MAX_MV,
            })
        } else if !millivolts.is_multiple_of(Self::STEP_MV) {
            Err(RailError::VoltageOffStep {
                millivolts,
                step: Self::STEP_MV,
            })
        } else {
            Ok(Self(millivolts))
        }
    }

    /// The voltage in millivolts.
    #[must_use]
    pub const fn millivolts(self) -> u16 {
        self.0
    }

    /// The 5-bit LDO voltage code: `(mV - 500) / 100`.
    #[must_use]
    pub const fn code(self) -> u8 {
        // In range by construction: 500..=3500 maps to 0..=30.
        ((self.0 - 500) / 100) as u8
    }

    /// New LDO voltage register value; preserves reserved bits 7:5.
    #[must_use]
    pub const fn register_value(self, current: u8) -> u8 {
        (current & !LDO_VOLTAGE_CODE_MASK) | self.code()
    }
}

/// New [`Register::TsPinCtrl`] value that disables TS-pin (NTC) measurement:
/// the pin becomes a fixed external input (bits 4:0 = `0x10`); bits 7:5 are
/// preserved.
///
/// The T-SIM7080G-S3 has no battery NTC. With TS measurement enabled the
/// charger sees an invalid temperature and refuses to charge, so this and
/// [`adc_channel_without_ts`] must be applied at PMU initialisation. Together
/// they mirror XPowersLib `disableTSPinMeasure()`.
#[must_use]
pub const fn ts_pin_as_external_input(current: u8) -> u8 {
    (current & !TS_PIN_FUNCTION_MASK) | TS_PIN_EXTERNAL_INPUT
}

/// New [`Register::AdcChannelCtrl`] value with the TS channel (bit 1) off;
/// every other channel is preserved. See [`ts_pin_as_external_input`].
#[must_use]
pub const fn adc_channel_without_ts(current: u8) -> u8 {
    current & !ADC_TS_ENABLE
}

/// Rejected rail operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RailError {
    /// The rail must stay on.
    Protected(ControllableRail),
    /// Requested voltage is outside the allowed window.
    VoltageOutOfRange {
        /// Requested voltage.
        millivolts: u16,
        /// Lowest allowed voltage.
        min: u16,
        /// Highest allowed voltage.
        max: u16,
    },
    /// Requested voltage is not on the regulator's step grid.
    VoltageOffStep {
        /// Requested voltage.
        millivolts: u16,
        /// Regulator step.
        step: u16,
    },
    /// An LDO voltage was requested for a DC-DC rail.
    NotAnLdo(ControllableRail),
    /// A write would have changed DC1 (the ESP32-S3 core supply). Only
    /// reachable through a driver bug; the write was not issued.
    Dc1Protected,
}

impl fmt::Display for RailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protected(rail) => write!(f, "{rail:?} ({}) must stay on", rail.load()),
            Self::VoltageOutOfRange {
                millivolts,
                min,
                max,
            } => write!(f, "{millivolts} mV is outside {min}..={max} mV"),
            Self::VoltageOffStep { millivolts, step } => {
                write!(f, "{millivolts} mV is not a multiple of {step} mV")
            }
            Self::NotAnLdo(rail) => write!(f, "{rail:?} is not an LDO"),
            Self::Dc1Protected => f.write_str("refusing to modify DC1 (ESP32-S3 core supply)"),
        }
    }
}

impl core::error::Error for RailError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enable_masks_are_single_distinct_bits_per_register() {
        for rail in ControllableRail::ALL {
            assert_eq!(rail.enable_mask().count_ones(), 1, "{rail:?}");
            for other in ControllableRail::ALL {
                if rail != other && rail.enable_register() == other.enable_register() {
                    assert_eq!(rail.enable_mask() & other.enable_mask(), 0);
                }
            }
        }
    }

    #[test]
    fn rail_switching_changes_exactly_one_bit_and_never_dc1() {
        for rail in ControllableRail::ALL {
            for current in 0..=u8::MAX {
                for enable in [true, false] {
                    let Ok(next) = rail_enable_value(current, rail, enable) else {
                        continue;
                    };
                    assert_eq!((next ^ current) & !rail.enable_mask(), 0, "{rail:?}");
                    assert_eq!(next & rail.enable_mask() != 0, enable, "{rail:?}");
                    if rail.enable_register() == Register::DcdcEnable {
                        assert_eq!(next & DC1_ENABLE_MASK, current & DC1_ENABLE_MASK);
                    }
                }
            }
        }
    }

    #[test]
    fn rails_display_as_padded_datasheet_names() {
        let names = ControllableRail::ALL.map(|rail| std::format!("{rail:<6}|"));
        assert_eq!(names, ["DC3   |", "BLDO1 |", "BLDO2 |", "ALDO3 |"]);
    }

    #[test]
    fn level_shifter_cannot_be_disabled() {
        assert_eq!(
            rail_enable_value(0xFF, ControllableRail::Bldo1, false),
            Err(RailError::Protected(ControllableRail::Bldo1))
        );
        assert_eq!(
            rail_enable_value(0x00, ControllableRail::Bldo1, true),
            Ok(0x10)
        );
        assert_eq!(
            rail_enable_value(0xFF, ControllableRail::Bldo2, false),
            Ok(0xDF)
        );
    }

    #[test]
    fn dc3_voltage_window_and_codes() {
        assert_eq!(Dc3VoltageMv::SIM7080G_NOMINAL.code(), 102);
        assert_eq!(Dc3VoltageMv::new(2700).map(Dc3VoltageMv::code), Ok(99));
        assert_eq!(Dc3VoltageMv::new(3400).map(Dc3VoltageMv::code), Ok(106));
        assert!(matches!(
            Dc3VoltageMv::new(2600),
            Err(RailError::VoltageOutOfRange { .. })
        ));
        assert!(matches!(
            Dc3VoltageMv::new(3500),
            Err(RailError::VoltageOutOfRange { .. })
        ));
        assert!(matches!(
            Dc3VoltageMv::new(3050),
            Err(RailError::VoltageOffStep { .. })
        ));
        assert_eq!(
            Dc3VoltageMv::SIM7080G_NOMINAL.register_value(0xFF),
            0x80 | 102
        );
        assert_eq!(Dc3VoltageMv::SIM7080G_NOMINAL.register_value(0x00), 102);
    }

    #[test]
    fn ldo_voltage_codes() {
        assert_eq!(LdoVoltageMv::GNSS_ANTENNA.code(), 28);
        // Real AXP2101 readback on the T-SIM7080G-S3: `0x96 = 0x0d`.
        assert_eq!(LdoVoltageMv::LEVEL_SHIFTER.millivolts(), 1800);
        assert_eq!(LdoVoltageMv::LEVEL_SHIFTER.code(), 0x0D);
        assert_eq!(LdoVoltageMv::LEVEL_SHIFTER.register_value(0x00), 0x0D);
        assert_eq!(LdoVoltageMv::new(500).map(LdoVoltageMv::code), Ok(0));
        assert_eq!(LdoVoltageMv::new(3500).map(LdoVoltageMv::code), Ok(30));
        assert!(LdoVoltageMv::new(400).is_err());
        assert!(LdoVoltageMv::new(3600).is_err());
        assert!(LdoVoltageMv::new(3310).is_err());
        assert_eq!(LdoVoltageMv::GNSS_ANTENNA.register_value(0xFF), 0xE0 | 28);
    }

    #[test]
    fn ldo_voltage_guards() {
        let v3300 = LdoVoltageMv::GNSS_ANTENNA;
        let v1800 = LdoVoltageMv::new(1800).unwrap();
        assert_eq!(
            ControllableRail::Dc3.check_ldo_voltage(v3300),
            Err(RailError::NotAnLdo(ControllableRail::Dc3))
        );
        // BLDO1 is pinned at the SIM7080G's 1.8 V I/O voltage: 3.3 V (the
        // old, wrong assumption) and every other voltage are refused.
        assert_eq!(ControllableRail::Bldo1.check_ldo_voltage(v1800), Ok(()));
        assert_eq!(
            ControllableRail::Bldo1.check_ldo_voltage(LdoVoltageMv::LEVEL_SHIFTER),
            Ok(())
        );
        assert_eq!(
            ControllableRail::Bldo1.check_ldo_voltage(v3300),
            Err(RailError::Protected(ControllableRail::Bldo1))
        );
        for mv in (LdoVoltageMv::MIN_MV..=LdoVoltageMv::MAX_MV).step_by(100) {
            let voltage = LdoVoltageMv::new(mv).unwrap();
            assert_eq!(
                ControllableRail::Bldo1.check_ldo_voltage(voltage).is_ok(),
                mv == 1800,
                "{mv} mV"
            );
        }
        assert_eq!(ControllableRail::Bldo2.check_ldo_voltage(v1800), Ok(()));
        assert_eq!(ControllableRail::Bldo2.check_ldo_voltage(v3300), Ok(()));
        assert_eq!(ControllableRail::Aldo3.check_ldo_voltage(v1800), Ok(()));
        assert_eq!(ControllableRail::Aldo3.check_ldo_voltage(v3300), Ok(()));
    }

    #[test]
    fn ts_measurement_disable_matches_reference_driver() {
        assert_eq!(ts_pin_as_external_input(0xA7), 0xB0);
        assert_eq!(adc_channel_without_ts(0xFF), 0xFD);
        for current in 0..=u8::MAX {
            // XPowersLib: `& 0xF0`, then `| 0x10`.
            assert_eq!(ts_pin_as_external_input(current), (current & 0xF0) | 0x10);
            assert_eq!(adc_channel_without_ts(current), current & 0xFD);
        }
    }
}
