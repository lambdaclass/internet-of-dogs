//// The community pet map: what other owners may see of a device.
////
//// What other owners see is a *materialized projection*: ingestion and the
//// sharing and lost endpoints compute it with `project_for_storage` and
//// store it in `devices.community_*`. The community read path
//// (`db/community`) selects and filters only those columns and decodes them
//// straight into a `CommunityPet`, so its spatial filters and `LIMIT` can
//// only ever reveal what the map itself shows, and private device data
//// (hardware id, battery, configuration, safe zones, history, the real
//// location) cannot leak through it by construction.
////
//// ## Visibility
////
//// | `map_visibility` | Visible to other owners |
//// | --- | --- |
//// | `community` | always, once the device has a fix |
//// | `lost_only` (the default) | only while the pet is reported lost |
//// | `private` | never |
////
//// A pet is lost when its owner reported it with
//// `POST /api/v1/devices/:id/lost` and the report has not expired
//// (`lost_expires_at`). `tracking_mode = live` is only the collar's wake
//// cadence: it changes nothing on the community map.
////
//// ## Approximate locations
////
//// Unless the pet is lost or its owner turned `approximate_location` off,
//// the published position is not the real one:
////
//// 1. The real fix is snapped to a 150 m x 150 m grid cell.
//// 2. The published point is the cell centre plus an offset of at most
////    40 m, derived from `HMAC-SHA256(k_loc, "cell:<owner id>:<cell row>:
////    <cell column>")`, where `k_loc = HMAC-SHA256(SECRET_KEY_BASE,
////    "community-location-v1")`.
////
//// The published point (the *anchor*) is a static function of the owner and
//// the cell: it does not depend on where inside the cell the pet is, on
//// time, or on which of the owner's pets it is. Averaging any number of
//// reports therefore converges to the anchor, never to the real position,
//// and two pets of one household in one cell show the same point. The
//// anchor is always within 150 m of the real fix (cell half-diagonal of
//// about 106 m plus the 40 m offset).
////
//// ## Change detection
////
//// `has_published_change` decides whether a new projection is worth storing
//// and broadcasting. While a pet is not lost, a fix in the same cell changes
//// nothing, so the stored `community_recorded_at` and the WebSocket feed do
//// not reveal how often the collar wakes up.

import gleam/bit_array
import gleam/crypto
import gleam/float
import gleam/int
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/order
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/sharing.{
  type MapVisibility, Community, LostOnly, Private,
}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}

/// The advertised accuracy of an approximate position: the real fix is
/// always within this distance of the published point.
pub const approximate_radius_m = 150

const metres_per_degree = 111_320.0

const cell_size_m = 150.0

const jitter_radius_m = 40.0

/// Longitude cells stop shrinking near the poles.
const min_cos_latitude = 0.1

/// Mean Earth radius, the same sphere PostGIS uses for
/// `ST_DWithin(..., use_spheroid => false)`.
const earth_radius_m = 6_371_008.8

/// Domain separation for the location key derived from `SECRET_KEY_BASE`.
const location_key_label = "community-location-v1"

/// What another owner sees of a pet.
pub type CommunityPet {
  CommunityPet(
    pet_id: Uuid,
    name: String,
    /// The owner's optional public handle; `None` shows only the pet name.
    owner_handle: Option(String),
    /// `"lost"` while the pet is reported lost, else `"community"`.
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

/// The newest stored fix of a device (`devices.last_*`). Private: it never
/// reaches another owner.
pub type LastLocation {
  LastLocation(latitude: Float, longitude: Float, recorded_at: Timestamp)
}

/// The public projection of a device, as stored in `devices.community_*`.
pub type MaterializedProjection {
  MaterializedProjection(
    latitude: Float,
    longitude: Float,
    recorded_at: Timestamp,
    is_lost: Bool,
    is_approximate: Bool,
    /// `Some(150)` for approximate positions, `None` for exact ones.
    approximate_radius_m: Option(Int),
  )
}

/// How a write changed what other owners see of a pet.
pub type CommunityDiff {
  /// The pet appeared on, or changed on, the community map.
  CommunityPublished(pet: CommunityPet)
  /// The pet left the community map.
  CommunityRemoved
  /// Nothing other owners see changed: publish nothing.
  CommunityUnchanged
}

/// A spatial filter for `GET /api/v1/community/pets`, applied to the
/// published positions.
pub type Area {
  Anywhere
  BoundingBox(min_lat: Float, max_lat: Float, min_lng: Float, max_lng: Float)
  Circle(latitude: Float, longitude: Float, radius_m: Float)
}

// Visibility --------------------------------------------------------------------

/// The visibility rule, ignoring whether the device has a fix yet. `is_lost`
/// must already account for expiry (see `is_effectively_lost`).
pub fn is_visible_on_community_map(
  map_visibility: MapVisibility,
  is_lost: Bool,
) -> Bool {
  case map_visibility, is_lost {
    Community, _ -> True
    LostOnly, True -> True
    LostOnly, False -> False
    Private, _ -> False
  }
}

/// Whether a lost report is in force at `now`: reported and not expired.
pub fn is_effectively_lost(
  is_lost: Bool,
  lost_expires_at: Option(Timestamp),
  now: Timestamp,
) -> Bool {
  is_lost
  && case lost_expires_at {
    Some(expires_at) -> timestamp.compare(expires_at, now) == order.Gt
    None -> False
  }
}

// Projection ----------------------------------------------------------------------

/// What other owners should see of a device right now, or `None` when it is
/// hidden or has no fix yet. Exact while the pet is lost or when its owner
/// turned `approximate_location` off; the static owner-keyed anchor of its
/// cell otherwise.
pub fn project_for_storage(
  secret_key_base secret_key_base: String,
  owner_id owner_id: Uuid,
  map_visibility map_visibility: MapVisibility,
  approximate_location approximate_location: Bool,
  is_lost is_lost: Bool,
  lost_expires_at lost_expires_at: Option(Timestamp),
  now now: Timestamp,
  last_location last_location: Option(LastLocation),
) -> Option(MaterializedProjection) {
  let effective_lost = is_effectively_lost(is_lost, lost_expires_at, now)
  case
    last_location,
    is_visible_on_community_map(map_visibility, effective_lost)
  {
    Some(location), True ->
      case effective_lost || !approximate_location {
        True ->
          Some(MaterializedProjection(
            latitude: location.latitude,
            longitude: location.longitude,
            recorded_at: location.recorded_at,
            is_lost: effective_lost,
            is_approximate: False,
            approximate_radius_m: None,
          ))
        False -> {
          let #(latitude, longitude) =
            fuzz(
              secret_key_base,
              owner_id,
              location.latitude,
              location.longitude,
            )
          Some(MaterializedProjection(
            latitude:,
            longitude:,
            recorded_at: location.recorded_at,
            is_lost: False,
            is_approximate: True,
            approximate_radius_m: Some(approximate_radius_m),
          ))
        }
      }
    _, _ -> None
  }
}

/// Whether going from the stored projection `before` to `after` changes what
/// other owners see.
///
/// A lost pet publishes every advancing fix. Otherwise only the position,
/// the lost flag and the accuracy count: a new fix in the same cell changes
/// nothing, and callers then keep the stored projection (including its
/// `recorded_at`), so neither REST nor WebSocket clients can infer the
/// collar's wake cadence.
pub fn has_published_change(
  before: Option(MaterializedProjection),
  after: Option(MaterializedProjection),
) -> Bool {
  case before, after {
    Some(b), Some(a) ->
      case a.is_lost {
        True -> True
        False ->
          #(b.latitude, b.longitude, b.is_lost, b.is_approximate, {
            b.approximate_radius_m
          })
          != #(a.latitude, a.longitude, a.is_lost, a.is_approximate, {
            a.approximate_radius_m
          })
      }
    None, None -> False
    _, _ -> True
  }
}

/// Whether the stored projection must be replaced by `after`: it publishes
/// a change and is not identical to what is stored already (re-deriving the
/// projection of a lost pet without a new fix publishes nothing).
pub fn needs_update(
  before: Option(MaterializedProjection),
  after: Option(MaterializedProjection),
) -> Bool {
  before != after && has_published_change(before, after)
}

// Location fuzzing ----------------------------------------------------------------

/// `HMAC-SHA256(SECRET_KEY_BASE, "community-location-v1")`: the key of every
/// approximate-location anchor, separate from wisp's own uses of the secret.
fn location_key(secret_key_base: String) -> BitArray {
  crypto.hmac(
    bit_array.from_string(location_key_label),
    crypto.Sha256,
    bit_array.from_string(secret_key_base),
  )
}

/// The `#(row, column)` of the 150 m grid cell containing a fix.
pub fn cell(latitude: Float, longitude: Float) -> #(Int, Int) {
  let grid = grid_cell(latitude, longitude)
  #(float.truncate(grid.y), float.truncate(grid.x))
}

type GridCell {
  GridCell(
    y: Float,
    x: Float,
    center_lat: Float,
    center_lng: Float,
    lng_scale: Float,
  )
}

fn grid_cell(latitude: Float, longitude: Float) -> GridCell {
  // Rows are 150 m tall. Each row's cells are 150 m wide at the row's
  // centre latitude, so every fix in a row uses the same column grid.
  let cell_lat = cell_size_m /. metres_per_degree
  let y = float.floor(latitude /. cell_lat)
  let center_lat = { y +. 0.5 } *. cell_lat
  let lng_scale = metres_per_degree *. longitude_factor(center_lat)
  let cell_lng = cell_size_m /. lng_scale
  let x = float.floor(longitude /. cell_lng)
  let center_lng = { x +. 0.5 } *. cell_lng
  GridCell(y:, x:, center_lat:, center_lng:, lng_scale:)
}

/// The anchor published for an approximate fix: the centre of its 150 m
/// cell plus a uniform offset of at most 40 m that depends only on the
/// owner and the cell (see the module documentation).
pub fn fuzz(
  secret_key_base: String,
  owner_id: Uuid,
  latitude: Float,
  longitude: Float,
) -> #(Float, Float) {
  let grid = grid_cell(latitude, longitude)
  let message =
    "cell:"
    <> uuid.to_string(owner_id)
    <> ":"
    <> int.to_string(float.truncate(grid.y))
    <> ":"
    <> int.to_string(float.truncate(grid.x))
  let mac =
    crypto.hmac(
      bit_array.from_string(message),
      crypto.Sha256,
      location_key(secret_key_base),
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
  let fuzzed_lat = grid.center_lat +. r *. sin(theta) /. metres_per_degree
  let fuzzed_lng = grid.center_lng +. r *. cos(theta) /. grid.lng_scale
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

// JSON ----------------------------------------------------------------------------

/// `"lost"` or `"community"`, as `CommunityPet.status` reports it.
pub fn status(is_lost: Bool) -> String {
  case is_lost {
    True -> "lost"
    False -> "community"
  }
}

pub fn to_json(pet: CommunityPet) -> Json {
  json.object([
    #("pet_id", uuid.to_json(pet.pet_id)),
    #("name", json.string(pet.name)),
    #("owner_handle", json.nullable(pet.owner_handle, json.string)),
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
