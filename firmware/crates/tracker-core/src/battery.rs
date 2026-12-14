//! Battery state of charge and the power-saving tier derived from it.

use core::fmt;

/// At or below this state of charge (while not charging) the battery is
/// [`BatteryTier::Low`].
pub const LOW_BATTERY_PCT: u8 = 20;

/// At or below this state of charge (while not charging) the battery is
/// [`BatteryTier::Critical`].
pub const CRITICAL_BATTERY_PCT: u8 = 10;

const _: () = assert!(CRITICAL_BATTERY_PCT < LOW_BATTERY_PCT);
const _: () = assert!(LOW_BATTERY_PCT <= 100);

/// Battery state of charge in percent, guaranteed to be within `0..=100`.
///
/// Mirrors the backend `battery_pct` column (`SMALLINT`, `0..=100`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BatteryPercent(u8);

impl BatteryPercent {
    /// Fully discharged.
    pub const EMPTY: Self = Self(0);
    /// Fully charged.
    pub const FULL: Self = Self(100);

    /// Validates a raw percentage. Returns `None` when `value > 100`.
    #[must_use]
    pub const fn new(value: u8) -> Option<Self> {
        if value <= 100 {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Clamps `value` into `0..=100`, for fuel gauges that may over-report
    /// briefly at the top of charge.
    #[must_use]
    pub const fn saturating(value: u8) -> Self {
        if value > 100 { Self::FULL } else { Self(value) }
    }

    /// The percentage as a plain integer.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl fmt::Display for BatteryPercent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0)
    }
}

/// Power-saving tier that the scheduler applies on top of the user-selected
/// tracking mode (see [`crate::cycle::effective_mode`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BatteryTier {
    /// Enough charge (or external power) for the requested mode.
    Normal,
    /// Conserve energy: no live tracking.
    Low,
    /// Survival: report as rarely as possible to keep the pet findable.
    Critical,
}

/// Classifies the battery into a power-saving tier.
///
/// While charging, the collar runs on external power and never throttles.
/// Otherwise the thresholds are inclusive: exactly [`LOW_BATTERY_PCT`] is
/// already `Low`, exactly [`CRITICAL_BATTERY_PCT`] is already `Critical`.
#[must_use]
pub const fn classify_battery_tier(level: BatteryPercent, charging: bool) -> BatteryTier {
    if charging {
        BatteryTier::Normal
    } else if level.0 <= CRITICAL_BATTERY_PCT {
        BatteryTier::Critical
    } else if level.0 <= LOW_BATTERY_PCT {
        BatteryTier::Low
    } else {
        BatteryTier::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pct(value: u8) -> BatteryPercent {
        BatteryPercent::new(value).unwrap()
    }

    #[test]
    fn percent_rejects_values_above_100() {
        assert_eq!(BatteryPercent::new(100), Some(BatteryPercent::FULL));
        assert_eq!(BatteryPercent::new(0), Some(BatteryPercent::EMPTY));
        assert_eq!(BatteryPercent::new(101), None);
        assert_eq!(BatteryPercent::new(u8::MAX), None);
    }

    #[test]
    fn percent_saturates_at_full() {
        assert_eq!(BatteryPercent::saturating(42).get(), 42);
        assert_eq!(BatteryPercent::saturating(101), BatteryPercent::FULL);
        assert_eq!(BatteryPercent::saturating(u8::MAX), BatteryPercent::FULL);
    }

    #[test]
    fn tier_boundaries_are_inclusive() {
        assert_eq!(classify_battery_tier(pct(100), false), BatteryTier::Normal);
        assert_eq!(classify_battery_tier(pct(21), false), BatteryTier::Normal);
        assert_eq!(classify_battery_tier(pct(20), false), BatteryTier::Low);
        assert_eq!(classify_battery_tier(pct(11), false), BatteryTier::Low);
        assert_eq!(classify_battery_tier(pct(10), false), BatteryTier::Critical);
        assert_eq!(classify_battery_tier(pct(0), false), BatteryTier::Critical);
    }

    #[test]
    fn charging_never_throttles() {
        for value in 0..=100 {
            assert_eq!(classify_battery_tier(pct(value), true), BatteryTier::Normal);
        }
    }

    #[test]
    fn tier_is_monotonic_in_charge_level() {
        let rank = |tier| match tier {
            BatteryTier::Critical => 0,
            BatteryTier::Low => 1,
            BatteryTier::Normal => 2,
        };
        for value in 0..100 {
            let lower = rank(classify_battery_tier(pct(value), false));
            let higher = rank(classify_battery_tier(pct(value + 1), false));
            assert!(
                lower <= higher,
                "tier regressed between {value}% and {}%",
                value + 1
            );
        }
    }
}
