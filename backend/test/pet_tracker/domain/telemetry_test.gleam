import gleam/dynamic/decode
import gleam/json
import gleam/option.{None, Some}
import gleam/time/duration
import gleam/time/timestamp
import pet_tracker/domain/telemetry.{NewTelemetry, Telemetry, TelemetryRequest}
import pet_tracker/domain/uuid

const device_id = "0f8fad5b-d9cb-469f-a165-70867728950e"

fn now() -> timestamp.Timestamp {
  timestamp.from_unix_seconds(1_767_225_600)
}

fn minimal_request() -> telemetry.TelemetryRequest {
  TelemetryRequest(
    device_id:,
    recorded_at: None,
    latitude: -34.6037,
    longitude: -58.3816,
    altitude_m: None,
    accuracy_m: None,
    speed_mps: None,
    battery_pct: None,
    signal_rssi: None,
  )
}

pub fn request_decoder_minimal_test() {
  let body =
    "{\"device_id\": \""
    <> device_id
    <> "\", \"latitude\": -34.6037, \"longitude\": -58.3816}"
  assert json.parse(body, telemetry.request_decoder()) == Ok(minimal_request())
}

pub fn request_decoder_full_test() {
  let body =
    json.object([
      #("device_id", json.string(device_id)),
      #("recorded_at", json.string("2026-01-01T00:00:00Z")),
      #("latitude", json.float(-34.6037)),
      #("longitude", json.int(-58)),
      #("altitude_m", json.float(25.5)),
      #("accuracy_m", json.int(5)),
      #("speed_mps", json.float(1.2)),
      #("battery_pct", json.int(87)),
      #("signal_rssi", json.int(-71)),
    ])
    |> json.to_string
  assert json.parse(body, telemetry.request_decoder())
    == Ok(TelemetryRequest(
      device_id:,
      recorded_at: Some("2026-01-01T00:00:00Z"),
      latitude: -34.6037,
      longitude: -58.0,
      altitude_m: Some(25.5),
      accuracy_m: Some(5.0),
      speed_mps: Some(1.2),
      battery_pct: Some(87),
      signal_rssi: Some(-71),
    ))
}

pub fn request_decoder_treats_null_as_absent_test() {
  let body =
    "{\"device_id\": \""
    <> device_id
    <> "\", \"latitude\": -34.6037, \"longitude\": -58.3816, \"battery_pct\": null, \"recorded_at\": null}"
  assert json.parse(body, telemetry.request_decoder()) == Ok(minimal_request())
}

pub fn request_decoder_rejects_fractional_battery_test() {
  let body =
    "{\"device_id\": \""
    <> device_id
    <> "\", \"latitude\": 0, \"longitude\": 0, \"battery_pct\": 50.5}"
  let assert Error(json.UnableToDecode([
    decode.DecodeError(path: ["battery_pct"], ..),
    ..
  ])) = json.parse(body, telemetry.request_decoder())
}

pub fn validate_minimal_test() {
  let assert Ok(id) = uuid.parse(device_id)
  assert telemetry.validate(minimal_request(), now: now())
    == Ok(NewTelemetry(
      device_id: id,
      recorded_at: None,
      latitude: -34.6037,
      longitude: -58.3816,
      altitude_m: None,
      accuracy_m: None,
      speed_mps: None,
      battery_pct: None,
      signal_rssi: None,
    ))
}

pub fn validate_rejects_invalid_device_id_test() {
  assert telemetry.validate(
      TelemetryRequest(..minimal_request(), device_id: "collar-001"),
      now: now(),
    )
    == Error("device_id must be a valid UUID")
}

pub fn validate_rejects_out_of_range_coordinates_test() {
  let assert Error("latitude must be between -90.0 and 90.0") =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), latitude: 95.0),
      now: now(),
    )
  let assert Error("longitude must be between -180.0 and 180.0") =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), longitude: -200.0),
      now: now(),
    )
}

pub fn validate_rejects_negative_accuracy_and_speed_test() {
  let assert Error("accuracy_m must be greater than or equal to 0") =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), accuracy_m: Some(-1.0)),
      now: now(),
    )
  let assert Error("speed_mps must be greater than or equal to 0") =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), speed_mps: Some(-0.5)),
      now: now(),
    )
}

pub fn validate_battery_bounds_test() {
  let assert Ok(_) =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), battery_pct: Some(0)),
      now: now(),
    )
  let assert Ok(_) =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), battery_pct: Some(100)),
      now: now(),
    )
  let assert Error("battery_pct must be between 0 and 100") =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), battery_pct: Some(101)),
      now: now(),
    )
  let assert Error("battery_pct must be between 0 and 100") =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), battery_pct: Some(-1)),
      now: now(),
    )
}

pub fn validate_signal_rssi_fits_smallint_test() {
  let assert Ok(_) =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), signal_rssi: Some(-120)),
      now: now(),
    )
  let assert Error(_) =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), signal_rssi: Some(40_000)),
      now: now(),
    )
}

pub fn validate_recorded_at_test() {
  let assert Ok(NewTelemetry(recorded_at: Some(recorded_at), ..)) =
    telemetry.validate(
      TelemetryRequest(
        ..minimal_request(),
        recorded_at: Some("2025-12-31T21:00:00-03:00"),
      ),
      now: now(),
    )
  assert recorded_at == now()

  let assert Error(_) =
    telemetry.validate(
      TelemetryRequest(..minimal_request(), recorded_at: Some("2026-01-01")),
      now: now(),
    )
}

pub fn validate_rejects_future_recorded_at_test() {
  let within_skew =
    timestamp.add(now(), duration.minutes(telemetry.max_clock_skew_minutes))
  let beyond_skew = timestamp.add(within_skew, duration.seconds(1))
  let at = fn(value) {
    TelemetryRequest(
      ..minimal_request(),
      recorded_at: Some(timestamp.to_rfc3339(value, duration.empty)),
    )
  }
  let assert Ok(_) = telemetry.validate(at(within_skew), now: now())
  assert telemetry.validate(at(beyond_skew), now: now())
    == Error("recorded_at must not be in the future")
}

pub fn to_json_test() {
  let assert Ok(id) = uuid.parse(device_id)
  let point =
    Telemetry(
      device_id: id,
      recorded_at: now(),
      received_at: timestamp.add(now(), duration.seconds(2)),
      latitude: -34.6037,
      longitude: -58.3816,
      altitude_m: None,
      accuracy_m: Some(4.5),
      speed_mps: None,
      battery_pct: Some(80),
      signal_rssi: None,
    )
  let decoder = {
    use device_id <- decode.field("device_id", decode.string)
    use recorded_at <- decode.field("recorded_at", decode.string)
    use received_at <- decode.field("received_at", decode.string)
    use latitude <- decode.field("latitude", decode.float)
    use longitude <- decode.field("longitude", decode.float)
    use altitude_m <- decode.field("altitude_m", decode.optional(decode.float))
    use accuracy_m <- decode.field("accuracy_m", decode.optional(decode.float))
    use battery_pct <- decode.field("battery_pct", decode.optional(decode.int))
    use signal_rssi <- decode.field("signal_rssi", decode.optional(decode.int))
    decode.success(#(
      device_id,
      recorded_at,
      received_at,
      latitude,
      longitude,
      altitude_m,
      accuracy_m,
      battery_pct,
      signal_rssi,
    ))
  }
  assert json.parse(json.to_string(telemetry.to_json(point)), decoder)
    == Ok(#(
      device_id,
      "2026-01-01T00:00:00Z",
      "2026-01-01T00:00:02Z",
      -34.6037,
      -58.3816,
      None,
      Some(4.5),
      Some(80),
      None,
    ))
}
