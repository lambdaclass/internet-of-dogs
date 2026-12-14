//// Circular geofences ("safe zones") attached to a device.

import gleam/dynamic/decode.{type Decoder}
import gleam/float
import gleam/int
import gleam/json.{type Json}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

/// Upper bound for a safe zone radius. Larger circles are almost certainly a
/// client bug (e.g. kilometres sent as metres) rather than a real pet yard.
pub const max_radius_m = 100_000.0

pub type SafeZone {
  SafeZone(
    id: Uuid,
    device_id: Uuid,
    name: String,
    center_lat: Float,
    center_lng: Float,
    radius_m: Float,
    active: Bool,
    created_at: Timestamp,
  )
}

/// The raw body of a `POST /api/v1/devices/:id/safe-zones` request.
pub type SafeZoneRequest {
  SafeZoneRequest(
    name: String,
    center_lat: Float,
    center_lng: Float,
    radius_m: Float,
  )
}

/// A validated safe zone definition.
pub type NewSafeZone {
  NewSafeZone(
    name: String,
    center_lat: Float,
    center_lng: Float,
    radius_m: Float,
  )
}

pub fn request_decoder() -> Decoder(SafeZoneRequest) {
  use name <- decode.field("name", decode.string)
  use center_lat <- decode.field("center_lat", validation.number_decoder())
  use center_lng <- decode.field("center_lng", validation.number_decoder())
  use radius_m <- decode.field("radius_m", validation.number_decoder())
  decode.success(SafeZoneRequest(name:, center_lat:, center_lng:, radius_m:))
}

pub fn validate(request: SafeZoneRequest) -> Result(NewSafeZone, String) {
  use name <- result.try(validation.non_empty(request.name, "name"))
  use center_lat <- result.try(validation.latitude(
    request.center_lat,
    "center_lat",
  ))
  use center_lng <- result.try(validation.longitude(
    request.center_lng,
    "center_lng",
  ))
  use radius_m <- result.try(validate_radius(request.radius_m))
  Ok(NewSafeZone(name:, center_lat:, center_lng:, radius_m:))
}

fn validate_radius(radius_m: Float) -> Result(Float, String) {
  case radius_m >. 0.0 && radius_m <=. max_radius_m {
    True -> Ok(radius_m)
    False ->
      Error(
        "radius_m must be greater than 0 and at most "
        <> int.to_string(float.round(max_radius_m)),
      )
  }
}

pub fn to_json(zone: SafeZone) -> Json {
  json.object([
    #("id", uuid.to_json(zone.id)),
    #("device_id", uuid.to_json(zone.device_id)),
    #("name", json.string(zone.name)),
    #("center_lat", json.float(zone.center_lat)),
    #("center_lng", json.float(zone.center_lng)),
    #("radius_m", json.float(zone.radius_m)),
    #("active", json.bool(zone.active)),
    #("created_at", time.to_json(zone.created_at)),
  ])
}
