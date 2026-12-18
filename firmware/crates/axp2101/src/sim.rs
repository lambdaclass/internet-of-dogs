//! In-memory AXP2101 for host tests, the host simulator and on-target
//! self-tests (feature `sim`).
//!
//! [`SimPmu`] is a 256-byte register file behind the `embedded-hal-async`
//! [`I2c`] trait, with the AXP2101's auto-incrementing register pointer. It
//! records every byte written and flags any write that would affect DC1
//! (the ESP32-S3 core supply), so callers can prove the driver never
//! touches it.
//!
//! The interrupt status registers (`0x48..=0x4A`) are write-1-to-clear as
//! on the real chip: writing a byte clears the bits set in it and leaves the
//! rest pending. [`SimPmu::raise_irq`] marks events pending, and
//! [`SimPmu::irq_line_asserted`] reports whether the open-drain `IRQ` pin
//! would be pulled low (any pending event that is also enabled).
//!
//! ```
//! use axp2101::{sim::SimPmu, Axp2101, ControllableRail, Error, RailError};
//! # embassy_futures::block_on(async {
//! let mut pmu = Axp2101::new(SimPmu::new());
//! pmu.init_t_sim7080g_s3().await?;
//! assert!(pmu.rail_enabled(ControllableRail::Bldo1).await?);
//! assert_eq!(
//!     pmu.set_rail_enabled(ControllableRail::Bldo1, false).await,
//!     Err(Error::Rail(RailError::Protected(ControllableRail::Bldo1)))
//! );
//! assert!(!pmu.release().dc1_violated());
//! # Ok::<(), Error<embedded_hal_async::i2c::ErrorKind>>(())
//! # }).unwrap();
//! ```

use embedded_hal_async::i2c::{ErrorKind, ErrorType, I2c, NoAcknowledgeSource, Operation};

use crate::irq::IrqMask;
use crate::rail::DC1_ENABLE_MASK;
use crate::register::{DC1_VOLTAGE_ADDR, Register};
use crate::{CHIP_ID, I2C_ADDR};

/// Number of writes kept in the log. Later writes are counted but dropped.
pub const WRITE_LOG_LEN: usize = 32;

/// One register write observed by [`SimPmu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PmuWrite {
    /// Register address.
    pub addr: u8,
    /// Value before the write.
    pub before: u8,
    /// Value written. For the write-1-to-clear interrupt status registers
    /// this is the clear mask, not the resulting register value.
    pub after: u8,
}

impl PmuWrite {
    const EMPTY: Self = Self {
        addr: 0,
        before: 0,
        after: 0,
    };
}

/// Simulated AXP2101. See the module docs.
#[derive(Clone, Debug)]
pub struct SimPmu {
    registers: [u8; 256],
    log: [PmuWrite; WRITE_LOG_LEN],
    write_count: usize,
    transactions: usize,
    dc1_violation: bool,
    bus_failure: bool,
}

impl Default for SimPmu {
    fn default() -> Self {
        Self::new()
    }
}

impl SimPmu {
    /// A deliberately untidy power-on state, so that board initialisation
    /// has real work to do:
    ///
    /// | Register        | Value          | Meaning                                         |
    /// | --------------- | -------------- | ----------------------------------------------- |
    /// | `0x00` STATUS1  | `0x28`         | VBUS good, battery present                      |
    /// | `0x01` STATUS2  | `0x20`         | charging                                        |
    /// | `0x30` ADC ctrl | `0x02`         | TS channel on, battery-voltage channel off      |
    /// | `0x34`/`0x35`   | `0x0F`/`0xAC`  | VBAT 4012 mV                                    |
    /// | `0x50` TS ctrl  | `0xA7`         | TS pin in NTC mode (reserved bits 7:5 = `101`)  |
    /// | `0x80` DC en    | `0x05`         | DC1 + DC3 on (modem left powered)               |
    /// | `0x82` DC1 V    | `0x12`         | 3300 mV (never written by the driver)           |
    /// | `0x84` DC3 V    | `0xEA`         | 3400 mV, reserved bit 7 set                     |
    /// | `0x90` LDO en   | `0x24`         | ALDO3 + BLDO2 on, BLDO1 **off**                 |
    /// | `0x94` ALDO3 V  | `0xBC`         | 3300 mV, reserved bits 7:5 = `101`              |
    /// | `0x96` BLDO1 V  | `0x0D`         | 1800 mV, as read back from real silicon         |
    /// | `0x97` BLDO2 V  | `0xED`         | 1800 mV, reserved bits 7:5 = `111`              |
    /// | `0xA4` percent  | `87`           | fuel gauge                                      |
    #[must_use]
    pub fn new() -> Self {
        let mut pmu = Self {
            registers: [0_u8; 256],
            log: [PmuWrite::EMPTY; WRITE_LOG_LEN],
            write_count: 0,
            transactions: 0,
            dc1_violation: false,
            bus_failure: false,
        };
        let initial: [(u8, u8); 15] = [
            (Register::Status1.addr(), 0x28),
            (Register::Status2.addr(), 0x20),
            (Register::ChipId.addr(), CHIP_ID),
            (Register::AdcChannelCtrl.addr(), 0x02),
            (Register::BatteryVoltageHigh.addr(), 0x0F),
            (Register::BatteryVoltageLow.addr(), 0xAC),
            (Register::TsPinCtrl.addr(), 0xA7),
            (Register::DcdcEnable.addr(), 0x05),
            (DC1_VOLTAGE_ADDR, 0x12),
            (Register::Dc3Voltage.addr(), 0xEA),
            (Register::LdoEnable0.addr(), 0x24),
            (Register::Aldo3Voltage.addr(), 0xBC),
            (Register::Bldo1Voltage.addr(), 0x0D),
            (Register::Bldo2Voltage.addr(), 0xED),
            (Register::BatteryPercent.addr(), 87),
        ];
        for (addr, value) in initial {
            pmu.set_register(addr, value);
        }
        pmu
    }

    /// Current value of the register at `addr`.
    #[must_use]
    pub fn register(&self, addr: u8) -> u8 {
        self.registers.get(usize::from(addr)).copied().unwrap_or(0)
    }

    /// Overwrites a register directly (test setup; not logged).
    pub fn set_register(&mut self, addr: u8, value: u8) {
        if let Some(slot) = self.registers.get_mut(usize::from(addr)) {
            *slot = value;
        }
    }

    /// The logged writes, oldest first (at most [`WRITE_LOG_LEN`]).
    #[must_use]
    pub fn writes(&self) -> &[PmuWrite] {
        let len = self.write_count.min(WRITE_LOG_LEN);
        self.log.get(..len).unwrap_or(&[])
    }

    /// Total register writes, including any not kept in the log.
    #[must_use]
    pub const fn write_count(&self) -> usize {
        self.write_count
    }

    /// Total I2C transactions addressed to the PMU (reads and writes).
    #[must_use]
    pub const fn transactions(&self) -> usize {
        self.transactions
    }

    /// Whether any write targeted DC1's voltage register or changed DC1's
    /// enable bit.
    #[must_use]
    pub const fn dc1_violated(&self) -> bool {
        self.dc1_violation
    }

    /// Makes every subsequent transaction fail (or succeed again).
    pub fn set_bus_failure(&mut self, fail: bool) {
        self.bus_failure = fail;
    }

    /// Marks the interrupt events in `mask` pending, as the chip does when
    /// they occur (whether or not they are enabled). Not logged.
    pub fn raise_irq(&mut self, mask: IrqMask) {
        let current = self.irq_status();
        let raised = current.union(mask).to_registers();
        for (addr, value) in IRQ_STATUS_ADDRS.into_iter().zip(raised) {
            self.set_register(addr, value);
        }
    }

    /// The pending interrupt events.
    #[must_use]
    pub fn irq_status(&self) -> IrqMask {
        IrqMask::from_registers(IRQ_STATUS_ADDRS.map(|addr| self.register(addr)))
    }

    /// The enabled interrupt sources.
    #[must_use]
    pub fn irq_enabled(&self) -> IrqMask {
        IrqMask::from_registers(IRQ_ENABLE_ADDRS.map(|addr| self.register(addr)))
    }

    /// Whether the `IRQ` pin would be asserted: some pending event is
    /// enabled.
    #[must_use]
    pub fn irq_line_asserted(&self) -> bool {
        !self
            .irq_status()
            .intersection(self.irq_enabled())
            .is_empty()
    }

    /// Clears the write log and counters (register contents are kept).
    pub fn clear_log(&mut self) {
        self.log = [PmuWrite::EMPTY; WRITE_LOG_LEN];
        self.write_count = 0;
        self.transactions = 0;
    }

    fn store(&mut self, addr: u8, value: u8) {
        let before = self.register(addr);
        if addr == DC1_VOLTAGE_ADDR
            || (addr == Register::DcdcEnable.addr() && (before ^ value) & DC1_ENABLE_MASK != 0)
        {
            self.dc1_violation = true;
        }
        if let Some(slot) = self.log.get_mut(self.write_count) {
            *slot = PmuWrite {
                addr,
                before,
                after: value,
            };
        }
        self.write_count = self.write_count.saturating_add(1);
        let stored = if IRQ_STATUS_ADDRS.contains(&addr) {
            // Write-1-to-clear.
            before & !value
        } else {
            value
        };
        self.set_register(addr, stored);
    }
}

/// Addresses of the three interrupt enable registers.
const IRQ_ENABLE_ADDRS: [u8; 3] = [
    Register::IrqEnable1.addr(),
    Register::IrqEnable2.addr(),
    Register::IrqEnable3.addr(),
];

/// Addresses of the three write-1-to-clear interrupt status registers.
const IRQ_STATUS_ADDRS: [u8; 3] = [
    Register::IrqStatus1.addr(),
    Register::IrqStatus2.addr(),
    Register::IrqStatus3.addr(),
];

impl ErrorType for SimPmu {
    type Error = ErrorKind;
}

impl I2c for SimPmu {
    async fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), ErrorKind> {
        if address != I2C_ADDR {
            return Err(ErrorKind::NoAcknowledge(NoAcknowledgeSource::Address));
        }
        self.transactions = self.transactions.saturating_add(1);
        if self.bus_failure {
            return Err(ErrorKind::Other);
        }
        // The first byte written in a transaction sets the register pointer;
        // further written bytes are data. Both directions auto-increment.
        let mut pointer: Option<u8> = None;
        for operation in operations {
            match operation {
                Operation::Write(bytes) => {
                    for &byte in bytes.iter() {
                        match pointer {
                            None => pointer = Some(byte),
                            Some(addr) => {
                                self.store(addr, byte);
                                pointer = Some(addr.wrapping_add(1));
                            }
                        }
                    }
                }
                Operation::Read(buffer) => {
                    let mut addr = pointer.unwrap_or(0);
                    for byte in buffer.iter_mut() {
                        *byte = self.register(addr);
                        addr = addr.wrapping_add(1);
                    }
                    pointer = Some(addr);
                }
            }
        }
        Ok(())
    }
}
