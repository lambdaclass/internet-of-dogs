//! Bit masks of the registers in [`crate::Register`], one definition each.
//!
//! The interrupt bits are [`crate::IrqMask`]'s.

/// `STATUS1` bit 3: battery connected.
pub const STATUS1_BATTERY_PRESENT: u8 = 1 << 3;

/// `STATUS1` bit 5: VBUS present and good.
pub const STATUS1_VBUS_GOOD: u8 = 1 << 5;

/// Battery-voltage ADC channel enable bit in
/// [`crate::Register::AdcChannelCtrl`] (XPowersLib
/// `enableBattVoltageMeasure()`).
pub const ADC_VBAT_ENABLE: u8 = 1 << 0;

/// TS-pin (NTC) ADC channel enable bit in
/// [`crate::Register::AdcChannelCtrl`].
pub const ADC_TS_ENABLE: u8 = 1 << 1;

/// TS-pin function bits in [`crate::Register::TsPinCtrl`].
pub const TS_PIN_FUNCTION_MASK: u8 = 0x1F;

/// The [`TS_PIN_FUNCTION_MASK`] value for a fixed external input (no NTC).
pub const TS_PIN_EXTERNAL_INPUT: u8 = 0x10;

/// DC1's enable bit in [`crate::Register::DcdcEnable`]. Used only to prove (at
/// compile time, in tests, and by the driver's write guard) that no rail
/// operation can touch it.
pub const DC1_ENABLE_MASK: u8 = 1 << 0;

/// DC3's enable bit in [`crate::Register::DcdcEnable`].
pub const DC3_ENABLE: u8 = 1 << 2;

/// ALDO3's enable bit in [`crate::Register::LdoEnable0`].
pub const ALDO3_ENABLE: u8 = 1 << 2;

/// BLDO1's enable bit in [`crate::Register::LdoEnable0`].
pub const BLDO1_ENABLE: u8 = 1 << 4;

/// BLDO2's enable bit in [`crate::Register::LdoEnable0`].
pub const BLDO2_ENABLE: u8 = 1 << 5;

/// Voltage code in [`crate::Register::Dc3Voltage`]; bit 7 is reserved.
pub const DC3_VOLTAGE_CODE_MASK: u8 = 0x7F;

/// Voltage code in the ALDO/BLDO voltage registers; bits 7:5 are reserved.
pub const LDO_VOLTAGE_CODE_MASK: u8 = 0x1F;
