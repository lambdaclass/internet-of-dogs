import gleam/dynamic/decode.{type Decoder}
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/geofence.{
  type ZoneState, type ZoneStatus, ZoneState, ZoneStatus,
}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// A stored telemetry point measured against one active safe zone, together
/// with the zone's previously recorded state (if any).
pub type Evaluation {
  Evaluation(status: ZoneStatus, prior: Option(ZoneState))
}

/// Measure a stored telemetry point against every active safe zone of its
/// device using PostGIS geography (metres, WGS 84 spheroid).
pub fn evaluate(
  conn: pog.Connection,
  device_id: Uuid,
  recorded_at: Timestamp,
) -> Result(List(Evaluation), DbError) {
  pog.query(
    "SELECT sz.id::text,
            sz.name,
            ST_DWithin(t.location, sz.center, sz.radius_m) AS inside,
            ST_Distance(t.location, sz.center) AS distance_m,
            st.is_inside,
            st.updated_at
     FROM telemetry t
     JOIN safe_zones sz
       ON sz.device_id = t.device_id AND sz.active
     LEFT JOIN safe_zone_states st
       ON st.device_id = sz.device_id AND st.safe_zone_id = sz.id
     WHERE t.device_id = $1 AND t.recorded_at = $2
     ORDER BY sz.created_at, sz.id",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.parameter(pog.timestamp(recorded_at))
  |> pog.returning(evaluation_decoder())
  |> pog.execute(conn)
  |> db.all
}

/// Insert or overwrite the stored state of a device for one safe zone.
pub fn save_state(
  conn: pog.Connection,
  device_id: Uuid,
  safe_zone_id: Uuid,
  state: ZoneState,
) -> Result(Nil, DbError) {
  pog.query(
    "INSERT INTO safe_zone_states (device_id, safe_zone_id, is_inside, updated_at)
     VALUES ($1, $2, $3, $4)
     ON CONFLICT (device_id, safe_zone_id)
     DO UPDATE SET is_inside = EXCLUDED.is_inside,
                   updated_at = EXCLUDED.updated_at",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.parameter(db.uuid_param(safe_zone_id))
  |> pog.parameter(pog.bool(state.is_inside))
  |> pog.parameter(pog.timestamp(state.updated_at))
  |> pog.execute(conn)
  |> result.replace(Nil)
  |> result.map_error(db.QueryFailed)
}

fn evaluation_decoder() -> Decoder(Evaluation) {
  use safe_zone_id <- decode.field(0, uuid.decoder())
  use name <- decode.field(1, decode.string)
  use inside <- decode.field(2, decode.bool)
  use distance_m <- decode.field(3, decode.float)
  use prior_inside <- decode.field(4, decode.optional(decode.bool))
  use prior_updated_at <- decode.field(
    5,
    decode.optional(db.timestamptz_decoder()),
  )
  let prior = case prior_inside, prior_updated_at {
    Some(is_inside), Some(updated_at) ->
      Some(ZoneState(is_inside:, updated_at:))
    _, _ -> None
  }
  decode.success(Evaluation(
    status: ZoneStatus(safe_zone_id:, name:, inside:, distance_m:),
    prior:,
  ))
}
