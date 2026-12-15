//// Community map queries. They return `Snapshot`s with real coordinates;
//// callers must project them through `community.from_device_snapshot`
//// before anything reaches another owner.

import gleam/dynamic/decode.{type Decoder}
import gleam/list
import gleam/option.{None, Some}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/community.{
  type Snapshot, BoundingBox, Circle, LastLocation, Snapshot,
}
import pet_tracker/domain/device_config
import pet_tracker/domain/query_params.{type CommunityQuery}
import pet_tracker/domain/sharing
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The columns decoded by `decoder`, in order.
const columns = "d.id::text, d.name, o.id::text, o.display_name,
  d.map_visibility, d.approximate_location, d.tracking_mode,
  d.last_lat, d.last_lng, d.last_recorded_at"

/// The community view of one owned device, visible or not. Returns
/// `NotFound` for unknown and ownerless devices.
pub fn snapshot(
  conn: pog.Connection,
  device_id: Uuid,
) -> Result(Snapshot, DbError) {
  pog.query(
    "SELECT "
    <> columns
    <> " FROM devices d JOIN owners o ON o.id = d.owner_id WHERE d.id = $1",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Candidate pets of other owners for the community map, most recently seen
/// first.
///
/// Spatial filters run on the real location, widened by more than the
/// largest possible approximation offset (see
/// `community.bounding_box_margin` and `community.radius_prefilter_margin_m`).
/// The result is therefore a superset; the handler filters the projected
/// positions precisely.
pub fn list_visible(
  conn: pog.Connection,
  caller_id: Uuid,
  query: CommunityQuery,
) -> Result(List(Snapshot), DbError) {
  let base =
    "SELECT " <> columns <> " FROM devices d JOIN owners o ON o.id = d.owner_id
     WHERE d.owner_id <> $1
       AND d.last_location IS NOT NULL
       AND (d.map_visibility = 'community'
            OR (d.map_visibility = 'lost_only' AND d.tracking_mode = 'live'))
       AND ($2::bool IS FALSE OR d.tracking_mode = 'live')"
  let order = " ORDER BY d.last_recorded_at DESC, d.id LIMIT $3"
  let params = [
    db.uuid_param(caller_id),
    pog.bool(query.lost_only),
    pog.int(query.limit),
  ]
  let #(sql, params) = case query.area {
    community.Anywhere -> #(base <> order, params)
    BoundingBox(min_lat:, max_lat:, min_lng:, max_lng:) -> {
      let #(dx, dy) = community.bounding_box_margin(min_lat:, max_lat:)
      #(
        base
          <> " AND ST_Intersects(d.last_location::geometry, ST_Expand("
          <> "ST_MakeEnvelope($4::float8, $5::float8, $6::float8, $7::float8, 4326), "
          <> "$8::float8, $9::float8))"
          <> order,
        list.append(params, [
          pog.float(min_lng),
          pog.float(min_lat),
          pog.float(max_lng),
          pog.float(max_lat),
          pog.float(dx),
          pog.float(dy),
        ]),
      )
    }
    Circle(latitude:, longitude:, radius_m:) -> #(
      base
        <> " AND ST_DWithin(d.last_location, "
        <> "ST_SetSRID(ST_MakePoint($4::float8, $5::float8), 4326)::geography, "
        <> "$6::float8, false)"
        <> order,
      list.append(params, [
        pog.float(longitude),
        pog.float(latitude),
        pog.float(radius_m +. community.radius_prefilter_margin_m),
      ]),
    )
  }
  params
  |> list.fold(pog.query(sql), pog.parameter)
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

fn decoder() -> Decoder(Snapshot) {
  use pet_id <- decode.field(0, uuid.decoder())
  use name <- decode.field(1, decode.string)
  use owner_id <- decode.field(2, uuid.decoder())
  use owner_display_name <- decode.field(3, decode.string)
  use map_visibility <- decode.field(4, sharing.visibility_decoder())
  use approximate_location <- decode.field(5, decode.bool)
  use tracking_mode <- decode.field(6, device_config.mode_decoder())
  use latitude <- decode.field(7, decode.optional(decode.float))
  use longitude <- decode.field(8, decode.optional(decode.float))
  use recorded_at <- decode.field(9, decode.optional(db.timestamptz_decoder()))
  let last_location = case latitude, longitude, recorded_at {
    Some(latitude), Some(longitude), Some(recorded_at) ->
      Some(LastLocation(latitude:, longitude:, recorded_at:))
    _, _, _ -> None
  }
  decode.success(Snapshot(
    pet_id:,
    name:,
    owner_id:,
    owner_display_name:,
    map_visibility:,
    approximate_location:,
    tracking_mode:,
    last_location:,
  ))
}
