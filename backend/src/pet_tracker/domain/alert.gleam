//// Alerts raised when a device crosses a safe zone boundary.

import gleam/float
import gleam/json.{type Json}
import gleam/option.{type Option}
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}

pub type AlertType {
  ExitedSafeZone
  EnteredSafeZone
}

pub type Alert {
  Alert(
    id: Uuid,
    device_id: Uuid,
    /// `None` once the safe zone that raised the alert has been deleted.
    safe_zone_id: Option(Uuid),
    alert_type: AlertType,
    message: String,
    latitude: Float,
    longitude: Float,
    recorded_at: Timestamp,
    created_at: Timestamp,
  )
}

/// The value stored in the `alerts.alert_type` column.
pub fn type_to_string(alert_type: AlertType) -> String {
  case alert_type {
    ExitedSafeZone -> "exited_safe_zone"
    EnteredSafeZone -> "entered_safe_zone"
  }
}

pub fn type_from_string(value: String) -> Result(AlertType, Nil) {
  case value {
    "exited_safe_zone" -> Ok(ExitedSafeZone)
    "entered_safe_zone" -> Ok(EnteredSafeZone)
    _ -> Error(Nil)
  }
}

/// Build the human readable message stored with an alert.
pub fn message(
  alert_type: AlertType,
  device_name device_name: String,
  zone_name zone_name: String,
  distance_m distance_m: Float,
) -> String {
  let action = case alert_type {
    ExitedSafeZone -> " left safe zone '"
    EnteredSafeZone -> " entered safe zone '"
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
  ])
}
