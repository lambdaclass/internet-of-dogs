//! AXP2101 registers used by this firmware.
//!
//! Deliberately incomplete: only registers with a known use are listed, and the
//! DC1 voltage register (`0x82`) is omitted on purpose (see the crate docs).
//! Addresses match XPowersLib `src/REG/AXP2101Constants.h`.

/// An AXP2101 register address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Register {
    /// PMU status 1: VBUS good (bit 5), battery present (bit 3).
    Status1 = 0x00,
    /// PMU status 2: charge direction (bits 7:5).
    Status2 = 0x01,
    /// IC type; reads [`crate::CHIP_ID`] on an AXP2101.
    ChipId = 0x03,
    /// ADC channel enable. Bit 0 enables battery-voltage measurement, bit 1
    /// TS-pin (NTC) measurement.
    AdcChannelCtrl = 0x30,
    /// Battery voltage ADC result, high bits (`ADC_DATA_RELUST0`; only bits
    /// 4:0 are significant).
    BatteryVoltageHigh = 0x34,
    /// Battery voltage ADC result, low byte (`ADC_DATA_RELUST1`).
    BatteryVoltageLow = 0x35,
    /// Interrupt enable 1 (`INTEN1`): [`crate::IrqMask`] bits 0..7.
    IrqEnable1 = 0x40,
    /// Interrupt enable 2 (`INTEN2`): [`crate::IrqMask`] bits 8..15.
    IrqEnable2 = 0x41,
    /// Interrupt enable 3 (`INTEN3`): [`crate::IrqMask`] bits 16..23.
    IrqEnable3 = 0x42,
    /// Interrupt status 1 (`INTSTS1`), write 1 to clear.
    IrqStatus1 = 0x48,
    /// Interrupt status 2 (`INTSTS2`), write 1 to clear.
    IrqStatus2 = 0x49,
    /// Interrupt status 3 (`INTSTS3`), write 1 to clear.
    IrqStatus3 = 0x4A,
    /// TS-pin function control.
    TsPinCtrl = 0x50,
    /// DC-DC enable bits. Bit 0 is DC1 (ESP32-S3 core): never clear it.
    DcdcEnable = 0x80,
    /// DC3 output voltage (bits 6:0).
    Dc3Voltage = 0x84,
    /// LDO enable bits 0: ALDO1..4 (bits 0..3), BLDO1 (bit 4), BLDO2 (bit 5).
    LdoEnable0 = 0x90,
    /// ALDO3 output voltage (bits 4:0).
    Aldo3Voltage = 0x94,
    /// BLDO1 output voltage (bits 4:0).
    Bldo1Voltage = 0x96,
    /// BLDO2 output voltage (bits 4:0).
    Bldo2Voltage = 0x97,
    /// Fuel-gauge state of charge, percent.
    BatteryPercent = 0xA4,
}

/// The DC1 (ESP32-S3 core) output voltage register. Not a [`Register`]
/// variant, so the driver cannot address it; exported only so tests and the
/// simulator can prove it is never written.
pub const DC1_VOLTAGE_ADDR: u8 = 0x82;

impl Register {
    /// The register address on the I2C bus.
    #[must_use]
    pub const fn addr(self) -> u8 {
        self as u8
    }
}
