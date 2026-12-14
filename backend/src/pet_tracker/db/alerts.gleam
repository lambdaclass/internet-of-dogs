import gleam/dynamic/decode.{type Decoder}
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/alert.{type Alert, type AlertType, Alert}
import pet_tracker/domain/uuid.{type Uuid}
import pog

pub type NewAlert {
  NewAlert(
    device_id: Uuid,
    safe_zone_id: Uuid,
    alert_type: AlertType,
    message: String,
    latitude: Float,
    longitude: Float,
    recorded_at: Timestamp,
  )
}

pub fn insert(conn: pog.Connection, new: NewAlert) -> Result(Alert, DbError) {
  pog.query(
    "INSERT INTO alerts (
       device_id, safe_zone_id, alert_type, message, latitude, longitude,
       recorded_at
     )
     VALUES ($1, $2, $3, $4, $5, $6, $7)
     RETURNING id::text, device_id::text, safe_zone_id::text, alert_type,
               message, latitude, longitude, recorded_at, created_at",
  )
  |> pog.parameter(db.uuid_param(new.device_id))
  |> pog.parameter(db.uuid_param(new.safe_zone_id))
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
    "SELECT id::text, device_id::text, safe_zone_id::text, alert_type,
            message, latitude, longitude, recorded_at, created_at
     FROM alerts
     WHERE device_id = $1
     ORDER BY recorded_at DESC, created_at DESC
     LIMIT $2",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.parameter(pog.int(limit))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

fn decoder() -> Decoder(Alert) {
  use id <- decode.field(0, uuid.decoder())
  use device_id <- decode.field(1, uuid.decoder())
  use safe_zone_id <- decode.field(2, decode.optional(uuid.decoder()))
  use alert_type <- decode.field(3, alert_type_decoder())
  use message <- decode.field(4, decode.string)
  use latitude <- decode.field(5, decode.float)
  use longitude <- decode.field(6, decode.float)
  use recorded_at <- decode.field(7, db.timestamptz_decoder())
  use created_at <- decode.field(8, db.timestamptz_decoder())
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
  ))
}

fn alert_type_decoder() -> Decoder(AlertType) {
  use raw <- decode.then(decode.string)
  case alert.type_from_string(raw) {
    Ok(alert_type) -> decode.success(alert_type)
    Error(Nil) -> decode.failure(alert.ExitedSafeZone, "AlertType")
  }
}
