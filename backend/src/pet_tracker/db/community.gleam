//// Community map queries.
////
//// Every query here reads only the materialized public projection
//// (`devices.community_*`, written by `db/devices` from
//// `community.project_for_storage`) plus the pet's name and its owner's
//// optional public handle. None of them references `devices.last_*`, so no
//// spatial filter, ordering or `LIMIT` can depend on a pet's real location.

import gleam/dynamic/decode.{type Decoder}
import gleam/list
import pet_tracker/db.{type DbError}
import pet_tracker/domain/community.{
  type CommunityPet, BoundingBox, Circle, CommunityPet,
}
import pet_tracker/domain/query_params.{type CommunityQuery}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The columns decoded by `pet_decoder`, in order: the materialized
/// projection only.
const published_columns = "d.id::text, d.name, o.community_handle,
  d.community_is_lost, d.community_lat, d.community_lng,
  d.community_is_approximate, d.community_radius_m, d.community_recorded_at"

const published_from = " FROM devices d JOIN owners o ON o.id = d.owner_id"

/// Published, and not a lost report that has expired since it was stored.
const currently_published = "d.community_location IS NOT NULL
  AND (NOT d.community_is_lost OR d.lost_expires_at > NOW())"

/// Pets of other owners on the community map, most recently published
/// first.
///
/// The spatial filters run on the published point itself, exactly (no
/// widening margin), and the result is decoded straight into
/// `CommunityPet`s with no post-filter. `LIMIT` therefore truncates exactly
/// the set the response shows: which pets come back never depends on more
/// than the map shows.
pub fn list_visible(
  conn: pog.Connection,
  caller_id: Uuid,
  query: CommunityQuery,
) -> Result(List(CommunityPet), DbError) {
  let base =
    "SELECT "
    <> published_columns
    <> published_from
    <> " WHERE d.owner_id <> $1 AND "
    <> currently_published
    <> " AND ($2::bool IS FALSE OR d.community_is_lost)"
  let order = " ORDER BY d.community_recorded_at DESC, d.id LIMIT $3"
  let params = [
    db.uuid_param(caller_id),
    pog.bool(query.lost_only),
    pog.int(query.limit),
  ]
  let #(sql, params) = case query.area {
    community.Anywhere -> #(base <> order, params)
    BoundingBox(min_lat:, max_lat:, min_lng:, max_lng:) -> #(
      base
        <> " AND ST_Intersects(d.community_location::geometry, "
        <> "ST_MakeEnvelope($4::float8, $5::float8, $6::float8, $7::float8, 4326))"
        <> order,
      list.append(params, [
        pog.float(min_lng),
        pog.float(min_lat),
        pog.float(max_lng),
        pog.float(max_lat),
      ]),
    )
    Circle(latitude:, longitude:, radius_m:) -> #(
      base
        <> " AND ST_DWithin(d.community_location, "
        <> "ST_SetSRID(ST_MakePoint($4::float8, $5::float8), 4326)::geography, "
        <> "$6::float8, false)"
        <> order,
      list.append(params, [
        pog.float(longitude),
        pog.float(latitude),
        pog.float(radius_m),
      ]),
    )
  }
  params
  |> list.fold(pog.query(sql), pog.parameter)
  |> pog.returning(pet_decoder())
  |> pog.execute(conn)
  |> db.all
}

/// The currently published pets of one owner, for re-broadcasting them when
/// the owner's public handle changes.
pub fn list_published_for_owner(
  conn: pog.Connection,
  owner_id: Uuid,
) -> Result(List(CommunityPet), DbError) {
  pog.query(
    "SELECT "
    <> published_columns
    <> published_from
    <> " WHERE d.owner_id = $1 AND "
    <> currently_published
    <> " ORDER BY d.community_recorded_at DESC, d.id",
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning(pet_decoder())
  |> pog.execute(conn)
  |> db.all
}

/// The stored projection of one device as other owners see it, or
/// `NotFound` when it is not published. Used right after writing the
/// projection, inside the same transaction.
pub fn get_published(
  conn: pog.Connection,
  device_id: Uuid,
) -> Result(CommunityPet, DbError) {
  pog.query(
    "SELECT "
    <> published_columns
    <> published_from
    <> " WHERE d.id = $1 AND d.community_location IS NOT NULL",
  )
  |> pog.parameter(db.uuid_param(device_id))
  |> pog.returning(pet_decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

fn pet_decoder() -> Decoder(CommunityPet) {
  use pet_id <- decode.field(0, uuid.decoder())
  use name <- decode.field(1, decode.string)
  use owner_handle <- decode.field(2, decode.optional(decode.string))
  use is_lost <- decode.field(3, decode.bool)
  use latitude <- decode.field(4, decode.float)
  use longitude <- decode.field(5, decode.float)
  use is_approximate <- decode.field(6, decode.bool)
  use approximate_radius_m <- decode.field(7, decode.optional(decode.int))
  use recorded_at <- decode.field(8, db.timestamptz_decoder())
  decode.success(CommunityPet(
    pet_id:,
    name:,
    owner_handle:,
    status: community.status(is_lost),
    is_lost:,
    latitude:,
    longitude:,
    is_approximate:,
    approximate_radius_m:,
    recorded_at:,
  ))
}
