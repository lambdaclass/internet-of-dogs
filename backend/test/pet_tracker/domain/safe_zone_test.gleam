import gleam/dynamic/decode
import gleam/json
import gleam/time/timestamp
import pet_tracker/domain/safe_zone.{NewSafeZone, SafeZone, SafeZoneRequest}
import pet_tracker/domain/uuid

fn request(
  name name: String,
  lat center_lat: Float,
  lng center_lng: Float,
  radius radius_m: Float,
) -> safe_zone.SafeZoneRequest {
  SafeZoneRequest(name:, center_lat:, center_lng:, radius_m:)
}

pub fn request_decoder_accepts_integer_numbers_test() {
  let body =
    "{\"name\": \"Home Yard\", \"center_lat\": -34.6037, \"center_lng\": -58.3816, \"radius_m\": 150}"
  assert json.parse(body, safe_zone.request_decoder())
    == Ok(request(
      name: "Home Yard",
      lat: -34.6037,
      lng: -58.3816,
      radius: 150.0,
    ))
}

pub fn validate_accepts_valid_zone_test() {
  assert safe_zone.validate(request(
      name: " Home Yard ",
      lat: -34.6037,
      lng: -58.3816,
      radius: 150.0,
    ))
    == Ok(NewSafeZone(
      name: "Home Yard",
      center_lat: -34.6037,
      center_lng: -58.3816,
      radius_m: 150.0,
    ))
}

pub fn validate_rejects_empty_name_test() {
  assert safe_zone.validate(request(name: "", lat: 0.0, lng: 0.0, radius: 1.0))
    == Error("name must not be empty")
}

pub fn validate_rejects_out_of_range_center_test() {
  let assert Error("center_lat must be between -90.0 and 90.0") =
    safe_zone.validate(request(name: "Yard", lat: 91.0, lng: 0.0, radius: 1.0))
  let assert Error("center_lng must be between -180.0 and 180.0") =
    safe_zone.validate(request(name: "Yard", lat: 0.0, lng: -180.5, radius: 1.0))
}

pub fn validate_rejects_bad_radius_test() {
  assert safe_zone.validate(request(
      name: "Yard",
      lat: 0.0,
      lng: 0.0,
      radius: 0.0,
    ))
    == Error("radius_m must be greater than 0 and at most 100000")
  let assert Error(_) =
    safe_zone.validate(request(name: "Yard", lat: 0.0, lng: 0.0, radius: -5.0))
  let assert Error(_) =
    safe_zone.validate(request(
      name: "Yard",
      lat: 0.0,
      lng: 0.0,
      radius: safe_zone.max_radius_m +. 1.0,
    ))
  let assert Ok(_) =
    safe_zone.validate(request(
      name: "Yard",
      lat: 0.0,
      lng: 0.0,
      radius: safe_zone.max_radius_m,
    ))
}

pub fn to_json_round_trip_test() {
  let assert Ok(id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let original =
    SafeZone(
      id:,
      device_id:,
      name: "Home Yard",
      center_lat: -34.6037,
      center_lng: -58.3816,
      radius_m: 150.0,
      active: True,
      created_at: timestamp.from_unix_seconds(1_767_225_600),
    )

  let decoder = {
    use id <- decode.field("id", uuid.decoder())
    use device_id <- decode.field("device_id", uuid.decoder())
    use name <- decode.field("name", decode.string)
    use center_lat <- decode.field("center_lat", decode.float)
    use center_lng <- decode.field("center_lng", decode.float)
    use radius_m <- decode.field("radius_m", decode.float)
    use active <- decode.field("active", decode.bool)
    use created_at <- decode.field("created_at", decode.string)
    let assert Ok(created_at) = timestamp.parse_rfc3339(created_at)
    decode.success(SafeZone(
      id:,
      device_id:,
      name:,
      center_lat:,
      center_lng:,
      radius_m:,
      active:,
      created_at:,
    ))
  }

  let encoded = json.to_string(safe_zone.to_json(original))
  assert json.parse(encoded, decoder) == Ok(original)
}
