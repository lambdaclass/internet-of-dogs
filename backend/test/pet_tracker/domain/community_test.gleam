import gleam/dict
import gleam/dynamic/decode
import gleam/float
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/community.{
  type LastLocation, type MaterializedProjection, CommunityPet, LastLocation,
  MaterializedProjection,
}
import pet_tracker/domain/sharing.{Community, LostOnly, Private}
import pet_tracker/domain/uuid.{type Uuid}

const secret = "test-secret-key-base-0123456789abcdef0123456789"

fn id(raw: String) -> Uuid {
  let assert Ok(id) = uuid.parse(raw)
  id
}

fn owner_a() -> Uuid {
  id("0f8fad5b-d9cb-469f-a165-70867728950e")
}

fn owner_b() -> Uuid {
  id("7c9e6679-7425-40de-944b-e07fc1f90ae7")
}

fn device_a() -> Uuid {
  id("16fd2706-8baf-433b-82eb-8c7fada847da")
}

/// 2026-01-01T00:00:00Z plus `seconds`.
fn at(seconds: Int) -> Timestamp {
  timestamp.from_unix_seconds(1_767_225_600 + seconds)
}

fn fix(latitude: Float, longitude: Float, seconds: Int) -> Option(LastLocation) {
  Some(LastLocation(latitude:, longitude:, recorded_at: at(seconds)))
}

/// The projection of an owner's device with the given settings at `at(0)`.
fn project(
  owner_id owner_id: Uuid,
  map_visibility map_visibility: sharing.MapVisibility,
  approximate_location approximate_location: Bool,
  is_lost is_lost: Bool,
  lost_expires_at lost_expires_at: Option(Timestamp),
  last_location last_location: Option(LastLocation),
) -> Option(MaterializedProjection) {
  community.project_for_storage(
    secret_key_base: secret,
    owner_id:,
    map_visibility:,
    approximate_location:,
    is_lost:,
    lost_expires_at:,
    now: at(0),
    last_location:,
  )
}

/// A `community`, approximate, not lost projection of `owner_id`'s fix.
fn approximate(
  owner_id: Uuid,
  latitude: Float,
  longitude: Float,
  seconds: Int,
) -> MaterializedProjection {
  let assert Some(projection) =
    project(
      owner_id:,
      map_visibility: Community,
      approximate_location: True,
      is_lost: False,
      lost_expires_at: None,
      last_location: fix(latitude, longitude, seconds),
    )
  projection
}

/// A lost report that is still in force at `at(0)`.
fn lost_until() -> Option(Timestamp) {
  Some(at(86_400))
}

// Visibility ----------------------------------------------------------------------

pub fn visibility_rule_test() {
  assert community.is_visible_on_community_map(Community, False)
  assert community.is_visible_on_community_map(Community, True)
  assert community.is_visible_on_community_map(LostOnly, True)
  assert !community.is_visible_on_community_map(LostOnly, False)
  assert !community.is_visible_on_community_map(Private, False)
  assert !community.is_visible_on_community_map(Private, True)
}

pub fn lost_reports_expire_test() {
  assert community.is_effectively_lost(True, Some(at(1)), at(0))
  assert !community.is_effectively_lost(True, Some(at(0)), at(0))
  assert !community.is_effectively_lost(True, Some(at(-1)), at(0))
  assert !community.is_effectively_lost(True, None, at(0))
  assert !community.is_effectively_lost(False, Some(at(1)), at(0))
}

pub fn hidden_pets_have_no_projection_test() {
  let location = fix(-34.6037, -58.3816, 30)
  // No fix yet.
  assert project(
      owner_id: owner_a(),
      map_visibility: Community,
      approximate_location: True,
      is_lost: True,
      lost_expires_at: lost_until(),
      last_location: None,
    )
    == None
  // Private, even while lost.
  assert project(
      owner_id: owner_a(),
      map_visibility: Private,
      approximate_location: False,
      is_lost: True,
      lost_expires_at: lost_until(),
      last_location: location,
    )
    == None
  // Lost only, not lost.
  assert project(
      owner_id: owner_a(),
      map_visibility: LostOnly,
      approximate_location: True,
      is_lost: False,
      lost_expires_at: None,
      last_location: location,
    )
    == None
  // Lost only, with an expired report.
  assert project(
      owner_id: owner_a(),
      map_visibility: LostOnly,
      approximate_location: True,
      is_lost: True,
      lost_expires_at: Some(at(0)),
      last_location: location,
    )
    == None
}

pub fn lost_pets_are_exact_test() {
  [Community, LostOnly]
  |> list.each(fn(map_visibility) {
    assert project(
        owner_id: owner_a(),
        map_visibility:,
        approximate_location: True,
        is_lost: True,
        lost_expires_at: lost_until(),
        last_location: fix(-34.6037, -58.3816, 30),
      )
      == Some(MaterializedProjection(
        latitude: -34.6037,
        longitude: -58.3816,
        recorded_at: at(30),
        is_lost: True,
        is_approximate: False,
        approximate_radius_m: None,
      ))
  })
}

pub fn community_pets_are_approximate_test() {
  let projection = approximate(owner_a(), -34.6037, -58.3816, 30)
  assert !projection.is_lost
  assert projection.is_approximate
  assert projection.approximate_radius_m == Some(150)
  assert projection.recorded_at == at(30)
  assert #(projection.latitude, projection.longitude) != #(-34.6037, -58.3816)
  assert community.distance_m(#(-34.6037, -58.3816), #(
      projection.latitude,
      projection.longitude,
    ))
    <=. 150.0
}

pub fn owners_can_opt_out_of_approximation_test() {
  assert project(
      owner_id: owner_a(),
      map_visibility: Community,
      approximate_location: False,
      is_lost: False,
      lost_expires_at: None,
      last_location: fix(-34.6037, -58.3816, 30),
    )
    == Some(MaterializedProjection(
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: at(30),
      is_lost: False,
      is_approximate: False,
      approximate_radius_m: None,
    ))
}

/// T5: `tracking_mode` is not an input of the projection at all; only the
/// explicit, unexpired lost report makes a pet exact or reveals a
/// `lost_only` pet.
pub fn live_tracking_is_decoupled_from_lost_test() {
  let location = fix(-34.6037, -58.3816, 30)
  // A Live-cadence pet that is not reported lost stays approximate...
  let assert Some(not_lost) =
    project(
      owner_id: owner_a(),
      map_visibility: Community,
      approximate_location: True,
      is_lost: False,
      lost_expires_at: None,
      last_location: location,
    )
  assert not_lost.is_approximate && !not_lost.is_lost
  // ...and hidden when lost_only.
  assert project(
      owner_id: owner_a(),
      map_visibility: LostOnly,
      approximate_location: True,
      is_lost: False,
      lost_expires_at: None,
      last_location: location,
    )
    == None
  // Reported lost: exact for community and lost_only, hidden when private.
  [Community, LostOnly]
  |> list.each(fn(map_visibility) {
    let assert Some(lost) =
      project(
        owner_id: owner_a(),
        map_visibility:,
        approximate_location: True,
        is_lost: True,
        lost_expires_at: lost_until(),
        last_location: location,
      )
    assert lost.is_lost && !lost.is_approximate
    assert #(lost.latitude, lost.longitude) == #(-34.6037, -58.3816)
  })
  // An expired report counts as not lost: approximate again.
  let assert Some(expired) =
    project(
      owner_id: owner_a(),
      map_visibility: Community,
      approximate_location: True,
      is_lost: True,
      lost_expires_at: Some(at(-1)),
      last_location: location,
    )
  assert expired == not_lost
}

// Static owner-keyed anchors -----------------------------------------------------------

/// The south-west corner and size in degrees of the 150 m cell containing a
/// fix, as `#(min_lat, min_lng, cell_lat, cell_lng)`.
fn cell_bounds(
  latitude: Float,
  longitude: Float,
) -> #(Float, Float, Float, Float) {
  let cell_lat = 150.0 /. 111_320.0
  let #(row, column) = community.cell(latitude, longitude)
  let center_lat = { int.to_float(row) +. 0.5 } *. cell_lat
  let cell_lng =
    150.0 /. { 111_320.0 *. float.max(cos(center_lat *. pi() /. 180.0), 0.1) }
  #(
    int.to_float(row) *. cell_lat,
    int.to_float(column) *. cell_lng,
    { cell_lat },
    cell_lng,
  )
}

/// A deterministic pseudo-random fraction in [0.02, 0.98).
fn fraction(seed: Int) -> Float {
  let value = { seed * 7919 + 104_729 } % 9973
  0.02 +. 0.96 *. int.to_float(value) /. 9973.0
}

/// T2: any number of fixes anywhere inside one cell, at any time, publish
/// exactly one point, so averaging reports converges to the anchor, never to
/// the real position.
pub fn averaging_converges_to_one_anchor_test() {
  let #(min_lat, min_lng, cell_lat, cell_lng) = cell_bounds(-34.6037, -58.3816)
  let points =
    range(0, 149)
    |> list.map(fn(i) {
      let latitude = min_lat +. fraction(i) *. cell_lat
      let longitude = min_lng +. fraction(i * 31 + 7) *. cell_lng
      assert community.cell(latitude, longitude)
        == community.cell(-34.6037, -58.3816)
      // Uploads spread over about a month, every 4h 57m.
      let projection =
        approximate(owner_a(), latitude, longitude, i * 17_820 + i)
      #(projection.latitude, projection.longitude)
    })
    |> list.unique
  assert points
    == [
      community.fuzz(secret, owner_a(), -34.6037, -58.3816),
    ]
}

/// T4: anchors are keyed by owner, never by device: two pets of one
/// household in one cell share one point, and other owners get other points.
pub fn anchors_are_keyed_by_owner_test() {
  let #(min_lat, min_lng, cell_lat, cell_lng) = cell_bounds(-34.6037, -58.3816)
  let first =
    approximate(
      owner_a(),
      min_lat +. 0.2 *. cell_lat,
      min_lng +. 0.3 *. cell_lng,
      0,
    )
  let second =
    approximate(
      owner_a(),
      min_lat +. 0.8 *. cell_lat,
      min_lng +. 0.9 *. cell_lng,
      600,
    )
  assert #(first.latitude, first.longitude)
    == #(second.latitude, second.longitude)
  let other =
    approximate(
      owner_b(),
      min_lat +. 0.2 *. cell_lat,
      min_lng +. 0.3 *. cell_lng,
      0,
    )
  assert #(first.latitude, first.longitude)
    != #(other.latitude, other.longitude)
  // The anchor takes no device id at all, and a different secret moves it.
  assert community.fuzz(secret, owner_a(), -34.6037, -58.3816)
    != community.fuzz(
      "another-secret-key-base-0123456789abcdef",
      owner_a(),
      -34.6037,
      -58.3816,
    )
}

pub fn anchors_differ_between_cells_test() {
  // Neighbouring cells of one owner get unrelated offsets.
  let points =
    range(0, 49)
    |> list.map(fn(step) {
      let projection =
        approximate(
          owner_a(),
          -34.6037 +. int.to_float(step) *. 0.0014,
          -58.3816,
          0,
        )
      let #(row, _) = community.cell(projection.latitude, projection.longitude)
      let center = { int.to_float(row) +. 0.5 } *. { 150.0 /. 111_320.0 }
      projection.latitude -. center
    })
    |> list.unique
  assert list.length(points) > 45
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

pub fn anchors_stay_within_150_m_test() {
  let fixes = sample_fixes()
  assert list.length(fixes) > 800
  list.each(fixes, fn(fix) {
    [owner_a(), owner_b()]
    |> list.each(fn(owner_id) {
      let projection = approximate(owner_id, fix.0, fix.1, 0)
      let distance =
        community.distance_m(fix, #(projection.latitude, projection.longitude))
      assert distance <=. 150.0 as string.inspect(#(fix, distance))
      assert projection.latitude >=. -90.0 && projection.latitude <=. 90.0
      assert projection.longitude >=. -180.0 && projection.longitude <=. 180.0
    })
  })
}

// Change detection ----------------------------------------------------------------

/// T7: a non-lost pet that stays in its cell publishes nothing; crossing a
/// cell, being lost, appearing and disappearing all publish.
pub fn change_detection_test() {
  let #(min_lat, min_lng, cell_lat, cell_lng) = cell_bounds(-34.6037, -58.3816)
  let inside = fn(i) {
    approximate(
      owner_a(),
      min_lat +. fraction(i) *. cell_lat,
      min_lng +. fraction(i + 11) *. cell_lng,
      i * 300,
    )
  }
  let first = inside(0)
  // Repeated same-cell fixes, minutes to hours apart: no change.
  range(1, 30)
  |> list.each(fn(i) {
    let next = inside(i)
    assert next.recorded_at != first.recorded_at
    assert !community.has_published_change(Some(first), Some(next))
    assert !community.needs_update(Some(first), Some(next))
  })
  // Crossing into the next cell north.
  let crossed =
    approximate(owner_a(), min_lat +. 1.5 *. cell_lat, min_lng, 9000)
  assert community.has_published_change(Some(first), Some(crossed))
  // Lost: every advancing fix, even at the same spot.
  let lost =
    MaterializedProjection(
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: at(30),
      is_lost: True,
      is_approximate: False,
      approximate_radius_m: None,
    )
  let later = MaterializedProjection(..lost, recorded_at: at(60))
  assert community.has_published_change(Some(lost), Some(later))
  assert community.needs_update(Some(lost), Some(later))
  // ...but re-deriving the same lost projection stores nothing.
  assert !community.needs_update(Some(lost), Some(lost))
  // Found, approximate again in the same place: a change.
  assert community.has_published_change(Some(lost), Some(first))
  // Exact (approximate_location off) pets publish when the fix moves.
  let exact =
    MaterializedProjection(..lost, is_lost: False, recorded_at: at(90))
  let moved = MaterializedProjection(..exact, latitude: -34.6038)
  assert community.has_published_change(Some(exact), Some(moved))
  assert !community.has_published_change(
    Some(exact),
    Some(MaterializedProjection(..exact, recorded_at: at(120))),
  )
  // Appearing, disappearing, and staying hidden.
  assert community.has_published_change(None, Some(first))
  assert community.has_published_change(Some(first), None)
  assert !community.has_published_change(None, None)
  assert !community.needs_update(None, None)
}

// Spatial helpers -------------------------------------------------------------------

pub fn distance_test() {
  // One degree of latitude on the PostGIS sphere.
  let degree = community.distance_m(#(0.0, 0.0), #(1.0, 0.0))
  assert float.absolute_value(degree -. 111_195.08) <. 0.1
  assert community.distance_m(#(10.0, 179.9999), #(10.0, -179.9999)) <. 25.0
}

pub fn cell_test() {
  let #(row, column) = community.cell(-34.6037, -58.3816)
  assert row == -25_681
  assert column < 0
  // About 150 m north is the next row.
  assert community.cell(-34.6037 +. 150.0 /. 111_320.0, -58.3816).0 == row + 1
}

// JSON ----------------------------------------------------------------------------

fn pet(owner_handle: Option(String)) -> community.CommunityPet {
  CommunityPet(
    pet_id: device_a(),
    name: "Luna",
    owner_handle:,
    status: community.status(False),
    is_lost: False,
    latitude: -34.6,
    longitude: -58.38,
    is_approximate: True,
    approximate_radius_m: Some(150),
    recorded_at: at(0),
  )
}

pub fn to_json_has_only_public_fields_test() {
  let encoded = json.to_string(community.to_json(pet(Some("Ana"))))
  let assert Ok(fields) =
    json.parse(encoded, decode.dict(decode.string, decode.dynamic))
  assert list.sort(dict.keys(fields), string.compare)
    == [
      "approximate_radius_m", "is_approximate", "is_lost", "latitude",
      "longitude", "name", "owner_handle", "pet_id", "recorded_at", "status",
    ]
  assert json.parse(encoded, decode.at(["approximate_radius_m"], decode.int))
    == Ok(150)
  assert json.parse(encoded, decode.at(["owner_handle"], decode.string))
    == Ok("Ana")
  assert json.parse(encoded, decode.at(["status"], decode.string))
    == Ok("community")
  let exact =
    CommunityPet(
      ..pet(None),
      status: community.status(True),
      is_lost: True,
      is_approximate: False,
      approximate_radius_m: None,
    )
  let encoded = json.to_string(community.to_json(exact))
  assert json.parse(
      encoded,
      decode.at(["approximate_radius_m"], decode.optional(decode.int)),
    )
    == Ok(None)
  assert json.parse(
      encoded,
      decode.at(["owner_handle"], decode.optional(decode.string)),
    )
    == Ok(None)
  assert json.parse(encoded, decode.at(["status"], decode.string)) == Ok("lost")
  assert !string.contains(encoded, "display_name")
}

/// `[from, from + 1, ..., to]`.
fn range(from: Int, to: Int) -> List(Int) {
  case from > to {
    True -> []
    False -> [from, ..range(from + 1, to)]
  }
}

@external(erlang, "math", "cos")
fn cos(x: Float) -> Float

@external(erlang, "math", "pi")
fn pi() -> Float
