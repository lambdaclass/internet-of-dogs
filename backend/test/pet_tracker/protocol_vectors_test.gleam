//// The collar-backend protocol vectors in `protocol/vectors/` (shared with the
//// firmware's `cargo test`), checked against the backend: the backend decodes
//// and validates the exact bytes the firmware encodes, reads the piggybacked
//// `config` of every upload response vector, and agrees with the vectors on
//// `DeviceConfig` bounds and rules, battery tiers and alerts, and the HTTP
//// status codes it emits.
////
//// The vectors are the authority (`protocol/README.md`). A constant changed
//// on this side only fails here; the same change on the firmware side fails
//// `firmware/crates/*/tests/protocol_vectors.rs`.

import gleam/dict
import gleam/dynamic.{type Dynamic}
import gleam/dynamic/decode.{type Decoder}
import gleam/http
import gleam/http/response
import gleam/json
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/set
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db
import pet_tracker/domain/alert
import pet_tracker/domain/battery.{type BatteryTier}
import pet_tracker/domain/device_config.{type DeviceConfig, DeviceConfig}
import pet_tracker/domain/telemetry.{type NewTelemetry, TelemetryRequest}
import pet_tracker/domain/telemetry_batch.{BatchRequest}
import pet_tracker/domain/uuid
import pet_tracker/domain/validation
import pet_tracker/handlers/telemetry as telemetry_handler
import pet_tracker/ingest
import pet_tracker/web
import pog
import simplifile
import wisp
import wisp/simulate

// Loading ---------------------------------------------------------------------

/// `gleam test` runs in `backend/`; the vectors live at the repository root.
const vectors_dir = "../protocol/vectors/"

fn load(name: String, decoder: Decoder(a)) -> a {
  let assert Ok(text) = simplifile.read(vectors_dir <> name)
    as { "cannot read " <> vectors_dir <> name }
  let assert Ok(value) = json.parse(text, decoder)
    as { name <> " does not match its expected structure" }
  value
}

fn number() -> Decoder(Float) {
  validation.number_decoder()
}

fn optional_number(
  name: String,
  next: fn(Option(Float)) -> Decoder(a),
) -> Decoder(a) {
  decode.optional_field(name, None, decode.optional(number()), next)
}

fn optional_int(name: String, next: fn(Option(Int)) -> Decoder(a)) -> Decoder(a) {
  decode.optional_field(name, None, decode.optional(decode.int), next)
}

fn optional_string(
  name: String,
  next: fn(Option(String)) -> Decoder(a),
) -> Decoder(a) {
  decode.optional_field(name, None, decode.optional(decode.string), next)
}

fn ts(seconds: Int) -> Timestamp {
  timestamp.from_unix_seconds(seconds)
}

fn unix_seconds(value: Timestamp) -> Int {
  let #(seconds, _nanoseconds) =
    timestamp.to_unix_seconds_and_nanoseconds(value)
  seconds
}

/// Element `index` of `items`.
fn at(items: List(a), index: Int) -> a {
  let assert Ok(item) = items |> list.drop(index) |> list.first
  item
}

// Telemetry points ------------------------------------------------------------

/// A telemetry point as the vectors describe it: either a firmware input
/// (`fix`) or what the backend must decode (`expected_decoded`). A
/// `recorded_at_unix` of `None` means "stamped by the backend clock".
type Point {
  Point(
    recorded_at_unix: Option(Int),
    latitude: Float,
    longitude: Float,
    altitude_m: Option(Float),
    accuracy_m: Option(Float),
    speed_mps: Option(Float),
    battery_pct: Option(Int),
    signal_rssi: Option(Int),
  )
}

fn point_decoder() -> Decoder(Point) {
  use recorded_at_unix <- optional_int("recorded_at_unix")
  use latitude <- decode.field("latitude", number())
  use longitude <- decode.field("longitude", number())
  use altitude_m <- optional_number("altitude_m")
  use accuracy_m <- optional_number("accuracy_m")
  use speed_mps <- optional_number("speed_mps")
  use battery_pct <- optional_int("battery_pct")
  use signal_rssi <- optional_int("signal_rssi")
  decode.success(Point(
    recorded_at_unix:,
    latitude:,
    longitude:,
    altitude_m:,
    accuracy_m:,
    speed_mps:,
    battery_pct:,
    signal_rssi:,
  ))
}

/// A firmware input fix: the point plus its RFC 3339 rendering.
type Fix {
  Fix(point: Point, recorded_at_rfc3339: String)
}

fn fix_decoder() -> Decoder(Fix) {
  use point <- decode.then(point_decoder())
  use recorded_at_rfc3339 <- decode.field("recorded_at_rfc3339", decode.string)
  decode.success(Fix(point:, recorded_at_rfc3339:))
}

fn to_point(point: NewTelemetry) -> Point {
  Point(
    recorded_at_unix: option.map(point.recorded_at, unix_seconds),
    latitude: point.latitude,
    longitude: point.longitude,
    altitude_m: point.altitude_m,
    accuracy_m: point.accuracy_m,
    speed_mps: point.speed_mps,
    battery_pct: point.battery_pct,
    signal_rssi: point.signal_rssi,
  )
}

/// The firmware input and the decoded point agree on everything but the
/// rounding of measurements, which may only change their value, never their
/// presence.
fn assert_matches_fix(decoded: Point, fix: Fix, context: String) -> Nil {
  let input = fix.point
  assert decoded.recorded_at_unix == input.recorded_at_unix as context
  let assert Some(seconds) = input.recorded_at_unix as context
  assert timestamp.parse_rfc3339(fix.recorded_at_rfc3339) == Ok(ts(seconds))
    as context
  assert decoded.latitude == input.latitude as context
  assert decoded.longitude == input.longitude as context
  assert option.is_some(decoded.altitude_m) == option.is_some(input.altitude_m)
    as context
  assert option.is_some(decoded.accuracy_m) == option.is_some(input.accuracy_m)
    as context
  assert option.is_some(decoded.speed_mps) == option.is_some(input.speed_mps)
    as context
  assert decoded.battery_pct == input.battery_pct as context
  assert decoded.signal_rssi == input.signal_rssi as context
}

/// How a request vector fared: `"decode"` or `"validate"` (where it was
/// rejected), or `"accepted"`.
fn rejection_stage(
  decoded: Result(a, json.DecodeError),
  validate: fn(a) -> Result(b, String),
) -> String {
  case decoded {
    Error(_) -> "decode"
    Ok(request) ->
      case validate(request) {
        Ok(_) -> "accepted"
        Error(_) -> "validate"
      }
  }
}

type RejectedRequest {
  RejectedRequest(
    name: String,
    reference_now_unix: Int,
    request_json: String,
    rejected_by: String,
    expected_error_prefix: Option(String),
  )
}

fn rejected_request_decoder() -> Decoder(RejectedRequest) {
  use name <- decode.field("name", decode.string)
  use reference_now_unix <- decode.field("reference_now_unix", decode.int)
  use request_json <- decode.field("request_json", decode.string)
  use rejected_by <- decode.field("rejected_by", decode.string)
  use expected_error_prefix <- optional_string("expected_error_prefix")
  decode.success(RejectedRequest(
    name:,
    reference_now_unix:,
    request_json:,
    rejected_by:,
    expected_error_prefix:,
  ))
}

// telemetry_single.json -------------------------------------------------------

type SingleCase {
  SingleCase(
    name: String,
    reference_now_unix: Int,
    device_id: String,
    fix: Fix,
    expected_json: String,
    expected: Point,
  )
}

fn single_case_decoder() -> Decoder(SingleCase) {
  use name <- decode.field("name", decode.string)
  use reference_now_unix <- decode.field("reference_now_unix", decode.int)
  use device_id <- decode.subfield(["fix", "device_id"], decode.string)
  use fix <- decode.field("fix", fix_decoder())
  use expected_json <- decode.field("expected_json", decode.string)
  use expected <- decode.field("expected_decoded", point_decoder())
  decode.success(SingleCase(
    name:,
    reference_now_unix:,
    device_id:,
    fix:,
    expected_json:,
    expected:,
  ))
}

type SingleConstants {
  SingleConstants(
    max_clock_skew_minutes: Int,
    battery_pct: #(Int, Int),
    signal_rssi: #(Int, Int),
    latitude: #(Float, Float),
    longitude: #(Float, Float),
  )
}

fn single_constants_decoder() -> Decoder(SingleConstants) {
  use skew <- decode.field("max_clock_skew_minutes", decode.int)
  use battery_min <- decode.field("battery_pct_min", decode.int)
  use battery_max <- decode.field("battery_pct_max", decode.int)
  use rssi_min <- decode.field("signal_rssi_min", decode.int)
  use rssi_max <- decode.field("signal_rssi_max", decode.int)
  use lat_min <- decode.field("latitude_min", number())
  use lat_max <- decode.field("latitude_max", number())
  use lon_min <- decode.field("longitude_min", number())
  use lon_max <- decode.field("longitude_max", number())
  decode.success(
    SingleConstants(
      max_clock_skew_minutes: skew,
      battery_pct: #(battery_min, battery_max),
      signal_rssi: #(rssi_min, rssi_max),
      latitude: #(lat_min, lat_max),
      longitude: #(lon_min, lon_max),
    ),
  )
}

const telemetry_device = "6f1e3c52-9a4b-4c2d-8e7f-0123456789ab"

fn base_request() -> telemetry.TelemetryRequest {
  TelemetryRequest(
    device_id: telemetry_device,
    recorded_at: None,
    latitude: 0.0,
    longitude: 0.0,
    altitude_m: None,
    accuracy_m: None,
    speed_mps: None,
    battery_pct: None,
    signal_rssi: None,
  )
}

fn accepts(request: telemetry.TelemetryRequest) -> Bool {
  result.is_ok(telemetry.validate(request, now: ts(1_797_258_600)))
}

pub fn telemetry_single_constants_test() {
  let constants =
    load(
      "telemetry_single.json",
      decode.at(["constants"], single_constants_decoder()),
    )
  let base = base_request()
  assert telemetry.max_clock_skew_minutes == constants.max_clock_skew_minutes

  let #(battery_min, battery_max) = constants.battery_pct
  assert accepts(TelemetryRequest(..base, battery_pct: Some(battery_min)))
  assert accepts(TelemetryRequest(..base, battery_pct: Some(battery_max)))
  assert !accepts(TelemetryRequest(..base, battery_pct: Some(battery_min - 1)))
  assert !accepts(TelemetryRequest(..base, battery_pct: Some(battery_max + 1)))

  let #(rssi_min, rssi_max) = constants.signal_rssi
  assert accepts(TelemetryRequest(..base, signal_rssi: Some(rssi_min)))
  assert accepts(TelemetryRequest(..base, signal_rssi: Some(rssi_max)))
  assert !accepts(TelemetryRequest(..base, signal_rssi: Some(rssi_min - 1)))
  assert !accepts(TelemetryRequest(..base, signal_rssi: Some(rssi_max + 1)))

  let #(lat_min, lat_max) = constants.latitude
  assert accepts(TelemetryRequest(..base, latitude: lat_min))
  assert accepts(TelemetryRequest(..base, latitude: lat_max))
  assert !accepts(TelemetryRequest(..base, latitude: lat_min -. 0.000001))
  assert !accepts(TelemetryRequest(..base, latitude: lat_max +. 0.000001))

  let #(lon_min, lon_max) = constants.longitude
  assert accepts(TelemetryRequest(..base, longitude: lon_min))
  assert accepts(TelemetryRequest(..base, longitude: lon_max))
  assert !accepts(TelemetryRequest(..base, longitude: lon_min -. 0.000001))
  assert !accepts(TelemetryRequest(..base, longitude: lon_max +. 0.000001))
}

pub fn telemetry_single_firmware_encoded_test() {
  let cases =
    load(
      "telemetry_single.json",
      decode.at(["firmware_encoded"], decode.list(single_case_decoder())),
    )
  assert list.length(cases) >= 5
  list.each(cases, fn(vector) {
    let assert Ok(request) =
      json.parse(vector.expected_json, telemetry.request_decoder())
      as vector.name
    assert request.device_id == vector.device_id as vector.name
    assert request.recorded_at == Some(vector.fix.recorded_at_rfc3339)
      as vector.name
    let assert Ok(point) =
      telemetry.validate(request, now: ts(vector.reference_now_unix))
      as vector.name
    assert uuid.to_string(point.device_id) == vector.device_id as vector.name
    assert to_point(point) == vector.expected as vector.name
    assert_matches_fix(vector.expected, vector.fix, vector.name)
  })
}

type NullCase {
  NullCase(
    name: String,
    reference_now_unix: Int,
    request_json: String,
    omitted_json: String,
    expected: Point,
  )
}

fn null_case_decoder() -> Decoder(NullCase) {
  use name <- decode.field("name", decode.string)
  use reference_now_unix <- decode.field("reference_now_unix", decode.int)
  use request_json <- decode.field("request_json", decode.string)
  use omitted_json <- decode.field("equivalent_omitted_json", decode.string)
  use expected <- decode.field("expected_decoded", point_decoder())
  decode.success(NullCase(
    name:,
    reference_now_unix:,
    request_json:,
    omitted_json:,
    expected:,
  ))
}

pub fn telemetry_single_null_equals_absent_test() {
  let cases =
    load(
      "telemetry_single.json",
      decode.at(["optional_null_equivalents"], decode.list(null_case_decoder())),
    )
  assert list.length(cases) >= 3
  list.each(cases, fn(vector) {
    let assert Ok(with_nulls) =
      json.parse(vector.request_json, telemetry.request_decoder())
      as vector.name
    let assert Ok(omitted) =
      json.parse(vector.omitted_json, telemetry.request_decoder())
      as vector.name
    assert with_nulls == omitted as vector.name
    let assert Ok(point) =
      telemetry.validate(with_nulls, now: ts(vector.reference_now_unix))
      as vector.name
    assert to_point(point) == vector.expected as vector.name
  })
}

pub fn telemetry_single_invalid_requests_test() {
  let cases =
    load(
      "telemetry_single.json",
      decode.at(["invalid_requests"], decode.list(rejected_request_decoder())),
    )
  assert list.length(cases) >= 13
  list.each(cases, fn(vector) {
    let stage =
      rejection_stage(
        json.parse(vector.request_json, telemetry.request_decoder()),
        telemetry.validate(_, now: ts(vector.reference_now_unix)),
      )
    assert stage == vector.rejected_by as vector.name
  })
}

// telemetry_batch.json --------------------------------------------------------

type BatchCase {
  BatchCase(
    name: String,
    device_id: String,
    reference_now_unix: Int,
    fixes: List(Fix),
    expected_packed: Int,
    expected_json: String,
    expected_points: List(Point),
    order_unix: List(Int),
    order_index: List(Int),
  )
}

fn batch_case_decoder() -> Decoder(BatchCase) {
  use name <- decode.field("name", decode.string)
  use device_id <- decode.field("device_id", decode.string)
  use reference_now_unix <- decode.field("reference_now_unix", decode.int)
  use fixes <- decode.field("fixes", decode.list(fix_decoder()))
  use expected_packed <- decode.field("expected_packed", decode.int)
  use expected_json <- decode.field("expected_json", decode.string)
  use expected_points <- decode.field(
    "expected_decoded_points",
    decode.list(point_decoder()),
  )
  use order_unix <- decode.field(
    "expected_chronological_order_unix",
    decode.list(decode.int),
  )
  use order_index <- decode.field(
    "expected_chronological_order_index",
    decode.list(decode.int),
  )
  decode.success(BatchCase(
    name:,
    device_id:,
    reference_now_unix:,
    fixes:,
    expected_packed:,
    expected_json:,
    expected_points:,
    order_unix:,
    order_index:,
  ))
}

/// Identifies a point independently of the `recorded_at` stamping done by
/// `in_chronological_order`.
fn identity(point: NewTelemetry) -> #(Float, Float, Option(Int)) {
  #(point.latitude, point.longitude, point.battery_pct)
}

fn assert_order(
  points: List(NewTelemetry),
  order_index: List(Int),
  now: Timestamp,
  context: String,
) -> List(NewTelemetry) {
  let sorted = telemetry_batch.in_chronological_order(points, now:)
  assert list.map(sorted, identity)
    == list.map(order_index, fn(index) { identity(at(points, index)) })
    as context
  sorted
}

pub fn telemetry_batch_constants_test() {
  let #(max_points, firmware_max) =
    load("telemetry_batch.json", {
      use max_points <- decode.subfield(
        ["constants", "backend_max_points"],
        decode.int,
      )
      use firmware_max <- decode.subfield(
        ["constants", "firmware_max_batch_fixes"],
        decode.int,
      )
      decode.success(#(max_points, firmware_max))
    })
  assert telemetry_batch.max_points == max_points
  assert firmware_max <= max_points

  let point = TelemetryRequest(..base_request(), latitude: -34.6037)
  let validate = fn(count) {
    BatchRequest(device_id: telemetry_device, points: list.repeat(point, count))
    |> telemetry_batch.validate(now: ts(1_797_258_600))
    |> result.is_ok
  }
  assert validate(1)
  assert validate(max_points)
  assert !validate(max_points + 1)
  assert !validate(0)
}

pub fn telemetry_batch_firmware_encoded_test() {
  let cases =
    load(
      "telemetry_batch.json",
      decode.at(["firmware_encoded"], decode.list(batch_case_decoder())),
    )
  assert list.length(cases) >= 7
  list.each(cases, fn(vector) {
    let now = ts(vector.reference_now_unix)
    let assert Ok(request) =
      json.parse(vector.expected_json, telemetry_batch.request_decoder())
      as vector.name
    assert request.device_id == vector.device_id as vector.name
    assert list.all(request.points, fn(point) {
      point.device_id == vector.device_id
    })
      as vector.name
    let assert Ok(batch) = telemetry_batch.validate(request, now:)
      as vector.name
    assert uuid.to_string(batch.device_id) == vector.device_id as vector.name
    assert list.length(batch.points) == vector.expected_packed as vector.name
    assert list.map(batch.points, to_point) == vector.expected_points
      as vector.name
    // The points are the packed prefix of the firmware's fixes, in order.
    list.zip(
      vector.expected_points,
      list.take(vector.fixes, vector.expected_packed),
    )
    |> list.each(fn(pair) { assert_matches_fix(pair.0, pair.1, vector.name) })

    let sorted =
      assert_order(batch.points, vector.order_index, now, vector.name)
    assert list.map(sorted, fn(point) {
        option.map(point.recorded_at, unix_seconds)
      })
      == list.map(vector.order_unix, Some)
      as vector.name
  })
}

type NullBatch {
  NullBatch(
    name: String,
    reference_now_unix: Int,
    request_json: String,
    expected_points: List(Point),
    order_index: List(Int),
  )
}

fn null_batch_decoder() -> Decoder(NullBatch) {
  use name <- decode.field("name", decode.string)
  use reference_now_unix <- decode.field("reference_now_unix", decode.int)
  use request_json <- decode.field("request_json", decode.string)
  use expected_points <- decode.field(
    "expected_points",
    decode.list(point_decoder()),
  )
  use order_index <- decode.field(
    "expected_chronological_order_index",
    decode.list(decode.int),
  )
  decode.success(NullBatch(
    name:,
    reference_now_unix:,
    request_json:,
    expected_points:,
    order_index:,
  ))
}

pub fn telemetry_batch_null_optionals_test() {
  let cases =
    load(
      "telemetry_batch.json",
      decode.at(["optional_null_batches"], decode.list(null_batch_decoder())),
    )
  assert list.length(cases) >= 2
  list.each(cases, fn(vector) {
    let now = ts(vector.reference_now_unix)
    let assert Ok(request) =
      json.parse(vector.request_json, telemetry_batch.request_decoder())
      as vector.name
    let assert Ok(batch) = telemetry_batch.validate(request, now:)
      as vector.name
    assert list.map(batch.points, to_point) == vector.expected_points
      as vector.name
    let _sorted =
      assert_order(batch.points, vector.order_index, now, vector.name)
    Nil
  })
}

pub fn telemetry_batch_invalid_batches_test() {
  let cases =
    load(
      "telemetry_batch.json",
      decode.at(["invalid_batches"], decode.list(rejected_request_decoder())),
    )
  assert list.length(cases) >= 6
  // The pre-M3 firmware shape is among them.
  assert list.any(cases, fn(vector) { vector.name == "bare_json_array" })
  list.each(cases, fn(vector) {
    let now = ts(vector.reference_now_unix)
    let decoded =
      json.parse(vector.request_json, telemetry_batch.request_decoder())
    let stage = rejection_stage(decoded, telemetry_batch.validate(_, now:))
    assert stage == vector.rejected_by as vector.name
    case vector.expected_error_prefix, decoded {
      Some(prefix), Ok(request) -> {
        let assert Error(message) = telemetry_batch.validate(request, now:)
        assert string.starts_with(message, prefix) as vector.name
      }
      Some(_), Error(_) -> panic as { vector.name <> ": did not decode" }
      None, _ -> Nil
    }
  })
}

// DeviceConfig ----------------------------------------------------------------

/// Builds a `DeviceConfig` from a vector object without going through
/// `device_config.decoder()`, so the decoder itself is under test.
fn vector_config_decoder() -> Decoder(DeviceConfig) {
  use device_id <- decode.field("device_id", decode.string)
  use config_version <- decode.field("config_version", decode.int)
  use tracking_mode <- decode.field("tracking_mode", decode.string)
  use normal_interval_s <- decode.field("normal_interval_s", decode.int)
  use live_interval_s <- decode.field("live_interval_s", decode.int)
  use eco_interval_s <- decode.field("eco_interval_s", decode.int)
  use stationary_max_interval_s <- decode.field(
    "stationary_max_interval_s",
    decode.int,
  )
  use stationary_radius_m <- decode.field("stationary_radius_m", decode.int)
  use gnss_timeout_warm_s <- decode.field("gnss_timeout_warm_s", decode.int)
  use gnss_timeout_cold_s <- decode.field("gnss_timeout_cold_s", decode.int)
  use max_batches_per_wake <- decode.field("max_batches_per_wake", decode.int)
  let assert Ok(device_id) = uuid.parse(device_id)
  let tracking_mode = case tracking_mode {
    "normal" -> device_config.Normal
    "live" -> device_config.Live
    "eco" -> device_config.Eco
    other -> panic as { "unknown tracking_mode " <> other }
  }
  decode.success(DeviceConfig(
    device_id:,
    config_version:,
    tracking_mode:,
    normal_interval_s:,
    live_interval_s:,
    eco_interval_s:,
    stationary_max_interval_s:,
    stationary_radius_m:,
    gnss_timeout_warm_s:,
    gnss_timeout_cold_s:,
    max_batches_per_wake:,
  ))
}

fn backend_bounds() -> List(#(String, #(Int, Int))) {
  [
    #("normal_interval_s", device_config.normal_interval_s_bounds),
    #("live_interval_s", device_config.live_interval_s_bounds),
    #("eco_interval_s", device_config.eco_interval_s_bounds),
    #(
      "stationary_max_interval_s",
      device_config.stationary_max_interval_s_bounds,
    ),
    #("stationary_radius_m", device_config.stationary_radius_m_bounds),
    #("gnss_timeout_warm_s", device_config.gnss_timeout_warm_s_bounds),
    #("gnss_timeout_cold_s", device_config.gnss_timeout_cold_s_bounds),
    #("max_batches_per_wake", device_config.max_batches_per_wake_bounds),
  ]
}

fn field_value(config: DeviceConfig, field: String) -> Int {
  case field {
    "normal_interval_s" -> config.normal_interval_s
    "live_interval_s" -> config.live_interval_s
    "eco_interval_s" -> config.eco_interval_s
    "stationary_max_interval_s" -> config.stationary_max_interval_s
    "stationary_radius_m" -> config.stationary_radius_m
    "gnss_timeout_warm_s" -> config.gnss_timeout_warm_s
    "gnss_timeout_cold_s" -> config.gnss_timeout_cold_s
    "max_batches_per_wake" -> config.max_batches_per_wake
    other -> panic as { "unknown bounded field " <> other }
  }
}

pub fn device_config_bounds_test() {
  let bounds =
    load(
      "device_config.json",
      decode.at(["bounds"], decode.dict(decode.string, decode.list(decode.int))),
    )
  assert dict.size(bounds) == list.length(backend_bounds())
  list.each(backend_bounds(), fn(entry) {
    let #(field, #(min, max)) = entry
    assert dict.get(bounds, field) == Ok([min, max]) as field
  })
}

pub fn device_config_defaults_test() {
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let #(defaults, backend_version, firmware_version) =
    load(
      "device_config.json",
      decode.at(["defaults"], {
        use version <- decode.field(
          "backend_default_config_version",
          decode.int,
        )
        use firmware_version <- decode.field(
          "firmware_default_config_version",
          decode.int,
        )
        use mode <- decode.field("tracking_mode", decode.string)
        use normal <- decode.field("normal_interval_s", decode.int)
        use live <- decode.field("live_interval_s", decode.int)
        use eco <- decode.field("eco_interval_s", decode.int)
        use stationary <- decode.field("stationary_max_interval_s", decode.int)
        use radius <- decode.field("stationary_radius_m", decode.int)
        use warm <- decode.field("gnss_timeout_warm_s", decode.int)
        use cold <- decode.field("gnss_timeout_cold_s", decode.int)
        use batches <- decode.field("max_batches_per_wake", decode.int)
        let assert Ok(tracking_mode) = device_config.mode_from_string(mode)
        decode.success(#(
          DeviceConfig(
            device_id:,
            config_version: version,
            tracking_mode:,
            normal_interval_s: normal,
            live_interval_s: live,
            eco_interval_s: eco,
            stationary_max_interval_s: stationary,
            stationary_radius_m: radius,
            gnss_timeout_warm_s: warm,
            gnss_timeout_cold_s: cold,
            max_batches_per_wake: batches,
          ),
          version,
          firmware_version,
        ))
      }),
    )
  assert device_config.default(device_id) == defaults
  assert device_config.validate(defaults) == Ok(defaults)
  // The first configuration a collar receives is newer than its own.
  assert backend_version > firmware_version
}

pub fn device_config_tracking_modes_test() {
  let #(valid, invalid) =
    load("device_config.json", {
      use valid <- decode.subfield(
        ["tracking_modes", "valid"],
        decode.list(decode.string),
      )
      use invalid <- decode.subfield(
        ["tracking_modes", "invalid"],
        decode.list(decode.string),
      )
      decode.success(#(valid, invalid))
    })
  assert list.length(valid) == 3
  list.each(valid, fn(mode) {
    let assert Ok(parsed) = device_config.mode_from_string(mode) as mode
    assert device_config.mode_to_string(parsed) == mode
    assert json.parse(
        json.to_string(json.string(mode)),
        device_config.mode_decoder(),
      )
      == Ok(parsed)
  })
  list.each(invalid, fn(mode) {
    assert result.is_error(device_config.mode_from_string(mode)) as mode
    assert result.is_error(json.parse(
      json.to_string(json.string(mode)),
      device_config.mode_decoder(),
    ))
      as mode
  })
}

type ValidationCase {
  ValidationCase(
    name: String,
    raw: Dynamic,
    config: DeviceConfig,
    valid: Bool,
    boundary: Option(#(String, String)),
  )
}

fn validation_case_decoder() -> Decoder(ValidationCase) {
  use name <- decode.field("name", decode.string)
  use raw <- decode.field("config", decode.dynamic)
  use config <- decode.field("config", vector_config_decoder())
  use valid <- decode.field("valid", decode.bool)
  use boundary <- decode.optional_field("boundary", None, {
    use field <- decode.field("field", decode.string)
    use point <- decode.field("point", decode.string)
    decode.success(Some(#(field, point)))
  })
  decode.success(ValidationCase(name:, raw:, config:, valid:, boundary:))
}

pub fn device_config_validation_cases_test() {
  let cases =
    load(
      "device_config.json",
      decode.at(["validation_cases"], decode.list(validation_case_decoder())),
    )
  let boundaries =
    list.filter_map(cases, fn(vector) {
      // The backend decoder reads the vector as the firmware does.
      assert decode.run(vector.raw, device_config.decoder())
        == Ok(vector.config)
        as vector.name
      let result = device_config.validate(vector.config)
      assert result.is_ok(result) == vector.valid as vector.name
      case vector.valid {
        True -> {
          // Valid configs survive the backend's own encoding.
          assert json.parse(
              json.to_string(device_config.to_json(vector.config)),
              device_config.decoder(),
            )
            == Ok(vector.config)
            as vector.name
        }
        False -> Nil
      }
      case vector.boundary {
        None -> Error(Nil)
        Some(#(field, point)) -> {
          let assert Ok(#(_, #(min, max))) =
            list.find(backend_bounds(), fn(entry) { entry.0 == field })
          let expected = case point {
            "min" -> min
            "max" -> max
            "below_min" -> min - 1
            "above_max" -> max + 1
            other -> panic as { vector.name <> ": unknown point " <> other }
          }
          assert field_value(vector.config, field) == expected as vector.name
          assert vector.valid == { point == "min" || point == "max" }
            as vector.name
          Ok(#(field, point))
        }
      }
    })
  // Every bounded field at min, max, min - 1 and max + 1.
  assert set.size(set.from_list(boundaries))
    == 4 * list.length(backend_bounds())
}

type UpdateCase {
  UpdateCase(
    name: String,
    current: DeviceConfig,
    candidate: DeviceConfig,
    expected: String,
  )
}

pub fn device_config_update_cases_test() {
  let cases =
    load(
      "device_config.json",
      decode.at(
        ["update_cases"],
        decode.list({
          use name <- decode.field("name", decode.string)
          use current <- decode.field("current", vector_config_decoder())
          use candidate <- decode.field("candidate", vector_config_decoder())
          use expected <- decode.field("expected", decode.string)
          decode.success(UpdateCase(name:, current:, candidate:, expected:))
        }),
      ),
    )
  assert cases != []
  list.each(cases, fn(vector) {
    // The collar's documented rule (DeviceConfig::check_update), with the
    // backend's validator: valid, same device, strictly newer.
    let verdict = case
      device_config.validate(vector.candidate),
      vector.candidate.device_id == vector.current.device_id,
      vector.candidate.config_version > vector.current.config_version
    {
      Error(_), _, _ -> "invalid"
      Ok(_), False, _ -> "device_id_mismatch"
      Ok(_), True, False -> "stale_version"
      Ok(_), True, True -> "accepted"
    }
    assert verdict == vector.expected as vector.name
  })
}

// upload_responses.json -------------------------------------------------------

type ValidResponse {
  ValidResponse(
    name: String,
    http_status: Int,
    expected_outcome: String,
    shape: String,
    keys: List(String),
    canonical: Bool,
    response_json: String,
    expected_config: DeviceConfig,
  )
}

fn valid_response_decoder() -> Decoder(ValidResponse) {
  use name <- decode.field("name", decode.string)
  use http_status <- decode.field("http_status", decode.int)
  use expected_outcome <- decode.field("expected_outcome", decode.string)
  use shape <- decode.field("shape", decode.string)
  use keys <- decode.field(
    "expected_top_level_keys",
    decode.list(decode.string),
  )
  use canonical <- decode.field("canonical_backend_config_json", decode.bool)
  use response_json <- decode.field("response_json", decode.string)
  use expected_config <- decode.field(
    "expected_config",
    vector_config_decoder(),
  )
  decode.success(ValidResponse(
    name:,
    http_status:,
    expected_outcome:,
    shape:,
    keys:,
    canonical:,
    response_json:,
    expected_config:,
  ))
}

/// The top-level members `handlers/telemetry.gleam` emits, and the status.
fn response_shape(shape: String) -> #(Int, List(String)) {
  case shape {
    "single_201" -> #(201, [
      "telemetry", "geofence_status", "alerts_triggered", "config",
    ])
    "single_409" -> #(409, ["error", "config"])
    "batch_201" -> #(201, [
      "accepted", "duplicates", "telemetry", "geofence_status",
      "alerts_triggered", "config",
    ])
    "batch_409" -> #(409, ["error", "accepted", "duplicates", "config"])
    other -> panic as { "unknown response shape " <> other }
  }
}

fn status_cases() -> List(#(Int, String, Bool)) {
  load(
    "status_outcomes.json",
    decode.at(
      ["cases"],
      decode.list({
        use status <- decode.field("http_status", decode.int)
        use outcome <- decode.field("expected_outcome", decode.string)
        use is_ack <- decode.field("is_ack", decode.bool)
        decode.success(#(status, outcome, is_ack))
      }),
    ),
  )
}

fn top_level_keys(text: String) -> set.Set(String) {
  let assert Ok(object) =
    json.parse(text, decode.dict(decode.string, decode.dynamic))
  object |> dict.keys |> set.from_list
}

/// The `device_id` of every echoed `telemetry` row (a single object or an
/// array) and every `alerts_triggered` entry of an upload response.
fn echoed_device_ids(text: String) -> List(String) {
  let device_id = decode.at(["device_id"], decode.string)
  let decoder = {
    use telemetry <- decode.optional_field(
      "telemetry",
      [],
      decode.one_of(decode.list(device_id), or: [
        decode.map(device_id, list.wrap),
      ]),
    )
    use alerts <- decode.optional_field(
      "alerts_triggered",
      [],
      decode.list(device_id),
    )
    decode.success(list.append(telemetry, alerts))
  }
  let assert Ok(device_ids) = json.parse(text, decoder)
  device_ids
}

pub fn upload_responses_valid_test() {
  let cases =
    load(
      "upload_responses.json",
      decode.at(["valid_responses"], decode.list(valid_response_decoder())),
    )
  let statuses = status_cases()
  assert list.length(cases) >= 6
  list.each(cases, fn(vector) {
    let assert Ok(config) =
      json.parse(
        vector.response_json,
        decode.at(["config"], device_config.decoder()),
      )
      as vector.name
    assert config == vector.expected_config as vector.name
    assert device_config.validate(config) == Ok(config) as vector.name
    // One device per response: every echoed telemetry row and alert names
    // the config's device, or the collar's `DeviceConfig::check_update`
    // would reject its own answer with `DeviceIdMismatch`.
    let device = uuid.to_string(vector.expected_config.device_id)
    assert list.filter(echoed_device_ids(vector.response_json), fn(id) {
        id != device
      })
      == []
      as vector.name

    let #(status, keys) = response_shape(vector.shape)
    assert vector.http_status == status as vector.name
    assert vector.keys == keys as vector.name
    assert top_level_keys(vector.response_json) == set.from_list(keys)
      as vector.name
    // The outcome agrees with the status classification table.
    assert list.any(statuses, fn(row) {
      row.0 == vector.http_status && row.1 == vector.expected_outcome && row.2
    })
      as vector.name

    // Canonical: the config member is exactly `to_json` and comes last.
    let canonical_tail =
      ",\"config\":"
      <> json.to_string(device_config.to_json(vector.expected_config))
      <> "}"
    assert string.ends_with(vector.response_json, canonical_tail)
      == vector.canonical
      as vector.name
  })
}

type InvalidConfigResponse {
  InvalidConfigResponse(
    name: String,
    response_json: String,
    backend_rejects_config: Bool,
  )
}

pub fn upload_responses_invalid_config_test() {
  let cases =
    load(
      "upload_responses.json",
      decode.at(
        ["invalid_config_responses"],
        decode.list({
          use name <- decode.field("name", decode.string)
          use response_json <- decode.field("response_json", decode.string)
          use backend_rejects_config <- decode.field(
            "backend_rejects_config",
            decode.bool,
          )
          decode.success(InvalidConfigResponse(
            name:,
            response_json:,
            backend_rejects_config:,
          ))
        }),
      ),
    )
  let checked = list.filter(cases, fn(vector) { vector.backend_rejects_config })
  assert list.length(checked) >= 5
  list.each(checked, fn(vector) {
    // Well-formed JSON with a `config` object...
    let assert Ok(_) =
      json.parse(
        vector.response_json,
        decode.at(["config"], decode.dict(decode.string, decode.dynamic)),
      )
      as vector.name
    // ...that the backend's decoder or validator rejects.
    let rejected = case
      json.parse(
        vector.response_json,
        decode.at(["config"], device_config.decoder()),
      )
    {
      Error(_) -> True
      Ok(config) -> result.is_error(device_config.validate(config))
    }
    assert rejected as vector.name
  })
}

// battery_tiers.json ----------------------------------------------------------

fn tier(name: String) -> BatteryTier {
  let assert Ok(tier) = battery.tier_from_string(name) as name
  tier
}

fn alert_name(decision: battery.Decision) -> Option(String) {
  case decision {
    battery.Advance(alert: Some(alert_type), ..) ->
      Some(alert.type_to_string(alert_type))
    _ -> None
  }
}

pub fn battery_thresholds_test() {
  let thresholds =
    load(
      "battery_tiers.json",
      decode.at(["thresholds"], decode.dict(decode.string, decode.int)),
    )
  assert dict.size(thresholds) == 4
  assert dict.get(thresholds, "critical_battery_pct")
    == Ok(battery.critical_battery_pct)
  assert dict.get(thresholds, "critical_exit_pct")
    == Ok(battery.critical_exit_pct)
  assert dict.get(thresholds, "low_battery_pct") == Ok(battery.low_battery_pct)
  assert dict.get(thresholds, "low_exit_pct") == Ok(battery.low_exit_pct)
}

type Transition {
  Transition(
    from: String,
    battery_pct: Int,
    charging: Bool,
    expected_tier: String,
    expected_alert: Option(String),
  )
}

pub fn battery_transitions_test() {
  let cases =
    load(
      "battery_tiers.json",
      decode.at(
        ["transitions"],
        decode.list({
          use from <- decode.field("from", decode.string)
          use battery_pct <- decode.field("battery_pct", decode.int)
          use charging <- decode.field("charging", decode.bool)
          use expected_tier <- decode.field("expected_tier", decode.string)
          use expected_alert <- decode.field(
            "expected_backend_alert",
            decode.optional(decode.string),
          )
          decode.success(Transition(
            from:,
            battery_pct:,
            charging:,
            expected_tier:,
            expected_alert:,
          ))
        }),
      ),
    )
  assert list.length(cases) == 36
  list.each(cases, fn(vector) {
    let context = vector.from <> " at " <> string.inspect(vector.battery_pct)
    // The wire carries no charging flag; these vectors are all on battery.
    assert !vector.charging as context
    let next = battery.next_tier(tier(vector.from), vector.battery_pct)
    assert battery.tier_to_string(next) == vector.expected_tier as context
    let decision =
      battery.decide(
        prior_tier: tier(vector.from),
        prior_updated_at: Some(ts(1_797_258_600)),
        battery_pct: Some(vector.battery_pct),
        recorded_at: ts(1_797_258_660),
      )
    assert decision
      == battery.Advance(tier: next, alert: case vector.expected_alert {
        Some("low_battery") -> Some(alert.LowBattery)
        Some("critical_battery") -> Some(alert.CriticalBattery)
        Some(other) -> panic as { "unknown alert " <> other }
        None -> None
      })
      as context
    assert alert_name(decision) == vector.expected_alert as context
  })
}

type Sequence {
  Sequence(
    name: String,
    start_tier: String,
    readings: List(Int),
    expected_tiers: List(String),
    expected_alerts: List(#(Int, String)),
  )
}

pub fn battery_sequences_test() {
  let cases =
    load(
      "battery_tiers.json",
      decode.at(
        ["sequences"],
        decode.list({
          use name <- decode.field("name", decode.string)
          use start_tier <- decode.field("start_tier", decode.string)
          use readings <- decode.field("readings", decode.list(decode.int))
          use expected_tiers <- decode.field(
            "expected_tiers",
            decode.list(decode.string),
          )
          use expected_alerts <- decode.field(
            "expected_backend_alerts",
            decode.list({
              use index <- decode.field("index", decode.int)
              use alert <- decode.field("alert", decode.string)
              decode.success(#(index, alert))
            }),
          )
          decode.success(Sequence(
            name:,
            start_tier:,
            readings:,
            expected_tiers:,
            expected_alerts:,
          ))
        }),
      ),
    )
  assert list.length(cases) >= 3
  list.each(cases, fn(vector) {
    let #(_, _, tiers, alerts) =
      list.fold(
        vector.readings,
        #(tier(vector.start_tier), 0, [], []),
        fn(state, pct) {
          let #(prior, index, tiers, alerts) = state
          let decision =
            battery.decide(
              prior_tier: prior,
              prior_updated_at: Some(ts(1_797_258_600 + index * 60)),
              battery_pct: Some(pct),
              recorded_at: ts(1_797_258_600 + { index + 1 } * 60),
            )
          let assert battery.Advance(tier: next, ..) = decision
          let alerts = case alert_name(decision) {
            Some(name) -> [#(index, name), ..alerts]
            None -> alerts
          }
          #(next, index + 1, [battery.tier_to_string(next), ..tiers], alerts)
        },
      )
    assert list.reverse(tiers) == vector.expected_tiers as vector.name
    assert list.reverse(alerts) == vector.expected_alerts as vector.name
  })
}

type BackendDecision {
  BackendDecision(
    name: String,
    prior_tier: String,
    prior_updated_at_unix: Option(Int),
    battery_pct: Option(Int),
    recorded_at_unix: Int,
    expected: String,
    expected_tier: Option(String),
    expected_alert: Option(String),
  )
}

pub fn battery_backend_decisions_test() {
  let cases =
    load(
      "battery_tiers.json",
      decode.at(
        ["backend_decisions"],
        decode.list({
          use name <- decode.field("name", decode.string)
          use prior_tier <- decode.field("prior_tier", decode.string)
          use prior_updated_at_unix <- decode.field(
            "prior_updated_at_unix",
            decode.optional(decode.int),
          )
          use battery_pct <- decode.field(
            "battery_pct",
            decode.optional(decode.int),
          )
          use recorded_at_unix <- decode.field("recorded_at_unix", decode.int)
          use expected <- decode.field("expected", decode.string)
          use expected_tier <- decode.field(
            "expected_tier",
            decode.optional(decode.string),
          )
          use expected_alert <- decode.field(
            "expected_alert",
            decode.optional(decode.string),
          )
          decode.success(BackendDecision(
            name:,
            prior_tier:,
            prior_updated_at_unix:,
            battery_pct:,
            recorded_at_unix:,
            expected:,
            expected_tier:,
            expected_alert:,
          ))
        }),
      ),
    )
  assert cases != []
  list.each(cases, fn(vector) {
    let decision =
      battery.decide(
        prior_tier: tier(vector.prior_tier),
        prior_updated_at: option.map(vector.prior_updated_at_unix, ts),
        battery_pct: vector.battery_pct,
        recorded_at: ts(vector.recorded_at_unix),
      )
    let actual = case decision {
      battery.Keep -> #("keep", None)
      battery.Advance(tier: next, ..) -> #(
        "advance",
        Some(battery.tier_to_string(next)),
      )
    }
    assert actual == #(vector.expected, vector.expected_tier) as vector.name
    assert alert_name(decision) == vector.expected_alert as vector.name
  })
}

// status_outcomes.json --------------------------------------------------------

fn json_request(body: String) -> wisp.Request {
  simulate.request(http.Post, "/api/v1/telemetry")
  |> simulate.string_body(body)
  |> simulate.header("content-type", "application/json")
}

fn through_require_json(request: wisp.Request) -> wisp.Response {
  use _ <- web.require_json(request, telemetry.request_decoder())
  wisp.ok()
}

/// The response the backend produces for each documented ingestion result.
fn backend_response(result_name: String) -> wisp.Response {
  let valid_body =
    "{\"device_id\":\""
    <> telemetry_device
    <> "\",\"latitude\":0,\"longitude\":0}"
  case result_name {
    "stored" -> web.json_response(json.object([]), 201)
    "duplicate" -> web.conflict("already received")
    "bad_request" -> through_require_json(json_request("{\"device_id\":"))
    "body_too_large" ->
      through_require_json(
        json_request(valid_body) |> wisp.set_max_body_size(16),
      )
    "unsupported_media_type" ->
      simulate.request(http.Post, "/api/v1/telemetry")
      |> simulate.string_body(valid_body)
      |> through_require_json
    "missing_token" ->
      telemetry_handler.ingest_error_response(ingest.MissingToken)
    "invalid_token" ->
      telemetry_handler.ingest_error_response(ingest.InvalidToken)
    "unknown_device" ->
      telemetry_handler.ingest_error_response(ingest.UnknownDevice)
    "internal_error" ->
      telemetry_handler.ingest_error_response(
        ingest.DatabaseFailure(db.QueryFailed(pog.ConnectionUnavailable)),
      )
    other -> panic as { "no backend path for " <> other }
  }
}

pub fn status_outcomes_backend_statuses_test() {
  let statuses = status_cases()
  let entries =
    load(
      "status_outcomes.json",
      decode.at(
        ["backend_ingestion_statuses"],
        decode.list({
          use name <- decode.field("backend_result", decode.string)
          use status <- decode.field("http_status", decode.int)
          use outcome <- decode.field("expected_outcome", decode.string)
          decode.success(#(name, status, outcome))
        }),
      ),
    )
  assert list.length(entries) == 9
  list.each(entries, fn(entry) {
    let #(name, status, outcome) = entry
    // Every status the backend emits is a row of the classification table.
    assert list.any(statuses, fn(row) { row.0 == status && row.1 == outcome })
      as name
    // And the backend really emits it.
    let response = backend_response(name)
    assert response.status == status as name
  })
  // A missing token is a Bearer challenge.
  assert response.get_header(
      backend_response("missing_token"),
      "www-authenticate",
    )
    == Ok("Bearer")
}

pub fn status_outcomes_table_is_complete_test() {
  let statuses = status_cases()
  let outcomes = statuses |> list.map(fn(row) { row.1 }) |> set.from_list
  assert outcomes
    == set.from_list([
      "accepted", "duplicate_accepted", "malformed_rejected",
      "auth_or_device_rejected", "transient_failure",
    ])
  // Exactly the two acknowledging outcomes pop the collar's queue.
  list.each(statuses, fn(row) {
    let #(status, outcome, is_ack) = row
    assert is_ack
      == { outcome == "accepted" || outcome == "duplicate_accepted" }
      as string.inspect(status)
  })
}
