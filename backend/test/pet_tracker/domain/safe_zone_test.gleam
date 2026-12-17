import gleam/dynamic/decode
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/polygon.{Vertex}
import pet_tracker/domain/safe_zone.{
  Circle, CircleShape, NewSafeZone, Polygon, PolygonShape, SafeZone,
  SafeZonePatch, SafeZoneRequest,
}
import pet_tracker/domain/uuid

fn request(
  name name: String,
  lat center_lat: Float,
  lng center_lng: Float,
  radius radius_m: Float,
) -> safe_zone.SafeZoneRequest {
  SafeZoneRequest(
    name:,
    shape: None,
    center_lat: Some(center_lat),
    center_lng: Some(center_lng),
    radius_m: Some(radius_m),
    vertices: None,
  )
}

fn parse_request(body: String) -> Result(safe_zone.NewSafeZone, String) {
  let assert Ok(request) = json.parse(body, safe_zone.request_decoder())
  safe_zone.validate(request)
}

/// A closed 3-vertex ring around Buenos Aires, as JSON and as vertices.
const triangle_json = "[{\"lat\": -34.6, \"lng\": -58.38}, {\"lat\": -34.6, \"lng\": -58.37}, {\"lat\": -34.59, \"lng\": -58.37}, {\"lat\": -34.6, \"lng\": -58.38}]"

fn triangle() -> List(polygon.Vertex) {
  [
    Vertex(lat: -34.6, lng: -58.38),
    Vertex(lat: -34.6, lng: -58.37),
    Vertex(lat: -34.59, lng: -58.37),
    Vertex(lat: -34.6, lng: -58.38),
  ]
}

// Creation: circles ---------------------------------------------------------------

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

pub fn circle_payload_without_shape_is_unchanged_test() {
  let expected =
    Ok(NewSafeZone(
      name: "Home Yard",
      geometry: Circle(
        center_lat: -34.6037,
        center_lng: -58.3816,
        radius_m: 150.0,
      ),
    ))
  assert parse_request(
      "{\"name\": \"Home Yard\", \"center_lat\": -34.6037, \"center_lng\": -58.3816, \"radius_m\": 150}",
    )
    == expected
  assert parse_request(
      "{\"name\": \"Home Yard\", \"shape\": \"circle\", \"center_lat\": -34.6037, \"center_lng\": -58.3816, \"radius_m\": 150}",
    )
    == expected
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
      geometry: Circle(
        center_lat: -34.6037,
        center_lng: -58.3816,
        radius_m: 150.0,
      ),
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

pub fn circle_requires_its_fields_test() {
  assert parse_request(
      "{\"name\": \"Yard\", \"center_lng\": -58.3816, \"radius_m\": 150}",
    )
    == Error("Missing required field: center_lat")
  assert parse_request(
      "{\"name\": \"Yard\", \"center_lat\": -34.6, \"center_lng\": -58.3816}",
    )
    == Error("Missing required field: radius_m")
}

pub fn circle_rejects_vertices_test() {
  assert parse_request(
      "{\"name\": \"Yard\", \"shape\": \"circle\", \"center_lat\": -34.6, \"center_lng\": -58.38, \"radius_m\": 150, \"vertices\": "
      <> triangle_json
      <> "}",
    )
    == Error("vertices requires shape \"polygon\"")
  // Without a shape the zone is a circle, so vertices are rejected too.
  assert parse_request(
      "{\"name\": \"Yard\", \"vertices\": " <> triangle_json <> "}",
    )
    == Error("vertices requires shape \"polygon\"")
}

pub fn validate_rejects_unknown_shape_test() {
  assert parse_request(
      "{\"name\": \"Yard\", \"shape\": \"hexagon\", \"vertices\": "
      <> triangle_json
      <> "}",
    )
    == Error("shape must be \"circle\" or \"polygon\"")
}

// Creation: polygons ----------------------------------------------------------------

pub fn polygon_request_test() {
  assert parse_request(
      "{\"name\": \" Park \", \"shape\": \"polygon\", \"vertices\": "
      <> triangle_json
      <> "}",
    )
    == Ok(NewSafeZone(name: "Park", geometry: Polygon(triangle())))
}

pub fn polygon_rejects_circle_fields_test() {
  ["center_lat", "center_lng", "radius_m"]
  |> list.each(fn(field) {
    assert parse_request(
        "{\"name\": \"Park\", \"shape\": \"polygon\", \"vertices\": "
        <> triangle_json
        <> ", \""
        <> field
        <> "\": 10}",
      )
      == Error(field <> " is not allowed with shape \"polygon\" (use vertices)")
  })
}

pub fn polygon_requires_valid_vertices_test() {
  assert parse_request("{\"name\": \"Park\", \"shape\": \"polygon\"}")
    == Error("Missing required field: vertices")
  // Unclosed: the closing vertex is missing.
  assert parse_request(
      "{\"name\": \"Park\", \"shape\": \"polygon\", \"vertices\": [{\"lat\": 0, \"lng\": 0}, {\"lat\": 0, \"lng\": 1}, {\"lat\": 1, \"lng\": 1}, {\"lat\": 1, \"lng\": 0}]}",
    )
    == Error(
      "vertices must form a closed ring: the last vertex must repeat the first one",
    )
  let assert Error(json.UnableToDecode([
    decode.DecodeError(
      expected: "Float",
      found: "String",
      path: ["vertices", "1", "lat"],
    ),
    ..
  ])) =
    json.parse(
      "{\"name\": \"Park\", \"shape\": \"polygon\", \"vertices\": [{\"lat\": 0, \"lng\": 0}, {\"lat\": \"x\", \"lng\": 1}]}",
      safe_zone.request_decoder(),
    )
}

// JSON ---------------------------------------------------------------------------

fn stored_zone() -> safe_zone.SafeZone {
  let assert Ok(id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  SafeZone(
    id:,
    device_id:,
    name: "Home Yard",
    geometry: Circle(
      center_lat: -34.6037,
      center_lng: -58.3816,
      radius_m: 150.0,
    ),
    active: True,
    created_at: timestamp.from_unix_seconds(1_767_225_600),
  )
}

fn stored_polygon() -> safe_zone.SafeZone {
  SafeZone(..stored_zone(), name: "Park", geometry: Polygon(triangle()))
}

pub fn to_json_round_trip_test() {
  let original = stored_zone()
  let decoder = {
    use id <- decode.field("id", uuid.decoder())
    use device_id <- decode.field("device_id", uuid.decoder())
    use name <- decode.field("name", decode.string)
    use shape <- decode.field("shape", decode.string)
    use center_lat <- decode.field("center_lat", decode.float)
    use center_lng <- decode.field("center_lng", decode.float)
    use radius_m <- decode.field("radius_m", decode.float)
    use active <- decode.field("active", decode.bool)
    use created_at <- decode.field("created_at", decode.string)
    let assert "circle" = shape
    let assert Ok(created_at) = timestamp.parse_rfc3339(created_at)
    decode.success(SafeZone(
      id:,
      device_id:,
      name:,
      geometry: Circle(center_lat:, center_lng:, radius_m:),
      active:,
      created_at:,
    ))
  }

  let encoded = json.to_string(safe_zone.to_json(original))
  assert json.parse(encoded, decoder) == Ok(original)
  assert encoded
    == "{\"id\":\"11111111-2222-4333-8444-555555555555\",\"device_id\":\"0f8fad5b-d9cb-469f-a165-70867728950e\",\"name\":\"Home Yard\",\"shape\":\"circle\",\"center_lat\":-34.6037,\"center_lng\":-58.3816,\"radius_m\":150.0,\"active\":true,\"created_at\":\"2026-01-01T00:00:00Z\"}"
}

pub fn polygon_to_json_test() {
  assert json.to_string(safe_zone.to_json(stored_polygon()))
    == "{\"id\":\"11111111-2222-4333-8444-555555555555\",\"device_id\":\"0f8fad5b-d9cb-469f-a165-70867728950e\",\"name\":\"Park\",\"shape\":\"polygon\",\"vertices\":[{\"lat\":-34.6,\"lng\":-58.38},{\"lat\":-34.6,\"lng\":-58.37},{\"lat\":-34.59,\"lng\":-58.37},{\"lat\":-34.6,\"lng\":-58.38}],\"active\":true,\"created_at\":\"2026-01-01T00:00:00Z\"}"
}

pub fn shape_strings_match_migration_005_test() {
  assert safe_zone.shape_to_string(CircleShape) == "circle"
  assert safe_zone.shape_to_string(PolygonShape) == "polygon"
  assert safe_zone.shape_from_string("polygon") == Ok(PolygonShape)
  assert safe_zone.shape_from_string("circle") == Ok(CircleShape)
  assert safe_zone.shape_from_string("Polygon") == Error(Nil)
}

// Partial updates -----------------------------------------------------------------

fn parse_patch(body: String) -> Result(safe_zone.SafeZonePatch, String) {
  let assert Ok(request) = json.parse(body, safe_zone.patch_decoder())
  safe_zone.validate_patch(request)
}

fn no_change() -> safe_zone.SafeZonePatch {
  SafeZonePatch(
    name: None,
    shape: None,
    center_lat: None,
    center_lng: None,
    radius_m: None,
    vertices: None,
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
    == Ok(
      SafeZonePatch(
        ..no_change(),
        name: Some("Park"),
        center_lat: Some(-34.0),
        center_lng: Some(-58.0),
        radius_m: Some(200.0),
      ),
    )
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
  assert parse_patch(
      "{\"vertices\": [{\"lat\": 0, \"lng\": 0}, {\"lat\": 1, \"lng\": 1}, {\"lat\": 2, \"lng\": 2}, {\"lat\": 0, \"lng\": 0}]}",
    )
    == Error(
      "polygon must enclose a non-zero area: its vertices are collinear or nearly so",
    )
  assert parse_patch("{\"shape\": \"square\", \"active\": true}")
    == Error("shape must be \"circle\" or \"polygon\"")
}

pub fn patch_accepts_vertices_test() {
  assert parse_patch("{\"vertices\": " <> triangle_json <> "}")
    == Ok(SafeZonePatch(..no_change(), vertices: Some(triangle())))
}

pub fn patch_rejects_unknown_and_empty_bodies_test() {
  assert parse_patch("{\"radius\": 10}")
    == Error(
      "Unknown field: radius (allowed: name, center_lat, center_lng, radius_m, vertices, active)",
    )
  assert parse_patch("{}")
    == Error(
      "Request body must include at least one of: name, center_lat, center_lng, radius_m, vertices, active",
    )
  // Read-only fields of the SafeZone JSON may be echoed back but are ignored.
  assert parse_patch(
      "{\"id\": \"x\", \"created_at\": \"y\", \"shape\": \"polygon\"}",
    )
    == Error(
      "Request body must include at least one of: name, center_lat, center_lng, radius_m, vertices, active",
    )
  [stored_zone(), stored_polygon()]
  |> list.each(fn(zone) {
    let body = json.to_string(safe_zone.to_json(zone))
    let assert Ok(patch) = parse_patch(body)
    assert safe_zone.apply_patch(zone, patch) == Ok(zone)
  })
}

pub fn patch_rejects_mixed_shapes_test() {
  assert parse_patch(
      "{\"vertices\": " <> triangle_json <> ", \"radius_m\": 10}",
    )
    == Error(
      "vertices cannot be combined with center_lat, center_lng or radius_m",
    )
  assert parse_patch("{\"shape\": \"polygon\", \"radius_m\": 10}")
    == Error("radius_m is not allowed with shape \"polygon\" (use vertices)")
  assert parse_patch(
      "{\"shape\": \"circle\", \"vertices\": " <> triangle_json <> "}",
    )
    == Error("vertices requires shape \"polygon\"")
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
  let assert Error(json.UnableToDecode([
    decode.DecodeError(expected: "List", path: ["vertices"], ..),
    ..
  ])) = json.parse("{\"vertices\": {}}", safe_zone.patch_decoder())
}

pub fn apply_patch_merges_test() {
  let zone = stored_zone()
  assert safe_zone.apply_patch(
      zone,
      SafeZonePatch(..no_change(), radius_m: Some(80.0)),
    )
    == Ok(
      SafeZone(
        ..zone,
        geometry: Circle(
          center_lat: -34.6037,
          center_lng: -58.3816,
          radius_m: 80.0,
        ),
      ),
    )
  assert safe_zone.apply_patch(zone, no_change()) == Ok(zone)

  let park = stored_polygon()
  let moved = [
    Vertex(lat: -34.5, lng: -58.38),
    Vertex(lat: -34.5, lng: -58.37),
    Vertex(lat: -34.49, lng: -58.37),
    Vertex(lat: -34.5, lng: -58.38),
  ]
  assert safe_zone.apply_patch(
      park,
      SafeZonePatch(..no_change(), vertices: Some(moved), active: Some(False)),
    )
    == Ok(SafeZone(..park, geometry: Polygon(moved), active: False))
  assert safe_zone.apply_patch(
      park,
      SafeZonePatch(..no_change(), name: Some("Dog park")),
    )
    == Ok(SafeZone(..park, name: "Dog park"))
}

pub fn apply_patch_rejects_the_other_shape_test() {
  assert safe_zone.apply_patch(
      stored_zone(),
      SafeZonePatch(..no_change(), vertices: Some(triangle())),
    )
    == Error("vertices can only be changed on a polygon safe zone")
  [
    SafeZonePatch(..no_change(), radius_m: Some(80.0)),
    SafeZonePatch(..no_change(), center_lat: Some(-34.0)),
    SafeZonePatch(..no_change(), center_lng: Some(-58.0)),
  ]
  |> list.each(fn(patch) {
    assert safe_zone.apply_patch(stored_polygon(), patch)
      == Error(
        "center_lat, center_lng and radius_m can only be changed on a circle safe zone",
      )
  })
  // Echoing the zone's own shape is allowed; changing it is not.
  assert safe_zone.apply_patch(
      stored_polygon(),
      SafeZonePatch(
        ..no_change(),
        shape: Some(PolygonShape),
        active: Some(False),
      ),
    )
    == Ok(SafeZone(..stored_polygon(), active: False))
  assert safe_zone.apply_patch(
      stored_polygon(),
      SafeZonePatch(
        ..no_change(),
        shape: Some(CircleShape),
        active: Some(False),
      ),
    )
    == Error("shape cannot be changed: this safe zone is a polygon")
  assert safe_zone.apply_patch(
      stored_zone(),
      SafeZonePatch(..no_change(), shape: Some(PolygonShape), name: Some("x")),
    )
    == Error("shape cannot be changed: this safe zone is a circle")
}

pub fn resets_state_only_for_geometry_or_activation_changes_test() {
  let zone = stored_zone()
  let circle = fn(lat, lng, radius) {
    SafeZone(
      ..zone,
      geometry: Circle(center_lat: lat, center_lng: lng, radius_m: radius),
    )
  }
  assert !safe_zone.resets_state(zone, zone)
  assert !safe_zone.resets_state(zone, SafeZone(..zone, name: "Garden"))
  assert safe_zone.resets_state(zone, SafeZone(..zone, active: False))
  assert safe_zone.resets_state(zone, circle(-34.6037, -58.3816, 151.0))
  assert safe_zone.resets_state(zone, circle(-34.6, -58.3816, 150.0))
  assert safe_zone.resets_state(zone, circle(-34.6037, -58.38, 150.0))
}

pub fn resets_state_for_polygon_changes_test() {
  let park = stored_polygon()
  let assert [first, second, third, _] = triangle()
  let moved = [first, second, Vertex(..third, lat: -34.58), first]
  assert !safe_zone.resets_state(park, park)
  assert !safe_zone.resets_state(park, SafeZone(..park, name: "Dog park"))
  assert safe_zone.resets_state(park, SafeZone(..park, active: False))
  assert safe_zone.resets_state(
    park,
    SafeZone(..park, geometry: Polygon(moved)),
  )
}
