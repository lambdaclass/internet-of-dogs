import gleam/dynamic/decode.{type Decoder}
import gleam/list
import gleam/option.{type Option}
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/alert.{type Alert, type AlertType, Alert}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The columns decoded by `decoder`, in order.
const columns = "id::text, device_id::text, safe_zone_id::text, alert_type,
  message, latitude, longitude, recorded_at, created_at, acknowledged_at"

/// `columns` qualified with a table alias, for queries that join alerts.
/// `decoder_from` reads them back.
pub fn qualified_columns(alias: String) -> String {
  [
    "id::text", "device_id::text", "safe_zone_id::text", "alert_type", "message",
    "latitude", "longitude", "recorded_at", "created_at", "acknowledged_at",
  ]
  |> list.map(fn(column) { alias <> "." <> column })
  |> string.join(", ")
}

pub type NewAlert {
  NewAlert(
    device_id: Uuid,
    /// The safe zone that raised the alert; `None` for battery alerts.
    safe_zone_id: Option(Uuid),
    alert_type: AlertType,
    message: String,
    latitude: Float,
    longitude: Float,
    recorded_at: Timestamp,
  )
}

pub fn insert(conn: pog.Connection, new: NewAlert) -> Result(Alert, DbError) {
  pog.query(
    "INSERT INTO alerts (device_id, safe_zone_id, alert_type, message, "
    <> "latitude, longitude, recorded_at) "
    <> "VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(new.device_id))
  |> pog.parameter(pog.nullable(db.uuid_param, new.safe_zone_id))
  |> pog.parameter(pog.text(alert.type_to_string(new.alert_type)))
  |> pog.parameter(pog.text(new.message))
  |> pog.parameter(pog.float(new.latitude))
  |> pog.parameter(pog.float(new.longitude))
  |> pog.parameter(pog.timestamp(new.recorded_at))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// The most recent alerts of a device, newest first.
pub fn list_for_device(
  conn: pog.Connection,
  device_id: Uuid,
  limit: Int,
) -> Result(List(Alert), DbError) {
  pog.query(
    "SELECT "
    <> columns
    <> " FROM alerts WHERE device_id = $1"
    <> " ORDER BY recorded_at DESC, created_at DESC LIMIT $2",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.parameter(pog.int(limit))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

/// Mark an alert as acknowledged, scoped to its device so an alert cannot be
/// acknowledged through another device's URL. Acknowledging again keeps the
/// original `acknowledged_at`. Returns `NotFound` if no such alert exists.
pub fn acknowledge(
  conn: pog.Connection,
  device_id: Uuid,
  alert_id: Uuid,
) -> Result(Alert, DbError) {
  pog.query(
    "UPDATE alerts SET acknowledged_at = COALESCE(acknowledged_at, NOW()) "
    <> "WHERE id = $1 AND device_id = $2 RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(alert_id))
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

fn decoder() -> Decoder(Alert) {
  decoder_from(0)
}

/// Decode an alert whose columns (see `qualified_columns`) start at
/// position `offset` of the row.
pub fn decoder_from(offset: Int) -> Decoder(Alert) {
  use id <- decode.field(offset, uuid.decoder())
  use device_id <- decode.field(offset + 1, uuid.decoder())
  use safe_zone_id <- decode.field(offset + 2, decode.optional(uuid.decoder()))
  use alert_type <- decode.field(offset + 3, alert_type_decoder())
  use message <- decode.field(offset + 4, decode.string)
  use latitude <- decode.field(offset + 5, decode.float)
  use longitude <- decode.field(offset + 6, decode.float)
  use recorded_at <- decode.field(offset + 7, db.timestamptz_decoder())
  use created_at <- decode.field(offset + 8, db.timestamptz_decoder())
  use acknowledged_at <- decode.field(
    offset + 9,
    decode.optional(db.timestamptz_decoder()),
  )
  decode.success(Alert(
    id:,
    device_id:,
    safe_zone_id:,
    alert_type:,
    message:,
    latitude:,
    longitude:,
    recorded_at:,
    created_at:,
    acknowledged_at:,
  ))
}

fn alert_type_decoder() -> Decoder(AlertType) {
  use raw <- decode.then(decode.string)
  case alert.type_from_string(raw) {
    Ok(alert_type) -> decode.success(alert_type)
    Error(Nil) -> decode.failure(alert.ExitedSafeZone, "AlertType")
  }
}
