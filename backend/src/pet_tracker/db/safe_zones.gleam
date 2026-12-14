import gleam/dynamic/decode.{type Decoder}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/safe_zone.{type NewSafeZone, type SafeZone, SafeZone}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// Create a safe zone for a device. Returns `NotFound` if the device does not
/// exist.
///
/// PostGIS points are built as `ST_MakePoint(longitude, latitude)`.
pub fn create(
  conn: pog.Connection,
  device_id: Uuid,
  new: NewSafeZone,
) -> Result(SafeZone, DbError) {
  pog.query(
    "INSERT INTO safe_zones (device_id, name, center_lat, center_lng, radius_m, center)
     SELECT d.id, $2::text, $3::float8, $4::float8, $5::float8,
            ST_SetSRID(ST_MakePoint($4::float8, $3::float8), 4326)::geography
     FROM devices d
     WHERE d.id = $1
     RETURNING id::text, device_id::text, name, center_lat, center_lng,
               radius_m, active, created_at",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.parameter(pog.text(new.name))
  |> pog.parameter(pog.float(new.center_lat))
  |> pog.parameter(pog.float(new.center_lng))
  |> pog.parameter(pog.float(new.radius_m))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// All safe zones of a device, oldest first.
pub fn list_for_device(
  conn: pog.Connection,
  device_id: Uuid,
) -> Result(List(SafeZone), DbError) {
  pog.query(
    "SELECT id::text, device_id::text, name, center_lat, center_lng,
            radius_m, active, created_at
     FROM safe_zones
     WHERE device_id = $1
     ORDER BY created_at, id",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

/// Delete a safe zone, scoped to its device so a zone cannot be deleted
/// through another device's URL.
pub fn delete(
  conn: pog.Connection,
  device_id: Uuid,
  zone_id: Uuid,
) -> Result(Nil, DbError) {
  pog.query("DELETE FROM safe_zones WHERE id = $1 AND device_id = $2")
  |> pog.parameter(db.uuid_param(zone_id))
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.execute(conn)
  |> db.affected_some
}

fn decoder() -> Decoder(SafeZone) {
  use id <- decode.field(0, uuid.decoder())
  use device_id <- decode.field(1, uuid.decoder())
  use name <- decode.field(2, decode.string)
  use center_lat <- decode.field(3, decode.float)
  use center_lng <- decode.field(4, decode.float)
  use radius_m <- decode.field(5, decode.float)
  use active <- decode.field(6, decode.bool)
  use created_at <- decode.field(7, db.timestamptz_decoder())
  decode.success(SafeZone(
    id:,
    device_id:,
    name:,
    center_lat:,
    center_lng:,
    radius_m:,
    active:,
    created_at:,
  ))
}
