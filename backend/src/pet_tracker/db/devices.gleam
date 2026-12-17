import gleam/dynamic/decode.{type Decoder}
import gleam/int
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/duration
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db.{type DbError}
import pet_tracker/db/community as community_db
import pet_tracker/domain/battery.{type BatteryTier}
import pet_tracker/domain/community.{
  type CommunityDiff, type LastLocation, type MaterializedProjection,
  CommunityPublished, CommunityRemoved, CommunityUnchanged, LastLocation,
  MaterializedProjection,
}
import pet_tracker/domain/device.{type Device, type NewDevice, Device}
import pet_tracker/domain/device_config.{
  type ConfigPatch, type TrackingMode, DeviceConfig, Live, Normal,
}
import pet_tracker/domain/sharing.{type SharingPatch}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The columns decoded by `decoder`, in order. Never includes `token_hash`
/// itself, only whether it is set.
const columns = "id::text, name, hardware_id, created_at,
  token_hash IS NOT NULL, battery_tier,
  config_version, tracking_mode, normal_interval_s, live_interval_s,
  eco_interval_s, stationary_max_interval_s, stationary_radius_m,
  gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake,
  owner_id::text, map_visibility, approximate_location,
  is_lost, lost_since, lost_expires_at"

/// How many columns `columns` has; the private columns `lock` adds start at
/// this index.
const column_count = 22

/// A device row locked for the rest of the transaction, with the private
/// fields telemetry ingestion and the community projection need.
pub type Locked {
  Locked(
    device: Device,
    /// SHA-256 hex digest of the collar token, `None` for legacy devices.
    token_hash: Option(String),
    /// `recorded_at` of the point that last set `device.battery_tier`.
    battery_tier_updated_at: Option(Timestamp),
    /// The real newest fix (`devices.last_*`). Private: it only ever feeds
    /// `community.project_for_storage`.
    last_location: Option(LastLocation),
    /// The projection other owners currently see (`devices.community_*`).
    community: Option(MaterializedProjection),
  )
}

/// A device before and after an update.
pub type Change {
  Change(before: Device, after: Device)
}

/// A device before and after an update that may change what other owners
/// see of it, and how it did.
pub type Updated {
  Updated(before: Device, after: Device, community: CommunityDiff)
}

/// A deleted device, as it was right before the deletion.
pub type Deleted {
  Deleted(device: Device, was_published: Bool)
}

/// The outcome of `advance_last_location`.
pub type LocationUpdate {
  /// The device already has a newer (or equally recent) fix.
  Unchanged
  /// `devices.last_*` now holds the given fix.
  Advanced
}

/// Why `update_config` did not store a patch.
pub type ConfigUpdateError {
  /// The merged configuration breaks a bound or a cross-field rule.
  InvalidConfig(String)
  /// The device does not exist (`db.NotFound`) or the query failed.
  ConfigDbError(DbError)
}

/// Register a device for `owner_id` with the SHA-256 digest of its collar
/// token. Returns `Conflict` if the hardware id is already taken.
pub fn create(
  conn: pog.Connection,
  owner_id: Uuid,
  new: NewDevice,
  token_hash: String,
) -> Result(Device, DbError) {
  pog.query(
    "INSERT INTO devices (name, hardware_id, token_hash, owner_id, "
    <> "map_visibility, approximate_location) VALUES ($1, $2, $3, $4, $5, $6) "
    <> "ON CONFLICT (hardware_id) DO NOTHING RETURNING "
    <> columns,
  )
  |> pog.parameter(pog.text(new.name))
  |> pog.parameter(pog.text(new.hardware_id))
  |> pog.parameter(pog.text(token_hash))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.text(sharing.visibility_to_string(new.map_visibility)))
  |> pog.parameter(pog.bool(new.approximate_location))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.Conflict)
}

/// The devices of one owner, newest first.
pub fn list_for_owner(
  conn: pog.Connection,
  owner_id: Uuid,
) -> Result(List(Device), DbError) {
  pog.query(
    "SELECT "
    <> columns
    <> " FROM devices WHERE owner_id = $1 ORDER BY created_at DESC, id",
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

/// A device of `owner_id`. Returns `NotFound` both when the device does not
/// exist and when another owner has it, so callers cannot tell the two apart.
pub fn get_owned(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
) -> Result(Device, DbError) {
  pog.query(
    "SELECT " <> columns <> " FROM devices WHERE id = $1 AND owner_id = $2",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Fetch a device and lock its row until the surrounding transaction ends.
///
/// `FOR NO KEY UPDATE` serialises everything that reads and then writes
/// per-device state (telemetry ingestion, configuration and safe zone
/// updates), without blocking foreign key checks from other writers.
pub fn lock(conn: pog.Connection, id: Uuid) -> Result(Locked, DbError) {
  lock_query(conn, id, None)
}

/// `lock`, scoped to a device of `owner_id` (`NotFound` otherwise).
pub fn lock_owned(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
) -> Result(Locked, DbError) {
  lock_query(conn, id, Some(owner_id))
}

fn lock_query(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Option(Uuid),
) -> Result(Locked, DbError) {
  pog.query(
    "SELECT "
    <> columns
    <> ", token_hash, battery_tier_updated_at,"
    <> " last_lat, last_lng, last_recorded_at,"
    <> " community_lat, community_lng, community_recorded_at,"
    <> " community_is_lost, community_is_approximate, community_radius_m"
    <> " FROM devices WHERE id = $1"
    <> " AND ($2::uuid IS NULL OR owner_id = $2::uuid) FOR NO KEY UPDATE",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(pog.nullable(db.uuid_param, owner_id))
  |> pog.returning(locked_decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

fn locked_decoder() -> Decoder(Locked) {
  let at = fn(offset) { column_count + offset }
  let optional_float = decode.optional(decode.float)
  let optional_timestamp = decode.optional(db.timestamptz_decoder())
  use device <- decode.then(decoder())
  use token_hash <- decode.field(at(0), decode.optional(decode.string))
  use battery_tier_updated_at <- decode.field(at(1), optional_timestamp)
  use last_lat <- decode.field(at(2), optional_float)
  use last_lng <- decode.field(at(3), optional_float)
  use last_recorded_at <- decode.field(at(4), optional_timestamp)
  use community_lat <- decode.field(at(5), optional_float)
  use community_lng <- decode.field(at(6), optional_float)
  use community_recorded_at <- decode.field(at(7), optional_timestamp)
  use community_is_lost <- decode.field(at(8), decode.bool)
  use community_is_approximate <- decode.field(at(9), decode.bool)
  use community_radius_m <- decode.field(at(10), decode.optional(decode.int))
  let last_location = case last_lat, last_lng, last_recorded_at {
    Some(latitude), Some(longitude), Some(recorded_at) ->
      Some(LastLocation(latitude:, longitude:, recorded_at:))
    _, _, _ -> None
  }
  let community = case community_lat, community_lng, community_recorded_at {
    Some(latitude), Some(longitude), Some(recorded_at) ->
      Some(MaterializedProjection(
        latitude:,
        longitude:,
        recorded_at:,
        is_lost: community_is_lost,
        is_approximate: community_is_approximate,
        approximate_radius_m: community_radius_m,
      ))
    _, _, _ -> None
  }
  decode.success(Locked(
    device:,
    token_hash:,
    battery_tier_updated_at:,
    last_location:,
    community:,
  ))
}

/// Merge a patch onto the stored configuration of a device of `owner_id`,
/// validate the result, and store it with `config_version` bumped by one. The
/// device row stays locked in between, so concurrent patches and uploads see
/// a consistent version.
pub fn update_config(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
  patch: ConfigPatch,
) -> Result(Change, ConfigUpdateError) {
  pog.transaction(conn, fn(tx) {
    use locked <- result.try(
      lock_owned(tx, id, owner_id) |> result.map_error(ConfigDbError),
    )
    use merged <- result.try(
      device_config.apply_patch(locked.device.config, patch)
      |> result.map_error(InvalidConfig),
    )
    pog.query(
      "UPDATE devices SET tracking_mode = $2, normal_interval_s = $3, "
      <> "live_interval_s = $4, eco_interval_s = $5, "
      <> "stationary_max_interval_s = $6, stationary_radius_m = $7, "
      <> "gnss_timeout_warm_s = $8, gnss_timeout_cold_s = $9, "
      <> "max_batches_per_wake = $10, config_version = config_version + 1 "
      <> "WHERE id = $1 RETURNING "
      <> columns,
    )
    |> pog.parameter(db.uuid_param(id))
    |> pog.parameter(
      pog.text(device_config.mode_to_string(merged.tracking_mode)),
    )
    |> pog.parameter(pog.int(merged.normal_interval_s))
    |> pog.parameter(pog.int(merged.live_interval_s))
    |> pog.parameter(pog.int(merged.eco_interval_s))
    |> pog.parameter(pog.int(merged.stationary_max_interval_s))
    |> pog.parameter(pog.int(merged.stationary_radius_m))
    |> pog.parameter(pog.int(merged.gnss_timeout_warm_s))
    |> pog.parameter(pog.int(merged.gnss_timeout_cold_s))
    |> pog.parameter(pog.int(merged.max_batches_per_wake))
    |> pog.returning(decoder())
    |> pog.execute(tx)
    |> db.one(when_empty: db.NotFound)
    |> result.map(fn(after) { Change(before: locked.device, after:) })
    |> result.map_error(ConfigDbError)
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> ConfigDbError(db.QueryFailed(error))
    }
  })
}

/// Apply a sharing patch to a device of `owner_id`, recomputing what other
/// owners see of it in the same statement (so the projection always obeys
/// the new `map_visibility`).
pub fn update_sharing(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
  patch: SharingPatch,
  now now: Timestamp,
  secret_key_base secret_key_base: String,
) -> Result(Updated, DbError) {
  transaction(conn, fn(tx) {
    use locked <- result.try(lock_owned(tx, id, owner_id))
    let before = locked.device
    let map_visibility =
      option.unwrap(patch.map_visibility, before.map_visibility)
    let approximate_location =
      option.unwrap(patch.approximate_location, before.approximate_location)
    let projection =
      project(
        locked,
        Device(..before, map_visibility:, approximate_location:),
        now,
        secret_key_base,
      )
    let #(assignments, projection_params) =
      projection_update(locked.community, projection, 4)
    use after <- result.try(
      pog.query(
        "UPDATE devices SET map_visibility = $2, approximate_location = $3"
        <> assignments
        <> " WHERE id = $1 RETURNING "
        <> columns,
      )
      |> with_parameters([
        db.uuid_param(id),
        pog.text(sharing.visibility_to_string(map_visibility)),
        pog.bool(approximate_location),
        ..projection_params
      ])
      |> pog.returning(decoder())
      |> pog.execute(tx)
      |> db.one(when_empty: db.NotFound),
    )
    use community <- result.map(diff(tx, id, locked.community, projection))
    Updated(before:, after:, community:)
  })
}

/// Report a device of `owner_id` lost for `ttl_hours` from `now`.
///
/// The pet becomes visible at its exact last fix to other owners (unless
/// it is `private`) and the collar is switched to `live` cadence, bumping
/// `config_version` if it was in another mode. Reporting a pet that is
/// already lost renews the report: `lost_since` is kept and only the expiry
/// moves.
pub fn mark_lost(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
  now now: Timestamp,
  ttl_hours ttl_hours: Int,
  secret_key_base secret_key_base: String,
) -> Result(Updated, DbError) {
  transaction(conn, fn(tx) {
    use locked <- result.try(lock_owned(tx, id, owner_id))
    let before = locked.device
    let lost_since = case
      community.is_effectively_lost(before.is_lost, before.lost_expires_at, now),
      before.lost_since
    {
      True, Some(since) -> since
      _, _ -> now
    }
    let lost_expires_at = timestamp.add(now, duration.hours(ttl_hours))
    let switches_mode = before.config.tracking_mode != Live
    let projection =
      project(
        locked,
        Device(
          ..before,
          is_lost: True,
          lost_since: Some(lost_since),
          lost_expires_at: Some(lost_expires_at),
        ),
        now,
        secret_key_base,
      )
    let #(assignments, projection_params) =
      projection_update(locked.community, projection, 6)
    use after <- result.try(
      pog.query(
        "UPDATE devices SET is_lost = TRUE, lost_since = $2, "
        <> "lost_expires_at = $3, tracking_mode = $4, "
        <> "config_version = config_version + $5"
        <> assignments
        <> " WHERE id = $1 RETURNING "
        <> columns,
      )
      |> with_parameters([
        db.uuid_param(id),
        pog.timestamp(lost_since),
        pog.timestamp(lost_expires_at),
        pog.text(device_config.mode_to_string(Live)),
        pog.int(bool_to_int(switches_mode)),
        ..projection_params
      ])
      |> pog.returning(decoder())
      |> pog.execute(tx)
      |> db.one(when_empty: db.NotFound),
    )
    use community <- result.map(diff(tx, id, locked.community, projection))
    Updated(before:, after:, community:)
  })
}

/// Mark a device of `owner_id` as found: clear its lost report and
/// recompute what other owners see. A pet that was reported lost and is
/// still in `live` cadence goes back to `normal` (bumping
/// `config_version`); a pet that was never reported lost keeps its mode, so
/// this is a no-op for it.
pub fn clear_lost(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
  now now: Timestamp,
  secret_key_base secret_key_base: String,
) -> Result(Updated, DbError) {
  transaction(conn, fn(tx) {
    use locked <- result.try(lock_owned(tx, id, owner_id))
    let before = locked.device
    let reverts_mode = before.is_lost && before.config.tracking_mode == Live
    let tracking_mode: TrackingMode = case reverts_mode {
      True -> Normal
      False -> before.config.tracking_mode
    }
    let projection =
      project(
        locked,
        Device(
          ..before,
          is_lost: False,
          lost_since: None,
          lost_expires_at: None,
        ),
        now,
        secret_key_base,
      )
    let #(assignments, projection_params) =
      projection_update(locked.community, projection, 4)
    use after <- result.try(
      pog.query(
        "UPDATE devices SET is_lost = FALSE, lost_since = NULL, "
        <> "lost_expires_at = NULL, tracking_mode = $2, "
        <> "config_version = config_version + $3"
        <> assignments
        <> " WHERE id = $1 RETURNING "
        <> columns,
      )
      |> with_parameters([
        db.uuid_param(id),
        pog.text(device_config.mode_to_string(tracking_mode)),
        pog.int(bool_to_int(reverts_mode)),
        ..projection_params
      ])
      |> pog.returning(decoder())
      |> pog.execute(tx)
      |> db.one(when_empty: db.NotFound),
    )
    use community <- result.map(diff(tx, id, locked.community, projection))
    Updated(before:, after:, community:)
  })
}

/// Store `projection` as what other owners see of a device, replacing the
/// stored one entirely (`None` clears every `community_*` column).
pub fn save_community_projection(
  tx: pog.Connection,
  device_id: Uuid,
  projection: Option(MaterializedProjection),
) -> Result(Nil, DbError) {
  let #(assignments, params) = projection_assignments(projection, 2)
  pog.query("UPDATE devices SET " <> assignments <> " WHERE id = $1")
  |> with_parameters([db.uuid_param(device_id), ..params])
  |> pog.execute(tx)
  |> db.affected_some
}

/// After `save_community_projection` (or an update carrying the same
/// assignments): how other owners' view of the device changed.
pub fn diff(
  tx: pog.Connection,
  device_id: Uuid,
  before: Option(MaterializedProjection),
  after: Option(MaterializedProjection),
) -> Result(CommunityDiff, DbError) {
  case community.needs_update(before, after), after {
    False, _ -> Ok(CommunityUnchanged)
    True, None -> Ok(CommunityRemoved)
    True, Some(_) ->
      community_db.get_published(tx, device_id)
      |> result.map(CommunityPublished)
  }
}

/// The projection of `device` (the locked row with pending changes applied)
/// from the locked row's real last fix. Devices without an owner are never
/// published.
pub fn project(
  locked: Locked,
  device: Device,
  now: Timestamp,
  secret_key_base: String,
) -> Option(MaterializedProjection) {
  case device.owner_id {
    None -> None
    Some(owner_id) ->
      community.project_for_storage(
        secret_key_base:,
        owner_id:,
        map_visibility: device.map_visibility,
        approximate_location: device.approximate_location,
        is_lost: device.is_lost,
        lost_expires_at: device.lost_expires_at,
        now:,
        last_location: locked.last_location,
      )
  }
}

/// `, <community_* assignments>` when the stored projection must change to
/// `after`, else nothing. Placeholders are numbered from `first`.
fn projection_update(
  before: Option(MaterializedProjection),
  after: Option(MaterializedProjection),
  first: Int,
) -> #(String, List(pog.Value)) {
  case community.needs_update(before, after) {
    False -> #("", [])
    True -> {
      let #(assignments, params) = projection_assignments(after, first)
      #(", " <> assignments, params)
    }
  }
}

/// The `SET` assignments that store a projection in `devices.community_*`.
fn projection_assignments(
  projection: Option(MaterializedProjection),
  first: Int,
) -> #(String, List(pog.Value)) {
  case projection {
    None -> #(
      "community_lat = NULL, community_lng = NULL, community_location = NULL, "
        <> "community_recorded_at = NULL, community_is_lost = FALSE, "
        <> "community_is_approximate = TRUE, community_radius_m = NULL",
      [],
    )
    Some(projection) -> {
      let param = fn(offset) { "$" <> int.to_string(first + offset) }
      #(
        "community_lat = "
          <> param(0)
          <> "::float8, community_lng = "
          <> param(1)
          <> "::float8, community_location = ST_SetSRID(ST_MakePoint("
          <> param(1)
          <> "::float8, "
          <> param(0)
          <> "::float8), 4326)::geography, community_recorded_at = "
          <> param(2)
          <> ", community_is_lost = "
          <> param(3)
          <> ", community_is_approximate = "
          <> param(4)
          <> ", community_radius_m = "
          <> param(5),
        [
          pog.float(projection.latitude),
          pog.float(projection.longitude),
          pog.timestamp(projection.recorded_at),
          pog.bool(projection.is_lost),
          pog.bool(projection.is_approximate),
          pog.nullable(pog.int, projection.approximate_radius_m),
        ],
      )
    }
  }
}

fn with_parameters(query: pog.Query(a), params: List(pog.Value)) -> pog.Query(a) {
  list.fold(params, query, pog.parameter)
}

fn bool_to_int(value: Bool) -> Int {
  case value {
    True -> 1
    False -> 0
  }
}

/// Run `body` in a transaction, flattening the transaction error.
fn transaction(
  conn: pog.Connection,
  body: fn(pog.Connection) -> Result(a, DbError),
) -> Result(a, DbError) {
  pog.transaction(conn, body)
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> db.QueryFailed(error)
    }
  })
}

/// Replace the stored token digest of a device of `owner_id`. Returns
/// `NotFound` if there is no such device.
pub fn set_token_hash(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
  token_hash: String,
) -> Result(Nil, DbError) {
  pog.query(
    "UPDATE devices SET token_hash = $3 WHERE id = $1 AND owner_id = $2",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.text(token_hash))
  |> pog.execute(conn)
  |> db.affected_some
}

/// Record a stored fix as the device's newest one, unless the device already
/// has a newer (or equally recent) fix. Late, out-of-order points therefore
/// never move `last_location` backwards.
pub fn advance_last_location(
  conn: pog.Connection,
  id: Uuid,
  latitude: Float,
  longitude: Float,
  recorded_at: Timestamp,
) -> Result(LocationUpdate, DbError) {
  pog.query(
    "UPDATE devices d
     SET last_lat = $2::float8,
         last_lng = $3::float8,
         last_location = ST_SetSRID(ST_MakePoint($3::float8, $2::float8), 4326)::geography,
         last_recorded_at = $4
     WHERE d.id = $1
       AND (d.last_recorded_at IS NULL OR d.last_recorded_at <= $4)",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(pog.float(latitude))
  |> pog.parameter(pog.float(longitude))
  |> pog.parameter(pog.timestamp(recorded_at))
  |> pog.execute(conn)
  |> db.affected_some
  |> fn(updated) {
    case updated {
      Ok(Nil) -> Ok(Advanced)
      Error(db.NotFound) -> Ok(Unchanged)
      Error(error) -> Error(error)
    }
  }
}

/// Store the battery tier set by the point recorded at `updated_at`.
pub fn save_battery_tier(
  conn: pog.Connection,
  id: Uuid,
  tier: BatteryTier,
  updated_at: Timestamp,
) -> Result(Nil, DbError) {
  pog.query(
    "UPDATE devices
     SET battery_tier = $2, battery_tier_updated_at = $3
     WHERE id = $1",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(pog.text(battery.tier_to_string(tier)))
  |> pog.parameter(pog.timestamp(updated_at))
  |> pog.execute(conn)
  |> db.affected_some
}

/// Delete a device of `owner_id` together with its telemetry, safe zones and
/// alerts. Returns `NotFound` if there is no such device. `was_published`
/// tells whether other owners could see it.
pub fn delete(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
) -> Result(Deleted, DbError) {
  pog.query(
    "DELETE FROM devices WHERE id = $1 AND owner_id = $2 RETURNING "
    <> columns
    <> ", community_location IS NOT NULL",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning({
    use device <- decode.then(decoder())
    use was_published <- decode.field(column_count, decode.bool)
    decode.success(Deleted(device:, was_published:))
  })
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

fn decoder() -> Decoder(Device) {
  use id <- decode.field(0, uuid.decoder())
  use name <- decode.field(1, decode.string)
  use hardware_id <- decode.field(2, decode.string)
  use created_at <- decode.field(3, db.timestamptz_decoder())
  use has_token <- decode.field(4, decode.bool)
  use battery_tier <- decode.field(5, battery_tier_decoder())
  use config_version <- decode.field(6, decode.int)
  use tracking_mode <- decode.field(7, device_config.mode_decoder())
  use normal_interval_s <- decode.field(8, decode.int)
  use live_interval_s <- decode.field(9, decode.int)
  use eco_interval_s <- decode.field(10, decode.int)
  use stationary_max_interval_s <- decode.field(11, decode.int)
  use stationary_radius_m <- decode.field(12, decode.int)
  use gnss_timeout_warm_s <- decode.field(13, decode.int)
  use gnss_timeout_cold_s <- decode.field(14, decode.int)
  use max_batches_per_wake <- decode.field(15, decode.int)
  use owner_id <- decode.field(16, decode.optional(uuid.decoder()))
  use map_visibility <- decode.field(17, sharing.visibility_decoder())
  use approximate_location <- decode.field(18, decode.bool)
  use is_lost <- decode.field(19, decode.bool)
  use lost_since <- decode.field(20, decode.optional(db.timestamptz_decoder()))
  use lost_expires_at <- decode.field(
    21,
    decode.optional(db.timestamptz_decoder()),
  )
  decode.success(Device(
    id:,
    name:,
    hardware_id:,
    created_at:,
    has_token:,
    battery_tier:,
    config: DeviceConfig(
      device_id: id,
      config_version:,
      tracking_mode:,
      normal_interval_s:,
      live_interval_s:,
      eco_interval_s:,
      stationary_max_interval_s:,
      stationary_radius_m:,
      gnss_timeout_warm_s:,
      gnss_timeout_cold_s:,
      max_batches_per_wake:,
    ),
    owner_id:,
    map_visibility:,
    approximate_location:,
    is_lost:,
    lost_since:,
    lost_expires_at:,
  ))
}

fn battery_tier_decoder() -> Decoder(BatteryTier) {
  use raw <- decode.then(decode.string)
  case battery.tier_from_string(raw) {
    Ok(tier) -> decode.success(tier)
    Error(Nil) -> decode.failure(battery.Normal, "BatteryTier")
  }
}
