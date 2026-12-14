import gleam/dynamic/decode
import gleam/json
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/safe_zone.{
  NewSafeZone, SafeZone, SafeZonePatch, SafeZoneRequest,
}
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

// Partial updates -----------------------------------------------------------------

fn stored_zone() -> safe_zone.SafeZone {
  let assert Ok(id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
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
}

fn parse_patch(body: String) -> Result(safe_zone.SafeZonePatch, String) {
  let assert Ok(request) = json.parse(body, safe_zone.patch_decoder())
  safe_zone.validate_patch(request)
}

fn no_change() -> safe_zone.SafeZonePatch {
  SafeZonePatch(
    name: None,
    center_lat: None,
    center_lng: None,
    radius_m: None,
    active: None,
  )
}

pub fn patch_toggle_active_test() {
  assert parse_patch("{\"active\": false}")
    == Ok(SafeZonePatch(..no_change(), active: Some(False)))
}

pub fn patch_accepts_integer_numbers_and_trims_name_test() {
  assert parse_patch(
      "{\"name\": \"  Park \", \"center_lat\": -34, \"center_lng\": -58, \"radius_m\": 200}",
    )
    == Ok(SafeZonePatch(
      name: Some("Park"),
      center_lat: Some(-34.0),
      center_lng: Some(-58.0),
      radius_m: Some(200.0),
      active: None,
    ))
}

pub fn patch_validates_each_field_test() {
  assert parse_patch("{\"name\": \"  \"}") == Error("name must not be empty")
  assert parse_patch("{\"center_lat\": 91}")
    == Error("center_lat must be between -90.0 and 90.0")
  assert parse_patch("{\"center_lng\": -180.5}")
    == Error("center_lng must be between -180.0 and 180.0")
  assert parse_patch("{\"radius_m\": 0}")
    == Error("radius_m must be greater than 0 and at most 100000")
  assert parse_patch("{\"radius_m\": 100001}")
    == Error("radius_m must be greater than 0 and at most 100000")
  let assert Ok(_) = parse_patch("{\"radius_m\": 100000}")
}

pub fn patch_rejects_unknown_and_empty_bodies_test() {
  assert parse_patch("{\"radius\": 10}")
    == Error(
      "Unknown field: radius (allowed: name, center_lat, center_lng, radius_m, active)",
    )
  assert parse_patch("{}")
    == Error(
      "Request body must include at least one of: name, center_lat, center_lng, radius_m, active",
    )
  // Read-only fields of the SafeZone JSON may be echoed back but are ignored.
  assert parse_patch("{\"id\": \"x\", \"created_at\": \"y\"}")
    == Error(
      "Request body must include at least one of: name, center_lat, center_lng, radius_m, active",
    )
  let body = json.to_string(safe_zone.to_json(stored_zone()))
  let assert Ok(patch) = parse_patch(body)
  assert safe_zone.apply_patch(stored_zone(), patch) == stored_zone()
}

pub fn patch_decoder_rejects_wrong_types_test() {
  let assert Error(json.UnableToDecode([
    decode.DecodeError(expected: "Bool", found: "String", path: ["active"]),
    ..
  ])) = json.parse("{\"active\": \"no\"}", safe_zone.patch_decoder())
  let assert Error(json.UnableToDecode([
    decode.DecodeError(found: "Nil", path: ["name"], ..),
    ..
  ])) = json.parse("{\"name\": null}", safe_zone.patch_decoder())
}

pub fn apply_patch_merges_test() {
  let zone = stored_zone()
  assert safe_zone.apply_patch(
      zone,
      SafeZonePatch(..no_change(), radius_m: Some(80.0)),
    )
    == SafeZone(..zone, radius_m: 80.0)
  assert safe_zone.apply_patch(zone, no_change()) == zone
}

pub fn resets_state_only_for_geometry_or_activation_changes_test() {
  let zone = stored_zone()
  assert !safe_zone.resets_state(zone, zone)
  assert !safe_zone.resets_state(zone, SafeZone(..zone, name: "Garden"))
  assert safe_zone.resets_state(zone, SafeZone(..zone, active: False))
  assert safe_zone.resets_state(zone, SafeZone(..zone, radius_m: 151.0))
  assert safe_zone.resets_state(zone, SafeZone(..zone, center_lat: -34.6))
  assert safe_zone.resets_state(zone, SafeZone(..zone, center_lng: -58.38))
}
