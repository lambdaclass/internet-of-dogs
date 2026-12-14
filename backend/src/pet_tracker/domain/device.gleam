//// GPS collars registered with the backend.

import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

pub type Device {
  Device(id: Uuid, name: String, hardware_id: String, created_at: Timestamp)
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

pub fn to_json(device: Device) -> Json {
  json.object([
    #("id", uuid.to_json(device.id)),
    #("name", json.string(device.name)),
    #("hardware_id", json.string(device.hardware_id)),
    #("created_at", time.to_json(device.created_at)),
  ])
}
