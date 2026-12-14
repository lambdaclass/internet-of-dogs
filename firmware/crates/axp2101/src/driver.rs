//! Read-only async driver over any `embedded-hal-async` I2C bus.

use core::fmt;

use embedded_hal_async::i2c::I2c;

use crate::battery::BatteryStatus;
use crate::register::Register;
use crate::{CHIP_ID, I2C_ADDR};

/// Driver failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The I2C transfer failed.
    Bus(E),
    /// The device at [`I2C_ADDR`] is not an AXP2101.
    UnexpectedChipId(u8),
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
        }
    }
}

impl<E: fmt::Debug> core::error::Error for Error<E> {}

/// AXP2101 driver. In Milestone 0 it only reads registers; it never changes
/// PMU state.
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

    /// Reads the IC type register.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] if the transfer fails.
    pub async fn chip_id(&mut self) -> Result<u8, Error<I::Error>> {
        let mut id = [0_u8; 1];
        self.read(Register::ChipId, &mut id).await?;
        let [id] = id;
        Ok(id)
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
        let mut percent = [0_u8; 1];
        self.read(Register::BatteryPercent, &mut percent).await?;

        let [status1, status2] = status;
        let [percent] = percent;
        Ok(BatteryStatus::decode(status1, status2, percent))
    }

    async fn read(&mut self, first: Register, buffer: &mut [u8]) -> Result<(), Error<I::Error>> {
        self.i2c
            .write_read(I2C_ADDR, &[first.addr()], buffer)
            .await
            .map_err(Error::Bus)
    }
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;
    use embedded_hal_async::i2c::{ErrorKind, ErrorType, Operation};

    use super::*;
    use crate::battery::ChargeState;

    /// In-memory AXP2101 register file. Panics on any write that is not a
    /// bare register pointer, which proves the driver is read-only.
    struct FakePmu {
        registers: [u8; 256],
        fail: bool,
    }

    impl FakePmu {
        fn new() -> Self {
            let mut registers = [0; 256];
            registers[Register::ChipId.addr() as usize] = CHIP_ID;
            Self {
                registers,
                fail: false,
            }
        }
    }

    impl ErrorType for FakePmu {
        type Error = ErrorKind;
    }

    impl I2c for FakePmu {
        async fn transaction(
            &mut self,
            address: u8,
            operations: &mut [Operation<'_>],
        ) -> Result<(), ErrorKind> {
            assert_eq!(address, I2C_ADDR);
            if self.fail {
                return Err(ErrorKind::Other);
            }
            let mut pointer = 0_usize;
            for operation in operations {
                match operation {
                    Operation::Write(bytes) => {
                        assert_eq!(bytes.len(), 1, "driver must only write register pointers");
                        pointer = usize::from(bytes[0]);
                    }
                    Operation::Read(buffer) => {
                        for byte in buffer.iter_mut() {
                            *byte = self.registers[pointer];
                            pointer += 1;
                        }
                    }
                }
            }
            Ok(())
        }
    }

    #[test]
    fn verifies_chip_id() {
        let mut pmu = Axp2101::new(FakePmu::new());
        assert_eq!(block_on(pmu.verify_chip_id()), Ok(()));

        let mut bus = pmu.release();
        bus.registers[Register::ChipId.addr() as usize] = 0x47;
        let mut pmu = Axp2101::new(bus);
        assert_eq!(
            block_on(pmu.verify_chip_id()),
            Err(Error::UnexpectedChipId(0x47))
        );
    }

    #[test]
    fn reads_battery_status() {
        let mut bus = FakePmu::new();
        bus.registers[Register::Status1.addr() as usize] = 0b0010_1000;
        bus.registers[Register::Status2.addr() as usize] = 0b0010_0000;
        bus.registers[Register::BatteryPercent.addr() as usize] = 64;
        let mut pmu = Axp2101::new(bus);

        let status = block_on(pmu.battery_status()).unwrap();
        assert!(status.battery_present);
        assert!(status.vbus_good);
        assert_eq!(status.charge_state, ChargeState::Charging);
        assert_eq!(status.percent, Some(64));
    }

    #[test]
    fn surfaces_bus_errors() {
        let mut bus = FakePmu::new();
        bus.fail = true;
        let mut pmu = Axp2101::new(bus);
        assert_eq!(block_on(pmu.chip_id()), Err(Error::Bus(ErrorKind::Other)));
    }
}
