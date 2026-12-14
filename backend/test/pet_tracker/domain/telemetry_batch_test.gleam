import gleam/dynamic/decode
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/time/duration
import gleam/time/timestamp
import pet_tracker/domain/telemetry.{NewTelemetry, TelemetryRequest}
import pet_tracker/domain/telemetry_batch.{BatchRequest}
import pet_tracker/domain/uuid
import pet_tracker/web

const device_id = "0f8fad5b-d9cb-469f-a165-70867728950e"

fn now() -> timestamp.Timestamp {
  timestamp.from_unix_seconds(1_767_225_600)
}

fn point(seconds_ago: Int) -> telemetry.TelemetryRequest {
  TelemetryRequest(
    device_id:,
    recorded_at: Some(
      timestamp.add(now(), duration.seconds(-seconds_ago))
      |> timestamp.to_rfc3339(duration.empty),
    ),
    latitude: -34.6037,
    longitude: -58.3816,
    altitude_m: None,
    accuracy_m: Some(4.5),
    speed_mps: None,
    battery_pct: Some(80),
    signal_rssi: None,
  )
}

fn batch(
  points: List(telemetry.TelemetryRequest),
) -> telemetry_batch.BatchRequest {
  BatchRequest(device_id:, points:)
}

// Decoding ----------------------------------------------------------------------

pub fn request_decoder_test() {
  let body =
    "{\"device_id\": \""
    <> device_id
    <> "\", \"points\": ["
    <> "{\"recorded_at\": \"2026-01-01T00:00:00Z\", \"latitude\": -34.6, \"longitude\": -58.38, \"battery_pct\": 85},"
    <> "{\"latitude\": 1, \"longitude\": 2}"
    <> "]}"
  assert json.parse(body, telemetry_batch.request_decoder())
    == Ok(
      batch([
        TelemetryRequest(
          device_id:,
          recorded_at: Some("2026-01-01T00:00:00Z"),
          latitude: -34.6,
          longitude: -58.38,
          altitude_m: None,
          accuracy_m: None,
          speed_mps: None,
          battery_pct: Some(85),
          signal_rssi: None,
        ),
        TelemetryRequest(
          device_id:,
          recorded_at: None,
          latitude: 1.0,
          longitude: 2.0,
          altitude_m: None,
          accuracy_m: None,
          speed_mps: None,
          battery_pct: None,
          signal_rssi: None,
        ),
      ]),
    )
}

fn decode_error(body: String) -> String {
  let assert Error(json.UnableToDecode(errors)) =
    json.parse(body, telemetry_batch.request_decoder())
  web.describe_decode_errors(errors)
}

pub fn request_decoder_errors_test() {
  assert decode_error("{\"device_id\": \"" <> device_id <> "\"}")
    == "Missing required field: points"
  assert decode_error("{\"points\": []}") == "Missing required field: device_id"
  assert decode_error(
      "{\"device_id\": \"" <> device_id <> "\", \"points\": {}}",
    )
    == "Invalid field points: expected array, got object"
  // A malformed item is reported with its index.
  assert decode_error(
      "{\"device_id\": \""
      <> device_id
      <> "\", \"points\": [{\"latitude\": 1, \"longitude\": 2}, {\"latitude\": \"north\", \"longitude\": 2}]}",
    )
    == "Invalid field points.1.latitude: expected number, got string"
}

// Validation ----------------------------------------------------------------------

pub fn validate_accepts_a_batch_in_input_order_test() {
  let assert Ok(validated) =
    telemetry_batch.validate(batch([point(30), point(90)]), now: now())
  let assert Ok(id) = uuid.parse(device_id)
  assert validated.device_id == id
  assert list.map(validated.points, fn(p) { p.recorded_at })
    == [
      Some(timestamp.add(now(), duration.seconds(-30))),
      Some(timestamp.add(now(), duration.seconds(-90))),
    ]
}

pub fn validate_rejects_empty_batch_test() {
  assert telemetry_batch.validate(batch([]), now: now())
    == Error("points must contain between 1 and 100 items")
}

pub fn validate_size_limits_test() {
  let points = fn(count) { list.map(inclusive_range(1, count), point) }
  let assert Ok(_) = telemetry_batch.validate(batch(points(1)), now: now())
  let assert Ok(_) =
    telemetry_batch.validate(
      batch(points(telemetry_batch.max_points)),
      now: now(),
    )
  assert telemetry_batch.validate(
      batch(points(telemetry_batch.max_points + 1)),
      now: now(),
    )
    == Error("points must contain between 1 and 100 items")
}

pub fn validate_rejects_bad_device_id_test() {
  assert telemetry_batch.validate(
      BatchRequest(device_id: "collar-001", points: [point(0)]),
      now: now(),
    )
    == Error("device_id must be a valid UUID")
}

pub fn validate_rejects_the_whole_batch_for_one_bad_item_test() {
  let bad = TelemetryRequest(..point(10), latitude: 95.0)
  assert telemetry_batch.validate(
      batch([point(30), point(20), bad, point(5)]),
      now: now(),
    )
    == Error("points[2]: latitude must be between -90.0 and 90.0")

  let future =
    TelemetryRequest(..point(0), recorded_at: Some("2026-01-01T01:00:00Z"))
  assert telemetry_batch.validate(batch([future]), now: now())
    == Error("points[0]: recorded_at must not be in the future")

  let negative_speed = TelemetryRequest(..point(0), speed_mps: Some(-1.0))
  assert telemetry_batch.validate(batch([point(1), negative_speed]), now: now())
    == Error("points[1]: speed_mps must be greater than or equal to 0")
}

// Chronological order -------------------------------------------------------------

fn new_point(
  recorded_at: option.Option(Int),
  latitude: Float,
) -> telemetry.NewTelemetry {
  let assert Ok(id) = uuid.parse(device_id)
  NewTelemetry(
    device_id: id,
    recorded_at: option.map(recorded_at, fn(seconds) {
      timestamp.add(now(), duration.seconds(seconds))
    }),
    latitude:,
    longitude: 0.0,
    altitude_m: None,
    accuracy_m: None,
    speed_mps: None,
    battery_pct: None,
    signal_rssi: None,
  )
}

pub fn in_chronological_order_sorts_oldest_first_test() {
  let sorted =
    telemetry_batch.in_chronological_order(
      [
        new_point(Some(-10), 1.0),
        new_point(Some(-90), 2.0),
        new_point(Some(-30), 3.0),
      ],
      now: now(),
    )
  assert list.map(sorted, fn(p) { p.latitude }) == [2.0, 3.0, 1.0]
}

pub fn in_chronological_order_is_stable_for_equal_timestamps_test() {
  let sorted =
    telemetry_batch.in_chronological_order(
      [
        new_point(Some(-10), 1.0),
        new_point(Some(-20), 2.0),
        new_point(Some(-10), 3.0),
      ],
      now: now(),
    )
  assert list.map(sorted, fn(p) { p.latitude }) == [2.0, 1.0, 3.0]
}

pub fn in_chronological_order_stamps_missing_timestamps_test() {
  // A server clock with sub-microsecond precision is truncated first.
  let server_now = timestamp.add(now(), duration.nanoseconds(123_456_789))
  let sorted =
    telemetry_batch.in_chronological_order(
      [
        new_point(None, 1.0),
        new_point(Some(-60), 2.0),
        new_point(None, 3.0),
        new_point(Some(-30), 4.0),
      ],
      now: server_now,
    )
  assert list.map(sorted, fn(p) { p.latitude }) == [2.0, 4.0, 1.0, 3.0]
  let stamp = fn(microseconds) {
    Some(timestamp.add(now(), duration.nanoseconds(microseconds * 1000)))
  }
  assert list.map(sorted, fn(p) { p.recorded_at })
    == [
      Some(timestamp.add(now(), duration.seconds(-60))),
      Some(timestamp.add(now(), duration.seconds(-30))),
      stamp(123_456),
      stamp(123_457),
    ]
  // Every point now has a distinct timestamp.
  assert list.length(list.unique(list.map(sorted, fn(p) { p.recorded_at })))
    == 4
}

pub fn decode_errors_have_paths_test() {
  let assert Error(json.UnableToDecode([decode.DecodeError(path:, ..), ..])) =
    json.parse(
      "{\"device_id\": \"x\", \"points\": [{\"latitude\": 1}]}",
      telemetry_batch.request_decoder(),
    )
  assert path == ["points", "0", "longitude"]
}

/// `[from, from + 1, ..., to]`.
fn inclusive_range(from: Int, to: Int) -> List(Int) {
  int.range(from: to, to: from - 1, with: [], run: list.prepend)
}
