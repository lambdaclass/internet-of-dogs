//! Battery and charger status decoded from AXP2101 status registers.

/// Charger direction reported in `STATUS2[7:5]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChargeState {
    /// `000`: neither charging nor discharging.
    Standby,
    /// `001`: charging.
    Charging,
    /// `010`: discharging (running on battery).
    Discharging,
    /// Any other (reserved) value of the 3-bit field.
    Unknown(u8),
}

impl ChargeState {
    /// Decodes `STATUS2[7:5]`.
    #[must_use]
    pub const fn from_status2(status2: u8) -> Self {
        match status2 >> 5 {
            0b000 => Self::Standby,
            0b001 => Self::Charging,
            0b010 => Self::Discharging,
            other => Self::Unknown(other),
        }
    }
}

/// One snapshot of battery and charger state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BatteryStatus {
    /// A battery is connected (`STATUS1` bit 3).
    pub battery_present: bool,
    /// USB/VBUS input is present and good (`STATUS1` bit 5).
    pub vbus_good: bool,
    /// Charger direction.
    pub charge_state: ChargeState,
    /// Fuel-gauge state of charge. `None` without a battery or when the gauge
    /// reports an impossible value (> 100).
    pub percent: Option<u8>,
}

impl BatteryStatus {
    /// Decodes `STATUS1`, `STATUS2` and the fuel-gauge percentage register.
    #[must_use]
    pub const fn decode(status1: u8, status2: u8, percent: u8) -> Self {
        let battery_present = status1 & (1 << 3) != 0;
        Self {
            battery_present,
            vbus_good: status1 & (1 << 5) != 0,
            charge_state: ChargeState::from_status2(status2),
            percent: if battery_present && percent <= 100 {
                Some(percent)
            } else {
                None
            },
        }
    }

    /// Whether the battery is currently being charged.
    #[must_use]
    pub const fn is_charging(&self) -> bool {
        matches!(self.charge_state, ChargeState::Charging)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_charging_on_usb() {
        let status = BatteryStatus::decode(0b0010_1000, 0b0010_0000, 76);
        assert!(status.battery_present);
        assert!(status.vbus_good);
        assert!(status.is_charging());
        assert_eq!(status.percent, Some(76));
    }

    #[test]
    fn decodes_discharging_on_battery() {
        let status = BatteryStatus::decode(0b0000_1000, 0b0100_0000, 41);
        assert!(!status.vbus_good);
        assert_eq!(status.charge_state, ChargeState::Discharging);
        assert!(!status.is_charging());
        assert_eq!(status.percent, Some(41));
    }

    #[test]
    fn no_battery_means_no_percentage() {
        let status = BatteryStatus::decode(0b0010_0000, 0, 100);
        assert!(!status.battery_present);
        assert_eq!(status.percent, None);
        assert_eq!(status.charge_state, ChargeState::Standby);
    }

    #[test]
    fn impossible_gauge_readings_are_dropped() {
        assert_eq!(BatteryStatus::decode(0b1000, 0, 101).percent, None);
        assert_eq!(BatteryStatus::decode(0b1000, 0, 0xFF).percent, None);
    }

    #[test]
    fn reserved_charge_states_are_preserved() {
        assert_eq!(
            ChargeState::from_status2(0b1110_0000),
            ChargeState::Unknown(0b111)
        );
        // Low bits of STATUS2 do not leak into the direction field.
        assert_eq!(ChargeState::from_status2(0b0001_1111), ChargeState::Standby);
    }
}
