//! Driver tests against [`SimPmu`], which logs every register write, flags
//! any write that reaches DC1 and models the write-1-to-clear interrupt
//! status registers.

use std::vec::Vec;

use embassy_futures::block_on;
use embedded_hal_async::i2c::ErrorKind;
use proptest::prelude::*;

use super::*;
use crate::battery::ChargeState;
use crate::register::DC1_VOLTAGE_ADDR;
use crate::sim::{PmuWrite, SimPmu};

const DCDC_EN: u8 = Register::DcdcEnable.addr();
const LDO_EN: u8 = Register::LdoEnable0.addr();

const IRQ_EN: [u8; 3] = [
    Register::IrqEnable1.addr(),
    Register::IrqEnable2.addr(),
    Register::IrqEnable3.addr(),
];
const IRQ_STS: [u8; 3] = [
    Register::IrqStatus1.addr(),
    Register::IrqStatus2.addr(),
    Register::IrqStatus3.addr(),
];

/// Registers the driver is allowed to write.
const WRITABLE: [Register; 14] = [
    Register::AdcChannelCtrl,
    Register::TsPinCtrl,
    Register::DcdcEnable,
    Register::Dc3Voltage,
    Register::LdoEnable0,
    Register::Aldo3Voltage,
    Register::Bldo1Voltage,
    Register::Bldo2Voltage,
    Register::IrqEnable1,
    Register::IrqEnable2,
    Register::IrqEnable3,
    Register::IrqStatus1,
    Register::IrqStatus2,
    Register::IrqStatus3,
];

fn pmu() -> Axp2101<SimPmu> {
    Axp2101::new(SimPmu::new())
}

/// Invariants that must hold after *any* sequence of driver calls.
fn assert_power_safety(bus: &SimPmu, initial: &SimPmu) {
    assert!(!bus.dc1_violated(), "DC1 touched: {:?}", bus.writes());
    for write in bus.writes() {
        assert_ne!(write.addr, DC1_VOLTAGE_ADDR, "DC1 voltage register written");
        assert!(
            WRITABLE.iter().any(|r| r.addr() == write.addr),
            "unexpected write {write:?}"
        );
        if write.addr == DCDC_EN {
            assert_eq!(
                write.before & DC1_ENABLE_MASK,
                write.after & DC1_ENABLE_MASK
            );
        }
        if write.addr == LDO_EN {
            let bldo1 = ControllableRail::Bldo1.enable_mask();
            assert!(
                write.before & bldo1 == 0 || write.after & bldo1 != 0,
                "BLDO1 disabled: {write:?}"
            );
        }
        if IRQ_STS.contains(&write.addr) {
            // Write-1-to-clear: only bits that were pending, never an
            // empty write.
            assert_ne!(write.after, 0, "empty status clear {write:?}");
            assert_eq!(write.after & !write.before, 0, "cleared {write:?}");
        }
    }
    assert_eq!(
        bus.register(DC1_VOLTAGE_ADDR),
        initial.register(DC1_VOLTAGE_ADDR)
    );
    assert_eq!(
        bus.register(DCDC_EN) & DC1_ENABLE_MASK,
        initial.register(DCDC_EN) & DC1_ENABLE_MASK
    );
    // Reserved bits survive every voltage write.
    assert_eq!(
        bus.register(Register::Dc3Voltage.addr()) & 0x80,
        initial.register(Register::Dc3Voltage.addr()) & 0x80
    );
    for register in [
        Register::Aldo3Voltage,
        Register::Bldo1Voltage,
        Register::Bldo2Voltage,
    ] {
        assert_eq!(
            bus.register(register.addr()) & 0xE0,
            initial.register(register.addr()) & 0xE0,
            "{register:?}"
        );
    }
}

// ----------------------------------------------------------------------
// Reads
// ----------------------------------------------------------------------

#[test]
fn verifies_chip_id() {
    let mut pmu = pmu();
    assert_eq!(block_on(pmu.verify_chip_id()), Ok(()));

    let mut bus = pmu.release();
    bus.set_register(Register::ChipId.addr(), 0x47);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(
        block_on(pmu.verify_chip_id()),
        Err(Error::UnexpectedChipId(0x47))
    );
}

#[test]
fn reads_battery_status() {
    let mut bus = SimPmu::new();
    bus.set_register(Register::Status1.addr(), 0b0010_1000);
    bus.set_register(Register::Status2.addr(), 0b0010_0000);
    bus.set_register(Register::BatteryPercent.addr(), 64);
    let mut pmu = Axp2101::new(bus);

    let status = block_on(pmu.battery_status()).unwrap();
    assert!(status.battery_present);
    assert!(status.vbus_good);
    assert_eq!(status.charge_state, ChargeState::Charging);
    assert_eq!(status.percent, Some(64));
    assert_eq!(pmu.release().write_count(), 0, "reads never write");
}

#[test]
fn reads_battery_voltage() {
    let mut pmu = pmu();
    assert_eq!(block_on(pmu.battery_voltage_mv()), Ok(Some(4012)));

    // Bits 7:5 of the high register are not part of the result.
    let mut bus = pmu.release();
    bus.set_register(Register::BatteryVoltageHigh.addr(), 0xE0 | 0x0E);
    bus.set_register(Register::BatteryVoltageLow.addr(), 0x74);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(block_on(pmu.battery_voltage_mv()), Ok(Some(3700)));

    // No battery: None, like XPowersLib's 0.
    let mut bus = pmu.release();
    bus.set_register(Register::Status1.addr(), 0b0010_0000);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(block_on(pmu.battery_voltage_mv()), Ok(None));
    assert_eq!(pmu.release().write_count(), 0);
}

#[test]
fn surfaces_bus_errors() {
    let mut bus = SimPmu::new();
    bus.set_bus_failure(true);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(block_on(pmu.chip_id()), Err(Error::Bus(ErrorKind::Other)));
    assert_eq!(
        block_on(pmu.set_rail_enabled(ControllableRail::Bldo2, true)),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(
        block_on(pmu.init_t_sim7080g_s3()),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(pmu.release().write_count(), 0);
}

// ----------------------------------------------------------------------
// Guarded writes
// ----------------------------------------------------------------------

#[test]
fn ts_pin_disable_matches_reference_driver() {
    let mut pmu = pmu();
    block_on(pmu.disable_ts_pin_measure()).unwrap();
    let bus = pmu.release();
    // 0x50: (0xA7 & 0xF0) | 0x10; 0x30: bit 1 cleared, others kept.
    assert_eq!(
        bus.writes(),
        &[
            PmuWrite {
                addr: Register::TsPinCtrl.addr(),
                before: 0xA7,
                after: 0xB0,
            },
            PmuWrite {
                addr: Register::AdcChannelCtrl.addr(),
                before: 0x02,
                after: 0x00,
            },
        ]
    );
}

#[test]
fn battery_voltage_measurement_enable_sets_only_bit_0() {
    let mut bus = SimPmu::new();
    bus.set_register(Register::AdcChannelCtrl.addr(), 0b1010_0000);
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.enable_battery_voltage_measure()).unwrap();
    assert_eq!(
        pmu.release().register(Register::AdcChannelCtrl.addr()),
        0b1010_0001
    );
}

#[test]
fn bldo1_disable_is_rejected_without_bus_traffic() {
    let mut pmu = pmu();
    assert_eq!(
        block_on(pmu.set_rail_enabled(ControllableRail::Bldo1, false)),
        Err(Error::Rail(RailError::Protected(ControllableRail::Bldo1)))
    );
    let bus = pmu.release();
    assert_eq!(bus.transactions(), 0, "policy check must precede any I2C");
    assert_eq!(bus.write_count(), 0);
}

#[test]
fn rail_switching_changes_only_its_own_bit() {
    for dc1_on in [true, false] {
        for rail in ControllableRail::ALL {
            for enable in [true, false] {
                if !enable && !rail.may_disable() {
                    continue;
                }
                let mut bus = SimPmu::new();
                // Both polarities of every other bit, including DC1.
                for start in [0x00_u8, 0xFF] {
                    let start = if dc1_on {
                        start | DC1_ENABLE_MASK
                    } else {
                        start & !DC1_ENABLE_MASK
                    };
                    bus.set_register(DCDC_EN, start);
                    bus.set_register(LDO_EN, start);
                    let initial = bus.clone();
                    let mut pmu = Axp2101::new(bus);
                    block_on(pmu.set_rail_enabled(rail, enable)).unwrap();
                    assert_eq!(block_on(pmu.rail_enabled(rail)), Ok(enable));
                    bus = pmu.release();
                    let register = rail.enable_register().addr();
                    assert_eq!(
                        (bus.register(register) ^ start) & !rail.enable_mask(),
                        0,
                        "{rail:?} enable={enable} start={start:#04x}"
                    );
                    assert_power_safety(&bus, &initial);
                    bus.clear_log();
                }
            }
        }
    }
}

#[test]
fn unchanged_values_are_not_rewritten() {
    let mut bus = SimPmu::new();
    bus.set_register(LDO_EN, 0x20);
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.set_rail_enabled(ControllableRail::Bldo2, true)).unwrap();
    let bus = pmu.release();
    assert_eq!(bus.transactions(), 1, "one read, no write");
    assert_eq!(bus.write_count(), 0);
}

#[test]
fn dc3_voltage_preserves_reserved_bit_7() {
    for reserved in [0x00_u8, 0x80] {
        let mut bus = SimPmu::new();
        bus.set_register(Register::Dc3Voltage.addr(), reserved | 0x7F);
        let mut pmu = Axp2101::new(bus);
        block_on(pmu.set_dc3_voltage(Dc3VoltageMv::SIM7080G_NOMINAL)).unwrap();
        assert_eq!(
            pmu.release().register(Register::Dc3Voltage.addr()),
            reserved | 102
        );
    }
}

#[test]
fn ldo_voltage_preserves_reserved_bits_7_to_5() {
    for rail in [ControllableRail::Bldo2, ControllableRail::Aldo3] {
        for reserved in [0x00_u8, 0xA0, 0xE0] {
            let mut bus = SimPmu::new();
            bus.set_register(rail.voltage_register().addr(), reserved | 0x1F);
            let mut pmu = Axp2101::new(bus);
            block_on(pmu.set_ldo_voltage(rail, LdoVoltageMv::GNSS_ANTENNA)).unwrap();
            assert_eq!(
                pmu.release().register(rail.voltage_register().addr()),
                reserved | 28,
                "{rail:?}"
            );
        }
    }
}

#[test]
fn ldo_voltage_rejects_dc3_and_bldo1_changes_without_bus_traffic() {
    let mut pmu = pmu();
    assert_eq!(
        block_on(pmu.set_ldo_voltage(ControllableRail::Dc3, LdoVoltageMv::GNSS_ANTENNA)),
        Err(Error::Rail(RailError::NotAnLdo(ControllableRail::Dc3)))
    );
    // BLDO1 feeds the SIM7080G's 1.8 V I/O side: 3.3 V and any lower
    // voltage are refused.
    for millivolts in [3300, 1200] {
        let voltage = LdoVoltageMv::new(millivolts).unwrap();
        assert_eq!(
            block_on(pmu.set_ldo_voltage(ControllableRail::Bldo1, voltage)),
            Err(Error::Rail(RailError::Protected(ControllableRail::Bldo1))),
            "{millivolts} mV"
        );
    }
    assert_eq!(pmu.release().transactions(), 0);
}

#[test]
fn bldo1_accepts_only_the_level_shifter_voltage() {
    // Already at 1800 mV (the real board's value): nothing to write.
    let mut pmu = pmu();
    block_on(pmu.set_ldo_voltage(ControllableRail::Bldo1, LdoVoltageMv::LEVEL_SHIFTER)).unwrap();
    let mut bus = pmu.release();
    assert_eq!(bus.write_count(), 0);
    assert_eq!(bus.register(Register::Bldo1Voltage.addr()), 0x0D);

    // Elsewhere: retuned to 1800 mV, reserved bits 7:5 kept.
    bus.set_register(Register::Bldo1Voltage.addr(), 0xA0 | 28);
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.set_ldo_voltage(ControllableRail::Bldo1, LdoVoltageMv::LEVEL_SHIFTER)).unwrap();
    let bus = pmu.release();
    assert_eq!(bus.register(Register::Bldo1Voltage.addr()), 0xA0 | 13);
    assert_eq!(bus.write_count(), 1);
}

#[test]
fn write_guard_refuses_any_dc1_change() {
    // Unreachable through the public API; exercise the guard directly.
    for start in [0x00_u8, 0x05, 0xFF] {
        let mut bus = SimPmu::new();
        bus.set_register(DCDC_EN, start);
        let mut pmu = Axp2101::new(bus);
        assert_eq!(
            block_on(pmu.modify(Register::DcdcEnable, |v| Ok(v ^ DC1_ENABLE_MASK))),
            Err(Error::Rail(RailError::Dc1Protected))
        );
        let bus = pmu.release();
        assert_eq!(bus.write_count(), 0);
        assert_eq!(bus.register(DCDC_EN), start);
    }
}

// ----------------------------------------------------------------------
// Interrupts
// ----------------------------------------------------------------------

#[test]
fn irq_enable_writes_exactly_the_mask_bytes() {
    // Power-on: everything disabled, so only INTEN2 changes.
    let mut pmu = pmu();
    block_on(pmu.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)).unwrap();
    assert_eq!(
        block_on(pmu.irq_enabled()),
        Ok(IrqMask::SLEEP_WAKE_DEFAULTS)
    );
    let bus = pmu.release();
    assert_eq!(
        bus.writes(),
        &[PmuWrite {
            addr: Register::IrqEnable2.addr(),
            before: 0x00,
            after: 0xC8,
        }]
    );

    // Everything enabled (XPowersLib leaves several sources on): all three
    // registers are rewritten, other sources disabled.
    let mut bus = SimPmu::new();
    for addr in IRQ_EN {
        bus.set_register(addr, 0xFF);
    }
    let initial = bus.clone();
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)).unwrap();
    let bus = pmu.release();
    let written: Vec<(u8, u8)> = bus.writes().iter().map(|w| (w.addr, w.after)).collect();
    assert_eq!(written, [(0x40, 0x00), (0x41, 0xC8), (0x42, 0x00)]);
    assert_power_safety(&bus, &initial);

    // Idempotent.
    let mut bus = bus;
    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)).unwrap();
    assert_eq!(pmu.release().write_count(), 0);
}

#[test]
fn irq_status_is_one_read_and_does_not_clear() {
    let mut bus = SimPmu::new();
    bus.raise_irq(IrqMask::VBUS_INSERT.union(IrqMask::WARNING_LEVEL1));
    let mut pmu = Axp2101::new(bus);
    let expected = IrqMask::VBUS_INSERT.union(IrqMask::WARNING_LEVEL1);
    assert_eq!(block_on(pmu.irq_status()), Ok(expected));
    assert_eq!(block_on(pmu.irq_status()), Ok(expected));
    let bus = pmu.release();
    assert_eq!(bus.transactions(), 2);
    assert_eq!(bus.write_count(), 0);
}

#[test]
fn clear_writes_back_only_the_pending_bytes() {
    let mut bus = SimPmu::new();
    let pending = IrqMask::VBUS_INSERT
        .union(IrqMask::PKEY_SHORT)
        .union(IrqMask::WARNING_LEVEL1);
    bus.raise_irq(pending);
    let initial = bus.clone();
    let mut pmu = Axp2101::new(bus);
    assert_eq!(block_on(pmu.clear_irq_status()), Ok(pending));
    let bus = pmu.release();
    assert_eq!(
        bus.writes(),
        &[
            PmuWrite {
                addr: Register::IrqStatus1.addr(),
                before: 0x40,
                after: 0x40,
            },
            PmuWrite {
                addr: Register::IrqStatus2.addr(),
                before: 0x88,
                after: 0x88,
            },
        ],
        "INTSTS3 had nothing pending and is not written"
    );
    assert_eq!(bus.irq_status(), IrqMask::NONE);
    assert_power_safety(&bus, &initial);
}

#[test]
fn clear_with_nothing_pending_only_reads() {
    let mut pmu = pmu();
    assert_eq!(block_on(pmu.clear_irq_status()), Ok(IrqMask::NONE));
    let bus = pmu.release();
    assert_eq!(bus.transactions(), 1);
    assert_eq!(bus.write_count(), 0);
}

#[test]
fn write_one_to_clear_keeps_events_it_did_not_name() {
    // An event that arrives between the status read and the clear is not in
    // the clear mask, so it stays pending.
    let mut bus = SimPmu::new();
    bus.raise_irq(IrqMask::VBUS_INSERT.union(IrqMask::PKEY_SHORT));
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.write_one_to_clear(IrqStatusRegister::Status2, 0x80)).unwrap();
    assert_eq!(block_on(pmu.irq_status()), Ok(IrqMask::PKEY_SHORT));
}

#[test]
fn irq_line_follows_enabled_pending_events() {
    let mut pmu = pmu();
    block_on(pmu.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)).unwrap();
    let mut bus = pmu.release();
    assert!(!bus.irq_line_asserted());
    // Pending but not enabled: no wake.
    bus.raise_irq(IrqMask::WARNING_LEVEL1);
    assert!(!bus.irq_line_asserted());
    bus.raise_irq(IrqMask::PKEY_SHORT);
    assert!(bus.irq_line_asserted());
    let mut pmu = Axp2101::new(bus);
    let cleared = block_on(pmu.clear_irq_status()).unwrap();
    assert_eq!(cleared, IrqMask::WARNING_LEVEL1.union(IrqMask::PKEY_SHORT));
    assert!(!pmu.release().irq_line_asserted());
}

#[test]
fn irq_calls_surface_bus_errors_without_writing() {
    let mut bus = SimPmu::new();
    bus.raise_irq(IrqMask::ALL);
    bus.set_bus_failure(true);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(
        block_on(pmu.set_irq_enable(IrqMask::ALL)),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(
        block_on(pmu.irq_status()),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(
        block_on(pmu.clear_irq_status()),
        Err(Error::Bus(ErrorKind::Other))
    );
    let bus = pmu.release();
    assert_eq!(bus.write_count(), 0);
    assert_eq!(bus.irq_status(), IrqMask::ALL);
}

// ----------------------------------------------------------------------
// Board bring-up
// ----------------------------------------------------------------------

#[test]
fn board_init_reaches_the_documented_state() {
    let initial = SimPmu::new();
    let mut pmu = Axp2101::new(initial.clone());
    block_on(pmu.init_t_sim7080g_s3()).unwrap();
    let bus = pmu.release();

    assert_power_safety(&bus, &initial);
    assert_eq!(bus.register(Register::TsPinCtrl.addr()), 0xB0);
    assert_eq!(
        bus.register(Register::AdcChannelCtrl.addr()),
        0x01,
        "TS off, VBAT on"
    );
    // DC1 still on, DC3 off.
    assert_eq!(bus.register(DCDC_EN), 0x01);
    // BLDO1 on; BLDO2 and ALDO3 off.
    assert_eq!(bus.register(LDO_EN), 0x10);
    assert_eq!(bus.register(Register::Dc3Voltage.addr()), 0x80 | 102);
    assert_eq!(bus.register(Register::Bldo2Voltage.addr()), 0xE0 | 28);
    // Untouched: BLDO1 keeps the 1800 mV the PMU holds (`0x96 = 0x0d`).
    assert_eq!(bus.register(Register::Aldo3Voltage.addr()), 0xBC);
    assert_eq!(bus.register(Register::Bldo1Voltage.addr()), 0x0D);

    // Order: TS first (charger), rails switched off before retuning.
    let order: Vec<(u8, u8)> = bus.writes().iter().map(|w| (w.addr, w.after)).collect();
    assert_eq!(
        order,
        [
            (0x50, 0xB0),
            (0x30, 0x00),
            (0x30, 0x01),
            (0x90, 0x34),
            (0x80, 0x01),
            (0x84, 0x80 | 102),
            (0x90, 0x14),
            (0x97, 0xE0 | 28),
            (0x90, 0x10),
        ]
    );
}

#[test]
fn board_init_is_idempotent() {
    let mut pmu = pmu();
    block_on(pmu.init_t_sim7080g_s3()).unwrap();
    let mut bus = pmu.release();
    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.init_t_sim7080g_s3()).unwrap();
    assert_eq!(pmu.release().write_count(), 0);
}

#[test]
fn bringup_readback_after_board_init_is_read_only_and_decodes_the_baseline() {
    let initial = SimPmu::new();
    let mut pmu = Axp2101::new(initial.clone());
    block_on(pmu.init_t_sim7080g_s3()).unwrap();
    let mut bus = pmu.release();
    bus.clear_log();
    let after_init = bus.clone();

    let mut pmu = Axp2101::new(bus);
    let readback = block_on(pmu.read_bringup_registers()).unwrap();
    let bus = pmu.release();

    // Read-only: one read per register, no write, nothing changed.
    assert_eq!(bus.write_count(), 0);
    assert_eq!(bus.transactions(), BringupReadback::REGISTERS.len());
    assert!(!bus.dc1_violated());
    for addr in 0..=u8::MAX {
        assert_eq!(bus.register(addr), after_init.register(addr), "{addr:#04x}");
    }
    assert_power_safety(&bus, &initial);

    // The raw values are the register file's.
    for (register, value) in readback.values() {
        assert_eq!(value, bus.register(register.addr()), "{register:?}");
        assert_ne!(register.addr(), DC1_VOLTAGE_ADDR);
    }
    assert_eq!(
        readback,
        BringupReadback {
            adc_channel_ctrl: 0x01,
            ts_pin_ctrl: 0xB0,
            dcdc_enable: 0x01,
            dc3_voltage: 0x80 | 102,
            ldo_enable0: 0x10,
            aldo3_voltage: 0xBC,
            bldo1_voltage: 0x0D,
            bldo2_voltage: 0xE0 | 28,
        }
    );

    // Decoded: the documented bring-up state.
    assert!(readback.dc1_enabled());
    assert!(!readback.rail_enabled(ControllableRail::Dc3));
    assert!(readback.rail_enabled(ControllableRail::Bldo1));
    assert!(!readback.rail_enabled(ControllableRail::Bldo2));
    assert!(!readback.rail_enabled(ControllableRail::Aldo3));
    assert_eq!(readback.rail_millivolts(ControllableRail::Dc3), Some(3000));
    assert_eq!(
        readback.rail_millivolts(ControllableRail::Bldo1),
        Some(1800)
    );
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
fn bringup_readback_reports_the_untidy_power_on_state() {
    let mut pmu = pmu();
    let readback = block_on(pmu.read_bringup_registers()).unwrap();
    assert_eq!(pmu.release().write_count(), 0);
    assert!(readback.dc1_enabled());
    // Modem left powered at 3400 mV, level shifter off, GNSS antenna on at
    // 1800 mV, TS measurement on: every one is a baseline deviation.
    assert!(readback.rail_enabled(ControllableRail::Dc3));
    assert_eq!(readback.rail_millivolts(ControllableRail::Dc3), Some(3400));
    assert!(!readback.rail_enabled(ControllableRail::Bldo1));
    assert!(readback.rail_enabled(ControllableRail::Bldo2));
    assert_eq!(
        readback.rail_millivolts(ControllableRail::Bldo2),
        Some(1800)
    );
    assert!(readback.ts_measurement_enabled());
    assert!(!readback.battery_voltage_measurement_enabled());
    assert!(!readback.matches_baseline());
    let failed: Vec<&str> = readback
        .baseline_checks()
        .into_iter()
        .filter(|&(_, holds)| !holds)
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        failed,
        [
            "BLDO1 on",
            "DC3 off",
            "DC3 = 3000 mV",
            "BLDO2 off",
            "BLDO2 = 3300 mV",
            "ALDO3 off",
            "TS ADC off",
            "TS pin = external input",
            "VBAT ADC on",
        ]
    );
}

#[test]
fn bringup_readback_follows_rail_switching() {
    let mut pmu = pmu();
    block_on(pmu.init_t_sim7080g_s3()).unwrap();
    block_on(pmu.set_rail_enabled(ControllableRail::Dc3, true)).unwrap();
    block_on(pmu.set_rail_enabled(ControllableRail::Bldo2, true)).unwrap();
    let readback = block_on(pmu.read_bringup_registers()).unwrap();
    assert!(readback.rail_enabled(ControllableRail::Dc3));
    assert!(readback.rail_enabled(ControllableRail::Bldo2));
    assert!(readback.dc1_enabled());
    assert!(!readback.matches_baseline());
}

#[test]
fn read_register_reads_without_writing() {
    let mut pmu = pmu();
    for register in BringupReadback::REGISTERS {
        let expected = SimPmu::new().register(register.addr());
        assert_eq!(block_on(pmu.read_register(register)), Ok(expected));
    }
    assert_eq!(
        block_on(pmu.read_register(Register::ChipId)),
        Ok(crate::CHIP_ID)
    );
    let mut bus = pmu.release();
    assert_eq!(bus.write_count(), 0);

    bus.set_bus_failure(true);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(
        block_on(pmu.read_register(Register::DcdcEnable)),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(
        block_on(pmu.read_bringup_registers()),
        Err(Error::Bus(ErrorKind::Other))
    );
    assert_eq!(pmu.release().write_count(), 0);
}

#[test]
fn board_init_writes_nothing_to_an_unknown_chip() {
    let mut bus = SimPmu::new();
    bus.set_register(Register::ChipId.addr(), 0x00);
    let mut pmu = Axp2101::new(bus);
    assert_eq!(
        block_on(pmu.init_t_sim7080g_s3()),
        Err(Error::UnexpectedChipId(0x00))
    );
    assert_eq!(pmu.release().write_count(), 0);
}

// ----------------------------------------------------------------------
// Property: no operation sequence can touch DC1 or disable BLDO1
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Op {
    Rail(ControllableRail, bool),
    Dc3(u16),
    Ldo(ControllableRail, u16),
    TsDisable,
    VbatEnable,
    Init,
    IrqEnable(u32),
    IrqClear,
    /// Not a driver call: an interrupt event arrives.
    IrqRaise(u32),
}

fn rail() -> impl Strategy<Value = ControllableRail> {
    prop::sample::select(ControllableRail::ALL.to_vec())
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (rail(), any::<bool>()).prop_map(|(r, e)| Op::Rail(r, e)),
        (0_u16..4000).prop_map(Op::Dc3),
        (rail(), 0_u16..4000).prop_map(|(r, v)| Op::Ldo(r, v)),
        Just(Op::TsDisable),
        Just(Op::VbatEnable),
        Just(Op::Init),
        any::<u32>().prop_map(Op::IrqEnable),
        Just(Op::IrqClear),
        any::<u32>().prop_map(Op::IrqRaise),
    ]
}

proptest! {
    #[test]
    fn no_operation_sequence_touches_dc1(
        registers in prop::array::uniform14(any::<u8>()),
        dc1_voltage in any::<u8>(),
        ops in prop::collection::vec(op(), 0..24),
    ) {
        let mut bus = SimPmu::new();
        for (register, value) in WRITABLE.iter().zip(registers) {
            bus.set_register(register.addr(), value);
        }
        bus.set_register(DC1_VOLTAGE_ADDR, dc1_voltage);
        let initial = bus.clone();
        let bldo1_was_on = initial.register(LDO_EN) & ControllableRail::Bldo1.enable_mask() != 0;

        // Check after every operation so the bounded write log never wraps.
        let mut pmu = Axp2101::new(bus);
        for op in ops {
            let result = match op {
                Op::Rail(rail, enable) => block_on(pmu.set_rail_enabled(rail, enable)),
                Op::Dc3(mv) => match Dc3VoltageMv::new(mv) {
                    Ok(v) => block_on(pmu.set_dc3_voltage(v)),
                    Err(e) => Err(Error::Rail(e)),
                },
                Op::Ldo(rail, mv) => match LdoVoltageMv::new(mv) {
                    Ok(v) => block_on(pmu.set_ldo_voltage(rail, v)),
                    Err(e) => Err(Error::Rail(e)),
                },
                Op::TsDisable => block_on(pmu.disable_ts_pin_measure()),
                Op::VbatEnable => block_on(pmu.enable_battery_voltage_measure()),
                Op::Init => block_on(pmu.init_t_sim7080g_s3()),
                Op::IrqEnable(bits) => {
                    let mask = IrqMask::from_bits(bits);
                    let result = block_on(pmu.set_irq_enable(mask));
                    prop_assert_eq!(block_on(pmu.irq_enabled()), Ok(mask));
                    result
                }
                Op::IrqClear => {
                    let before = block_on(pmu.irq_status());
                    let result = block_on(pmu.clear_irq_status());
                    prop_assert_eq!(result, before);
                    prop_assert_eq!(block_on(pmu.irq_status()), Ok(IrqMask::NONE));
                    result.map(|_| ())
                }
                Op::IrqRaise(bits) => {
                    let mut bus = pmu.release();
                    bus.raise_irq(IrqMask::from_bits(bits));
                    pmu = Axp2101::new(bus);
                    Ok(())
                }
            };
            prop_assert!(!matches!(result, Err(Error::Bus(_))));
            prop_assert_ne!(result, Err(Error::Rail(RailError::Dc1Protected)));

            let mut bus = pmu.release();
            prop_assert!(bus.write_count() <= crate::sim::WRITE_LOG_LEN);
            assert_power_safety(&bus, &initial);
            if bldo1_was_on {
                prop_assert!(bus.register(LDO_EN) & ControllableRail::Bldo1.enable_mask() != 0);
            }
            bus.clear_log();
            pmu = Axp2101::new(bus);
        }
    }
}
