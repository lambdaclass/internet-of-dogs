//// GPS collars registered with the backend.

import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/battery.{type BatteryTier}
import pet_tracker/domain/device_config.{type DeviceConfig}
import pet_tracker/domain/sharing.{type MapVisibility}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

pub type Device {
  Device(
    id: Uuid,
    name: String,
    hardware_id: String,
    created_at: Timestamp,
    /// Whether the collar must authenticate its telemetry uploads. Devices
    /// registered before migration 003 have no token until one is rotated
    /// in. The token itself is never stored, only its SHA-256 digest.
    has_token: Bool,
    /// Battery tier as of the newest telemetry point that carried a reading.
    battery_tier: BatteryTier,
    config: DeviceConfig,
    /// The owning account. `None` only for devices registered before
    /// migration 004, which no owner can see.
    owner_id: Option(Uuid),
    /// Who else may see the device on the community map.
    map_visibility: MapVisibility,
    /// Whether the community map shows an approximate (~150 m) position
    /// instead of the exact one while the pet is not lost.
    approximate_location: Bool,
    /// Whether the owner reported the pet lost (`POST .../lost`). The
    /// report stops counting at `lost_expires_at`, even while this is still
    /// `True`.
    is_lost: Bool,
    /// When the current lost report started; `None` while not lost.
    lost_since: Option(Timestamp),
    /// When the current lost report expires; `None` while not lost.
    lost_expires_at: Option(Timestamp),
  )
}

/// The raw body of a `POST /api/v1/devices` request, before validation.
pub type DeviceRequest {
  DeviceRequest(
    name: String,
    hardware_id: String,
    map_visibility: Option(String),
    approximate_location: Option(Bool),
  )
}

/// A validated device registration with trimmed, non-empty fields.
pub type NewDevice {
  NewDevice(
    name: String,
    hardware_id: String,
    map_visibility: MapVisibility,
    approximate_location: Bool,
  )
}

/// `map_visibility` and `approximate_location` are optional; when present
/// they must have the right type (`null` is rejected).
pub fn request_decoder() -> Decoder(DeviceRequest) {
  use name <- decode.field("name", decode.string)
  use hardware_id <- decode.field("hardware_id", decode.string)
  use map_visibility <- validation.present_field(
    "map_visibility",
    decode.string,
  )
  use approximate_location <- validation.present_field(
    "approximate_location",
    decode.bool,
  )
  decode.success(DeviceRequest(
    name:,
    hardware_id:,
    map_visibility:,
    approximate_location:,
  ))
}

/// New devices appear on the community map only while reported lost
/// (`lost_only`), at an approximate position when they do appear without
/// being lost, unless the request says otherwise.
pub fn validate(request: DeviceRequest) -> Result(NewDevice, String) {
  use name <- result.try(validation.non_empty(request.name, "name"))
  use hardware_id <- result.try(validation.non_empty(
    request.hardware_id,
    "hardware_id",
  ))
  use map_visibility <- result.try(sharing.parse_optional(
    request.map_visibility,
  ))
  Ok(NewDevice(
    name:,
    hardware_id:,
    map_visibility: option.unwrap(map_visibility, sharing.LostOnly),
    approximate_location: option.unwrap(request.approximate_location, True),
  ))
}

/// The public fields of a device. Never includes the collar token or its
/// digest, so the result is safe to send over REST and WebSockets to the
/// device's owner. Other owners only ever see a `CommunityPet`.
pub fn to_json_fields(device: Device) -> List(#(String, Json)) {
  [
    #("id", uuid.to_json(device.id)),
    #("name", json.string(device.name)),
    #("hardware_id", json.string(device.hardware_id)),
    #("created_at", time.to_json(device.created_at)),
    #("has_token", json.bool(device.has_token)),
    #("battery_tier", battery.tier_to_json(device.battery_tier)),
    #("config", device_config.to_json(device.config)),
    #("map_visibility", sharing.visibility_to_json(device.map_visibility)),
    #("approximate_location", json.bool(device.approximate_location)),
    #("is_lost", json.bool(device.is_lost)),
    #("lost_since", json.nullable(device.lost_since, time.to_json)),
    #("lost_expires_at", json.nullable(device.lost_expires_at, time.to_json)),
  ]
}

pub fn to_json(device: Device) -> Json {
  json.object(to_json_fields(device))
}

/// The `POST /api/v1/devices` response: the device plus its freshly
/// generated collar token. This is the only response that carries a token.
pub fn with_token_to_json(device: Device, device_token: String) -> Json {
  json.object([
    #("device_token", json.string(device_token)),
    ..to_json_fields(device)
  ])
}

// Lost reports ------------------------------------------------------------------

/// How long a lost report lasts unless the request says otherwise.
pub const default_lost_ttl_hours = 24

pub const max_lost_ttl_hours = 168

/// The fields `POST /api/v1/devices/:id/lost` accepts.
pub const lost_request_fields = ["ttl_hours"]

/// The raw body of `POST /api/v1/devices/:id/lost`. `fields` lists every
/// key of the JSON object, so unknown keys can be rejected.
pub type LostRequest {
  LostRequest(fields: List(String), ttl_hours: Option(Int))
}

/// An empty body means "use the defaults".
pub const empty_lost_request = LostRequest(fields: [], ttl_hours: None)

/// `ttl_hours` is optional; when present it must be an integer.
pub fn lost_request_decoder() -> Decoder(LostRequest) {
  use fields <- decode.then(validation.object_keys())
  use ttl_hours <- validation.present_field("ttl_hours", decode.int)
  decode.success(LostRequest(fields:, ttl_hours:))
}

/// The validated report duration in hours: `default_lost_ttl_hours` unless
/// the request sets 1 to `max_lost_ttl_hours`. Unknown keys are rejected.
pub fn validate_lost_request(request: LostRequest) -> Result(Int, String) {
  case
    list.find(request.fields, fn(field) {
      !list.contains(lost_request_fields, field)
    })
  {
    Ok(field) -> Error("Unknown field: " <> field <> " (allowed: ttl_hours)")
    Error(Nil) ->
      case request.ttl_hours {
        None -> Ok(default_lost_ttl_hours)
        Some(hours) ->
          validation.int_in_range(hours, "ttl_hours", 1, max_lost_ttl_hours)
      }
  }
}
