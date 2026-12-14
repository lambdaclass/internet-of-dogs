import gleam/dynamic/decode.{type Decoder}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/device.{type Device, type NewDevice, Device}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// Register a device. Returns `Conflict` if the hardware id is already taken.
pub fn create(conn: pog.Connection, new: NewDevice) -> Result(Device, DbError) {
  pog.query(
    "INSERT INTO devices (name, hardware_id)
     VALUES ($1, $2)
     ON CONFLICT (hardware_id) DO NOTHING
     RETURNING id::text, name, hardware_id, created_at",
  )
  |> pog.parameter(pog.text(new.name))
  |> pog.parameter(pog.text(new.hardware_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.Conflict)
}

/// All devices, newest first.
pub fn list(conn: pog.Connection) -> Result(List(Device), DbError) {
  pog.query(
    "SELECT id::text, name, hardware_id, created_at
     FROM devices
     ORDER BY created_at DESC, id",
  )
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

pub fn get(conn: pog.Connection, id: Uuid) -> Result(Device, DbError) {
  pog.query(
    "SELECT id::text, name, hardware_id, created_at
     FROM devices
     WHERE id = $1",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Fetch a device and lock its row until the surrounding transaction ends.
///
/// `FOR NO KEY UPDATE` serialises concurrent telemetry ingestion for the same
/// device (so geofence state transitions cannot race) without blocking
/// foreign key checks from other writers such as safe zone creation.
pub fn lock(conn: pog.Connection, id: Uuid) -> Result(Device, DbError) {
  pog.query(
    "SELECT id::text, name, hardware_id, created_at
     FROM devices
     WHERE id = $1
     FOR NO KEY UPDATE",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Delete a device together with its telemetry, safe zones and alerts.
pub fn delete(conn: pog.Connection, id: Uuid) -> Result(Nil, DbError) {
  pog.query("DELETE FROM devices WHERE id = $1")
  |> pog.parameter(db.uuid_param(id))
  |> pog.execute(conn)
  |> db.affected_some
}

fn decoder() -> Decoder(Device) {
  use id <- decode.field(0, uuid.decoder())
  use name <- decode.field(1, decode.string)
  use hardware_id <- decode.field(2, decode.string)
  use created_at <- decode.field(3, db.timestamptz_decoder())
  decode.success(Device(id:, name:, hardware_id:, created_at:))
}
