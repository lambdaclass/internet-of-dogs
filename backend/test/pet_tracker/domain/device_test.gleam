import gleam/dynamic/decode
import gleam/json
import gleam/time/timestamp
import pet_tracker/domain/device.{Device, DeviceRequest, NewDevice}
import pet_tracker/domain/uuid

pub fn request_decoder_test() {
  let body =
    json.object([
      #("name", json.string("Luna")),
      #("hardware_id", json.string("collar-001")),
    ])
    |> json.to_string
  assert json.parse(body, device.request_decoder())
    == Ok(DeviceRequest(name: "Luna", hardware_id: "collar-001"))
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

pub fn validate_trims_fields_test() {
  assert device.validate(DeviceRequest(name: "  Luna ", hardware_id: " c-1 "))
    == Ok(NewDevice(name: "Luna", hardware_id: "c-1"))
}

pub fn validate_rejects_blank_fields_test() {
  assert device.validate(DeviceRequest(name: "   ", hardware_id: "c-1"))
    == Error("name must not be empty")
  assert device.validate(DeviceRequest(name: "Luna", hardware_id: ""))
    == Error("hardware_id must not be empty")
}

pub fn to_json_round_trip_test() {
  let assert Ok(id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let created_at =
    timestamp.from_unix_seconds_and_nanoseconds(1_767_225_600, 123_456_000)
  let original =
    Device(id:, name: "Luna", hardware_id: "collar-001", created_at:)

  let decoder = {
    use id <- decode.field("id", uuid.decoder())
    use name <- decode.field("name", decode.string)
    use hardware_id <- decode.field("hardware_id", decode.string)
    use created_at <- decode.field("created_at", decode.string)
    let assert Ok(created_at) = timestamp.parse_rfc3339(created_at)
    decode.success(Device(id:, name:, hardware_id:, created_at:))
  }

  let encoded = json.to_string(device.to_json(original))
  assert json.parse(encoded, decoder) == Ok(original)
  assert json.parse(encoded, decode.at(["created_at"], decode.string))
    == Ok("2026-01-01T00:00:00.123456Z")
}
