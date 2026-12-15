//! The AXP2101 interrupt sources.
//!
//! The PMU has 24 interrupt sources, split over three enable registers
//! (`INTEN1..3`, [`crate::Register::IrqEnable1`] to `IrqEnable3`) and three
//! write-1-to-clear status registers (`INTSTS1..3`,
//! [`crate::Register::IrqStatus1`] to `IrqStatus3`). [`IrqMask`] is the
//! 24-bit view: bits 0..7 are the first register, 8..15 the second, 16..23
//! the third (XPowersLib `xpowers_axp2101_irq_t`). The `IRQ` pin (GPIO6 on
//! the T-SIM7080G-S3, active low) is asserted while any enabled source is
//! pending, so a pending status must be cleared before the ESP32-S3 can
//! sleep with GPIO6 armed as a wake source.

use core::fmt;

/// A set of AXP2101 interrupt sources (24 bits; higher bits are dropped).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct IrqMask(u32);

impl IrqMask {
    /// Bits that exist: three 8-bit registers.
    const VALID: u32 = 0x00FF_FFFF;

    /// No source.
    pub const NONE: Self = Self(0);
    /// State of charge dropped to warning level 1 (`INTEN1` bit 6).
    pub const WARNING_LEVEL1: Self = Self(1 << 6);
    /// State of charge dropped to warning level 2 (`INTEN1` bit 7).
    pub const WARNING_LEVEL2: Self = Self(1 << 7);
    /// Power key long press (`INTEN2` bit 2).
    pub const PKEY_LONG: Self = Self(1 << 10);
    /// Power key short press (`INTEN2` bit 3).
    pub const PKEY_SHORT: Self = Self(1 << 11);
    /// USB power removed (`INTEN2` bit 6).
    pub const VBUS_REMOVE: Self = Self(1 << 14);
    /// USB power inserted (`INTEN2` bit 7).
    pub const VBUS_INSERT: Self = Self(1 << 15);
    /// The sources that wake the collar from deep sleep: charger plugged in
    /// or unplugged, and a short press of the power key.
    pub const SLEEP_WAKE_DEFAULTS: Self = Self::VBUS_INSERT
        .union(Self::VBUS_REMOVE)
        .union(Self::PKEY_SHORT);
    /// Every source.
    pub const ALL: Self = Self(Self::VALID);

    /// The names of the sources above, for [`fmt::Display`].
    const NAMED: [(Self, &'static str); 6] = [
        (Self::WARNING_LEVEL1, "WARNING_LEVEL1"),
        (Self::WARNING_LEVEL2, "WARNING_LEVEL2"),
        (Self::PKEY_LONG, "PKEY_LONG"),
        (Self::PKEY_SHORT, "PKEY_SHORT"),
        (Self::VBUS_REMOVE, "VBUS_REMOVE"),
        (Self::VBUS_INSERT, "VBUS_INSERT"),
    ];

    /// A mask from raw bits; bits above 23 are dropped.
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits & Self::VALID)
    }

    /// The raw 24-bit value.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The mask from the three register values, first register first.
    #[must_use]
    pub const fn from_registers(registers: [u8; 3]) -> Self {
        let [first, second, third] = registers;
        Self((first as u32) | ((second as u32) << 8) | ((third as u32) << 16))
    }

    /// The three register values, first register first.
    #[must_use]
    pub const fn to_registers(self) -> [u8; 3] {
        let [first, second, third, _] = self.0.to_le_bytes();
        [first, second, third]
    }

    /// Every source in `self` or `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The sources in both `self` and `other`.
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// `true` if every source of `other` is in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// `true` if `self` has no source.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Debug for IrqMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IrqMask({:#08x}: {self})", self.0)
    }
}

/// `NONE`, or the named sources joined with `|`; sources without a constant
/// here print as `bit N`.
impl fmt::Display for IrqMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("NONE");
        }
        let mut separator = "";
        for bit in 0..24 {
            let source = Self(1 << bit);
            if !self.contains(source) {
                continue;
            }
            f.write_str(separator)?;
            separator = " | ";
            match Self::NAMED.iter().find(|(named, _)| *named == source) {
                Some((_, name)) => f.write_str(name)?,
                None => write!(f, "bit {bit}")?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::format;

    use super::*;

    #[test]
    fn constants_match_xpowerslib() {
        assert_eq!(IrqMask::WARNING_LEVEL1.bits(), 0x0000_0040);
        assert_eq!(IrqMask::WARNING_LEVEL2.bits(), 0x0000_0080);
        assert_eq!(IrqMask::PKEY_LONG.bits(), 0x0000_0400);
        assert_eq!(IrqMask::PKEY_SHORT.bits(), 0x0000_0800);
        assert_eq!(IrqMask::VBUS_REMOVE.bits(), 0x0000_4000);
        assert_eq!(IrqMask::VBUS_INSERT.bits(), 0x0000_8000);
        assert_eq!(IrqMask::SLEEP_WAKE_DEFAULTS.bits(), 0x0000_C800);
        assert_eq!(IrqMask::ALL.bits(), 0x00FF_FFFF);
        assert!(IrqMask::NONE.is_empty());
    }

    #[test]
    fn masks_are_24_bits_wide() {
        assert_eq!(IrqMask::from_bits(u32::MAX), IrqMask::ALL);
        assert_eq!(IrqMask::from_bits(0xFF00_0000), IrqMask::NONE);
    }

    #[test]
    fn register_split_round_trips() {
        assert_eq!(
            IrqMask::SLEEP_WAKE_DEFAULTS.to_registers(),
            [0x00, 0xC8, 0x00]
        );
        assert_eq!(IrqMask::WARNING_LEVEL1.to_registers(), [0x40, 0x00, 0x00]);
        assert_eq!(
            IrqMask::from_registers([0x40, 0x08, 0x01]).bits(),
            0x0001_0840
        );
        for bits in [0, 1, 0x80_0000, 0x12_3456, 0xFF_FFFF] {
            let mask = IrqMask::from_bits(bits);
            assert_eq!(IrqMask::from_registers(mask.to_registers()), mask);
        }
    }

    #[test]
    fn set_operations() {
        let wake = IrqMask::SLEEP_WAKE_DEFAULTS;
        assert!(wake.contains(IrqMask::PKEY_SHORT));
        assert!(wake.contains(IrqMask::VBUS_INSERT.union(IrqMask::VBUS_REMOVE)));
        assert!(!wake.contains(IrqMask::PKEY_LONG));
        assert!(wake.contains(IrqMask::NONE));
        assert_eq!(
            wake.intersection(IrqMask::PKEY_SHORT.union(IrqMask::PKEY_LONG)),
            IrqMask::PKEY_SHORT
        );
        assert!(IrqMask::ALL.contains(wake));
    }

    #[test]
    fn display_names_known_sources() {
        assert_eq!(format!("{}", IrqMask::NONE), "NONE");
        assert_eq!(
            format!("{}", IrqMask::SLEEP_WAKE_DEFAULTS),
            "PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT"
        );
        assert_eq!(
            format!("{}", IrqMask::from_bits(1 | (1 << 20))),
            "bit 0 | bit 20"
        );
        assert_eq!(
            format!("{:?}", IrqMask::PKEY_LONG),
            "IrqMask(0x000400: PKEY_LONG)"
        );
    }
}
