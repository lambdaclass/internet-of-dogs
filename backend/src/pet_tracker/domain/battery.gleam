//// Battery power-saving tiers and the low/critical battery alerts derived
//// from them.
////
//// The tier rule mirrors `classify_battery_tier_with_hysteresis` in
//// `firmware/crates/tracker-core/src/battery.rs`, so the dashboard shows the
//// same tier the collar applies to its duty cycle. Fuel-gauge readings jitter
//// by a few percent; the hysteresis band keeps a battery sitting near a
//// threshold from flipping tiers (and raising an alert) on every report.
////
//// The telemetry payload carries no charging flag, so the firmware's
//// "charging is always Normal" rule cannot be applied here: a charging collar
//// leaves the low tiers once its reported charge crosses the exit threshold.

import gleam/int
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/order
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/alert.{type AlertType}

/// At or below this state of charge the battery is `Low`.
pub const low_battery_pct = 20

/// At or below this state of charge the battery is `Critical`.
pub const critical_battery_pct = 10

/// A `Low` or `Critical` battery returns to `Normal` only at or above this
/// state of charge.
pub const low_exit_pct = 25

/// A `Critical` battery returns to `Low` only at or above this state of
/// charge.
pub const critical_exit_pct = 15

pub type BatteryTier {
  /// Enough charge for the requested tracking mode.
  Normal
  /// Conserve energy: the collar disables live tracking.
  Low
  /// Survival: the collar reports as rarely as possible.
  Critical
}

/// What to do with the stored tier after a new telemetry point.
pub type Decision {
  /// The point carries no battery reading, or is older than the stored tier
  /// (late, out-of-order delivery): keep the stored tier and raise no alert.
  Keep
  /// Store `tier` as of the point's `recorded_at`. `alert` is set only when
  /// the battery got worse (entered `Low` or `Critical`); staying in a tier
  /// or recovering raises nothing.
  Advance(tier: BatteryTier, alert: Option(AlertType))
}

/// The tier for `battery_pct` given the previous tier.
///
/// Getting worse is immediate and uses the entry thresholds; getting better
/// requires crossing the exit thresholds (`Critical -> Low` at
/// `critical_exit_pct`, `Low | Critical -> Normal` at `low_exit_pct`).
pub fn next_tier(previous: BatteryTier, battery_pct: Int) -> BatteryTier {
  case previous {
    Normal ->
      case battery_pct {
        pct if pct <= critical_battery_pct -> Critical
        pct if pct <= low_battery_pct -> Low
        _ -> Normal
      }
    Low ->
      case battery_pct {
        pct if pct <= critical_battery_pct -> Critical
        pct if pct >= low_exit_pct -> Normal
        _ -> Low
      }
    Critical ->
      case battery_pct {
        pct if pct >= low_exit_pct -> Normal
        pct if pct >= critical_exit_pct -> Low
        _ -> Critical
      }
  }
}

/// Decide how a telemetry point changes the stored battery tier.
///
/// `prior_updated_at` is the `recorded_at` of the point that last set the
/// tier, or `None` if no point has. A point recorded at the same instant
/// still counts as current.
pub fn decide(
  prior_tier prior_tier: BatteryTier,
  prior_updated_at prior_updated_at: Option(Timestamp),
  battery_pct battery_pct: Option(Int),
  recorded_at recorded_at: Timestamp,
) -> Decision {
  let is_stale = case prior_updated_at {
    Some(updated_at) -> timestamp.compare(recorded_at, updated_at) == order.Lt
    None -> False
  }
  case battery_pct, is_stale {
    None, _ | _, True -> Keep
    Some(pct), False -> {
      let tier = next_tier(prior_tier, pct)
      Advance(tier:, alert: alert_for(prior_tier, tier))
    }
  }
}

fn alert_for(previous: BatteryTier, next: BatteryTier) -> Option(AlertType) {
  case previous, next {
    Normal, Low -> Some(alert.LowBattery)
    Normal, Critical | Low, Critical -> Some(alert.CriticalBattery)
    _, _ -> None
  }
}

/// The message stored with a battery alert, e.g.
/// `Luna battery is low (19%)`.
pub fn alert_message(
  tier: BatteryTier,
  device_name device_name: String,
  battery_pct battery_pct: Int,
) -> String {
  device_name
  <> " battery is "
  <> tier_to_string(tier)
  <> " ("
  <> int.to_string(battery_pct)
  <> "%)"
}

/// The value stored in `devices.battery_tier` and sent over the API.
pub fn tier_to_string(tier: BatteryTier) -> String {
  case tier {
    Normal -> "normal"
    Low -> "low"
    Critical -> "critical"
  }
}

pub fn tier_from_string(value: String) -> Result(BatteryTier, Nil) {
  case value {
    "normal" -> Ok(Normal)
    "low" -> Ok(Low)
    "critical" -> Ok(Critical)
    _ -> Error(Nil)
  }
}

pub fn tier_to_json(tier: BatteryTier) -> Json {
  json.string(tier_to_string(tier))
}
