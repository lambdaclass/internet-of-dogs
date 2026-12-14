//// Batched telemetry uploads (`POST /api/v1/telemetry/batch`).
////
//// A collar that was offline queues fixes and uploads them oldest first in
//// small batches. A batch is all or nothing at the validation level: if any
//// point is malformed the whole request is rejected with `400`, which lets
//// the firmware isolate and drop the bad fix. Points the backend already
//// holds are skipped individually as duplicates.

import gleam/dynamic/decode.{type Decoder}
import gleam/int
import gleam/list
import gleam/option.{None, Some}
import gleam/result
import gleam/time/duration
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/telemetry.{
  type NewTelemetry, type TelemetryRequest, NewTelemetry,
}
import pet_tracker/domain/uuid.{type Uuid}

/// Most points one request may carry.
pub const max_points = 100

/// The raw body of a batch request, before validation. Every point carries
/// the batch's `device_id`.
pub type BatchRequest {
  BatchRequest(device_id: String, points: List(TelemetryRequest))
}

/// A validated batch. Points keep the order they were sent in.
pub type NewBatch {
  NewBatch(device_id: Uuid, points: List(NewTelemetry))
}

pub fn request_decoder() -> Decoder(BatchRequest) {
  use device_id <- decode.field("device_id", decode.string)
  use points <- decode.field(
    "points",
    decode.list(telemetry.point_decoder(device_id)),
  )
  decode.success(BatchRequest(device_id:, points:))
}

/// Validate the device id, the number of points, and every point with the
/// same rules as a single upload. The first invalid point is reported with
/// its zero-based index, e.g. `points[2]: latitude must be between ...`.
pub fn validate(
  request: BatchRequest,
  now now: Timestamp,
) -> Result(NewBatch, String) {
  use device_id <- result.try(
    uuid.parse(request.device_id)
    |> result.replace_error("device_id must be a valid UUID"),
  )
  let count = list.length(request.points)
  use points <- result.try(case count >= 1 && count <= max_points {
    False ->
      Error(
        "points must contain between 1 and "
        <> int.to_string(max_points)
        <> " items",
      )
    True ->
      request.points
      |> list.index_map(fn(point, index) { #(index, point) })
      |> list.try_map(fn(entry) {
        let #(index, point) = entry
        telemetry.validate(point, now:)
        |> result.map_error(fn(message) {
          "points[" <> int.to_string(index) <> "]: " <> message
        })
      })
  })
  Ok(NewBatch(device_id:, points:))
}

/// Order points oldest first, so geofence and battery transitions are
/// evaluated in the order they happened.
///
/// Points without `recorded_at` are stamped with the server time `now`
/// (truncated to the microsecond precision of `timestamptz`), 1 µs apart in
/// the order they were sent. They therefore sort after every timestamped
/// point that is not in the future, and never collide with each other. The
/// sort is stable, so points with the same timestamp keep their input order
/// (the later ones are then rejected as duplicates).
pub fn in_chronological_order(
  points: List(NewTelemetry),
  now now: Timestamp,
) -> List(NewTelemetry) {
  let base = truncate_to_microseconds(now)
  let #(_, stamped) =
    list.map_fold(points, 0, fn(unstamped, point) {
      case point.recorded_at {
        Some(recorded_at) -> #(unstamped, #(recorded_at, point))
        None -> {
          let recorded_at =
            timestamp.add(base, duration.nanoseconds(unstamped * 1000))
          #(unstamped + 1, #(
            recorded_at,
            NewTelemetry(..point, recorded_at: Some(recorded_at)),
          ))
        }
      }
    })
  stamped
  |> list.sort(fn(left, right) { timestamp.compare(left.0, right.0) })
  |> list.map(fn(entry) { entry.1 })
}

fn truncate_to_microseconds(value: Timestamp) -> Timestamp {
  let #(seconds, nanoseconds) = timestamp.to_unix_seconds_and_nanoseconds(value)
  timestamp.from_unix_seconds_and_nanoseconds(
    seconds,
    nanoseconds - nanoseconds % 1000,
  )
}
