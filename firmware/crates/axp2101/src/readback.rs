//! Read-only snapshot of the registers [`crate::Axp2101::init_t_sim7080g_s3`]
//! configures, and their decoding.
//!
//! [`crate::Axp2101::read_bringup_registers`] fills a [`BringupReadback`]
//! with one plain read per register in [`BringupReadback::REGISTERS`]: no
//! write path is involved, and only [`Register`] variants can be named, so
//! DC1's voltage register stays out of reach. The decoders here are pure, so
//! the bit layouts are unit-tested on the host.

use crate::rail::{ControllableRail, DC1_ENABLE_MASK};
use crate::register::Register;

/// Battery-voltage ADC channel enable bit in [`Register::AdcChannelCtrl`].
const ADC_VBAT_ENABLE: u8 = 1 << 0;

/// TS-pin (NTC) ADC channel enable bit in [`Register::AdcChannelCtrl`].
const ADC_TS_ENABLE: u8 = 1 << 1;

/// The raw values of the bring-up registers, as read back from the PMU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BringupReadback {
    /// [`Register::AdcChannelCtrl`] (`0x30`).
    pub adc_channel_ctrl: u8,
    /// [`Register::TsPinCtrl`] (`0x50`).
    pub ts_pin_ctrl: u8,
    /// [`Register::DcdcEnable`] (`0x80`).
    pub dcdc_enable: u8,
    /// [`Register::Dc3Voltage`] (`0x84`).
    pub dc3_voltage: u8,
    /// [`Register::LdoEnable0`] (`0x90`).
    pub ldo_enable0: u8,
    /// [`Register::Aldo3Voltage`] (`0x94`).
    pub aldo3_voltage: u8,
    /// [`Register::Bldo1Voltage`] (`0x96`).
    pub bldo1_voltage: u8,
    /// [`Register::Bldo2Voltage`] (`0x97`).
    pub bldo2_voltage: u8,
}

impl BringupReadback {
    /// The registers read back, in bus order.
    pub const REGISTERS: [Register; 8] = [
        Register::AdcChannelCtrl,
        Register::TsPinCtrl,
        Register::DcdcEnable,
        Register::Dc3Voltage,
        Register::LdoEnable0,
        Register::Aldo3Voltage,
        Register::Bldo1Voltage,
        Register::Bldo2Voltage,
    ];

    /// Builds a snapshot from the values of [`Self::REGISTERS`], in that
    /// order.
    #[must_use]
    pub const fn from_values(values: [u8; 8]) -> Self {
        let [
            adc_channel_ctrl,
            ts_pin_ctrl,
            dcdc_enable,
            dc3_voltage,
            ldo_enable0,
            aldo3_voltage,
            bldo1_voltage,
            bldo2_voltage,
        ] = values;
        Self {
            adc_channel_ctrl,
            ts_pin_ctrl,
            dcdc_enable,
            dc3_voltage,
            ldo_enable0,
            aldo3_voltage,
            bldo1_voltage,
            bldo2_voltage,
        }
    }

    /// `(register, value)` pairs in the order of [`Self::REGISTERS`].
    #[must_use]
    pub const fn values(&self) -> [(Register, u8); 8] {
        [
            (Register::AdcChannelCtrl, self.adc_channel_ctrl),
            (Register::TsPinCtrl, self.ts_pin_ctrl),
            (Register::DcdcEnable, self.dcdc_enable),
            (Register::Dc3Voltage, self.dc3_voltage),
            (Register::LdoEnable0, self.ldo_enable0),
            (Register::Aldo3Voltage, self.aldo3_voltage),
            (Register::Bldo1Voltage, self.bldo1_voltage),
            (Register::Bldo2Voltage, self.bldo2_voltage),
        ]
    }

    /// Whether DC1 (the ESP32-S3 core supply) is on. Always `true` on a
    /// running board; read, never written.
    #[must_use]
    pub const fn dc1_enabled(&self) -> bool {
        self.dcdc_enable & DC1_ENABLE_MASK != 0
    }

    /// Whether `rail` is switched on.
    #[must_use]
    pub const fn rail_enabled(&self, rail: ControllableRail) -> bool {
        let enable = match rail {
            ControllableRail::Dc3 => self.dcdc_enable,
            ControllableRail::Bldo1 | ControllableRail::Bldo2 | ControllableRail::Aldo3 => {
                self.ldo_enable0
            }
        };
        enable & rail.enable_mask() != 0
    }

    /// `rail`'s programmed output voltage in millivolts (`None`: a reserved
    /// code).
    #[must_use]
    pub const fn rail_millivolts(&self, rail: ControllableRail) -> Option<u16> {
        match rail {
            ControllableRail::Dc3 => dc3_code_millivolts(self.dc3_voltage),
            ControllableRail::Bldo1 => ldo_code_millivolts(self.bldo1_voltage),
            ControllableRail::Bldo2 => ldo_code_millivolts(self.bldo2_voltage),
            ControllableRail::Aldo3 => ldo_code_millivolts(self.aldo3_voltage),
        }
    }

    /// Whether the TS-pin (NTC) ADC channel is on.
    #[must_use]
    pub const fn ts_measurement_enabled(&self) -> bool {
        self.adc_channel_ctrl & ADC_TS_ENABLE != 0
    }

    /// Whether the battery-voltage ADC channel is on.
    #[must_use]
    pub const fn battery_voltage_measurement_enabled(&self) -> bool {
        self.adc_channel_ctrl & ADC_VBAT_ENABLE != 0
    }

    /// The state [`crate::Axp2101::init_t_sim7080g_s3`] leaves behind, as
    /// named checks (`true`: the check holds): DC1 on; the level shifter
    /// (BLDO1) on at 1800 mV, the SIM7080G's I/O voltage
    /// ([`crate::LdoVoltageMv::LEVEL_SHIFTER`]; the bring-up only switches
    /// BLDO1 on and never writes its voltage, and real T-SIM7080G-S3
    /// silicon reads `0x96 = 0x0d`); the modem supply (DC3) off and preset to
    /// 3000 mV; the GNSS antenna (BLDO2) off and preset to 3300 mV; microSD
    /// (ALDO3) off; TS measurement off with the TS pin in external-input
    /// mode; the battery-voltage ADC on.
    #[must_use]
    pub const fn baseline_checks(&self) -> [(&'static str, bool); 11] {
        [
            ("DC1 on", self.dc1_enabled()),
            ("BLDO1 on", self.rail_enabled(ControllableRail::Bldo1)),
            (
                "BLDO1 = 1800 mV",
                matches!(self.rail_millivolts(ControllableRail::Bldo1), Some(1800)),
            ),
            ("DC3 off", !self.rail_enabled(ControllableRail::Dc3)),
            (
                "DC3 = 3000 mV",
                matches!(self.rail_millivolts(ControllableRail::Dc3), Some(3000)),
            ),
            ("BLDO2 off", !self.rail_enabled(ControllableRail::Bldo2)),
            (
                "BLDO2 = 3300 mV",
                matches!(self.rail_millivolts(ControllableRail::Bldo2), Some(3300)),
            ),
            ("ALDO3 off", !self.rail_enabled(ControllableRail::Aldo3)),
            ("TS ADC off", !self.ts_measurement_enabled()),
            ("TS pin = external input", self.ts_pin_ctrl & 0x1F == 0x10),
            ("VBAT ADC on", self.battery_voltage_measurement_enabled()),
        ]
    }

    /// Whether every [`Self::baseline_checks`] holds.
    #[must_use]
    pub fn matches_baseline(&self) -> bool {
        self.baseline_checks().iter().all(|&(_, holds)| holds)
    }
}

/// Decodes a DC3 voltage register value (bits 6:0; reserved bit 7 ignored)
/// into millivolts: codes 0–70 are 500–1200 mV in 10 mV steps, 71–87 are
/// 1220–1540 mV in 20 mV steps, 88–106 are 1600–3400 mV in 100 mV steps
/// (XPowersLib `getDC3Voltage()`). `None` for the reserved codes 107–127.
#[must_use]
pub const fn dc3_code_millivolts(value: u8) -> Option<u16> {
    let code = (value & 0x7F) as u16;
    match code {
        0..=70 => Some(500 + code * 10),
        71..=87 => Some(1220 + (code - 71) * 20),
        88..=106 => Some(1600 + (code - 88) * 100),
        _ => None,
    }
}

/// Decodes an ALDO/BLDO voltage register value (bits 4:0; reserved bits
/// 7:5 ignored) into millivolts: `500 + 100 * code` for codes 0–30. `None`
/// for the reserved code 31.
#[must_use]
pub const fn ldo_code_millivolts(value: u8) -> Option<u16> {
    let code = (value & 0x1F) as u16;
    if code <= 30 {
        Some(500 + code * 100)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::{Dc3VoltageMv, LdoVoltageMv};

    #[test]
    fn dc3_decoding_inverts_the_encoder_and_ignores_bit_7() {
        for mv in (Dc3VoltageMv::MIN_MV..=Dc3VoltageMv::MAX_MV).step_by(100) {
            let voltage = Dc3VoltageMv::new(mv).unwrap();
            for current in [0x00, 0x80] {
                assert_eq!(
                    dc3_code_millivolts(voltage.register_value(current)),
                    Some(mv)
                );
            }
        }
        assert_eq!(dc3_code_millivolts(0), Some(500));
        assert_eq!(dc3_code_millivolts(70), Some(1200));
        assert_eq!(dc3_code_millivolts(71), Some(1220));
        assert_eq!(dc3_code_millivolts(87), Some(1540));
        assert_eq!(dc3_code_millivolts(88), Some(1600));
        assert_eq!(dc3_code_millivolts(106), Some(3400));
        assert_eq!(dc3_code_millivolts(107), None);
        assert_eq!(dc3_code_millivolts(0xFF), None);
    }

    #[test]
    fn ldo_decoding_inverts_the_encoder_and_ignores_bits_7_to_5() {
        for mv in (LdoVoltageMv::MIN_MV..=LdoVoltageMv::MAX_MV).step_by(100) {
            let voltage = LdoVoltageMv::new(mv).unwrap();
            for current in [0x00, 0xE0, 0xA0] {
                assert_eq!(
                    ldo_code_millivolts(voltage.register_value(current)),
                    Some(mv)
                );
            }
        }
        assert_eq!(ldo_code_millivolts(31), None);
        assert_eq!(ldo_code_millivolts(0xFF), None);
    }

    #[test]
    fn values_follow_the_register_order() {
        let readback = BringupReadback::from_values([1, 2, 3, 4, 5, 6, 7, 8]);
        let pairs = readback.values();
        for (index, (register, value)) in pairs.into_iter().enumerate() {
            assert_eq!(register, BringupReadback::REGISTERS[index]);
            assert_eq!(usize::from(value), index + 1);
        }
    }

    #[test]
    fn baseline_level_shifter_voltage_is_the_pinned_one() {
        assert_eq!(LdoVoltageMv::LEVEL_SHIFTER.millivolts(), 1800);
        assert!(
            BringupReadback::from_values([0; 8])
                .baseline_checks()
                .iter()
                .any(|&(name, _)| name == "BLDO1 = 1800 mV")
        );
    }

    /// The values `bench-modem-test` read from a real LILYGO T-SIM7080G-S3
    /// (AXP2101 chip id `0x4a`) after `init_t_sim7080g_s3`, and again after
    /// the modem was powered off.
    #[test]
    fn real_t_sim7080g_s3_readback_matches_the_baseline() {
        let readback =
            BringupReadback::from_values([0x01, 0x10, 0x19, 0x66, 0x13, 0x1c, 0x0d, 0x1c]);
        assert!(readback.dc1_enabled());
        assert!(readback.rail_enabled(ControllableRail::Bldo1));
        assert!(!readback.rail_enabled(ControllableRail::Dc3));
        assert!(!readback.rail_enabled(ControllableRail::Bldo2));
        assert!(!readback.rail_enabled(ControllableRail::Aldo3));
        assert_eq!(
            readback.rail_millivolts(ControllableRail::Bldo1),
            Some(1800)
        );
        assert_eq!(readback.rail_millivolts(ControllableRail::Dc3), Some(3000));
        assert_eq!(
            readback.rail_millivolts(ControllableRail::Bldo2),
            Some(3300)
        );
        assert_eq!(
            readback.rail_millivolts(ControllableRail::Aldo3),
            Some(3300)
        );
        assert!(!readback.ts_measurement_enabled());
        assert!(readback.battery_voltage_measurement_enabled());
        assert!(
            readback.matches_baseline(),
            "{:?}",
            readback.baseline_checks()
        );
    }

    #[test]
    fn baseline_fails_on_any_single_deviation() {
        let baseline = BringupReadback {
            adc_channel_ctrl: 0x01,
            ts_pin_ctrl: 0xB0,
            dcdc_enable: 0x01,
            dc3_voltage: 0x80 | 102,
            ldo_enable0: 0x10,
            aldo3_voltage: 0xBC,
            bldo1_voltage: 0x0D,
            bldo2_voltage: 0xE0 | 28,
        };
        assert!(baseline.matches_baseline());
        let deviations = [
            BringupReadback {
                adc_channel_ctrl: 0x03,
                ..baseline
            },
            BringupReadback {
                adc_channel_ctrl: 0x00,
                ..baseline
            },
            BringupReadback {
                ts_pin_ctrl: 0xA7,
                ..baseline
            },
            BringupReadback {
                dcdc_enable: 0x00,
                ..baseline
            },
            BringupReadback {
                dcdc_enable: 0x05,
                ..baseline
            },
            BringupReadback {
                dc3_voltage: 0x80 | 106,
                ..baseline
            },
            BringupReadback {
                ldo_enable0: 0x00,
                ..baseline
            },
            BringupReadback {
                ldo_enable0: 0x30,
                ..baseline
            },
            BringupReadback {
                ldo_enable0: 0x14,
                ..baseline
            },
            // 3300 mV: the old, wrong level-shifter assumption.
            BringupReadback {
                bldo1_voltage: 0x1C,
                ..baseline
            },
            BringupReadback {
                bldo2_voltage: 0xE0 | 13,
                ..baseline
            },
        ];
        for readback in deviations {
            assert!(!readback.matches_baseline(), "{readback:x?}");
        }
    }
}
