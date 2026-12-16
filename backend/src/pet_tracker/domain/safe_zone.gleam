//// Geofences ("safe zones") attached to a device: circles (a center and a
//// radius) and polygons (a closed ring of vertices, see
//// `pet_tracker/domain/polygon`). The shape of a zone is fixed when it is
//// created.

import gleam/dynamic/decode.{type Decoder}
import gleam/float
import gleam/int
import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/polygon.{type Vertex}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

/// Upper bound for a safe zone radius. Larger circles are almost certainly a
/// client bug (e.g. kilometres sent as metres) rather than a real pet yard.
pub const max_radius_m = 100_000.0

pub type Shape {
  CircleShape
  PolygonShape
}

/// The geometry of a safe zone.
pub type Geometry {
  Circle(center_lat: Float, center_lng: Float, radius_m: Float)
  /// A closed ring: the last vertex repeats the first one.
  Polygon(vertices: List(Vertex))
}

pub type SafeZone {
  SafeZone(
    id: Uuid,
    device_id: Uuid,
    name: String,
    geometry: Geometry,
    active: Bool,
    created_at: Timestamp,
  )
}

/// The raw body of a `POST /api/v1/devices/:id/safe-zones` request. `shape`
/// defaults to `"circle"`, which needs the three circle fields; `"polygon"`
/// needs `vertices`. Every field of the other shape is rejected.
pub type SafeZoneRequest {
  SafeZoneRequest(
    name: String,
    shape: Option(String),
    center_lat: Option(Float),
    center_lng: Option(Float),
    radius_m: Option(Float),
    vertices: Option(List(Vertex)),
  )
}

/// A validated safe zone definition.
pub type NewSafeZone {
  NewSafeZone(name: String, geometry: Geometry)
}

/// The value stored in the `safe_zones.shape` column and sent as `shape`.
pub fn shape_to_string(shape: Shape) -> String {
  case shape {
    CircleShape -> "circle"
    PolygonShape -> "polygon"
  }
}

pub fn shape_from_string(value: String) -> Result(Shape, Nil) {
  case value {
    "circle" -> Ok(CircleShape)
    "polygon" -> Ok(PolygonShape)
    _ -> Error(Nil)
  }
}

pub fn shape(geometry: Geometry) -> Shape {
  case geometry {
    Circle(..) -> CircleShape
    Polygon(..) -> PolygonShape
  }
}

pub fn request_decoder() -> Decoder(SafeZoneRequest) {
  let number = validation.number_decoder()
  use name <- decode.field("name", decode.string)
  use shape <- validation.present_field("shape", decode.string)
  use center_lat <- validation.present_field("center_lat", number)
  use center_lng <- validation.present_field("center_lng", number)
  use radius_m <- validation.present_field("radius_m", number)
  use vertices <- validation.present_field(
    "vertices",
    decode.list(polygon.vertex_decoder()),
  )
  decode.success(SafeZoneRequest(
    name:,
    shape:,
    center_lat:,
    center_lng:,
    radius_m:,
    vertices:,
  ))
}

pub fn validate(request: SafeZoneRequest) -> Result(NewSafeZone, String) {
  use name <- result.try(validation.non_empty(request.name, "name"))
  use shape <- result.try(case request.shape {
    None -> Ok(CircleShape)
    Some(shape) -> parse_shape(shape)
  })
  use geometry <- result.try(case shape {
    CircleShape -> validate_circle(request)
    PolygonShape -> validate_polygon(request)
  })
  Ok(NewSafeZone(name:, geometry:))
}

fn validate_circle(request: SafeZoneRequest) -> Result(Geometry, String) {
  use _ <- result.try(case request.vertices {
    Some(_) -> Error(vertices_need_polygon)
    None -> Ok(Nil)
  })
  use center_lat <- result.try(required(request.center_lat, "center_lat"))
  use center_lng <- result.try(required(request.center_lng, "center_lng"))
  use radius_m <- result.try(required(request.radius_m, "radius_m"))
  use center_lat <- result.try(validation.latitude(center_lat, "center_lat"))
  use center_lng <- result.try(validation.longitude(center_lng, "center_lng"))
  use radius_m <- result.try(validate_radius(radius_m))
  Ok(Circle(center_lat:, center_lng:, radius_m:))
}

fn validate_polygon(request: SafeZoneRequest) -> Result(Geometry, String) {
  use _ <- result.try(reject_circle_fields(
    request.center_lat,
    request.center_lng,
    request.radius_m,
  ))
  use vertices <- result.try(required(request.vertices, "vertices"))
  use polygon <- result.try(polygon.validate(vertices))
  Ok(Polygon(polygon.vertices(polygon)))
}

const vertices_need_polygon = "vertices requires shape \"polygon\""

fn reject_circle_fields(
  center_lat: Option(Float),
  center_lng: Option(Float),
  radius_m: Option(Float),
) -> Result(Nil, String) {
  let present =
    [
      #("center_lat", option.is_some(center_lat)),
      #("center_lng", option.is_some(center_lng)),
      #("radius_m", option.is_some(radius_m)),
    ]
    |> list.find(fn(entry) { entry.1 })
  case present {
    Ok(#(field, _)) ->
      Error(field <> " is not allowed with shape \"polygon\" (use vertices)")
    Error(Nil) -> Ok(Nil)
  }
}

fn parse_shape(value: String) -> Result(Shape, String) {
  shape_from_string(value)
  |> result.replace_error("shape must be \"circle\" or \"polygon\"")
}

/// The same message the request decoder gives for a missing field.
fn required(value: Option(a), field: String) -> Result(a, String) {
  option.to_result(value, "Missing required field: " <> field)
}

// Partial updates -------------------------------------------------------------

/// The fields `PATCH /api/v1/devices/:id/safe-zones/:zone_id` may change:
/// `name` and `active` for every zone, the circle fields for circles, and
/// `vertices` for polygons.
pub const editable_fields = [
  "name", "center_lat", "center_lng", "radius_m", "vertices", "active",
]

/// Fields of the `SafeZone` JSON that a patch may echo back but never
/// changes. A `shape` other than the zone's own is rejected.
pub const read_only_fields = ["id", "device_id", "shape", "created_at"]

/// The raw body of a safe zone `PATCH` request. `fields` lists every key of
/// the JSON object, so unknown keys can be rejected.
pub type PatchRequest {
  PatchRequest(
    fields: List(String),
    name: Option(String),
    shape: Option(String),
    center_lat: Option(Float),
    center_lng: Option(Float),
    radius_m: Option(Float),
    vertices: Option(List(Vertex)),
    active: Option(Bool),
  )
}

/// A validated partial update: `None` keeps the current value. `shape` is
/// only the shape the client expects the zone to have.
pub type SafeZonePatch {
  SafeZonePatch(
    name: Option(String),
    shape: Option(Shape),
    center_lat: Option(Float),
    center_lng: Option(Float),
    radius_m: Option(Float),
    vertices: Option(List(Vertex)),
    active: Option(Bool),
  )
}

pub fn patch_decoder() -> Decoder(PatchRequest) {
  let number = validation.number_decoder()
  use fields <- decode.then(validation.object_keys())
  use name <- validation.present_field("name", decode.string)
  use shape <- validation.present_field("shape", decode.string)
  use center_lat <- validation.present_field("center_lat", number)
  use center_lng <- validation.present_field("center_lng", number)
  use radius_m <- validation.present_field("radius_m", number)
  use vertices <- validation.present_field(
    "vertices",
    decode.list(polygon.vertex_decoder()),
  )
  use active <- validation.present_field("active", decode.bool)
  decode.success(PatchRequest(
    fields:,
    name:,
    shape:,
    center_lat:,
    center_lng:,
    radius_m:,
    vertices:,
    active:,
  ))
}

/// Reject unknown keys and empty patches, validate every present field with
/// the same rules as zone creation, and reject patches that mix the fields
/// of both shapes. Whether the fields match the stored zone's shape is
/// checked by `apply_patch`.
pub fn validate_patch(request: PatchRequest) -> Result(SafeZonePatch, String) {
  use _ <- result.try(validation.check_patch_fields(
    request.fields,
    editable: editable_fields,
    read_only: read_only_fields,
  ))
  use shape <- result.try(optional(request.shape, parse_shape))
  let circle_fields =
    option.is_some(request.center_lat)
    || option.is_some(request.center_lng)
    || option.is_some(request.radius_m)
  use _ <- result.try(case shape, request.vertices {
    Some(PolygonShape), _ ->
      reject_circle_fields(
        request.center_lat,
        request.center_lng,
        request.radius_m,
      )
    Some(CircleShape), Some(_) -> Error(vertices_need_polygon)
    None, Some(_) if circle_fields ->
      Error(
        "vertices cannot be combined with center_lat, center_lng or radius_m",
      )
    _, _ -> Ok(Nil)
  })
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
  use vertices <- result.try(
    optional(request.vertices, fn(vertices) {
      polygon.validate(vertices) |> result.map(polygon.vertices)
    }),
  )
  Ok(SafeZonePatch(
    name:,
    shape:,
    center_lat:,
    center_lng:,
    radius_m:,
    vertices:,
    active: request.active,
  ))
}

fn optional(
  value: Option(a),
  validate: fn(a) -> Result(b, String),
) -> Result(Option(b), String) {
  case value {
    Some(value) -> validate(value) |> result.map(Some)
    None -> Ok(None)
  }
}

/// Merge a validated patch onto a stored zone. Fails when the patch changes
/// the shape or sets fields of the other shape.
pub fn apply_patch(
  zone: SafeZone,
  patch: SafeZonePatch,
) -> Result(SafeZone, String) {
  let current = shape(zone.geometry)
  use _ <- result.try(case patch.shape {
    Some(requested) if requested != current ->
      Error(
        "shape cannot be changed: this safe zone is a "
        <> shape_to_string(current),
      )
    _ -> Ok(Nil)
  })
  use geometry <- result.try(case zone.geometry {
    Circle(center_lat:, center_lng:, radius_m:) ->
      case patch.vertices {
        Some(_) -> Error("vertices can only be changed on a polygon safe zone")
        None ->
          Ok(Circle(
            center_lat: option.unwrap(patch.center_lat, center_lat),
            center_lng: option.unwrap(patch.center_lng, center_lng),
            radius_m: option.unwrap(patch.radius_m, radius_m),
          ))
      }
    Polygon(vertices:) ->
      case patch.center_lat, patch.center_lng, patch.radius_m {
        None, None, None ->
          Ok(Polygon(vertices: option.unwrap(patch.vertices, vertices)))
        _, _, _ ->
          Error(
            "center_lat, center_lng and radius_m can only be changed on a circle safe zone",
          )
      }
  })
  Ok(
    SafeZone(
      ..zone,
      name: option.unwrap(patch.name, zone.name),
      geometry:,
      active: option.unwrap(patch.active, zone.active),
    ),
  )
}

/// Whether an update invalidates the stored inside/outside state of the
/// zone: it moved, was resized or reshaped, or was switched on or off. The
/// next point is then treated like the first point after zone creation
/// (state recorded, no alert), instead of raising an alert for a boundary
/// the pet never crossed.
pub fn resets_state(before: SafeZone, after: SafeZone) -> Bool {
  before.geometry != after.geometry || before.active != after.active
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

/// Circles carry `center_lat`, `center_lng` and `radius_m`; polygons carry
/// `vertices` (a closed ring of `{"lat", "lng"}` objects) instead.
pub fn to_json(zone: SafeZone) -> Json {
  let geometry = case zone.geometry {
    Circle(center_lat:, center_lng:, radius_m:) -> [
      #("shape", json.string(shape_to_string(CircleShape))),
      #("center_lat", json.float(center_lat)),
      #("center_lng", json.float(center_lng)),
      #("radius_m", json.float(radius_m)),
    ]
    Polygon(vertices:) -> [
      #("shape", json.string(shape_to_string(PolygonShape))),
      #("vertices", json.array(vertices, polygon.vertex_to_json)),
    ]
  }
  json.object(
    list.flatten([
      [
        #("id", uuid.to_json(zone.id)),
        #("device_id", uuid.to_json(zone.device_id)),
        #("name", json.string(zone.name)),
      ],
      geometry,
      [
        #("active", json.bool(zone.active)),
        #("created_at", time.to_json(zone.created_at)),
      ],
    ]),
  )
}
