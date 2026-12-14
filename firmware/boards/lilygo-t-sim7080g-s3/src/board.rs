//! Verified pin and power-rail map of the LILYGO T-SIM7080G-S3.
//!
//! Sources: `Xinyuan-LilyGO/LilyGo-T-SIM7080G`, `examples/*/utilities.h`
//! (`LILYGO_ESP32S3_CAM_SIM7080G` block), the README hardware notes and its
//! "Power domain" table. Module: ESP32-S3-WROOM-1-N16R8 (16 MiB quad SPI
//! flash, 8 MiB octal SPI PSRAM).
//!
//! The `const` assertions at the bottom of this file reject, at compile time,
//! any edit that assigns a GPIO that does not exist on the ESP32-S3, assigns
//! one GPIO to two signals, or assigns a GPIO reserved for flash, PSRAM or the
//! USB console.

use core::ops::RangeInclusive;

use axp2101::{ControllableRail, Dc3VoltageMv, LdoVoltageMv};

/// An ESP32-S3 GPIO number.
pub type Gpio = u8;

/// SIM7080G modem (LTE-M/NB-IoT + GNSS).
pub mod modem {
    use super::Gpio;

    /// ESP32-S3 UART RX, driven by the modem's TXD (`BOARD_MODEM_RXD_PIN`).
    pub const UART_RX: Gpio = 4;
    /// ESP32-S3 UART TX, driving the modem's RXD (`BOARD_MODEM_TXD_PIN`).
    pub const UART_TX: Gpio = 5;
    /// Modem power key (`BOARD_MODEM_PWR_PIN`). Idle low; LILYGO's power-on
    /// sequence holds it high for 1 s (the modem's PWRKEY input is active low).
    pub const PWRKEY: Gpio = 41;
    /// Modem DTR, used for UART sleep control (`BOARD_MODEM_DTR_PIN`).
    pub const DTR: Gpio = 42;
    /// Modem ring indicator, a wake-up source (`BOARD_MODEM_RI_PIN`).
    /// GPIO3 is also an ESP32-S3 strapping pin (JTAG source select).
    pub const RI: Gpio = 3;
    /// AT-command UART baud rate used by LILYGO's reference firmware.
    pub const UART_BAUD: u32 = 115_200;
}

/// AXP2101 power-management IC on I2C.
pub mod pmu {
    use super::Gpio;

    /// I2C data.
    pub const SDA: Gpio = 15;
    /// I2C clock.
    pub const SCL: Gpio = 7;
    /// PMU interrupt output, active low (`PMU_INPUT_PIN`).
    pub const IRQ: Gpio = 6;
    /// 7-bit I2C address.
    pub const I2C_ADDR: u8 = axp2101::I2C_ADDR;
}

/// microSD card slot (1-bit SDMMC). Unused by the firmware; powered by
/// ALDO3, which is off by default.
pub mod sd_card {
    use super::Gpio;

    /// SDMMC command.
    pub const CMD: Gpio = 39;
    /// SDMMC clock.
    pub const CLK: Gpio = 38;
    /// SDMMC data 0.
    pub const DATA: Gpio = 40;
}

/// User button (the BOOT button): active low, external pull-up. GPIO0 is a
/// strapping pin; holding it low during reset enters the ROM bootloader.
pub const USER_BUTTON: Gpio = 0;

/// GPIOs that must never be assigned.
pub mod reserved {
    use core::ops::RangeInclusive;

    use super::Gpio;

    /// Wired to the octal PSRAM on N16R8 modules (LILYGO README note 12),
    /// although the module exposes them as pads.
    pub const OCTAL_PSRAM: RangeInclusive<Gpio> = 35..=37;
    /// In-package SPI flash/PSRAM bus (SPICS1, SPIHD, SPIWP, SPICS0, SPICLK,
    /// SPIQ, SPID, SPIIO4, SPIIO5); not routed to module pads.
    pub const MEMORY_BUS: RangeInclusive<Gpio> = 26..=34;
    /// Native USB D-/D+: USB-Serial-JTAG for flashing and the log console.
    pub const USB: RangeInclusive<Gpio> = 19..=20;
}

/// AXP2101 power domains. DC1 (ESP32-S3 core, 3.3 V) is deliberately absent:
/// [`ControllableRail`] cannot name it, so firmware cannot disable or retune it.
pub mod power {
    use super::{ControllableRail, Dc3VoltageMv, LdoVoltageMv};

    /// SIM7080G main supply.
    pub const MODEM_RAIL: ControllableRail = ControllableRail::Dc3;
    /// SIM7080G supply voltage (LILYGO: "please do not modify").
    pub const MODEM_VOLTAGE: Dc3VoltageMv = Dc3VoltageMv::SIM7080G_NOMINAL;
    /// UART level shifter between ESP32-S3 and SIM7080G. Must stay on.
    pub const LEVEL_SHIFTER_RAIL: ControllableRail = ControllableRail::Bldo1;
    /// Active GNSS antenna; required for GNSS fixes.
    pub const GNSS_ANTENNA_RAIL: ControllableRail = ControllableRail::Bldo2;
    /// Active GNSS antenna voltage.
    pub const GNSS_ANTENNA_VOLTAGE: LdoVoltageMv = LdoVoltageMv::GNSS_ANTENNA;
    /// microSD card supply; off by default.
    pub const SD_CARD_RAIL: ControllableRail = ControllableRail::Aldo3;

    /// Every controllable rail with its role on this board, for logging.
    pub const RAILS: [(&str, ControllableRail); 4] = [
        ("modem", MODEM_RAIL),
        ("level shifter", LEVEL_SHIFTER_RAIL),
        ("GNSS antenna", GNSS_ANTENNA_RAIL),
        ("microSD", SD_CARD_RAIL),
    ];
}

/// Every assigned signal with its GPIO, for logging and the checks below.
pub const SIGNALS: [(&str, Gpio); 12] = [
    ("modem UART RX", modem::UART_RX),
    ("modem UART TX", modem::UART_TX),
    ("modem PWRKEY", modem::PWRKEY),
    ("modem DTR", modem::DTR),
    ("modem RI", modem::RI),
    ("PMU I2C SDA", pmu::SDA),
    ("PMU I2C SCL", pmu::SCL),
    ("PMU IRQ", pmu::IRQ),
    ("SD CMD", sd_card::CMD),
    ("SD CLK", sd_card::CLK),
    ("SD DATA", sd_card::DATA),
    ("user button", USER_BUTTON),
];

// ---------------------------------------------------------------------------
// Compile-time sanity checks. Written with slice patterns and recursion
// because `const fn` cannot use iterators, and the firmware forbids indexing.
// ---------------------------------------------------------------------------

/// GPIOs that exist on the ESP32-S3: 0..=21 and 26..=48.
const fn is_esp32s3_gpio(pin: Gpio) -> bool {
    matches!(pin, 0..=21 | 26..=48)
}

const fn in_range(pin: Gpio, range: &RangeInclusive<Gpio>) -> bool {
    pin >= *range.start() && pin <= *range.end()
}

const fn is_reserved(pin: Gpio) -> bool {
    in_range(pin, &reserved::OCTAL_PSRAM)
        || in_range(pin, &reserved::MEMORY_BUS)
        || in_range(pin, &reserved::USB)
}

const fn contains(signals: &[(&str, Gpio)], pin: Gpio) -> bool {
    match signals {
        [] => false,
        [(_, first), rest @ ..] => *first == pin || contains(rest, pin),
    }
}

const fn all_unique(signals: &[(&str, Gpio)]) -> bool {
    match signals {
        [] => true,
        [(_, first), rest @ ..] => !contains(rest, *first) && all_unique(rest),
    }
}

const fn all_usable(signals: &[(&str, Gpio)]) -> bool {
    match signals {
        [] => true,
        [(_, pin), rest @ ..] => is_esp32s3_gpio(*pin) && !is_reserved(*pin) && all_usable(rest),
    }
}

const _: () = assert!(all_unique(&SIGNALS), "two signals share one GPIO");
const _: () = assert!(
    all_usable(&SIGNALS),
    "a signal uses a non-existent or reserved GPIO (flash/PSRAM bus, octal PSRAM, USB)"
);
const fn has_rail(rails: &[(&str, ControllableRail)], rail: ControllableRail) -> bool {
    match rails {
        [] => false,
        // Fieldless enum: comparing discriminants is the `const` equivalent of `==`.
        [(_, first), rest @ ..] => *first as u8 == rail as u8 || has_rail(rest, rail),
    }
}

const fn covers_all_rails(rails: &[(&str, ControllableRail)], all: &[ControllableRail]) -> bool {
    match all {
        [] => true,
        [rail, rest @ ..] => has_rail(rails, *rail) && covers_all_rails(rails, rest),
    }
}

const _: () = assert!(
    covers_all_rails(&power::RAILS, &ControllableRail::ALL),
    "power::RAILS must give every controllable rail a role"
);
const _: () = assert!(
    !power::LEVEL_SHIFTER_RAIL.may_disable(),
    "the modem UART level shifter rail must be protected"
);
const _: () = assert!(
    power::MODEM_VOLTAGE.millivolts() == 3000,
    "LILYGO specifies a 3.0 V SIM7080G supply"
);
