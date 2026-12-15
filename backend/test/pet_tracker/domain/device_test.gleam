import gleam/dict
import gleam/dynamic/decode
import gleam/json
import gleam/option.{None, Some}
import gleam/result
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/battery
import pet_tracker/domain/device.{Device, DeviceRequest, NewDevice}
import pet_tracker/domain/device_config.{DeviceConfig}
import pet_tracker/domain/sharing
import pet_tracker/domain/uuid

pub fn request_decoder_test() {
  let body =
    json.object([
      #("name", json.string("Luna")),
      #("hardware_id", json.string("collar-001")),
    ])
    |> json.to_string
  assert json.parse(body, device.request_decoder())
    == Ok(DeviceRequest(
      name: "Luna",
      hardware_id: "collar-001",
      map_visibility: None,
      approximate_location: None,
    ))
}

pub fn request_decoder_requires_fields_test() {
  let assert Error(json.UnableToDecode([decode.DecodeError(path: ["name"], ..)])) =
    json.parse("{\"hardware_id\": \"collar-001\"}", device.request_decoder())
  let assert Error(json.UnableToDecode(_)) =
    json.parse(
      "{\"name\": 1, \"hardware_id\": \"x\"}",
      device.request_decoder(),
    )
}

fn request(name: String, hardware_id: String) -> device.DeviceRequest {
  DeviceRequest(
    name:,
    hardware_id:,
    map_visibility: None,
    approximate_location: None,
  )
}

pub fn validate_trims_fields_test() {
  assert device.validate(request("  Luna ", " c-1 "))
    == Ok(NewDevice(
      name: "Luna",
      hardware_id: "c-1",
      map_visibility: sharing.Community,
      approximate_location: True,
    ))
}

pub fn validate_rejects_blank_fields_test() {
  assert device.validate(request("   ", "c-1"))
    == Error("name must not be empty")
  assert device.validate(request("Luna", ""))
    == Error("hardware_id must not be empty")
}

pub fn request_decoder_accepts_sharing_settings_test() {
  let body =
    "{\"name\":\"Luna\",\"hardware_id\":\"c-1\",\"map_visibility\":\"lost_only\",\"approximate_location\":false}"
  let assert Ok(parsed) = json.parse(body, device.request_decoder())
  assert parsed.map_visibility == Some("lost_only")
  assert parsed.approximate_location == Some(False)
  assert device.validate(parsed)
    == Ok(NewDevice(
      name: "Luna",
      hardware_id: "c-1",
      map_visibility: sharing.LostOnly,
      approximate_location: False,
    ))
}

pub fn request_decoder_rejects_bad_sharing_settings_test() {
  // null and wrong types fail decoding; unknown visibilities fail validation.
  let assert Error(json.UnableToDecode(_)) =
    json.parse(
      "{\"name\":\"L\",\"hardware_id\":\"c\",\"map_visibility\":null}",
      device.request_decoder(),
    )
  let assert Error(json.UnableToDecode(_)) =
    json.parse(
      "{\"name\":\"L\",\"hardware_id\":\"c\",\"approximate_location\":\"yes\"}",
      device.request_decoder(),
    )
  assert device.validate(
      DeviceRequest(..request("Luna", "c-1"), map_visibility: Some("public")),
    )
    == Error("map_visibility must be one of: community, private, lost_only")
}

fn sample_device() -> device.Device {
  let assert Ok(id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let created_at =
    timestamp.from_unix_seconds_and_nanoseconds(1_767_225_600, 123_456_000)
  Device(
    id:,
    name: "Luna",
    hardware_id: "collar-001",
    created_at:,
    has_token: True,
    battery_tier: battery.Low,
    config: DeviceConfig(
      ..device_config.default(id),
      tracking_mode: device_config.Live,
      config_version: 3,
    ),
    owner_id: Some(id),
    map_visibility: sharing.LostOnly,
    approximate_location: False,
  )
}

pub fn to_json_round_trip_test() {
  let original = sample_device()

  let decoder = {
    use id <- decode.field("id", uuid.decoder())
    use name <- decode.field("name", decode.string)
    use hardware_id <- decode.field("hardware_id", decode.string)
    use created_at <- decode.field("created_at", decode.string)
    use has_token <- decode.field("has_token", decode.bool)
    use battery_tier <- decode.field("battery_tier", decode.string)
    use config <- decode.field("config", device_config.decoder())
    use map_visibility <- decode.field(
      "map_visibility",
      sharing.visibility_decoder(),
    )
    use approximate_location <- decode.field(
      "approximate_location",
      decode.bool,
    )
    let assert Ok(created_at) = timestamp.parse_rfc3339(created_at)
    let assert Ok(battery_tier) = battery.tier_from_string(battery_tier)
    decode.success(Device(
      id:,
      name:,
      hardware_id:,
      created_at:,
      has_token:,
      battery_tier:,
      config:,
      // The owner id is not part of the device JSON.
      owner_id: original.owner_id,
      map_visibility:,
      approximate_location:,
    ))
  }

  let encoded = json.to_string(device.to_json(original))
  assert json.parse(encoded, decoder) == Ok(original)
  assert json.parse(encoded, decode.at(["created_at"], decode.string))
    == Ok("2026-01-01T00:00:00.123456Z")
  assert json.parse(encoded, decode.at(["config", "device_id"], decode.string))
    == Ok("0f8fad5b-d9cb-469f-a165-70867728950e")
}

pub fn to_json_never_carries_a_token_test() {
  let encoded = json.to_string(device.to_json(sample_device()))
  assert !string.contains(encoded, "device_token")
  assert !string.contains(encoded, "token_hash")
  assert !string.contains(encoded, "ptk_")
}

pub fn with_token_to_json_adds_the_token_test() {
  let original = sample_device()
  let encoded =
    json.to_string(device.with_token_to_json(original, "ptk_secret"))
  assert json.parse(encoded, decode.at(["device_token"], decode.string))
    == Ok("ptk_secret")
  // Every public device field is still there, with the same values.
  let without_token =
    json.parse(encoded, decode.dict(decode.string, decode.dynamic))
    |> result.map(dict.delete(_, "device_token"))
  assert without_token
    == json.parse(
      json.to_string(device.to_json(original)),
      decode.dict(decode.string, decode.dynamic),
    )
}
