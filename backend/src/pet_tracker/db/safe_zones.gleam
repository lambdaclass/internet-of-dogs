import gleam/bool
import gleam/dynamic/decode.{type Decoder}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import pet_tracker/db.{type DbError}
import pet_tracker/db/devices
import pet_tracker/domain/polygon.{type Vertex, Vertex}
import pet_tracker/domain/safe_zone.{
  type Geometry, type NewSafeZone, type SafeZone, type SafeZonePatch, Circle,
  Polygon, SafeZone,
}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// Largest accepted polygon area, in square metres: just under half of the
/// Earth's surface (about 510 million km²). A ring that PostGIS read as
/// "everything but the drawn shape" would be far larger.
pub const max_polygon_area_m2 = 250_000_000_000_000.0

/// The columns `decoder` reads. A polygon's vertices are read back as two
/// `float8[]` (latitudes, then longitudes) in ring order, closing vertex
/// included; both are empty for circles.
const columns = "id::text, device_id::text, name, shape,
  center_lat, center_lng, radius_m,
  ARRAY(SELECT ST_Y(p.geom) FROM ST_DumpPoints(boundary::geometry) AS p ORDER BY p.path),
  ARRAY(SELECT ST_X(p.geom) FROM ST_DumpPoints(boundary::geometry) AS p ORDER BY p.path),
  active, created_at"

/// Create a safe zone for a device. Returns `NotFound` if the device does not
/// exist, and `InvalidGeometry` if PostGIS rejects a polygon.
///
/// PostGIS points are built as `ST_MakePoint(longitude, latitude)`.
pub fn create(
  conn: pog.Connection,
  device_id: Uuid,
  new: NewSafeZone,
) -> Result(SafeZone, DbError) {
  case new.geometry {
    Circle(center_lat:, center_lng:, radius_m:) ->
      pog.query(
        "INSERT INTO safe_zones (device_id, name, shape, center_lat, center_lng, radius_m, center)
         SELECT d.id, $2::text, 'circle', $3::float8, $4::float8, $5::float8,
                ST_SetSRID(ST_MakePoint($4::float8, $3::float8), 4326)::geography
         FROM devices d
         WHERE d.id = $1
         RETURNING "
        <> columns,
      )
      |> pog.parameter(db.uuid_param(device_id))
      |> pog.parameter(pog.text(new.name))
      |> pog.parameter(pog.float(center_lat))
      |> pog.parameter(pog.float(center_lng))
      |> pog.parameter(pog.float(radius_m))
      |> pog.returning(decoder())
      |> pog.execute(conn)
      |> db.one(when_empty: db.NotFound)
    Polygon(vertices:) -> {
      use _ <- result.try(check_polygon(conn, vertices))
      pog.query("INSERT INTO safe_zones (device_id, name, shape, boundary)
         SELECT d.id, $2::text, 'polygon', " <> boundary_sql("$3", "$4") <> "
         FROM devices d
         WHERE d.id = $1
         RETURNING " <> columns)
      |> pog.parameter(db.uuid_param(device_id))
      |> pog.parameter(pog.text(new.name))
      |> pog.parameter(pog.text(polygon.to_wkt(vertices)))
      |> pog.parameter(pog.bool(polygon.crosses_antimeridian(vertices)))
      |> pog.returning(decoder())
      |> pog.execute(conn)
      |> db.one(when_empty: db.NotFound)
    }
  }
}

/// All safe zones of a device, oldest first.
pub fn list_for_device(
  conn: pog.Connection,
  device_id: Uuid,
) -> Result(List(SafeZone), DbError) {
  pog.query("SELECT " <> columns <> "
     FROM safe_zones
     WHERE device_id = $1
     ORDER BY created_at, id")
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

/// Apply a validated patch to a safe zone, scoped to its device. Returns
/// `NotFound` if the device or the zone does not exist, and
/// `InvalidGeometry` if the patch does not fit the zone's shape or PostGIS
/// rejects new polygon vertices.
///
/// A circle's center geography is recomputed from the merged coordinates; a
/// polygon's boundary only when the patch has new vertices. The device row
/// is locked first, like telemetry ingestion does, so a zone never changes
/// while one of the device's points is being evaluated against it. When the
/// zone moved, was resized or reshaped, or was switched on or off, its
/// stored inside/outside state is cleared, so the next point records a fresh
/// baseline instead of raising an alert for a crossing that never happened.
pub fn update(
  conn: pog.Connection,
  device_id: Uuid,
  zone_id: Uuid,
  patch: SafeZonePatch,
) -> Result(SafeZone, DbError) {
  pog.transaction(conn, fn(tx) {
    use _locked <- result.try(devices.lock(tx, device_id))
    use current <- result.try(get_for_update(tx, device_id, zone_id))
    use merged <- result.try(
      safe_zone.apply_patch(current, patch)
      |> result.map_error(db.InvalidGeometry),
    )
    let #(center_lat, center_lng, radius_m) = circle_columns(merged.geometry)
    let new_ring = case merged.geometry, patch.vertices {
      Polygon(..), Some(vertices) -> Some(vertices)
      _, _ -> None
    }
    use _ <- result.try(case new_ring {
      Some(vertices) -> check_polygon(tx, vertices)
      None -> Ok(Nil)
    })
    use updated <- result.try(
      pog.query("UPDATE safe_zones
         SET name = $3,
             center_lat = $4::float8,
             center_lng = $5::float8,
             radius_m = $6::float8,
             active = $7,
             center = ST_SetSRID(ST_MakePoint($5::float8, $4::float8), 4326)::geography,
             boundary = CASE WHEN $8::text IS NULL THEN boundary
                             ELSE " <> boundary_sql("$8", "$9") <> "
                        END
         WHERE id = $1 AND device_id = $2
         RETURNING " <> columns)
      |> pog.parameter(db.uuid_param(zone_id))
      |> pog.parameter(db.uuid_param(device_id))
      |> pog.parameter(pog.text(merged.name))
      |> pog.parameter(pog.nullable(pog.float, center_lat))
      |> pog.parameter(pog.nullable(pog.float, center_lng))
      |> pog.parameter(pog.nullable(pog.float, radius_m))
      |> pog.parameter(pog.bool(merged.active))
      |> pog.parameter(pog.nullable(
        pog.text,
        option.map(new_ring, polygon.to_wkt),
      ))
      |> pog.parameter(pog.bool(
        option.map(new_ring, polygon.crosses_antimeridian)
        |> option.unwrap(False),
      ))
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

fn circle_columns(
  geometry: Geometry,
) -> #(Option(Float), Option(Float), Option(Float)) {
  case geometry {
    Circle(center_lat:, center_lng:, radius_m:) -> #(
      Some(center_lat),
      Some(center_lng),
      Some(radius_m),
    )
    Polygon(..) -> #(None, None, None)
  }
}

fn get_for_update(
  conn: pog.Connection,
  device_id: Uuid,
  zone_id: Uuid,
) -> Result(SafeZone, DbError) {
  pog.query("SELECT " <> columns <> "
     FROM safe_zones
     WHERE id = $1 AND device_id = $2
     FOR UPDATE")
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

// Polygons ---------------------------------------------------------------------

/// SQL for the stored geography of a polygon, given the placeholders of its
/// WKT ring (submitted coordinates) and of whether it crosses the
/// antimeridian.
///
/// The ring is oriented counter-clockwise in planar coordinates. A ring
/// across the antimeridian is shifted to 0..360 first (otherwise its planar
/// form would wrap around the whole Earth) and shifted back afterwards:
/// `ST_ShiftLongitude` maps -180..0 to 180..360 and back, so the stored
/// longitudes stay within [-180, 180]. Geography edges are great-circle arcs,
/// so an edge from 179.9 to -179.9 is the short way across 180. PostGIS
/// decides geography containment without relying on ring orientation, and
/// the orientation is normalized anyway, so clockwise and counter-clockwise
/// input store the same zone.
fn boundary_sql(wkt: String, crosses: String) -> String {
  let ring = "ST_GeomFromText(" <> wkt <> "::text, 4326)"
  "(CASE WHEN " <> crosses <> "::bool
        THEN ST_ShiftLongitude(ST_ForcePolygonCCW(ST_ShiftLongitude(" <> ring <> ")))
        ELSE ST_ForcePolygonCCW(" <> ring <> ")
   END)::geography"
}

/// Check a ring that passed `polygon.validate` with PostGIS before storing
/// it: `ST_IsValid` in planar coordinates (shifted to 0..360 when the ring
/// crosses the antimeridian), then the area of the geography that would be
/// stored, which must be above 0 and below `max_polygon_area_m2`.
fn check_polygon(
  conn: pog.Connection,
  vertices: List(Vertex),
) -> Result(Nil, DbError) {
  let checked = {
    use valid <- decode.field(0, decode.bool)
    use reason <- decode.field(1, decode.string)
    use area_m2 <- decode.field(2, decode.optional(decode.float))
    decode.success(#(valid, reason, area_m2))
  }
  let result =
    pog.query("WITH planar AS (
         SELECT CASE WHEN $2::bool
                     THEN ST_ShiftLongitude(ST_GeomFromText($1::text, 4326))
                     ELSE ST_GeomFromText($1::text, 4326)
                END AS geom
       )
       SELECT ST_IsValid(geom),
              ST_IsValidReason(geom),
              CASE WHEN ST_IsValid(geom)
                   THEN ST_Area(" <> boundary_sql("$1", "$2") <> ")
              END
       FROM planar")
    |> pog.parameter(pog.text(polygon.to_wkt(vertices)))
    |> pog.parameter(pog.bool(polygon.crosses_antimeridian(vertices)))
    |> pog.returning(checked)
    |> pog.execute(conn)
    |> db.one(when_empty: db.NotFound)
  case result {
    Error(error) -> Error(error)
    Ok(#(False, reason, _)) ->
      Error(db.InvalidGeometry("polygon is not valid: " <> reason))
    Ok(#(True, _, Some(area_m2)))
      if area_m2 >. 0.0 && area_m2 <. max_polygon_area_m2
    -> Ok(Nil)
    Ok(#(True, _, _)) ->
      Error(db.InvalidGeometry(
        "polygon area must be greater than 0 and less than half of the Earth's surface",
      ))
  }
}

fn decoder() -> Decoder(SafeZone) {
  use id <- decode.field(0, uuid.decoder())
  use device_id <- decode.field(1, uuid.decoder())
  use name <- decode.field(2, decode.string)
  use shape <- decode.field(3, decode.string)
  use center_lat <- decode.field(4, decode.optional(decode.float))
  use center_lng <- decode.field(5, decode.optional(decode.float))
  use radius_m <- decode.field(6, decode.optional(decode.float))
  use latitudes <- decode.field(7, decode.list(decode.float))
  use longitudes <- decode.field(8, decode.list(decode.float))
  use active <- decode.field(9, decode.bool)
  use created_at <- decode.field(10, db.timestamptz_decoder())
  let zone = fn(geometry) {
    SafeZone(id:, device_id:, name:, geometry:, active:, created_at:)
  }
  case shape, center_lat, center_lng, radius_m {
    "circle", Some(center_lat), Some(center_lng), Some(radius_m) ->
      decode.success(zone(Circle(center_lat:, center_lng:, radius_m:)))
    "polygon", _, _, _ ->
      list.map2(latitudes, longitudes, fn(lat, lng) {
        Vertex(lat:, lng: polygon.normalize_longitude(lng))
      })
      |> Polygon
      |> zone
      |> decode.success
    _, _, _, _ -> decode.failure(zone(Polygon([])), "SafeZone")
  }
}
