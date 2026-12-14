import gleam/dynamic/decode.{type Decoder}
import gleam/string
import pet_tracker/db.{type DbError}
import pet_tracker/domain/query_params.{type HistoryQuery}
import pet_tracker/domain/telemetry.{
  type NewTelemetry, type Telemetry, Telemetry,
}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// Store a telemetry point. Returns `Conflict` if the device already has a
/// point with the same `recorded_at`, and `NotFound` if the device does not
/// exist.
///
/// PostGIS points are built as `ST_MakePoint(longitude, latitude)`.
pub fn insert(
  conn: pog.Connection,
  point: NewTelemetry,
) -> Result(Telemetry, DbError) {
  let result =
    pog.query(
      "INSERT INTO telemetry (
         device_id, recorded_at, location, latitude, longitude,
         altitude_m, accuracy_m, speed_mps, battery_pct, signal_rssi
       )
       VALUES (
         $1, COALESCE($2::timestamptz, NOW()),
         ST_SetSRID(ST_MakePoint($4::float8, $3::float8), 4326)::geography,
         $3, $4, $5, $6, $7, $8, $9
       )
       ON CONFLICT (device_id, recorded_at) DO NOTHING
       RETURNING device_id::text, recorded_at, received_at, latitude,
                 longitude, altitude_m, accuracy_m, speed_mps, battery_pct,
                 signal_rssi",
    )
    |> pog.parameter(db.uuid_param(point.device_id))
    |> pog.parameter(pog.nullable(pog.timestamp, point.recorded_at))
    |> pog.parameter(pog.float(point.latitude))
    |> pog.parameter(pog.float(point.longitude))
    |> pog.parameter(pog.nullable(pog.float, point.altitude_m))
    |> pog.parameter(pog.nullable(pog.float, point.accuracy_m))
    |> pog.parameter(pog.nullable(pog.float, point.speed_mps))
    |> pog.parameter(pog.nullable(pog.int, point.battery_pct))
    |> pog.parameter(pog.nullable(pog.int, point.signal_rssi))
    |> pog.returning(decoder())
    |> pog.execute(conn)

  case result {
    Error(pog.ConstraintViolated(constraint:, ..)) ->
      case string.ends_with(constraint, "telemetry_device_id_fkey") {
        True -> Error(db.NotFound)
        False -> db.one(result, when_empty: db.Conflict)
      }
    _ -> db.one(result, when_empty: db.Conflict)
  }
}

/// The most recent point of a device, or `NotFound` if it has none.
pub fn latest(
  conn: pog.Connection,
  device_id: Uuid,
) -> Result(Telemetry, DbError) {
  pog.query(
    "SELECT device_id::text, recorded_at, received_at, latitude, longitude,
            altitude_m, accuracy_m, speed_mps, battery_pct, signal_rssi
     FROM telemetry
     WHERE device_id = $1
     ORDER BY recorded_at DESC
     LIMIT 1",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Points of a device in chronological order, filtered by an inclusive
/// `[from, to]` range. Missing bounds are open-ended.
pub fn history(
  conn: pog.Connection,
  device_id: Uuid,
  query: HistoryQuery,
) -> Result(List(Telemetry), DbError) {
  pog.query(
    "SELECT device_id::text, recorded_at, received_at, latitude, longitude,
            altitude_m, accuracy_m, speed_mps, battery_pct, signal_rssi
     FROM telemetry
     WHERE device_id = $1
       AND recorded_at >= COALESCE($2::timestamptz, '-infinity'::timestamptz)
       AND recorded_at <= COALESCE($3::timestamptz, 'infinity'::timestamptz)
     ORDER BY recorded_at ASC
     LIMIT $4",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.parameter(pog.nullable(pog.timestamp, query.from))
  |> pog.parameter(pog.nullable(pog.timestamp, query.to))
  |> pog.parameter(pog.int(query.limit))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

fn decoder() -> Decoder(Telemetry) {
  use device_id <- decode.field(0, uuid.decoder())
  use recorded_at <- decode.field(1, db.timestamptz_decoder())
  use received_at <- decode.field(2, db.timestamptz_decoder())
  use latitude <- decode.field(3, decode.float)
  use longitude <- decode.field(4, decode.float)
  use altitude_m <- decode.field(5, decode.optional(decode.float))
  use accuracy_m <- decode.field(6, decode.optional(decode.float))
  use speed_mps <- decode.field(7, decode.optional(decode.float))
  use battery_pct <- decode.field(8, decode.optional(decode.int))
  use signal_rssi <- decode.field(9, decode.optional(decode.int))
  decode.success(Telemetry(
    device_id:,
    recorded_at:,
    received_at:,
    latitude:,
    longitude:,
    altitude_m:,
    accuracy_m:,
    speed_mps:,
    battery_pct:,
    signal_rssi:,
  ))
}
