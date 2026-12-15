import gleam/dynamic/decode.{type Decoder}
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/battery.{type BatteryTier}
import pet_tracker/domain/device.{type Device, type NewDevice, Device}
import pet_tracker/domain/device_config.{type ConfigPatch, DeviceConfig}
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
  owner_id::text, map_visibility, approximate_location"

/// A device row locked for the rest of the transaction, with the private
/// fields telemetry ingestion needs.
pub type Locked {
  Locked(
    device: Device,
    /// SHA-256 hex digest of the collar token, `None` for legacy devices.
    token_hash: Option(String),
    /// `recorded_at` of the point that last set `device.battery_tier`.
    battery_tier_updated_at: Option(Timestamp),
  )
}

/// A device before and after an update.
pub type Change {
  Change(before: Device, after: Device)
}

/// A deleted device, as it was right before the deletion.
pub type Deleted {
  Deleted(device: Device, had_location: Bool)
}

/// The outcome of `advance_last_location`.
pub type LocationUpdate {
  /// The device already has a newer (or equally recent) fix.
  Unchanged
  /// `devices.last_*` now holds the given fix. `owner_display_name` is
  /// `None` for devices without an owner.
  Advanced(owner_display_name: Option(String))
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
    <> ", token_hash, battery_tier_updated_at"
    <> " FROM devices WHERE id = $1"
    <> " AND ($2::uuid IS NULL OR owner_id = $2::uuid) FOR NO KEY UPDATE",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(pog.nullable(db.uuid_param, owner_id))
  |> pog.returning({
    use device <- decode.then(decoder())
    use token_hash <- decode.field(19, decode.optional(decode.string))
    use battery_tier_updated_at <- decode.field(
      20,
      decode.optional(db.timestamptz_decoder()),
    )
    decode.success(Locked(device:, token_hash:, battery_tier_updated_at:))
  })
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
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

/// Apply a sharing patch to a device of `owner_id`.
pub fn update_sharing(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
  patch: SharingPatch,
) -> Result(Change, DbError) {
  pog.transaction(conn, fn(tx) {
    use locked <- result.try(lock_owned(tx, id, owner_id))
    let before = locked.device
    pog.query(
      "UPDATE devices SET map_visibility = $2, approximate_location = $3 "
      <> "WHERE id = $1 RETURNING "
      <> columns,
    )
    |> pog.parameter(db.uuid_param(id))
    |> pog.parameter(
      pog.text(
        sharing.visibility_to_string(option.unwrap(
          patch.map_visibility,
          before.map_visibility,
        )),
      ),
    )
    |> pog.parameter(
      pog.bool(option.unwrap(
        patch.approximate_location,
        before.approximate_location,
      )),
    )
    |> pog.returning(decoder())
    |> pog.execute(tx)
    |> db.one(when_empty: db.NotFound)
    |> result.map(fn(after) { Change(before:, after:) })
  })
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
       AND (d.last_recorded_at IS NULL OR d.last_recorded_at <= $4)
     RETURNING (SELECT o.display_name FROM owners o WHERE o.id = d.owner_id)",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(pog.float(latitude))
  |> pog.parameter(pog.float(longitude))
  |> pog.parameter(pog.timestamp(recorded_at))
  |> pog.returning(decode.at([0], decode.optional(decode.string)))
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
  |> fn(updated) {
    case updated {
      Ok(owner_display_name) -> Ok(Advanced(owner_display_name:))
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
/// alerts. Returns `NotFound` if there is no such device.
pub fn delete(
  conn: pog.Connection,
  id: Uuid,
  owner_id: Uuid,
) -> Result(Deleted, DbError) {
  pog.query(
    "DELETE FROM devices WHERE id = $1 AND owner_id = $2 RETURNING "
    <> columns
    <> ", last_location IS NOT NULL",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning({
    use device <- decode.then(decoder())
    use had_location <- decode.field(19, decode.bool)
    decode.success(Deleted(device:, had_location:))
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
  ))
}

fn battery_tier_decoder() -> Decoder(BatteryTier) {
  use raw <- decode.then(decode.string)
  case battery.tier_from_string(raw) {
    Ok(tier) -> decode.success(tier)
    Error(Nil) -> decode.failure(battery.Normal, "BatteryTier")
  }
}
