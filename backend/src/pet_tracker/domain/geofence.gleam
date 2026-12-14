//// Pure geofence state machine.
////
//// The database tells us whether a telemetry point is inside a safe zone; this
//// module decides how that observation changes the stored per-zone state and
//// whether it should raise an alert.

import gleam/float
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/order
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/alert.{type AlertType}
import pet_tracker/domain/uuid.{type Uuid}

/// The last known position of a device relative to one safe zone.
pub type ZoneState {
  ZoneState(is_inside: Bool, updated_at: Timestamp)
}

/// What to do with the stored zone state after a new observation.
pub type Decision {
  /// First observation for this device and zone: store it, raise no alert.
  RecordInitial
  /// The observation is at least as recent as the stored state: overwrite the
  /// state and raise the given alert if the device crossed the boundary.
  Advance(alert: Option(AlertType))
  /// The observation is older than the stored state (late, out-of-order
  /// delivery): keep the stored state and raise no alert.
  IgnoreStale
}

/// Inside/outside status of a single telemetry point for one safe zone.
pub type ZoneStatus {
  ZoneStatus(safe_zone_id: Uuid, name: String, inside: Bool, distance_m: Float)
}

pub fn decide(
  prior prior: Option(ZoneState),
  is_inside is_inside: Bool,
  recorded_at recorded_at: Timestamp,
) -> Decision {
  case prior {
    None -> RecordInitial
    Some(state) ->
      case timestamp.compare(recorded_at, state.updated_at) {
        order.Lt -> IgnoreStale
        order.Eq | order.Gt -> Advance(transition(state.is_inside, is_inside))
      }
  }
}

fn transition(was_inside: Bool, is_inside: Bool) -> Option(AlertType) {
  case was_inside, is_inside {
    True, False -> Some(alert.ExitedSafeZone)
    False, True -> Some(alert.EnteredSafeZone)
    True, True | False, False -> None
  }
}

pub fn status_to_json(status: ZoneStatus) -> Json {
  json.object([
    #("safe_zone_id", uuid.to_json(status.safe_zone_id)),
    #("name", json.string(status.name)),
    #("inside", json.bool(status.inside)),
    #("distance_m", json.float(float.to_precision(status.distance_m, 2))),
  ])
}
