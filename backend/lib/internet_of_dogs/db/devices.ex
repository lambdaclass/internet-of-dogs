defmodule InternetOfDogs.DB.Devices do
  @moduledoc """
  Device rows: registration and the owner-scoped dashboard reads and writes,
  the locked read telemetry ingestion starts with, and the per-device state
  it writes back (battery tier, last location, community projection).

  Every owner-scoped query filters on `owner_id`, so another owner's device
  is `:not_found`, exactly like one that does not exist.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.Community, as: CommunityDB
  alias InternetOfDogs.Domain.{Battery, Community, Device, DeviceConfig, Sharing, Time}

  # Never includes `token_hash` itself, only whether it is set.
  @columns """
  id::text, name, hardware_id, created_at,
    token_hash IS NOT NULL, battery_tier,
    config_version, tracking_mode, normal_interval_s, live_interval_s,
    eco_interval_s, stationary_max_interval_s, stationary_radius_m,
    gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake,
    owner_id::text, map_visibility, approximate_location,
    is_lost, lost_since, lost_expires_at,
    is_favorite, ring_requested_at\
  """

  # How many columns `@columns` has; the private columns `lock` adds start
  # at this index.
  @column_count 24

  @typedoc """
  A device row locked for the rest of the transaction, with the private
  fields ingestion and the community projection need: the token digest,
  when the battery tier was last set, the real newest fix (`devices.last_*`,
  which only ever feeds `Community.project_for_storage/1`) and the
  projection other owners currently see (`devices.community_*`).
  """
  @type locked :: %{
          device: Device.t(),
          token_hash: String.t() | nil,
          battery_tier_updated_at: Time.t() | nil,
          last_location: Community.last_location() | nil,
          community: Community.projection() | nil
        }

  @typedoc """
  A device before and after an update that may change what other owners
  see of it, and how it did.
  """
  @type updated :: %{before: Device.t(), after: Device.t(), community: Community.diff()}

  @doc """
  Register a device for `owner_id` with the SHA-256 digest of its collar
  token. `:conflict` if the hardware id is already taken.
  """
  @spec create(String.t(), map(), String.t()) :: {:ok, Device.t()} | {:error, DB.error()}
  def create(owner_id, new, token_hash) do
    sql =
      "INSERT INTO devices (name, hardware_id, token_hash, owner_id, " <>
        "map_visibility, approximate_location) VALUES ($1, $2, $3, $4, $5, $6) " <>
        "ON CONFLICT (hardware_id) DO NOTHING RETURNING " <> @columns

    params = [
      new.name,
      new.hardware_id,
      token_hash,
      DB.uuid_param(owner_id),
      Sharing.visibility_to_string(new.map_visibility),
      new.approximate_location
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :conflict), do: {:ok, decode_device(row)}
  end

  @doc "The devices of one owner: favorites first, then newest first."
  @spec list_for_owner(String.t()) :: {:ok, [Device.t()]} | {:error, DB.error()}
  def list_for_owner(owner_id) do
    sql =
      "SELECT " <>
        @columns <>
        " FROM devices WHERE owner_id = $1 ORDER BY is_favorite DESC, created_at DESC, id"

    DB.all(DB.query(sql, [DB.uuid_param(owner_id)]), &decode_device/1)
  end

  @doc """
  A device of `owner_id`. `:not_found` both when the device does not exist
  and when another owner has it, so callers cannot tell the two apart.
  """
  @spec get_owned(String.t(), String.t()) :: {:ok, Device.t()} | {:error, DB.error()}
  def get_owned(id, owner_id) do
    sql = "SELECT " <> @columns <> " FROM devices WHERE id = $1 AND owner_id = $2"

    with {:ok, row} <-
           DB.one(DB.query(sql, [DB.uuid_param(id), DB.uuid_param(owner_id)]), :not_found),
         do: {:ok, decode_device(row)}
  end

  @doc "`:ok` if the device exists, whoever owns it (admin reads)."
  @spec ensure_exists(String.t()) :: :ok | {:error, DB.error()}
  def ensure_exists(id) do
    with {:ok, _row} <-
           DB.one(
             DB.query("SELECT 1 FROM devices WHERE id = $1", [DB.uuid_param(id)]),
             :not_found
           ),
         do: :ok
  end

  @doc """
  Fetch a device and lock its row until the surrounding transaction ends.

  `FOR NO KEY UPDATE` serialises everything that reads and then writes
  per-device state (telemetry ingestion, configuration and safe zone
  updates), without blocking foreign key checks from other writers.
  """
  @spec lock(String.t()) :: {:ok, locked()} | {:error, DB.error()}
  def lock(id), do: lock_query(id, nil)

  # `lock/1`, scoped to a device of `owner_id` (`:not_found` otherwise).
  @spec lock_owned(String.t(), String.t()) :: {:ok, locked()} | {:error, DB.error()}
  defp lock_owned(id, owner_id), do: lock_query(id, owner_id)

  defp lock_query(id, owner_id) do
    sql =
      "SELECT " <>
        @columns <>
        ", token_hash, battery_tier_updated_at," <>
        " last_lat, last_lng, last_recorded_at," <>
        " community_lat, community_lng, community_recorded_at," <>
        " community_is_lost, community_is_approximate, community_radius_m" <>
        " FROM devices WHERE id = $1" <>
        " AND ($2::uuid IS NULL OR owner_id = $2::uuid) FOR NO KEY UPDATE"

    params = [DB.uuid_param(id), DB.uuid_param(owner_id)]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode_locked(row)}
  end

  defp decode_locked(row) do
    {device_columns, private} = Enum.split(row, @column_count)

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

  # Configuration ------------------------------------------------------------

  @doc """
  Merge a validated patch onto the stored configuration of a device of
  `owner_id`, validate the result, and store it with `config_version`
  bumped by one. The device row stays locked in between, so concurrent
  patches and uploads see a consistent version.

  `{:invalid_config, message}` when the merged configuration breaks a bound
  or a cross-field rule.
  """
  @spec update_config(String.t(), String.t(), map()) ::
          {:ok, %{before: Device.t(), after: Device.t()}}
          | {:error, {:invalid_config, String.t()} | DB.error()}
  def update_config(id, owner_id, patch) do
    DB.transaction(fn ->
      with {:ok, locked} <- lock_owned(id, owner_id),
           {:ok, merged} <- merge_config(locked.device.config, patch),
           {:ok, after_update} <- store_config(id, merged) do
        {:ok, %{before: locked.device, after: after_update}}
      end
    end)
  end

  defp merge_config(config, patch) do
    case DeviceConfig.apply_patch(config, patch) do
      {:ok, merged} -> {:ok, merged}
      {:error, message} -> {:error, {:invalid_config, message}}
    end
  end

  defp store_config(id, merged) do
    sql =
      "UPDATE devices SET tracking_mode = $2, normal_interval_s = $3, " <>
        "live_interval_s = $4, eco_interval_s = $5, " <>
        "stationary_max_interval_s = $6, stationary_radius_m = $7, " <>
        "gnss_timeout_warm_s = $8, gnss_timeout_cold_s = $9, " <>
        "max_batches_per_wake = $10, config_version = config_version + 1 " <>
        "WHERE id = $1 RETURNING " <> @columns

    params = [
      DB.uuid_param(id),
      DeviceConfig.mode_to_string(merged.tracking_mode),
      merged.normal_interval_s,
      merged.live_interval_s,
      merged.eco_interval_s,
      merged.stationary_max_interval_s,
      merged.stationary_radius_m,
      merged.gnss_timeout_warm_s,
      merged.gnss_timeout_cold_s,
      merged.max_batches_per_wake
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode_device(row)}
  end

  # Sharing and lost reports -------------------------------------------------

  @doc """
  Apply a validated sharing patch to a device of `owner_id`, recomputing
  what other owners see of it in the same statement (so the projection
  always obeys the new `map_visibility`).
  """
  @spec update_sharing(String.t(), String.t(), map(), Time.t(), String.t()) ::
          {:ok, updated()} | {:error, DB.error()}
  def update_sharing(id, owner_id, patch, now, secret_key_base) do
    DB.transaction(fn ->
      with {:ok, locked} <- lock_owned(id, owner_id) do
        before = locked.device
        map_visibility = patch.map_visibility || before.map_visibility

        approximate_location =
          if patch.approximate_location == nil,
            do: before.approximate_location,
            else: patch.approximate_location

        changed = %{
          before
          | map_visibility: map_visibility,
            approximate_location: approximate_location
        }

        update_projected(
          locked,
          changed,
          now,
          secret_key_base,
          "UPDATE devices SET map_visibility = $2, approximate_location = $3",
          [Sharing.visibility_to_string(map_visibility), approximate_location]
        )
      end
    end)
  end

  @doc """
  Report a device of `owner_id` lost for `ttl_hours` from `now`.

  The pet becomes visible at its exact last fix to other owners (unless it
  is `private`) and the collar is switched to `live` cadence, bumping
  `config_version` if it was in another mode. Reporting a pet that is
  already lost renews the report: `lost_since` is kept and only the expiry
  moves.
  """
  @spec mark_lost(String.t(), String.t(), Time.t(), pos_integer(), String.t()) ::
          {:ok, updated()} | {:error, DB.error()}
  def mark_lost(id, owner_id, now, ttl_hours, secret_key_base) do
    DB.transaction(fn ->
      with {:ok, locked} <- lock_owned(id, owner_id) do
        before = locked.device

        lost_since =
          if Community.effectively_lost?(before.is_lost, before.lost_expires_at, now) and
               before.lost_since != nil,
             do: before.lost_since,
             else: now

        lost_expires_at = Time.add_minutes(now, ttl_hours * 60)
        switches_mode = before.config.tracking_mode != :live

        changed = %{
          before
          | is_lost: true,
            lost_since: lost_since,
            lost_expires_at: lost_expires_at
        }

        update_projected(
          locked,
          changed,
          now,
          secret_key_base,
          "UPDATE devices SET is_lost = TRUE, lost_since = $2, " <>
            "lost_expires_at = $3, tracking_mode = $4, " <>
            "config_version = config_version + $5",
          [
            DB.timestamp_param(lost_since),
            DB.timestamp_param(lost_expires_at),
            DeviceConfig.mode_to_string(:live),
            bool_to_int(switches_mode)
          ]
        )
      end
    end)
  end

  @doc """
  Mark a device of `owner_id` as found: clear its lost report and recompute
  what other owners see. A pet that was reported lost and is still in
  `live` cadence goes back to `normal` (bumping `config_version`); a pet
  that was never reported lost keeps its mode, so this is a no-op for it.
  """
  @spec clear_lost(String.t(), String.t(), Time.t(), String.t()) ::
          {:ok, updated()} | {:error, DB.error()}
  def clear_lost(id, owner_id, now, secret_key_base) do
    DB.transaction(fn ->
      with {:ok, locked} <- lock_owned(id, owner_id) do
        clear_lost_locked(locked, now, secret_key_base)
      end
    end)
  end

  @doc """
  The update of `clear_lost/4` for a device row already locked (`lock/1`)
  in the caller's transaction, whoever owns it. Used by the platform admin
  API, which clears a lost report on the owner's behalf with exactly the
  same rules.
  """
  @spec clear_lost_locked(locked(), Time.t(), String.t()) ::
          {:ok, updated()} | {:error, DB.error()}
  def clear_lost_locked(locked, now, secret_key_base) do
    before = locked.device
    reverts_mode = before.is_lost and before.config.tracking_mode == :live
    tracking_mode = if reverts_mode, do: :normal, else: before.config.tracking_mode
    changed = %{before | is_lost: false, lost_since: nil, lost_expires_at: nil}

    update_projected(
      locked,
      changed,
      now,
      secret_key_base,
      "UPDATE devices SET is_lost = FALSE, lost_since = NULL, " <>
        "lost_expires_at = NULL, tracking_mode = $2, " <>
        "config_version = config_version + $3",
      [DeviceConfig.mode_to_string(tracking_mode), bool_to_int(reverts_mode)]
    )
  end

  # Run `update` (whose own placeholders are `$2..$n`, `$1` being the device
  # id) with the projection of `changed` appended when it changes what other
  # owners see, then report how it did.
  defp update_projected(locked, changed, now, secret_key_base, update, params) do
    projection = project(locked, changed, now, secret_key_base)

    {assignments, projection_params} =
      projection_update(locked.community, projection, length(params) + 2)

    sql = update <> assignments <> " WHERE id = $1 RETURNING " <> @columns
    all_params = [DB.uuid_param(changed.id) | params] ++ projection_params

    with {:ok, row} <- DB.one(DB.query(sql, all_params), :not_found),
         {:ok, community} <- diff(changed.id, locked.community, projection) do
      {:ok, %{before: locked.device, after: decode_device(row), community: community}}
    end
  end

  @doc """
  Store `projection` as what other owners see of a device, replacing the
  stored one entirely (`nil` clears every `community_*` column).
  """
  @spec save_community_projection(String.t(), Community.projection() | nil) ::
          :ok | {:error, DB.error()}
  def save_community_projection(device_id, projection) do
    {assignments, params} = projection_assignments(projection, 2)
    sql = "UPDATE devices SET " <> assignments <> " WHERE id = $1"
    DB.affected_some(DB.query(sql, [DB.uuid_param(device_id) | params]))
  end

  @doc """
  After `save_community_projection/2` (or an update carrying the same
  assignments), in the same transaction: how other owners' view of the
  device changed.
  """
  @spec diff(String.t(), Community.projection() | nil, Community.projection() | nil) ::
          {:ok, Community.diff()} | {:error, DB.error()}
  def diff(device_id, before, later) do
    cond do
      not Community.needs_update?(before, later) ->
        {:ok, :unchanged}

      later == nil ->
        {:ok, :removed}

      true ->
        with {:ok, pet} <- CommunityDB.get_published(device_id), do: {:ok, {:published, pet}}
    end
  end

  @doc """
  The projection of `device` (the locked row with pending changes applied)
  from the locked row's real last fix. Devices without an owner are never
  published.
  """
  @spec project(locked(), Device.t(), Time.t(), String.t()) :: Community.projection() | nil
  def project(_locked, %{owner_id: nil}, _now, _secret_key_base), do: nil

  def project(locked, device, now, secret_key_base) do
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

  # `, <community_* assignments>` when the stored projection must change to
  # `later`, else nothing. Placeholders are numbered from `first`.
  defp projection_update(before, later, first) do
    if Community.needs_update?(before, later) do
      {assignments, params} = projection_assignments(later, first)
      {", " <> assignments, params}
    else
      {"", []}
    end
  end

  # The `SET` assignments that store a projection in `devices.community_*`.
  defp projection_assignments(nil, _first) do
    {"community_lat = NULL, community_lng = NULL, community_location = NULL, " <>
       "community_recorded_at = NULL, community_is_lost = FALSE, " <>
       "community_is_approximate = TRUE, community_radius_m = NULL", []}
  end

  defp projection_assignments(projection, first) do
    param = fn offset -> "$" <> Integer.to_string(first + offset) end

    {"community_lat = " <>
       param.(0) <>
       "::float8, community_lng = " <>
       param.(1) <>
       "::float8, community_location = ST_SetSRID(ST_MakePoint(" <>
       param.(1) <>
       "::float8, " <>
       param.(0) <>
       "::float8), 4326)::geography, community_recorded_at = " <>
       param.(2) <>
       ", community_is_lost = " <>
       param.(3) <>
       ", community_is_approximate = " <>
       param.(4) <>
       ", community_radius_m = " <> param.(5),
     [
       projection.latitude,
       projection.longitude,
       DB.timestamp_param(projection.recorded_at),
       projection.is_lost,
       projection.is_approximate,
       projection.approximate_radius_m
     ]}
  end

  defp bool_to_int(true), do: 1
  defp bool_to_int(false), do: 0

  # Favorites and ring requests ----------------------------------------------

  @doc """
  Mark a device of `owner_id` as a favorite, or not. `:not_found` if there is
  no such device. Setting the value it already has succeeds.
  """
  @spec set_favorite(String.t(), String.t(), boolean()) ::
          {:ok, Device.t()} | {:error, DB.error()}
  def set_favorite(id, owner_id, is_favorite) do
    sql =
      "UPDATE devices SET is_favorite = $3 WHERE id = $1 AND owner_id = $2 RETURNING " <> @columns

    params = [DB.uuid_param(id), DB.uuid_param(owner_id), is_favorite]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode_device(row)}
  end

  @doc """
  Record that `owner_id` asked the collar of a device to ring at `now`, or
  `{:rate_limited, seconds}` while the cooldown of the previous request runs
  (`Device.ring_retry_after_seconds/2`). The device row stays locked in
  between, so of several concurrent requests only one is accepted.

  Only `ring_requested_at` changes: neither the configuration (nor its
  `config_version`) nor what other owners see.
  """
  @spec request_ring(String.t(), String.t(), Time.t()) ::
          {:ok, Device.t()} | {:error, {:rate_limited, pos_integer()} | DB.error()}
  def request_ring(id, owner_id, now) do
    DB.transaction(fn ->
      with {:ok, locked} <- lock_owned(id, owner_id) do
        case Device.ring_retry_after_seconds(locked.device.ring_requested_at, now) do
          :ok -> store_ring_request(id, now)
          {:cooldown, retry_after} -> {:error, {:rate_limited, retry_after}}
        end
      end
    end)
  end

  defp store_ring_request(id, now) do
    sql = "UPDATE devices SET ring_requested_at = $2 WHERE id = $1 RETURNING " <> @columns
    params = [DB.uuid_param(id), DB.timestamp_param(now)]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode_device(row)}
  end

  # Tokens, ingestion state and deletion -------------------------------------

  @doc """
  Replace the stored token digest of a device of `owner_id`. `:not_found`
  if there is no such device.
  """
  @spec set_token_hash(String.t(), String.t(), String.t()) :: :ok | {:error, DB.error()}
  def set_token_hash(id, owner_id, token_hash) do
    sql = "UPDATE devices SET token_hash = $3 WHERE id = $1 AND owner_id = $2"
    DB.affected_some(DB.query(sql, [DB.uuid_param(id), DB.uuid_param(owner_id), token_hash]))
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
  Delete a device of `owner_id` together with its telemetry, safe zones and
  alerts. `:not_found` if there is no such device. `was_published` tells
  whether other owners could see it.
  """
  @spec delete(String.t(), String.t()) ::
          {:ok, %{device: Device.t(), was_published: boolean()}} | {:error, DB.error()}
  def delete(id, owner_id) do
    sql =
      "DELETE FROM devices WHERE id = $1 AND owner_id = $2 RETURNING " <>
        @columns <> ", community_location IS NOT NULL"

    with {:ok, row} <-
           DB.one(DB.query(sql, [DB.uuid_param(id), DB.uuid_param(owner_id)]), :not_found) do
      {device_columns, [was_published]} = Enum.split(row, @column_count)
      {:ok, %{device: decode_device(device_columns), was_published: was_published}}
    end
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
         lost_expires_at,
         is_favorite,
         ring_requested_at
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
      lost_expires_at: DB.timestamp(lost_expires_at),
      is_favorite: is_favorite,
      ring_requested_at: DB.timestamp(ring_requested_at)
    }
  end
end
