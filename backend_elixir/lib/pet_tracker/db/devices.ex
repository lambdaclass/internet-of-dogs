defmodule PetTracker.DB.Devices do
  @moduledoc """
  Device rows: the locked read telemetry ingestion starts with, and the
  per-device state it writes back (battery tier, last location, community
  projection). SQL identical to `backend/src/pet_tracker/db/devices.gleam`.
  """

  alias PetTracker.DB
  alias PetTracker.Domain.{Battery, Community, DeviceConfig, Sharing, Time}

  # Never includes `token_hash` itself, only whether it is set.
  @columns """
  id::text, name, hardware_id, created_at,
    token_hash IS NOT NULL, battery_tier,
    config_version, tracking_mode, normal_interval_s, live_interval_s,
    eco_interval_s, stationary_max_interval_s, stationary_radius_m,
    gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake,
    owner_id::text, map_visibility, approximate_location,
    is_lost, lost_since, lost_expires_at\
  """

  @typedoc """
  A device row locked for the rest of the transaction, with the private
  fields ingestion needs: the token digest, when the battery tier was last
  set, the real newest fix and the projection other owners currently see.
  """
  @type locked :: %{
          device: map(),
          token_hash: String.t() | nil,
          battery_tier_updated_at: Time.t() | nil,
          last_location: Community.last_location() | nil,
          community: Community.projection() | nil
        }

  @doc """
  Fetch a device and lock its row until the surrounding transaction ends.

  `FOR NO KEY UPDATE` serialises everything that reads and then writes
  per-device state, without blocking foreign key checks from other writers.
  """
  @spec lock(String.t()) :: {:ok, locked()} | {:error, DB.error()}
  def lock(device_id) do
    sql =
      "SELECT " <>
        @columns <>
        ", token_hash, battery_tier_updated_at," <>
        " last_lat, last_lng, last_recorded_at," <>
        " community_lat, community_lng, community_recorded_at," <>
        " community_is_lost, community_is_approximate, community_radius_m" <>
        " FROM devices WHERE id = $1" <>
        " AND ($2::uuid IS NULL OR owner_id = $2::uuid) FOR NO KEY UPDATE"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(device_id), nil]), :not_found) do
      {:ok, decode_locked(row)}
    end
  end

  defp decode_locked(row) do
    {device_columns, private} = Enum.split(row, 22)

    [
      token_hash,
      battery_tier_updated_at,
      last_lat,
      last_lng,
      last_recorded_at,
      community_lat,
      community_lng,
      community_recorded_at,
      community_is_lost,
      community_is_approximate,
      community_radius_m
    ] = private

    last_location =
      if last_lat && last_lng && last_recorded_at,
        do: %{
          latitude: last_lat,
          longitude: last_lng,
          recorded_at: DB.timestamp(last_recorded_at)
        }

    community =
      if community_lat && community_lng && community_recorded_at,
        do: %{
          latitude: community_lat,
          longitude: community_lng,
          recorded_at: DB.timestamp(community_recorded_at),
          is_lost: community_is_lost,
          is_approximate: community_is_approximate,
          approximate_radius_m: community_radius_m
        }

    %{
      device: decode_device(device_columns),
      token_hash: token_hash,
      battery_tier_updated_at: DB.timestamp(battery_tier_updated_at),
      last_location: last_location,
      community: community
    }
  end

  defp decode_device([
         id,
         name,
         hardware_id,
         created_at,
         has_token,
         battery_tier,
         config_version,
         tracking_mode,
         normal_interval_s,
         live_interval_s,
         eco_interval_s,
         stationary_max_interval_s,
         stationary_radius_m,
         gnss_timeout_warm_s,
         gnss_timeout_cold_s,
         max_batches_per_wake,
         owner_id,
         map_visibility,
         approximate_location,
         is_lost,
         lost_since,
         lost_expires_at
       ]) do
    {:ok, battery_tier} = Battery.tier_from_string(battery_tier)
    {:ok, tracking_mode} = DeviceConfig.mode_from_string(tracking_mode)
    {:ok, map_visibility} = Sharing.visibility_from_string(map_visibility)

    %{
      id: id,
      name: name,
      hardware_id: hardware_id,
      created_at: DB.timestamp(created_at),
      has_token: has_token,
      battery_tier: battery_tier,
      config: %DeviceConfig{
        device_id: id,
        config_version: config_version,
        tracking_mode: tracking_mode,
        normal_interval_s: normal_interval_s,
        live_interval_s: live_interval_s,
        eco_interval_s: eco_interval_s,
        stationary_max_interval_s: stationary_max_interval_s,
        stationary_radius_m: stationary_radius_m,
        gnss_timeout_warm_s: gnss_timeout_warm_s,
        gnss_timeout_cold_s: gnss_timeout_cold_s,
        max_batches_per_wake: max_batches_per_wake
      },
      owner_id: owner_id,
      map_visibility: map_visibility,
      approximate_location: approximate_location,
      is_lost: is_lost,
      lost_since: DB.timestamp(lost_since),
      lost_expires_at: DB.timestamp(lost_expires_at)
    }
  end

  @doc """
  Record a stored fix as the device's newest one, unless the device already
  has a newer (or equally recent) fix, so late points never move
  `last_location` backwards. `:advanced` or `:unchanged`.
  """
  @spec advance_last_location(String.t(), float(), float(), Time.t()) ::
          {:ok, :advanced | :unchanged} | {:error, DB.error()}
  def advance_last_location(device_id, latitude, longitude, recorded_at) do
    sql = """
    UPDATE devices d
         SET last_lat = $2::float8,
             last_lng = $3::float8,
             last_location = ST_SetSRID(ST_MakePoint($3::float8, $2::float8), 4326)::geography,
             last_recorded_at = $4
         WHERE d.id = $1
           AND (d.last_recorded_at IS NULL OR d.last_recorded_at <= $4)\
    """

    params = [DB.uuid_param(device_id), latitude, longitude, DB.timestamp_param(recorded_at)]

    case DB.affected_some(DB.query(sql, params)) do
      :ok -> {:ok, :advanced}
      {:error, :not_found} -> {:ok, :unchanged}
      {:error, _} = error -> error
    end
  end

  @doc "Store the battery tier set by the point recorded at `updated_at`."
  @spec save_battery_tier(String.t(), Battery.tier(), Time.t()) :: :ok | {:error, DB.error()}
  def save_battery_tier(device_id, tier, updated_at) do
    sql = """
    UPDATE devices
         SET battery_tier = $2, battery_tier_updated_at = $3
         WHERE id = $1\
    """

    params = [
      DB.uuid_param(device_id),
      Battery.tier_to_string(tier),
      DB.timestamp_param(updated_at)
    ]

    DB.affected_some(DB.query(sql, params))
  end

  @doc """
  Store `projection` as what other owners see of a device, replacing the
  stored one entirely (`nil` clears every `community_*` column).
  """
  @spec save_community_projection(String.t(), Community.projection() | nil) ::
          :ok | {:error, DB.error()}
  def save_community_projection(device_id, nil) do
    sql =
      "UPDATE devices SET " <>
        "community_lat = NULL, community_lng = NULL, community_location = NULL, " <>
        "community_recorded_at = NULL, community_is_lost = FALSE, " <>
        "community_is_approximate = TRUE, community_radius_m = NULL" <>
        " WHERE id = $1"

    DB.affected_some(DB.query(sql, [DB.uuid_param(device_id)]))
  end

  def save_community_projection(device_id, projection) do
    sql =
      "UPDATE devices SET " <>
        "community_lat = $2::float8, community_lng = $3::float8, " <>
        "community_location = ST_SetSRID(ST_MakePoint($3::float8, $2::float8), 4326)::geography, " <>
        "community_recorded_at = $4, community_is_lost = $5, " <>
        "community_is_approximate = $6, community_radius_m = $7" <>
        " WHERE id = $1"

    params = [
      DB.uuid_param(device_id),
      projection.latitude,
      projection.longitude,
      DB.timestamp_param(projection.recorded_at),
      projection.is_lost,
      projection.is_approximate,
      projection.approximate_radius_m
    ]

    DB.affected_some(DB.query(sql, params))
  end

  @doc """
  The projection of a locked device from its real last fix. Devices without
  an owner are never published.
  """
  @spec project(locked(), Time.t(), String.t()) :: Community.projection() | nil
  def project(%{device: %{owner_id: nil}}, _now, _secret_key_base), do: nil

  def project(%{device: device} = locked, now, secret_key_base) do
    Community.project_for_storage(
      secret_key_base: secret_key_base,
      owner_id: device.owner_id,
      map_visibility: device.map_visibility,
      approximate_location: device.approximate_location,
      is_lost: device.is_lost,
      lost_expires_at: device.lost_expires_at,
      now: now,
      last_location: locked.last_location
    )
  end
end
