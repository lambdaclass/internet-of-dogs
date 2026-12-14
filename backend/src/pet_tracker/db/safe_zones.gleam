import gleam/bool
import gleam/dynamic/decode.{type Decoder}
import gleam/result
import pet_tracker/db.{type DbError}
import pet_tracker/db/devices
import pet_tracker/domain/safe_zone.{
  type NewSafeZone, type SafeZone, type SafeZonePatch, SafeZone,
}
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

/// Apply a validated patch to a safe zone, scoped to its device. Returns
/// `NotFound` if the device or the zone does not exist.
///
/// The center geography is recomputed from the merged coordinates. The
/// device row is locked first, like telemetry ingestion does, so a zone
/// never changes while one of the device's points is being evaluated
/// against it. When the zone moved, was resized, or was switched on or off,
/// its stored inside/outside state is cleared, so the next point records a
/// fresh baseline instead of raising an alert for a crossing that never
/// happened.
pub fn update(
  conn: pog.Connection,
  device_id: Uuid,
  zone_id: Uuid,
  patch: SafeZonePatch,
) -> Result(SafeZone, DbError) {
  pog.transaction(conn, fn(tx) {
    use _locked <- result.try(devices.lock(tx, device_id))
    use current <- result.try(get_for_update(tx, device_id, zone_id))
    let merged = safe_zone.apply_patch(current, patch)
    use updated <- result.try(
      pog.query(
        "UPDATE safe_zones
         SET name = $3,
             center_lat = $4::float8,
             center_lng = $5::float8,
             radius_m = $6::float8,
             active = $7,
             center = ST_SetSRID(ST_MakePoint($5::float8, $4::float8), 4326)::geography
         WHERE id = $1 AND device_id = $2
         RETURNING id::text, device_id::text, name, center_lat, center_lng,
                   radius_m, active, created_at",
      )
      |> pog.parameter(db.uuid_param(zone_id))
      |> pog.parameter(db.uuid_param(device_id))
      |> pog.parameter(pog.text(merged.name))
      |> pog.parameter(pog.float(merged.center_lat))
      |> pog.parameter(pog.float(merged.center_lng))
      |> pog.parameter(pog.float(merged.radius_m))
      |> pog.parameter(pog.bool(merged.active))
      |> pog.returning(decoder())
      |> pog.execute(tx)
      |> db.one(when_empty: db.NotFound),
    )
    use <- bool.guard(!safe_zone.resets_state(current, updated), Ok(updated))
    pog.query("DELETE FROM safe_zone_states WHERE safe_zone_id = $1")
    |> pog.parameter(db.uuid_param(zone_id))
    |> pog.execute(tx)
    |> result.replace(updated)
    |> result.map_error(db.QueryFailed)
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> db.QueryFailed(error)
    }
  })
}

fn get_for_update(
  conn: pog.Connection,
  device_id: Uuid,
  zone_id: Uuid,
) -> Result(SafeZone, DbError) {
  pog.query(
    "SELECT id::text, device_id::text, name, center_lat, center_lng,
            radius_m, active, created_at
     FROM safe_zones
     WHERE id = $1 AND device_id = $2
     FOR UPDATE",
  )
  |> pog.parameter(db.uuid_param(zone_id))
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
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
