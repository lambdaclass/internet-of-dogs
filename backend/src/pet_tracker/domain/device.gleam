//// GPS collars registered with the backend.

import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/battery.{type BatteryTier}
import pet_tracker/domain/device_config.{type DeviceConfig}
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
  )
}

/// The raw body of a `POST /api/v1/devices` request, before validation.
pub type DeviceRequest {
  DeviceRequest(name: String, hardware_id: String)
}

/// A validated device registration with trimmed, non-empty fields.
pub type NewDevice {
  NewDevice(name: String, hardware_id: String)
}

pub fn request_decoder() -> Decoder(DeviceRequest) {
  use name <- decode.field("name", decode.string)
  use hardware_id <- decode.field("hardware_id", decode.string)
  decode.success(DeviceRequest(name:, hardware_id:))
}

pub fn validate(request: DeviceRequest) -> Result(NewDevice, String) {
  use name <- result.try(validation.non_empty(request.name, "name"))
  use hardware_id <- result.try(validation.non_empty(
    request.hardware_id,
    "hardware_id",
  ))
  Ok(NewDevice(name:, hardware_id:))
}

/// The public fields of a device. Never includes the collar token or its
/// digest, so the result is safe to send over REST and WebSockets.
pub fn to_json_fields(device: Device) -> List(#(String, Json)) {
  [
    #("id", uuid.to_json(device.id)),
    #("name", json.string(device.name)),
    #("hardware_id", json.string(device.hardware_id)),
    #("created_at", time.to_json(device.created_at)),
    #("has_token", json.bool(device.has_token)),
    #("battery_tier", battery.tier_to_json(device.battery_tier)),
    #("config", device_config.to_json(device.config)),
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
