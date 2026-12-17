import gleam/float
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/order
import gleam/time/timestamp
import pet_tracker/domain/alert
import pet_tracker/domain/geofence.{
  Advance, IgnoreStale, RecordInitial, ZoneState, ZoneStatus,
}
import pet_tracker/domain/polygon
import pet_tracker/domain/uuid

fn at(seconds: Int) -> timestamp.Timestamp {
  timestamp.from_unix_seconds(1_767_225_600 + seconds)
}

pub fn first_observation_records_state_without_alert_test() {
  assert geofence.decide(prior: None, is_inside: True, recorded_at: at(0))
    == RecordInitial
  assert geofence.decide(prior: None, is_inside: False, recorded_at: at(0))
    == RecordInitial
}

pub fn inside_to_inside_has_no_alert_test() {
  let prior = Some(ZoneState(is_inside: True, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: True, recorded_at: at(30))
    == Advance(alert: None)
}

pub fn inside_to_outside_raises_exit_alert_test() {
  let prior = Some(ZoneState(is_inside: True, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(30))
    == Advance(alert: Some(alert.ExitedSafeZone))
}

pub fn outside_to_outside_has_no_alert_test() {
  let prior = Some(ZoneState(is_inside: False, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(30))
    == Advance(alert: None)
}

pub fn outside_to_inside_raises_enter_alert_test() {
  let prior = Some(ZoneState(is_inside: False, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: True, recorded_at: at(30))
    == Advance(alert: Some(alert.EnteredSafeZone))
}

pub fn same_timestamp_counts_as_current_test() {
  let prior = Some(ZoneState(is_inside: True, updated_at: at(30)))
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(30))
    == Advance(alert: Some(alert.ExitedSafeZone))
}

pub fn out_of_order_point_is_ignored_test() {
  // The device is known to be outside as of t=60. A late point from t=10 that
  // was inside must neither overwrite the state nor raise "entered".
  let prior = Some(ZoneState(is_inside: False, updated_at: at(60)))
  assert geofence.decide(prior:, is_inside: True, recorded_at: at(10))
    == IgnoreStale
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(10))
    == IgnoreStale
}

pub fn status_to_json_rounds_distance_test() {
  let assert Ok(zone_id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let status =
    ZoneStatus(
      safe_zone_id: zone_id,
      name: "Home Yard",
      inside: True,
      distance_m: 12.34567,
    )
  assert json.to_string(geofence.status_to_json(status))
    == "{\"safe_zone_id\":\"11111111-2222-4333-8444-555555555555\",\"name\":\"Home Yard\",\"inside\":true,\"distance_m\":12.35}"
}

// Property: polygons keep the out-of-order-safe state machine ---------------------
//
// Random point sequences (interior, concave notch, exterior and boundary
// points; out-of-order and duplicate timestamps) are fed through
// `polygon.contains` and `geofence.decide` the way ingestion applies them.
// The alerts must equal those of a reference model that knows each point's
// region by construction: a point is applied when no earlier applied point
// is newer, and every change of inside/outside between consecutive applied
// points is an alert.

/// A deterministic 64-bit linear congruential generator.
type Rng {
  Rng(state: Int)
}

fn next_bits(rng: Rng) -> #(Int, Rng) {
  let state =
    int.bitwise_and(
      rng.state * 6_364_136_223_846_793_005 + 1_442_695_040_888_963_407,
      0xFFFFFFFFFFFFFFFF,
    )
  // The high 53 bits: the low bits of an LCG have short periods.
  #(int.bitwise_shift_right(state, 11), Rng(state))
}

fn uniform(rng: Rng, low: Float, high: Float) -> #(Float, Rng) {
  let #(bits, rng) = next_bits(rng)
  let unit = int.to_float(bits) /. 9_007_199_254_740_992.0
  #(low +. unit *. { high -. low }, rng)
}

fn below(rng: Rng, bound: Int) -> #(Int, Rng) {
  let #(bits, rng) = next_bits(rng)
  #(bits % bound, rng)
}

fn pick(rng: Rng, items: List(a)) -> #(a, Rng) {
  let #(index, rng) = below(rng, list.length(items))
  let assert [item, ..] = list.drop(items, index)
  #(item, rng)
}

/// A rectangle in latitude and planar longitude `x` (shifted to 0..360 for
/// rings across the antimeridian).
type Rect {
  Rect(min_lat: Float, max_lat: Float, min_x: Float, max_x: Float)
}

type Region {
  Interior
  Notch
  Exterior
  Boundary
}

type Fixture {
  Fixture(
    name: String,
    polygon: polygon.Polygon,
    /// The closed ring as (lat, x), in the order given to `polygon.validate`.
    ring: List(#(Float, Float)),
    interior: List(Rect),
    notch: List(Rect),
    exterior: List(Rect),
  )
}

type Sample {
  Sample(
    index: Int,
    lat: Float,
    lng: Float,
    at: timestamp.Timestamp,
    region: Region,
  )
}

/// Coordinates in units of `unit` degrees from (`lat`, `x`).
type Frame {
  Frame(lat: Float, x: Float, unit: Float)
}

fn wrap(x: Float) -> Float {
  case x >. 180.0 {
    True -> x -. 360.0
    False -> x
  }
}

fn rect(frame: Frame, lat: #(Float, Float), x: #(Float, Float)) -> Rect {
  Rect(
    min_lat: frame.lat +. lat.0 *. frame.unit,
    max_lat: frame.lat +. lat.1 *. frame.unit,
    min_x: frame.x +. x.0 *. frame.unit,
    max_x: frame.x +. x.1 *. frame.unit,
  )
}

/// Rectangles around a `height` x `width` bounding box, 0.05 units away.
fn around(frame: Frame, height: Float, width: Float) -> List(Rect) {
  [
    rect(frame, #(-2.0, -0.05), #(-2.0, width +. 2.0)),
    rect(frame, #(height +. 0.05, height +. 2.0), #(-2.0, width +. 2.0)),
    rect(frame, #(-2.0, height +. 2.0), #(-2.0, -0.05)),
    rect(frame, #(-2.0, height +. 2.0), #(width +. 0.05, width +. 2.0)),
  ]
}

/// `units` is the counter-clockwise open ring as (lat, x) units.
fn fixture(
  name: String,
  frame: Frame,
  units: List(#(Float, Float)),
  clockwise clockwise: Bool,
  interior interior: List(Rect),
  notch notch: List(Rect),
  exterior exterior: List(Rect),
) -> Fixture {
  let open =
    list.map(units, fn(point) {
      #(frame.lat +. point.0 *. frame.unit, frame.x +. point.1 *. frame.unit)
    })
  let assert [first, ..] = open
  let closed = list.append(open, [first])
  let ring = case clockwise {
    True -> list.reverse(closed)
    False -> closed
  }
  // For x in (180, 360), x - 360 and its shift back by +360 are exact
  // (Sterbenz), so the polygon sees exactly these planar coordinates.
  let assert Ok(validated) =
    polygon.validate(
      list.map(ring, fn(point) {
        polygon.Vertex(lat: point.0, lng: wrap(point.1))
      }),
    )
  Fixture(name:, polygon: validated, ring:, interior:, notch:, exterior:)
}

fn l_fixture(name: String, frame: Frame, clockwise: Bool) -> Fixture {
  fixture(
    name,
    frame,
    [
      #(0.0, 0.0),
      #(0.0, 4.0),
      #(1.5, 4.0),
      #(1.5, 1.5),
      #(4.0, 1.5),
      #(4.0, 0.0),
    ],
    clockwise:,
    interior: [
      rect(frame, #(0.05, 1.45), #(0.05, 3.95)),
      rect(frame, #(0.05, 3.95), #(0.05, 1.45)),
    ],
    notch: [rect(frame, #(1.55, 3.95), #(1.55, 3.95))],
    exterior: around(frame, 4.0, 4.0),
  )
}

fn u_fixture(name: String, frame: Frame, clockwise: Bool) -> Fixture {
  fixture(
    name,
    frame,
    [
      #(0.0, 0.0),
      #(0.0, 5.0),
      #(4.0, 5.0),
      #(4.0, 3.5),
      #(1.5, 3.5),
      #(1.5, 1.5),
      #(4.0, 1.5),
      #(4.0, 0.0),
    ],
    clockwise:,
    interior: [
      rect(frame, #(0.05, 1.45), #(0.05, 4.95)),
      rect(frame, #(0.05, 3.95), #(0.05, 1.45)),
      rect(frame, #(0.05, 3.95), #(3.55, 4.95)),
    ],
    notch: [rect(frame, #(1.55, 3.99), #(1.55, 3.45))],
    exterior: around(frame, 4.0, 5.0),
  )
}

fn fixtures() -> List(Fixture) {
  let buenos_aires = Frame(lat: -34.6, x: -58.38, unit: 0.001)
  // Both Fiji frames put the notch across 180.
  let fiji_l = Frame(lat: -17.0, x: 179.8, unit: 0.1)
  let fiji_u = Frame(lat: -17.0, x: 179.75, unit: 0.1)
  [
    l_fixture("concave L, counter-clockwise", buenos_aires, False),
    l_fixture("concave L, clockwise", buenos_aires, True),
    u_fixture("concave U, counter-clockwise", buenos_aires, False),
    u_fixture("concave U, clockwise", buenos_aires, True),
    l_fixture("antimeridian L, counter-clockwise", fiji_l, False),
    l_fixture("antimeridian L, clockwise", fiji_l, True),
    u_fixture("antimeridian U, counter-clockwise", fiji_u, False),
    u_fixture("antimeridian U, clockwise", fiji_u, True),
  ]
}

fn in_rect(rng: Rng, rects: List(Rect)) -> #(#(Float, Float), Rng) {
  let #(area, rng) = pick(rng, rects)
  let #(lat, rng) = uniform(rng, area.min_lat, area.max_lat)
  let #(x, rng) = uniform(rng, area.min_x, area.max_x)
  #(#(lat, x), rng)
}

/// A vertex, or a point on an edge. Every fixture edge is axis-aligned, so
/// one coordinate is exactly the edge's and the point lies exactly on it.
fn on_boundary(rng: Rng, ring: List(#(Float, Float))) -> #(#(Float, Float), Rng) {
  let #(#(a, b), rng) = pick(rng, list.window_by_2(ring))
  let #(choice, rng) = below(rng, 4)
  let #(t, rng) = uniform(rng, 0.0, 1.0)
  let between = fn(from: Float, to: Float) {
    let value = from +. t *. { to -. from }
    float.min(float.max(value, float.min(from, to)), float.max(from, to))
  }
  case choice {
    0 -> #(a, rng)
    _ -> #(#(between(a.0, b.0), between(a.1, b.1)), rng)
  }
}

fn sample(rng: Rng, fixture: Fixture, region: Region) -> #(#(Float, Float), Rng) {
  case region {
    Interior -> in_rect(rng, fixture.interior)
    Notch -> in_rect(rng, fixture.notch)
    Exterior -> in_rect(rng, fixture.exterior)
    Boundary -> on_boundary(rng, fixture.ring)
  }
}

fn expected_inside(region: Region) -> Bool {
  case region {
    Interior | Boundary -> True
    Notch | Exterior -> False
  }
}

/// `clock` is the newest timestamp issued so far, in seconds.
fn samples(rng: Rng, fixture: Fixture, count: Int) -> #(List(Sample), Rng) {
  let #(_, samples, rng) =
    int.range(from: 0, to: count, with: #(0, [], rng), run: fn(acc, index) {
      let #(clock, samples, rng) = acc
      let #(roll, rng) = below(rng, 100)
      let region = case roll {
        _ if roll < 35 -> Interior
        _ if roll < 55 -> Notch
        _ if roll < 75 -> Exterior
        _ -> Boundary
      }
      let #(#(lat, x), rng) = sample(rng, fixture, region)
      let #(roll, rng) = below(rng, 100)
      let #(step, rng) = below(rng, 120)
      let #(seconds, clock) = case roll {
        // Late delivery: older than the newest point.
        _ if roll < 20 -> #(clock - 1 - step, clock)
        // The same timestamp as the newest point.
        _ if roll < 30 -> #(clock, clock)
        _ -> #(clock + 1 + step % 60, clock + 1 + step % 60)
      }
      let point = Sample(index:, lat:, lng: wrap(x), at: at(seconds), region:)
      #(clock, [point, ..samples], rng)
    })
  #(list.reverse(samples), rng)
}

/// What ingestion does with each point, in delivery order.
fn decided_alerts(
  fixture: Fixture,
  points: List(Sample),
) -> List(#(Int, alert.AlertType)) {
  let #(_, alerts) =
    list.fold(points, #(None, []), fn(acc, point) {
      let #(state, alerts) = acc
      let inside =
        polygon.contains(fixture.polygon, lat: point.lat, lng: point.lng)
      assert inside == expected_inside(point.region)
        as "polygon.contains disagrees with the region a point was drawn from"
      let stored = Some(ZoneState(is_inside: inside, updated_at: point.at))
      case
        geofence.decide(prior: state, is_inside: inside, recorded_at: point.at)
      {
        IgnoreStale -> acc
        RecordInitial | Advance(alert: None) -> #(stored, alerts)
        Advance(alert: Some(alert_type)) -> #(stored, [
          #(point.index, alert_type),
          ..alerts
        ])
      }
    })
  list.reverse(alerts)
}

fn reference_alerts(points: List(Sample)) -> List(#(Int, alert.AlertType)) {
  let applied =
    list.fold(points, [], fn(applied, point) {
      let newer_applied =
        list.any(applied, fn(earlier: Sample) {
          timestamp.compare(earlier.at, point.at) == order.Gt
        })
      case newer_applied {
        True -> applied
        False -> [point, ..applied]
      }
    })
    |> list.reverse
  list.window_by_2(applied)
  |> list.filter_map(fn(pair) {
    let #(before, after) = pair
    case expected_inside(before.region), expected_inside(after.region) {
      True, False -> Ok(#(after.index, alert.ExitedSafeZone))
      False, True -> Ok(#(after.index, alert.EnteredSafeZone))
      _, _ -> Error(Nil)
    }
  })
}

pub fn polygon_alerts_match_reference_model_property_test() {
  let fixtures = fixtures()
  let trials = 240
  let #(totals, _) =
    int.range(
      from: 0,
      to: trials,
      with: #(#(0, 0, 0), Rng(0x5EED_B3)),
      run: fn(acc, trial) {
        let #(#(alerts, stale, boundary), rng) = acc
        let assert [fixture, ..] =
          list.drop(fixtures, trial % list.length(fixtures))
        let #(extra, rng) = below(rng, 21)
        let #(points, rng) = samples(rng, fixture, 30 + extra)
        let decided = decided_alerts(fixture, points)
        assert decided == reference_alerts(points)
          as { "alerts differ from the reference model: " <> fixture.name }
        let late =
          list.index_fold(points, 0, fn(count, point, index) {
            let newer =
              list.take(points, index)
              |> list.any(fn(earlier) {
                timestamp.compare(earlier.at, point.at) == order.Gt
              })
            case newer {
              True -> count + 1
              False -> count
            }
          })
        let on_edge = list.count(points, fn(point) { point.region == Boundary })
        #(
          #(alerts + list.length(decided), stale + late, boundary + on_edge),
          rng,
        )
      },
    )
  // The generator must exercise every case it claims to.
  let #(alerts, stale, boundary) = totals
  assert alerts > 1000
  assert stale > 1000
  assert boundary > 1000
}
