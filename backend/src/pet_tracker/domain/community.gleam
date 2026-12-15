//// The community pet map: what other owners may see of a device.
////
//// A `CommunityPet` is built only from a `Snapshot` and carries nothing but
//// the fields listed below, so private device data (hardware id, battery,
//// configuration, safe zones, history) cannot leak through it by
//// construction.
////
//// ## Visibility
////
//// | `map_visibility` | Visible to other owners |
//// | --- | --- |
//// | `community` | always, once the device has a fix |
//// | `lost_only` | only while `tracking_mode` is `live` |
//// | `private` | never |
////
//// ## Approximate locations
////
//// Unless the pet is lost (`live`) or its owner turned
//// `approximate_location` off, the reported position is not the real one:
////
//// 1. The real fix is snapped to a 150 m x 150 m grid cell.
//// 2. The reported point is the cell centre plus a jitter of at most 40 m,
////    derived from `HMAC-SHA256(SECRET_KEY_BASE, "<device id>:<15-minute
////    bucket of recorded_at>:<cell row>:<cell column>")`.
////
//// The reported point depends only on the cell, never on where inside the
//// cell the pet is, so averaging many reports converges to the cell centre
//// rather than to the real position. It is deterministic (the same fix
//// always reports the same point, so re-fetching reveals nothing new), it
//// differs between devices and between 15-minute buckets, and it is always
//// within 150 m of the real fix (cell half-diagonal of about 106 m plus the
//// 40 m jitter).

import gleam/bit_array
import gleam/crypto
import gleam/float
import gleam/int
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/device_config.{type TrackingMode, Live}
import pet_tracker/domain/sharing.{
  type MapVisibility, Community, LostOnly, Private,
}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}

/// The advertised accuracy of an approximate position: the real fix is
/// always within this distance of the reported point.
pub const approximate_radius_m = 150

/// Width of the time buckets that re-seed the jitter.
pub const fuzz_bucket_seconds = 900

/// Distance added to radius queries before projecting, so the database
/// prefilter returns every pet whose reported point may lie in the circle.
pub const radius_prefilter_margin_m = 200.0

const metres_per_degree = 111_320.0

const cell_size_m = 150.0

const jitter_radius_m = 40.0

/// Longitude cells stop shrinking near the poles.
const min_cos_latitude = 0.1

/// Mean Earth radius, the same sphere PostGIS uses for
/// `ST_DWithin(..., use_spheroid => false)`.
const earth_radius_m = 6_371_008.8

/// What another owner sees of a pet.
pub type CommunityPet {
  CommunityPet(
    pet_id: Uuid,
    name: String,
    owner_display_name: String,
    /// `"lost"` while the pet is in `live` mode, else `"community"`.
    status: String,
    is_lost: Bool,
    latitude: Float,
    longitude: Float,
    is_approximate: Bool,
    /// `Some(150)` for approximate positions, `None` for exact ones.
    approximate_radius_m: Option(Int),
    recorded_at: Timestamp,
  )
}

/// The newest stored fix of a device (`devices.last_*`).
pub type LastLocation {
  LastLocation(latitude: Float, longitude: Float, recorded_at: Timestamp)
}

/// Everything needed to decide whether and how a device appears on the
/// community map.
pub type Snapshot {
  Snapshot(
    pet_id: Uuid,
    name: String,
    owner_id: Uuid,
    owner_display_name: String,
    map_visibility: MapVisibility,
    approximate_location: Bool,
    tracking_mode: TrackingMode,
    last_location: Option(LastLocation),
  )
}

/// A position as shown on the community map.
pub type Projection {
  Projection(
    latitude: Float,
    longitude: Float,
    is_approximate: Bool,
    approximate_radius_m: Option(Int),
  )
}

/// A spatial filter for `GET /api/v1/community/pets`, applied to the
/// reported (projected) positions.
pub type Area {
  Anywhere
  BoundingBox(min_lat: Float, max_lat: Float, min_lng: Float, max_lng: Float)
  Circle(latitude: Float, longitude: Float, radius_m: Float)
}

// Visibility --------------------------------------------------------------------

/// The visibility rule, ignoring whether the device has a fix yet.
pub fn is_visible_on_community_map(
  map_visibility: MapVisibility,
  tracking_mode: TrackingMode,
) -> Bool {
  case map_visibility, tracking_mode {
    Community, _ -> True
    LostOnly, Live -> True
    LostOnly, _ -> False
    Private, _ -> False
  }
}

/// Whether other owners can see the device right now.
pub fn is_visible(snapshot: Snapshot) -> Bool {
  option.is_some(snapshot.last_location)
  && is_visible_on_community_map(
    snapshot.map_visibility,
    snapshot.tracking_mode,
  )
}

/// The device as other owners see it, or `None` when it is hidden or has no
/// fix yet.
pub fn from_device_snapshot(
  snapshot: Snapshot,
  secret_key_base: String,
) -> Option(CommunityPet) {
  case
    snapshot.last_location,
    is_visible_on_community_map(snapshot.map_visibility, snapshot.tracking_mode)
  {
    Some(location), True -> {
      let projection =
        project_coordinates(
          secret_key_base:,
          device_id: snapshot.pet_id,
          latitude: location.latitude,
          longitude: location.longitude,
          recorded_at: location.recorded_at,
          tracking_mode: snapshot.tracking_mode,
          approximate_location: snapshot.approximate_location,
        )
      let is_lost = snapshot.tracking_mode == Live
      Some(CommunityPet(
        pet_id: snapshot.pet_id,
        name: snapshot.name,
        owner_display_name: snapshot.owner_display_name,
        status: case is_lost {
          True -> "lost"
          False -> "community"
        },
        is_lost:,
        latitude: projection.latitude,
        longitude: projection.longitude,
        is_approximate: projection.is_approximate,
        approximate_radius_m: projection.approximate_radius_m,
        recorded_at: location.recorded_at,
      ))
    }
    _, _ -> None
  }
}

// Location fuzzing ----------------------------------------------------------------

/// The position shown to other owners for a fix: exact for lost pets and
/// when the owner turned `approximate_location` off, approximate otherwise
/// (see the module documentation).
pub fn project_coordinates(
  secret_key_base secret_key_base: String,
  device_id device_id: Uuid,
  latitude latitude: Float,
  longitude longitude: Float,
  recorded_at recorded_at: Timestamp,
  tracking_mode tracking_mode: TrackingMode,
  approximate_location approximate_location: Bool,
) -> Projection {
  case tracking_mode, approximate_location {
    Live, _ | _, False ->
      Projection(
        latitude:,
        longitude:,
        is_approximate: False,
        approximate_radius_m: None,
      )
    _, True -> {
      let #(latitude, longitude) =
        fuzz(secret_key_base, device_id, latitude, longitude, recorded_at)
      Projection(
        latitude:,
        longitude:,
        is_approximate: True,
        approximate_radius_m: Some(approximate_radius_m),
      )
    }
  }
}

fn fuzz(
  secret_key_base: String,
  device_id: Uuid,
  latitude: Float,
  longitude: Float,
  recorded_at: Timestamp,
) -> #(Float, Float) {
  // Rows are 150 m tall. Each row's cells are 150 m wide at the row's
  // centre latitude, so every fix in a row uses the same column grid.
  let cell_lat = cell_size_m /. metres_per_degree
  let cell_y = float.floor(latitude /. cell_lat)
  let center_lat = { cell_y +. 0.5 } *. cell_lat
  let lng_scale = metres_per_degree *. longitude_factor(center_lat)
  let cell_lng = cell_size_m /. lng_scale
  let cell_x = float.floor(longitude /. cell_lng)
  let center_lng = { cell_x +. 0.5 } *. cell_lng

  let #(seconds, _) = timestamp.to_unix_seconds_and_nanoseconds(recorded_at)
  let message =
    uuid.to_string(device_id)
    <> ":"
    <> int.to_string(seconds / fuzz_bucket_seconds)
    <> ":"
    <> int.to_string(float.truncate(cell_y))
    <> ":"
    <> int.to_string(float.truncate(cell_x))
  let mac =
    crypto.hmac(
      bit_array.from_string(message),
      crypto.Sha256,
      bit_array.from_string(secret_key_base),
    )
  let #(u, v) = case mac {
    <<a:size(32), b:size(32), _:bits>> -> #(
      int.to_float(a) /. 4_294_967_296.0,
      int.to_float(b) /. 4_294_967_296.0,
    )
    _ -> #(0.0, 0.0)
  }
  // Uniform on a disc: r = R * sqrt(u), theta = 2 * pi * v.
  let r = jitter_radius_m *. result.unwrap(float.square_root(u), 0.0)
  let theta = 2.0 *. pi() *. v
  let fuzzed_lat = center_lat +. r *. sin(theta) /. metres_per_degree
  let fuzzed_lng = center_lng +. r *. cos(theta) /. lng_scale
  #(
    float.to_precision(float.clamp(fuzzed_lat, -90.0, 90.0), 6),
    float.to_precision(wrap_longitude(fuzzed_lng), 6),
  )
}

fn longitude_factor(latitude: Float) -> Float {
  float.max(cos(radians(latitude)), min_cos_latitude)
}

fn wrap_longitude(longitude: Float) -> Float {
  case longitude >. 180.0, longitude <. -180.0 {
    True, _ -> longitude -. 360.0
    _, True -> longitude +. 360.0
    False, False -> longitude
  }
}

fn radians(degrees: Float) -> Float {
  degrees *. pi() /. 180.0
}

// Spatial filtering ---------------------------------------------------------------

/// Great-circle distance in metres between two `#(latitude, longitude)`
/// points, on the same sphere as `ST_DWithin(..., use_spheroid => false)`.
pub fn distance_m(from: #(Float, Float), to: #(Float, Float)) -> Float {
  let lat1 = radians(from.0)
  let lat2 = radians(to.0)
  let dlat = lat2 -. lat1
  let dlng = radians(to.1 -. from.1)
  let s1 = sin(dlat /. 2.0)
  let s2 = sin(dlng /. 2.0)
  let h = s1 *. s1 +. cos(lat1) *. cos(lat2) *. s2 *. s2
  let root = result.unwrap(float.square_root(float.min(h, 1.0)), 0.0)
  2.0 *. earth_radius_m *. asin(root)
}

/// Whether a pet's reported position lies in `area`. Filtering on the
/// reported position, never the real one, keeps the response from revealing
/// more than the map itself.
pub fn is_in_area(pet: CommunityPet, area: Area) -> Bool {
  case area {
    Anywhere -> True
    BoundingBox(min_lat:, max_lat:, min_lng:, max_lng:) ->
      pet.latitude >=. min_lat
      && pet.latitude <=. max_lat
      && pet.longitude >=. min_lng
      && pet.longitude <=. max_lng
    Circle(latitude:, longitude:, radius_m:) ->
      distance_m(#(latitude, longitude), #(pet.latitude, pet.longitude))
      <=. radius_m
  }
}

/// `#(dx, dy)` in degrees by which the database prefilter expands a bounding
/// box (`ST_Expand(envelope, dx, dy)`), so that it returns every pet whose
/// reported point may lie inside the box. `dy` is 0.002 degrees (about
/// 220 m); `dx` covers at least 200 m at the box's most poleward latitude.
pub fn bounding_box_margin(
  min_lat min_lat: Float,
  max_lat max_lat: Float,
) -> #(Float, Float) {
  let dy = 0.002
  let edge =
    float.min(
      90.0,
      float.max(float.absolute_value(min_lat), float.absolute_value(max_lat))
        +. 0.003,
    )
  let dx =
    radius_prefilter_margin_m /. { metres_per_degree *. longitude_factor(edge) }
  #(float.clamp(dx, 0.002, 180.0), dy)
}

// JSON ----------------------------------------------------------------------------

pub fn to_json(pet: CommunityPet) -> Json {
  json.object([
    #("pet_id", uuid.to_json(pet.pet_id)),
    #("name", json.string(pet.name)),
    #("owner_display_name", json.string(pet.owner_display_name)),
    #("status", json.string(pet.status)),
    #("is_lost", json.bool(pet.is_lost)),
    #("latitude", json.float(pet.latitude)),
    #("longitude", json.float(pet.longitude)),
    #("is_approximate", json.bool(pet.is_approximate)),
    #("approximate_radius_m", json.nullable(pet.approximate_radius_m, json.int)),
    #("recorded_at", time.to_json(pet.recorded_at)),
  ])
}

@external(erlang, "math", "cos")
fn cos(x: Float) -> Float

@external(erlang, "math", "sin")
fn sin(x: Float) -> Float

@external(erlang, "math", "pi")
fn pi() -> Float

@external(erlang, "math", "asin")
fn asin(x: Float) -> Float
