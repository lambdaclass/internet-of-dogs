//! Tracking modes, battery protection, and the actions of one wake cycle.

use crate::battery::BatteryTier;

/// User-selected tracking mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrackingMode {
    /// Duty-cycled tracking: periodic hot fixes and batched uploads.
    #[default]
    Normal,
    /// Lost-pet mode: fix and report as often as the hardware allows.
    Live,
    /// Maximum battery life: sparse fixes and infrequent uploads.
    Eco,
}

/// Applies battery protection on top of the user-selected mode.
///
/// - [`BatteryTier::Critical`] forces [`TrackingMode::Eco`], whatever was requested.
/// - [`BatteryTier::Low`] downgrades [`TrackingMode::Live`] to
///   [`TrackingMode::Normal`]; live tracking keeps the modem awake almost
///   continuously.
/// - [`BatteryTier::Normal`] honours the request.
///
/// Protection only ever lowers the energy budget: the result is never more
/// power-hungry than `requested`.
#[must_use]
pub const fn effective_mode(requested: TrackingMode, tier: BatteryTier) -> TrackingMode {
    match (tier, requested) {
        (BatteryTier::Critical, _) => TrackingMode::Eco,
        (BatteryTier::Low, TrackingMode::Live) => TrackingMode::Normal,
        (BatteryTier::Low | BatteryTier::Normal, mode) => mode,
    }
}

/// One step of the collar's wake cycle.
///
/// The scheduler decides the sequence of actions; the board executes them
/// through the [`crate::ports`] traits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CycleAction {
    /// Power the GNSS engine and acquire a position fix.
    AcquireFix,
    /// Attach to the cellular network and upload queued telemetry.
    UploadBatch,
    /// Deep-sleep for the given number of seconds.
    Sleep {
        /// Sleep duration in seconds.
        seconds: u32,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [TrackingMode; 3] = [TrackingMode::Normal, TrackingMode::Live, TrackingMode::Eco];
    const TIERS: [BatteryTier; 3] = [BatteryTier::Normal, BatteryTier::Low, BatteryTier::Critical];

    /// Relative energy cost of a mode; higher is hungrier.
    fn cost(mode: TrackingMode) -> u8 {
        match mode {
            TrackingMode::Eco => 0,
            TrackingMode::Normal => 1,
            TrackingMode::Live => 2,
        }
    }

    #[test]
    fn default_mode_is_normal() {
        assert_eq!(TrackingMode::default(), TrackingMode::Normal);
    }

    #[test]
    fn healthy_battery_honours_request() {
        for mode in MODES {
            assert_eq!(effective_mode(mode, BatteryTier::Normal), mode);
        }
    }

    #[test]
    fn low_battery_disables_live_tracking() {
        assert_eq!(
            effective_mode(TrackingMode::Live, BatteryTier::Low),
            TrackingMode::Normal
        );
        assert_eq!(
            effective_mode(TrackingMode::Normal, BatteryTier::Low),
            TrackingMode::Normal
        );
        assert_eq!(
            effective_mode(TrackingMode::Eco, BatteryTier::Low),
            TrackingMode::Eco
        );
    }

    #[test]
    fn critical_battery_forces_eco() {
        for mode in MODES {
            assert_eq!(
                effective_mode(mode, BatteryTier::Critical),
                TrackingMode::Eco
            );
        }
    }

    #[test]
    fn protection_never_raises_energy_budget() {
        for mode in MODES {
            for tier in TIERS {
                assert!(cost(effective_mode(mode, tier)) <= cost(mode));
            }
        }
    }
}
