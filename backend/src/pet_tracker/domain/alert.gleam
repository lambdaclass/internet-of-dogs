//// Alerts raised when a device crosses a safe zone boundary or its battery
//// runs low.

import gleam/float
import gleam/json.{type Json}
import gleam/option.{type Option}
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}

pub type AlertType {
  ExitedSafeZone
  EnteredSafeZone
  /// The battery dropped into the low tier (see `pet_tracker/domain/battery`).
  LowBattery
  /// The battery dropped into the critical tier.
  CriticalBattery
}

pub type Alert {
  Alert(
    id: Uuid,
    device_id: Uuid,
    /// The safe zone that raised the alert. `None` for battery alerts, and
    /// once the safe zone that raised the alert has been deleted.
    safe_zone_id: Option(Uuid),
    alert_type: AlertType,
    message: String,
    latitude: Float,
    longitude: Float,
    recorded_at: Timestamp,
    created_at: Timestamp,
    /// When a user acknowledged the alert, if they did.
    acknowledged_at: Option(Timestamp),
  )
}

/// The value stored in the `alerts.alert_type` column.
pub fn type_to_string(alert_type: AlertType) -> String {
  case alert_type {
    ExitedSafeZone -> "exited_safe_zone"
    EnteredSafeZone -> "entered_safe_zone"
    LowBattery -> "low_battery"
    CriticalBattery -> "critical_battery"
  }
}

pub fn type_from_string(value: String) -> Result(AlertType, Nil) {
  case value {
    "exited_safe_zone" -> Ok(ExitedSafeZone)
    "entered_safe_zone" -> Ok(EnteredSafeZone)
    "low_battery" -> Ok(LowBattery)
    "critical_battery" -> Ok(CriticalBattery)
    _ -> Error(Nil)
  }
}

/// Build the human readable message stored with a safe zone alert: "entered"
/// for `EnteredSafeZone`, "left" otherwise. Battery alert messages are built
/// by `battery.alert_message`.
pub fn message(
  alert_type: AlertType,
  device_name device_name: String,
  zone_name zone_name: String,
  distance_m distance_m: Float,
) -> String {
  let action = case alert_type {
    EnteredSafeZone -> " entered safe zone '"
    _ -> " left safe zone '"
  }
  device_name
  <> action
  <> zone_name
  <> "' ("
  <> float.to_string(float.to_precision(distance_m, 1))
  <> " m from center)"
}

pub fn to_json(alert: Alert) -> Json {
  json.object([
    #("id", uuid.to_json(alert.id)),
    #("device_id", uuid.to_json(alert.device_id)),
    #("safe_zone_id", json.nullable(alert.safe_zone_id, uuid.to_json)),
    #("alert_type", json.string(type_to_string(alert.alert_type))),
    #("message", json.string(alert.message)),
    #("latitude", json.float(alert.latitude)),
    #("longitude", json.float(alert.longitude)),
    #("recorded_at", time.to_json(alert.recorded_at)),
    #("created_at", time.to_json(alert.created_at)),
    #("acknowledged_at", json.nullable(alert.acknowledged_at, time.to_json)),
  ])
}
