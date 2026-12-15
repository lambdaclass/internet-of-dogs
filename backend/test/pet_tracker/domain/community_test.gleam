import gleam/dict
import gleam/dynamic/decode
import gleam/float
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/community.{
  type Snapshot, BoundingBox, Circle, CommunityPet, LastLocation, Projection,
  Snapshot,
}
import pet_tracker/domain/device_config.{Eco, Live, Normal}
import pet_tracker/domain/sharing.{Community, LostOnly, Private}
import pet_tracker/domain/uuid.{type Uuid}

const secret = "test-secret-key-base-0123456789abcdef0123456789"

fn id(raw: String) -> Uuid {
  let assert Ok(id) = uuid.parse(raw)
  id
}

fn device_a() -> Uuid {
  id("0f8fad5b-d9cb-469f-a165-70867728950e")
}

fn device_b() -> Uuid {
  id("7c9e6679-7425-40de-944b-e07fc1f90ae7")
}

/// 2026-01-01T00:00:00Z, the start of a 15-minute bucket.
fn at(seconds: Int) -> Timestamp {
  timestamp.from_unix_seconds(1_767_225_600 + seconds)
}

fn project(
  device_id: Uuid,
  latitude: Float,
  longitude: Float,
  recorded_at: Timestamp,
) -> community.Projection {
  community.project_coordinates(
    secret_key_base: secret,
    device_id:,
    latitude:,
    longitude:,
    recorded_at:,
    tracking_mode: Normal,
    approximate_location: True,
  )
}

fn snapshot(
  visibility: sharing.MapVisibility,
  mode: device_config.TrackingMode,
) -> Snapshot {
  Snapshot(
    pet_id: device_a(),
    name: "Luna",
    owner_id: device_b(),
    owner_display_name: "Ana",
    map_visibility: visibility,
    approximate_location: True,
    tracking_mode: mode,
    last_location: Some(LastLocation(
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: at(30),
    )),
  )
}

// Visibility ----------------------------------------------------------------------

pub fn visibility_rule_test() {
  assert community.is_visible_on_community_map(Community, Normal)
  assert community.is_visible_on_community_map(Community, Eco)
  assert community.is_visible_on_community_map(Community, Live)
  assert community.is_visible_on_community_map(LostOnly, Live)
  assert !community.is_visible_on_community_map(LostOnly, Normal)
  assert !community.is_visible_on_community_map(LostOnly, Eco)
  assert !community.is_visible_on_community_map(Private, Normal)
  assert !community.is_visible_on_community_map(Private, Live)
}

pub fn from_device_snapshot_hides_invisible_pets_test() {
  assert community.from_device_snapshot(snapshot(Private, Live), secret) == None
  assert community.from_device_snapshot(snapshot(LostOnly, Normal), secret)
    == None
  let without_fix = Snapshot(..snapshot(Community, Normal), last_location: None)
  assert community.from_device_snapshot(without_fix, secret) == None
  assert !community.is_visible(without_fix)
  assert community.is_visible(snapshot(LostOnly, Live))
}

pub fn lost_pets_are_exact_test() {
  let assert Some(pet) =
    community.from_device_snapshot(snapshot(LostOnly, Live), secret)
  assert pet
    == CommunityPet(
      pet_id: device_a(),
      name: "Luna",
      owner_display_name: "Ana",
      status: "lost",
      is_lost: True,
      latitude: -34.6037,
      longitude: -58.3816,
      is_approximate: False,
      approximate_radius_m: None,
      recorded_at: at(30),
    )
}

pub fn community_pets_are_approximate_test() {
  let assert Some(pet) =
    community.from_device_snapshot(snapshot(Community, Normal), secret)
  assert pet.status == "community"
  assert !pet.is_lost
  assert pet.is_approximate
  assert pet.approximate_radius_m == Some(150)
  assert #(pet.latitude, pet.longitude) != #(-34.6037, -58.3816)
  assert community.distance_m(#(-34.6037, -58.3816), #(
      pet.latitude,
      pet.longitude,
    ))
    <=. 150.0
}

pub fn owners_can_opt_out_of_approximation_test() {
  let exact = Snapshot(..snapshot(Community, Eco), approximate_location: False)
  let assert Some(pet) = community.from_device_snapshot(exact, secret)
  assert #(pet.latitude, pet.longitude, pet.is_approximate)
    == #(-34.6037, -58.3816, False)
  assert pet.approximate_radius_m == None
}

// Fuzzing -------------------------------------------------------------------------

pub fn fuzzing_is_deterministic_within_a_bucket_and_cell_test() {
  let first = project(device_a(), -34.6037, -58.3816, at(10))
  assert first == project(device_a(), -34.6037, -58.3816, at(10))
  // Any other moment of the same 15-minute bucket.
  assert first == project(device_a(), -34.6037, -58.3816, at(899))
  // Any other fix in the same 150 m cell (here about 1 m away): the reported
  // point depends only on the cell, so averaging cannot recover the fix.
  assert first == project(device_a(), -34.60369, -58.38159, at(500))
}

pub fn fuzzing_differs_across_devices_buckets_and_secrets_test() {
  let first = project(device_a(), -34.6037, -58.3816, at(10))
  assert first != project(device_b(), -34.6037, -58.3816, at(10))
  assert first != project(device_a(), -34.6037, -58.3816, at(900))
  assert first
    != community.project_coordinates(
      secret_key_base: "another-secret-key-base-0123456789abcdef",
      device_id: device_a(),
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: at(10),
      tracking_mode: Normal,
      approximate_location: True,
    )
}

pub fn live_mode_bypasses_fuzzing_test() {
  assert community.project_coordinates(
      secret_key_base: secret,
      device_id: device_a(),
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: at(10),
      tracking_mode: Live,
      approximate_location: True,
    )
    == Projection(
      latitude: -34.6037,
      longitude: -58.3816,
      is_approximate: False,
      approximate_radius_m: None,
    )
}

/// Fixes all over the globe, including both poles and the antimeridian.
fn sample_fixes() -> List(#(Float, Float)) {
  let latitudes =
    range(0, 34)
    |> list.map(fn(i) { -84.7 +. int.to_float(i) *. 4.97 })
    |> list.append([-89.99, -89.9, -0.0001, 0.0, 0.0001, 89.9, 89.99])
  let longitudes =
    range(0, 15)
    |> list.map(fn(i) { -179.37 +. int.to_float(i) *. 23.91 })
    |> list.append([-180.0, -179.9999, 179.9999, 180.0, 0.0])
  list.flat_map(latitudes, fn(lat) {
    list.map(longitudes, fn(lng) { #(lat, lng) })
  })
}

pub fn fuzzed_points_stay_within_150_m_test() {
  let fixes = sample_fixes()
  assert list.length(fixes) > 800
  list.each(fixes, fn(fix) {
    list.each([at(0), at(901), at(86_400 * 37 + 5)], fn(recorded_at) {
      let projection = project(device_a(), fix.0, fix.1, recorded_at)
      let distance =
        community.distance_m(fix, #(projection.latitude, projection.longitude))
      assert distance <=. 150.0 as string.inspect(#(fix, distance))
      assert projection.latitude >=. -90.0 && projection.latitude <=. 90.0
      assert projection.longitude >=. -180.0 && projection.longitude <=. 180.0
      assert projection.is_approximate
      assert projection.approximate_radius_m == Some(150)
    })
  })
}

pub fn fuzzed_points_are_spread_out_test() {
  // Over many buckets the jitter is not stuck at the cell centre.
  let points =
    range(0, 49)
    |> list.map(fn(bucket) {
      let projection = project(device_a(), -34.6037, -58.3816, at(bucket * 900))
      #(projection.latitude, projection.longitude)
    })
    |> list.unique
  assert list.length(points) > 45
}

// Spatial filtering ---------------------------------------------------------------

fn pet_at(latitude: Float, longitude: Float) -> community.CommunityPet {
  CommunityPet(
    pet_id: device_a(),
    name: "Luna",
    owner_display_name: "Ana",
    status: "community",
    is_lost: False,
    latitude:,
    longitude:,
    is_approximate: True,
    approximate_radius_m: Some(150),
    recorded_at: at(0),
  )
}

pub fn is_in_area_test() {
  let pet = pet_at(-34.6, -58.38)
  assert community.is_in_area(pet, community.Anywhere)
  assert community.is_in_area(
    pet,
    BoundingBox(
      min_lat: -34.61,
      max_lat: -34.59,
      min_lng: -58.39,
      max_lng: -58.37,
    ),
  )
  assert !community.is_in_area(
    pet,
    BoundingBox(
      min_lat: -34.59,
      max_lat: -34.58,
      min_lng: -58.39,
      max_lng: -58.37,
    ),
  )
  assert community.is_in_area(
    pet,
    Circle(latitude: -34.601, longitude: -58.38, radius_m: 120.0),
  )
  assert !community.is_in_area(
    pet,
    Circle(latitude: -34.601, longitude: -58.38, radius_m: 100.0),
  )
}

pub fn distance_test() {
  // One degree of latitude on the PostGIS sphere.
  let degree = community.distance_m(#(0.0, 0.0), #(1.0, 0.0))
  assert float.absolute_value(degree -. 111_195.08) <. 0.1
  assert community.distance_m(#(10.0, 179.9999), #(10.0, -179.9999)) <. 25.0
}

/// The database prefilter widens the requested area by more than any fuzzing
/// offset, so a pet whose reported point lies in the area is never dropped
/// because of where its real fix is.
pub fn prefilter_margins_cover_every_offset_test() {
  list.each(sample_fixes(), fn(fix) {
    let projection = project(device_b(), fix.0, fix.1, at(1800))
    let #(lat, lng) = #(projection.latitude, projection.longitude)
    // A tiny box around the reported point, expanded like the SQL does.
    let #(dx, dy) = community.bounding_box_margin(min_lat: lat, max_lat: lat)
    let lng_gap = float.absolute_value(fix.1 -. lng)
    let lng_gap = float.min(lng_gap, 360.0 -. lng_gap)
    assert float.absolute_value(fix.0 -. lat) <=. dy as string.inspect(fix)
    assert lng_gap <=. dx as string.inspect(fix)
    // A zero-radius circle around the reported point.
    assert community.distance_m(fix, #(lat, lng))
      <=. community.radius_prefilter_margin_m
  })
}

pub fn bounding_box_margin_test() {
  assert community.bounding_box_margin(min_lat: -1.0, max_lat: 1.0)
    == #(0.002, 0.002)
  let #(dx_mid, _) = community.bounding_box_margin(min_lat: 59.0, max_lat: 60.0)
  let #(dx_high, _) =
    community.bounding_box_margin(min_lat: -80.0, max_lat: 0.0)
  assert dx_mid >. 0.0035 && dx_mid <. 0.0037
  assert dx_high >. dx_mid
  let #(dx_pole, _) = community.bounding_box_margin(min_lat: 0.0, max_lat: 90.0)
  assert dx_pole <=. 180.0
}

// JSON ----------------------------------------------------------------------------

pub fn to_json_has_only_public_fields_test() {
  let encoded = json.to_string(community.to_json(pet_at(-34.6, -58.38)))
  let assert Ok(fields) =
    json.parse(encoded, decode.dict(decode.string, decode.dynamic))
  assert list.sort(dict.keys(fields), string.compare)
    == [
      "approximate_radius_m", "is_approximate", "is_lost", "latitude",
      "longitude", "name", "owner_display_name", "pet_id", "recorded_at",
      "status",
    ]
  assert json.parse(encoded, decode.at(["approximate_radius_m"], decode.int))
    == Ok(150)
  let exact =
    CommunityPet(
      ..pet_at(-34.6, -58.38),
      is_approximate: False,
      approximate_radius_m: None,
    )
  assert json.parse(
      json.to_string(community.to_json(exact)),
      decode.at(["approximate_radius_m"], decode.optional(decode.int)),
    )
    == Ok(None)
}

/// `[from, from + 1, ..., to]`.
fn range(from: Int, to: Int) -> List(Int) {
  case from > to {
    True -> []
    False -> [from, ..range(from + 1, to)]
  }
}
