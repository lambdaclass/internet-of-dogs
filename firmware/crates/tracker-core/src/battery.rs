//! Battery state of charge and the power-saving tier derived from it.

use core::fmt;

/// At or below this state of charge (while not charging) the battery is
/// [`BatteryTier::Low`].
pub const LOW_BATTERY_PCT: u8 = 20;

/// At or below this state of charge (while not charging) the battery is
/// [`BatteryTier::Critical`].
pub const CRITICAL_BATTERY_PCT: u8 = 10;

/// A [`BatteryTier::Low`] battery (not charging) returns to
/// [`BatteryTier::Normal`] only at or above this state of charge.
pub const LOW_EXIT_PCT: u8 = 25;

/// A [`BatteryTier::Critical`] battery (not charging) returns to
/// [`BatteryTier::Low`] only at or above this state of charge.
pub const CRITICAL_EXIT_PCT: u8 = 15;

const _: () = assert!(CRITICAL_BATTERY_PCT < LOW_BATTERY_PCT);
const _: () = assert!(LOW_BATTERY_PCT <= 100);
// Hysteresis bands: every exit threshold lies strictly above its entry
// threshold, and the Critical exit never skips past the Low entry.
const _: () = assert!(CRITICAL_BATTERY_PCT < CRITICAL_EXIT_PCT);
const _: () = assert!(CRITICAL_EXIT_PCT <= LOW_BATTERY_PCT);
const _: () = assert!(LOW_BATTERY_PCT < LOW_EXIT_PCT);
const _: () = assert!(LOW_EXIT_PCT <= 100);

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

impl BatteryTier {
    /// Every tier, from the fullest battery to the emptiest.
    pub const ALL: [Self; 3] = [Self::Normal, Self::Low, Self::Critical];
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

/// Classifies the battery like [`classify_battery_tier`], with hysteresis
/// against the tier chosen on the previous wake.
///
/// Fuel-gauge readings jitter by a few percent (load, temperature), so a
/// battery sitting near a threshold would otherwise flip tiers, and with them
/// the duty cycle, on every wake. The rule:
///
/// - Charging: always [`BatteryTier::Normal`].
/// - Getting worse is immediate and uses the entry thresholds
///   ([`LOW_BATTERY_PCT`], [`CRITICAL_BATTERY_PCT`]).
/// - Getting better requires crossing the exit thresholds:
///   `Critical -> Low` at `>=` [`CRITICAL_EXIT_PCT`],
///   `Low | Critical -> Normal` at `>=` [`LOW_EXIT_PCT`].
#[must_use]
pub const fn classify_battery_tier_with_hysteresis(
    level: BatteryPercent,
    charging: bool,
    previous: BatteryTier,
) -> BatteryTier {
    if charging {
        return BatteryTier::Normal;
    }
    let entry = classify_battery_tier(level, false);
    match previous {
        BatteryTier::Normal => entry,
        BatteryTier::Low => {
            if level.0 <= CRITICAL_BATTERY_PCT {
                BatteryTier::Critical
            } else if level.0 >= LOW_EXIT_PCT {
                BatteryTier::Normal
            } else {
                BatteryTier::Low
            }
        }
        BatteryTier::Critical => {
            if level.0 >= LOW_EXIT_PCT {
                BatteryTier::Normal
            } else if level.0 >= CRITICAL_EXIT_PCT {
                BatteryTier::Low
            } else {
                BatteryTier::Critical
            }
        }
    }
}

/// One battery reading from the power-management IC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BatterySnapshot {
    /// State of charge.
    pub level: BatteryPercent,
    /// `true` while external power is charging the battery.
    pub charging: bool,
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

    fn hysteresis(level: u8, previous: BatteryTier) -> BatteryTier {
        classify_battery_tier_with_hysteresis(pct(level), false, previous)
    }

    #[test]
    fn hysteresis_from_normal_matches_plain_classification() {
        for value in 0..=100 {
            assert_eq!(
                hysteresis(value, BatteryTier::Normal),
                classify_battery_tier(pct(value), false),
                "at {value}%"
            );
        }
    }

    #[test]
    fn hysteresis_exit_thresholds() {
        // Low -> Normal only at LOW_EXIT_PCT.
        assert_eq!(hysteresis(24, BatteryTier::Low), BatteryTier::Low);
        assert_eq!(hysteresis(25, BatteryTier::Low), BatteryTier::Normal);
        // Low -> Critical still immediate.
        assert_eq!(hysteresis(11, BatteryTier::Low), BatteryTier::Low);
        assert_eq!(hysteresis(10, BatteryTier::Low), BatteryTier::Critical);
        // Critical -> Low at CRITICAL_EXIT_PCT, Critical -> Normal at LOW_EXIT_PCT.
        assert_eq!(hysteresis(14, BatteryTier::Critical), BatteryTier::Critical);
        assert_eq!(hysteresis(15, BatteryTier::Critical), BatteryTier::Low);
        assert_eq!(hysteresis(24, BatteryTier::Critical), BatteryTier::Low);
        assert_eq!(hysteresis(25, BatteryTier::Critical), BatteryTier::Normal);
    }

    #[test]
    fn hysteresis_charging_always_normal() {
        for previous in BatteryTier::ALL {
            for value in 0..=100 {
                assert_eq!(
                    classify_battery_tier_with_hysteresis(pct(value), true, previous),
                    BatteryTier::Normal
                );
            }
        }
    }

    #[test]
    fn hysteresis_suppresses_chatter_around_thresholds() {
        // A gauge wobbling between 19 % and 22 % used to flip Normal/Low each wake.
        let mut tier = BatteryTier::Normal;
        let mut changes = 0;
        for level in [22, 19, 22, 19, 22, 21, 20, 22, 19, 23] {
            let next = hysteresis(level, tier);
            if next != tier {
                changes += 1;
            }
            tier = next;
        }
        assert_eq!(
            changes, 1,
            "only the first drop below 20 % changes the tier"
        );
        assert_eq!(tier, BatteryTier::Low);

        // Same around the Critical threshold (9 % .. 13 %).
        let mut tier = BatteryTier::Low;
        let mut changes = 0;
        for level in [12, 9, 13, 9, 12, 10, 14] {
            let next = hysteresis(level, tier);
            if next != tier {
                changes += 1;
            }
            tier = next;
        }
        assert_eq!(changes, 1);
        assert_eq!(tier, BatteryTier::Critical);
    }
}
