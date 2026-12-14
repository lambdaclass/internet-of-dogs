//// Circular geofences ("safe zones") attached to a device.

import gleam/dynamic/decode.{type Decoder}
import gleam/float
import gleam/int
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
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

// Partial updates -------------------------------------------------------------

/// The fields `PATCH /api/v1/devices/:id/safe-zones/:zone_id` may change.
pub const editable_fields = [
  "name", "center_lat", "center_lng", "radius_m", "active",
]

/// Fields of the `SafeZone` JSON that a patch may echo back but never changes.
pub const read_only_fields = ["id", "device_id", "created_at"]

/// The raw body of a safe zone `PATCH` request. `fields` lists every key of
/// the JSON object, so unknown keys can be rejected.
pub type PatchRequest {
  PatchRequest(
    fields: List(String),
    name: Option(String),
    center_lat: Option(Float),
    center_lng: Option(Float),
    radius_m: Option(Float),
    active: Option(Bool),
  )
}

/// A validated partial update: `None` keeps the current value.
pub type SafeZonePatch {
  SafeZonePatch(
    name: Option(String),
    center_lat: Option(Float),
    center_lng: Option(Float),
    radius_m: Option(Float),
    active: Option(Bool),
  )
}

pub fn patch_decoder() -> Decoder(PatchRequest) {
  let number = validation.number_decoder()
  use fields <- decode.then(validation.object_keys())
  use name <- validation.present_field("name", decode.string)
  use center_lat <- validation.present_field("center_lat", number)
  use center_lng <- validation.present_field("center_lng", number)
  use radius_m <- validation.present_field("radius_m", number)
  use active <- validation.present_field("active", decode.bool)
  decode.success(PatchRequest(
    fields:,
    name:,
    center_lat:,
    center_lng:,
    radius_m:,
    active:,
  ))
}

/// Reject unknown keys and empty patches, and validate every present field
/// with the same rules as zone creation. Safe zones have no cross-field
/// rules, so a patch whose fields are valid always merges into a valid zone.
pub fn validate_patch(request: PatchRequest) -> Result(SafeZonePatch, String) {
  use _ <- result.try(validation.check_patch_fields(
    request.fields,
    editable: editable_fields,
    read_only: read_only_fields,
  ))
  use name <- result.try(
    optional(request.name, validation.non_empty(_, "name")),
  )
  use center_lat <- result.try(
    optional(request.center_lat, validation.latitude(_, "center_lat")),
  )
  use center_lng <- result.try(
    optional(request.center_lng, validation.longitude(_, "center_lng")),
  )
  use radius_m <- result.try(optional(request.radius_m, validate_radius))
  Ok(SafeZonePatch(
    name:,
    center_lat:,
    center_lng:,
    radius_m:,
    active: request.active,
  ))
}

fn optional(
  value: Option(a),
  validate: fn(a) -> Result(a, String),
) -> Result(Option(a), String) {
  case value {
    Some(value) -> validate(value) |> result.map(Some)
    None -> Ok(None)
  }
}

/// Merge a validated patch onto a stored zone.
pub fn apply_patch(zone: SafeZone, patch: SafeZonePatch) -> SafeZone {
  SafeZone(
    ..zone,
    name: option.unwrap(patch.name, zone.name),
    center_lat: option.unwrap(patch.center_lat, zone.center_lat),
    center_lng: option.unwrap(patch.center_lng, zone.center_lng),
    radius_m: option.unwrap(patch.radius_m, zone.radius_m),
    active: option.unwrap(patch.active, zone.active),
  )
}

/// Whether an update invalidates the stored inside/outside state of the
/// zone: it moved, was resized, or was switched on or off. The next point is
/// then treated like the first point after zone creation (state recorded,
/// no alert), instead of raising an alert for a boundary the pet never
/// crossed.
pub fn resets_state(before: SafeZone, after: SafeZone) -> Bool {
  before.center_lat != after.center_lat
  || before.center_lng != after.center_lng
  || before.radius_m != after.radius_m
  || before.active != after.active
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
