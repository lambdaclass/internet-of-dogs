//! Async driver over any `embedded-hal-async` I2C bus.
//!
//! Reads are unrestricted ([`Axp2101::read_register`] and
//! [`Axp2101::read_bringup_registers`] expose them read-only). Every write
//! except the interrupt-status clear goes through one guarded
//! read-modify-write path ([`Axp2101::modify`]) that:
//!
//! * can only address a [`Register`] variant, so DC1's voltage register
//!   (`0x82`) is unreachable;
//! * refuses (before writing) any new [`Register::DcdcEnable`] value whose
//!   DC1 bit differs from the value just read;
//! * skips the write entirely when the value would not change.
//!
//! Policy checks that do not depend on register contents (BLDO1 may not be
//! disabled, DC3 is not an LDO) run before any bus traffic.
//!
//! The interrupt status registers are write-1-to-clear, so a
//! read-modify-write would be wrong for them. [`Axp2101::clear_irq_status`]
//! uses a second, private write path ([`Axp2101::write_one_to_clear`])
//! whose register argument is an [`IrqStatusRegister`]: it cannot name any
//! register but `0x48..=0x4A`.

use core::fmt;

use embedded_hal_async::i2c::I2c;

use crate::battery::{BatteryStatus, decode_battery_voltage_mv};
use crate::irq::IrqMask;
use crate::rail::{
    ControllableRail, DC1_ENABLE_MASK, Dc3VoltageMv, LdoVoltageMv, RailError, TsPinRegisters,
    rail_enable_value,
};
use crate::readback::BringupReadback;
use crate::register::Register;
use crate::{CHIP_ID, I2C_ADDR};

/// Battery-voltage ADC channel enable bit in [`Register::AdcChannelCtrl`]
/// (XPowersLib `enableBattVoltageMeasure()`).
const ADC_VBAT_ENABLE: u8 = 1 << 0;

/// `STATUS1` bit 3: battery connected.
const STATUS1_BATTERY_PRESENT: u8 = 1 << 3;

/// The three write-1-to-clear interrupt status registers: the only
/// registers [`Axp2101::write_one_to_clear`] can address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IrqStatusRegister {
    Status1,
    Status2,
    Status3,
}

impl IrqStatusRegister {
    const ALL: [Self; 3] = [Self::Status1, Self::Status2, Self::Status3];

    const fn register(self) -> Register {
        match self {
            Self::Status1 => Register::IrqStatus1,
            Self::Status2 => Register::IrqStatus2,
            Self::Status3 => Register::IrqStatus3,
        }
    }
}

/// Driver failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The I2C transfer failed.
    Bus(E),
    /// The device at [`I2C_ADDR`] is not an AXP2101.
    UnexpectedChipId(u8),
    /// The requested rail operation is not allowed. No register was written.
    Rail(RailError),
}

impl<E> From<RailError> for Error<E> {
    fn from(error: RailError) -> Self {
        Self::Rail(error)
    }
}

impl<E: fmt::Debug> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(error) => write!(f, "AXP2101 I2C error: {error:?}"),
            Self::UnexpectedChipId(id) => {
                write!(
                    f,
                    "unexpected AXP2101 chip id {id:#04x} (expected {CHIP_ID:#04x})"
                )
            }
            Self::Rail(error) => write!(f, "AXP2101 rail operation rejected: {error}"),
        }
    }
}

impl<E: fmt::Debug> core::error::Error for Error<E> {}

/// AXP2101 driver.
#[derive(Debug)]
pub struct Axp2101<I> {
    i2c: I,
}

impl<I: I2c> Axp2101<I> {
    /// Wraps an I2C bus. No traffic is generated until a method is called.
    #[must_use]
    pub const fn new(i2c: I) -> Self {
        Self { i2c }
    }

    /// Returns the I2C bus.
    #[must_use]
    pub fn release(self) -> I {
        self.i2c
    }

    // ------------------------------------------------------------------
    // Reads
    // ------------------------------------------------------------------

    /// Reads the IC type register.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if the transfer fails.
    pub async fn chip_id(&mut self) -> Result<u8, Error<I::Error>> {
        self.read_byte(Register::ChipId).await
    }

    /// Confirms that the device answering at [`I2C_ADDR`] is an AXP2101.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] or [`Error::UnexpectedChipId`].
    pub async fn verify_chip_id(&mut self) -> Result<(), Error<I::Error>> {
        match self.chip_id().await? {
            CHIP_ID => Ok(()),
            other => Err(Error::UnexpectedChipId(other)),
        }
    }

    /// Reads battery presence, charger direction and fuel-gauge percentage.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn battery_status(&mut self) -> Result<BatteryStatus, Error<I::Error>> {
        // STATUS1 and STATUS2 are adjacent: read both in one transfer.
        let mut status = [0_u8; 2];
        self.read(Register::Status1, &mut status).await?;
        let percent = self.read_byte(Register::BatteryPercent).await?;

        let [status1, status2] = status;
        Ok(BatteryStatus::decode(status1, status2, percent))
    }

    /// Battery voltage in millivolts, or `None` when no battery is connected
    /// (mirrors XPowersLib `getBattVoltage()`, which returns 0 in that case).
    ///
    /// The value is the 13-bit ADC result in [`Register::BatteryVoltageHigh`]
    /// / [`Register::BatteryVoltageLow`] (see
    /// [`decode_battery_voltage_mv`]). It is only refreshed while the
    /// battery-voltage ADC channel is enabled, which
    /// [`Self::init_t_sim7080g_s3`] does.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn battery_voltage_mv(&mut self) -> Result<Option<u16>, Error<I::Error>> {
        let status1 = self.read_byte(Register::Status1).await?;
        if status1 & STATUS1_BATTERY_PRESENT == 0 {
            return Ok(None);
        }
        // The two result registers are adjacent: read both in one transfer
        // so the halves come from the same conversion.
        let mut raw = [0_u8; 2];
        self.read(Register::BatteryVoltageHigh, &mut raw).await?;
        let [high, low] = raw;
        Ok(Some(decode_battery_voltage_mv(high, low)))
    }

    /// Whether `rail` is currently switched on.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if the transfer fails.
    pub async fn rail_enabled(&mut self, rail: ControllableRail) -> Result<bool, Error<I::Error>> {
        let value = self.read_byte(rail.enable_register()).await?;
        Ok(value & rail.enable_mask() != 0)
    }

    /// Reads one register. Read-only: only a [`Register`] variant can be
    /// named, so DC1's voltage register (`0x82`) stays out of reach.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if the transfer fails.
    pub async fn read_register(&mut self, register: Register) -> Result<u8, Error<I::Error>> {
        self.read_byte(register).await
    }

    /// Reads back every register [`Self::init_t_sim7080g_s3`] configures
    /// ([`BringupReadback::REGISTERS`]), one plain read each. Writes
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn read_bringup_registers(&mut self) -> Result<BringupReadback, Error<I::Error>> {
        let mut values = [0_u8; BringupReadback::REGISTERS.len()];
        for (value, register) in values.iter_mut().zip(BringupReadback::REGISTERS) {
            *value = self.read_byte(register).await?;
        }
        Ok(BringupReadback::from_values(values))
    }

    // ------------------------------------------------------------------
    // Guarded writes
    // ------------------------------------------------------------------

    /// Disables TS-pin (NTC) measurement so the charger works without a
    /// battery thermistor. Mirrors XPowersLib `disableTSPinMeasure()`; see
    /// [`TsPinRegisters::with_ts_measurement_disabled`] for the bit layout.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn disable_ts_pin_measure(&mut self) -> Result<(), Error<I::Error>> {
        // Same order as the reference driver: TS pin function, then the ADC
        // channel. Each register keeps every bit the helper does not own.
        self.modify(Register::TsPinCtrl, |ts_pin_ctrl| {
            Ok(TsPinRegisters {
                ts_pin_ctrl,
                adc_channel_ctrl: 0,
            }
            .with_ts_measurement_disabled()
            .ts_pin_ctrl)
        })
        .await?;
        self.modify(Register::AdcChannelCtrl, |adc_channel_ctrl| {
            Ok(TsPinRegisters {
                ts_pin_ctrl: 0,
                adc_channel_ctrl,
            }
            .with_ts_measurement_disabled()
            .adc_channel_ctrl)
        })
        .await
    }

    /// Enables the battery-voltage ADC channel used by
    /// [`Self::battery_voltage_mv`] (XPowersLib `enableBattVoltageMeasure()`).
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn enable_battery_voltage_measure(&mut self) -> Result<(), Error<I::Error>> {
        self.modify(
            Register::AdcChannelCtrl,
            |value| Ok(value | ADC_VBAT_ENABLE),
        )
        .await
    }

    /// Switches `rail` on or off, changing only that rail's enable bit.
    ///
    /// Disabling a rail that must stay on (BLDO1, the UART level shifter) is
    /// rejected **before any I2C traffic**.
    ///
    /// # Errors
    ///
    /// [`Error::Rail`] for a protected rail, [`Error::Bus`] if a transfer
    /// fails.
    pub async fn set_rail_enabled(
        &mut self,
        rail: ControllableRail,
        enable: bool,
    ) -> Result<(), Error<I::Error>> {
        if !enable && !rail.may_disable() {
            return Err(Error::Rail(RailError::Protected(rail)));
        }
        self.modify(rail.enable_register(), |current| {
            rail_enable_value(current, rail, enable)
        })
        .await
    }

    /// Sets the DC3 (SIM7080G) output voltage, preserving reserved bit 7.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn set_dc3_voltage(&mut self, voltage: Dc3VoltageMv) -> Result<(), Error<I::Error>> {
        self.modify(Register::Dc3Voltage, |current| {
            Ok(voltage.register_value(current))
        })
        .await
    }

    /// Sets an LDO's output voltage, preserving reserved bits 7:5.
    ///
    /// Rejected before any I2C traffic for [`ControllableRail::Dc3`] (not an
    /// LDO; use [`Self::set_dc3_voltage`]) and for any BLDO1 voltage other
    /// than [`LdoVoltageMv::LEVEL_SHIFTER`] (1800 mV, the SIM7080G's I/O
    /// voltage).
    ///
    /// # Errors
    ///
    /// [`Error::Rail`] for a rejected request, [`Error::Bus`] if a transfer
    /// fails.
    pub async fn set_ldo_voltage(
        &mut self,
        rail: ControllableRail,
        voltage: LdoVoltageMv,
    ) -> Result<(), Error<I::Error>> {
        rail.check_ldo_voltage(voltage)?;
        self.modify(rail.voltage_register(), |current| {
            Ok(voltage.register_value(current))
        })
        .await
    }

    /// Brings the PMU into the T-SIM7080G-S3 baseline state.
    ///
    /// In order:
    ///
    /// 1. verify the chip ID (nothing is written to an unknown device);
    /// 2. disable TS-pin measurement (no NTC on this board; otherwise the
    ///    charger refuses to charge) and enable the battery-voltage ADC;
    /// 3. ensure BLDO1 (UART level shifter) is on; its voltage is never
    ///    written (the PMU holds 1800 mV, `0x96 = 0x0d`, on real
    ///    T-SIM7080G-S3 silicon);
    /// 4. switch DC3 (SIM7080G) off, then set it to 3000 mV;
    /// 5. switch BLDO2 (GNSS antenna) off, then set it to 3300 mV;
    /// 6. switch ALDO3 (microSD) off.
    ///
    /// Afterwards the modem and antenna rails are off and preset, matching
    /// `sim7080g::Modem<PoweredOff>`. Each rail is switched off *before* its
    /// voltage changes, so a supply left running by a previous boot is never
    /// retuned live (LILYGO's examples likewise power-cycle DC3 on a cold
    /// boot). DC1 is never touched. Idempotent: a second call writes nothing.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedChipId`] before any write, or [`Error::Bus`].
    #[doc(alias = "init_board_defaults")]
    pub async fn init_t_sim7080g_s3(&mut self) -> Result<(), Error<I::Error>> {
        self.verify_chip_id().await?;

        self.disable_ts_pin_measure().await?;
        self.enable_battery_voltage_measure().await?;

        self.set_rail_enabled(ControllableRail::Bldo1, true).await?;

        self.set_rail_enabled(ControllableRail::Dc3, false).await?;
        self.set_dc3_voltage(Dc3VoltageMv::SIM7080G_NOMINAL).await?;

        self.set_rail_enabled(ControllableRail::Bldo2, false)
            .await?;
        self.set_ldo_voltage(ControllableRail::Bldo2, LdoVoltageMv::GNSS_ANTENNA)
            .await?;

        self.set_rail_enabled(ControllableRail::Aldo3, false).await
    }

    // ------------------------------------------------------------------
    // Interrupts
    // ------------------------------------------------------------------

    /// Enables exactly the interrupt sources in `mask` (every other source
    /// is disabled), through the guarded read-modify-write path: an enable
    /// register that already holds its value is not rewritten.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn set_irq_enable(&mut self, mask: IrqMask) -> Result<(), Error<I::Error>> {
        let [first, second, third] = mask.to_registers();
        self.modify(Register::IrqEnable1, |_| Ok(first)).await?;
        self.modify(Register::IrqEnable2, |_| Ok(second)).await?;
        self.modify(Register::IrqEnable3, |_| Ok(third)).await
    }

    /// The enabled interrupt sources.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if the transfer fails.
    pub async fn irq_enabled(&mut self) -> Result<IrqMask, Error<I::Error>> {
        let mut raw = [0_u8; 3];
        self.read(Register::IrqEnable1, &mut raw).await?;
        Ok(IrqMask::from_registers(raw))
    }

    /// The pending interrupt sources (enabled or not). Reading does not
    /// clear them.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if the transfer fails.
    pub async fn irq_status(&mut self) -> Result<IrqMask, Error<I::Error>> {
        // The three status registers are adjacent: one transfer.
        let mut raw = [0_u8; 3];
        self.read(Register::IrqStatus1, &mut raw).await?;
        Ok(IrqMask::from_registers(raw))
    }

    /// Clears the pending interrupt sources and returns them.
    ///
    /// Reads the three status registers, then writes back exactly the bits
    /// that were pending (write-1-to-clear), skipping registers with nothing
    /// pending. A source that fires between the read and the write stays
    /// pending, so no event is lost; it keeps the `IRQ` pin asserted.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if any transfer fails.
    pub async fn clear_irq_status(&mut self) -> Result<IrqMask, Error<I::Error>> {
        let pending = self.irq_status().await?;
        for (register, bits) in IrqStatusRegister::ALL
            .into_iter()
            .zip(pending.to_registers())
        {
            if bits != 0 {
                self.write_one_to_clear(register, bits).await?;
            }
        }
        Ok(pending)
    }

    // ------------------------------------------------------------------
    // Bus plumbing
    // ------------------------------------------------------------------

    /// The write-1-to-clear path: writes `bits` to one interrupt status
    /// register. The type of `register` keeps every other register, DC1's
    /// included, out of reach.
    async fn write_one_to_clear(
        &mut self,
        register: IrqStatusRegister,
        bits: u8,
    ) -> Result<(), Error<I::Error>> {
        self.i2c
            .write(I2C_ADDR, &[register.register().addr(), bits])
            .await
            .map_err(Error::Bus)
    }

    /// The only write path. Reads `register`, computes the new value with
    /// `update`, and writes it back unless it is unchanged.
    ///
    /// Refuses to write a [`Register::DcdcEnable`] value whose DC1 bit
    /// differs from the value just read. The rail helpers already guarantee
    /// this; the check is defence in depth against a future bug.
    async fn modify(
        &mut self,
        register: Register,
        update: impl FnOnce(u8) -> Result<u8, RailError>,
    ) -> Result<(), Error<I::Error>> {
        let current = self.read_byte(register).await?;
        let next = update(current)?;
        if next == current {
            return Ok(());
        }
        if register == Register::DcdcEnable && (next ^ current) & DC1_ENABLE_MASK != 0 {
            return Err(Error::Rail(RailError::Dc1Protected));
        }
        self.i2c
            .write(I2C_ADDR, &[register.addr(), next])
            .await
            .map_err(Error::Bus)
    }

    async fn read_byte(&mut self, register: Register) -> Result<u8, Error<I::Error>> {
        let mut value = [0_u8; 1];
        self.read(register, &mut value).await?;
        let [value] = value;
        Ok(value)
    }

    async fn read(&mut self, first: Register, buffer: &mut [u8]) -> Result<(), Error<I::Error>> {
        self.i2c
            .write_read(I2C_ADDR, &[first.addr()], buffer)
            .await
            .map_err(Error::Bus)
    }
}

#[cfg(test)]
mod tests;
