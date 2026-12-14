//// GPS fixes and device health readings reported by a collar.

import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/order
import gleam/result
import gleam/time/duration
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

/// How far ahead of the server clock a `recorded_at` may be. Points from the
/// far future would pin the geofence state and suppress later alerts.
pub const max_clock_skew_minutes = 5

/// Range of the PostgreSQL `SMALLINT` column backing `signal_rssi`.
const smallint_min = -32_768

const smallint_max = 32_767

pub type Telemetry {
  Telemetry(
    device_id: Uuid,
    recorded_at: Timestamp,
    received_at: Timestamp,
    latitude: Float,
    longitude: Float,
    altitude_m: Option(Float),
    accuracy_m: Option(Float),
    speed_mps: Option(Float),
    battery_pct: Option(Int),
    signal_rssi: Option(Int),
  )
}

/// The raw body of a `POST /api/v1/telemetry` request, before validation.
pub type TelemetryRequest {
  TelemetryRequest(
    device_id: String,
    recorded_at: Option(String),
    latitude: Float,
    longitude: Float,
    altitude_m: Option(Float),
    accuracy_m: Option(Float),
    speed_mps: Option(Float),
    battery_pct: Option(Int),
    signal_rssi: Option(Int),
  )
}

/// A validated telemetry point. A `recorded_at` of `None` means "use the
/// database clock at ingestion time".
pub type NewTelemetry {
  NewTelemetry(
    device_id: Uuid,
    recorded_at: Option(Timestamp),
    latitude: Float,
    longitude: Float,
    altitude_m: Option(Float),
    accuracy_m: Option(Float),
    speed_mps: Option(Float),
    battery_pct: Option(Int),
    signal_rssi: Option(Int),
  )
}

pub fn request_decoder() -> Decoder(TelemetryRequest) {
  use device_id <- decode.field("device_id", decode.string)
  point_decoder(device_id)
}

/// Decode the per-point fields of a telemetry payload, everything except
/// `device_id`, which is supplied by the caller. Batch uploads use this for
/// each item of `points`.
pub fn point_decoder(device_id: String) -> Decoder(TelemetryRequest) {
  let number = validation.number_decoder()
  use latitude <- decode.field("latitude", number)
  use longitude <- decode.field("longitude", number)
  use recorded_at <- optional_field("recorded_at", decode.string)
  use altitude_m <- optional_field("altitude_m", number)
  use accuracy_m <- optional_field("accuracy_m", number)
  use speed_mps <- optional_field("speed_mps", number)
  use battery_pct <- optional_field("battery_pct", decode.int)
  use signal_rssi <- optional_field("signal_rssi", decode.int)
  decode.success(TelemetryRequest(
    device_id:,
    recorded_at:,
    latitude:,
    longitude:,
    altitude_m:,
    accuracy_m:,
    speed_mps:,
    battery_pct:,
    signal_rssi:,
  ))
}

/// A field that may be absent or `null`.
fn optional_field(
  name: String,
  inner: Decoder(a),
  next: fn(Option(a)) -> Decoder(b),
) -> Decoder(b) {
  decode.optional_field(name, None, decode.optional(inner), next)
}

/// Validate a telemetry request. `now` is the current server time, used to
/// reject timestamps too far in the future.
pub fn validate(
  request: TelemetryRequest,
  now now: Timestamp,
) -> Result(NewTelemetry, String) {
  use device_id <- result.try(
    uuid.parse(request.device_id)
    |> result.replace_error("device_id must be a valid UUID"),
  )
  use latitude <- result.try(validation.latitude(request.latitude, "latitude"))
  use longitude <- result.try(validation.longitude(
    request.longitude,
    "longitude",
  ))
  use recorded_at <- result.try(validate_recorded_at(request.recorded_at, now))
  use accuracy_m <- result.try(validation.optional_non_negative(
    request.accuracy_m,
    "accuracy_m",
  ))
  use speed_mps <- result.try(validation.optional_non_negative(
    request.speed_mps,
    "speed_mps",
  ))
  use battery_pct <- result.try(validation.optional_int_in_range(
    request.battery_pct,
    "battery_pct",
    0,
    100,
  ))
  use signal_rssi <- result.try(validation.optional_int_in_range(
    request.signal_rssi,
    "signal_rssi",
    smallint_min,
    smallint_max,
  ))
  Ok(NewTelemetry(
    device_id:,
    recorded_at:,
    latitude:,
    longitude:,
    altitude_m: request.altitude_m,
    accuracy_m:,
    speed_mps:,
    battery_pct:,
    signal_rssi:,
  ))
}

fn validate_recorded_at(
  value: Option(String),
  now: Timestamp,
) -> Result(Option(Timestamp), String) {
  case value {
    None -> Ok(None)
    Some(raw) -> {
      use recorded_at <- result.try(validation.rfc3339(raw, "recorded_at"))
      let latest_allowed =
        timestamp.add(now, duration.minutes(max_clock_skew_minutes))
      case timestamp.compare(recorded_at, latest_allowed) {
        order.Gt -> Error("recorded_at must not be in the future")
        order.Lt | order.Eq -> Ok(Some(recorded_at))
      }
    }
  }
}

pub fn to_json(point: Telemetry) -> Json {
  json.object([
    #("device_id", uuid.to_json(point.device_id)),
    #("recorded_at", time.to_json(point.recorded_at)),
    #("received_at", time.to_json(point.received_at)),
    #("latitude", json.float(point.latitude)),
    #("longitude", json.float(point.longitude)),
    #("altitude_m", json.nullable(point.altitude_m, json.float)),
    #("accuracy_m", json.nullable(point.accuracy_m, json.float)),
    #("speed_mps", json.nullable(point.speed_mps, json.float)),
    #("battery_pct", json.nullable(point.battery_pct, json.int)),
    #("signal_rssi", json.nullable(point.signal_rssi, json.int)),
  ])
}
