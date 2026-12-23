defmodule InternetOfDogs.DB.Admin do
  @moduledoc """
  Cross-tenant reads and support actions of the platform admin API
  (`/api/v1/admin/*`). Nothing here filters by owner: callers must have
  checked `InternetOfDogsWeb.Auth.require_admin/1` first. The owner-facing
  modules (`InternetOfDogs.DB.Devices` and friends) stay tenant-scoped.

  Every query is explicit, parameterised SQL. Secrets are never selected:
  devices only expose whether they have a token (`token_hash IS NOT NULL`),
  and no query reads `owners.password_hash`, `owner_sessions.token_hash`,
  `webhooks.secret` or `push_subscriptions.p256dh`/`auth`.

  Listings return one page and the number of rows matching the filters,
  from a single statement (one snapshot): the filtered rows are counted and
  paged in SQL, so `total`, `limit` and `offset` agree even when filtering
  by operational status, which is computed in SQL by `status_sql/0` with
  the rule of `InternetOfDogs.Domain.Admin.operational_status/3`.

  Each support action runs in one transaction that also writes its
  `admin_audit_logs` row, so a change is never committed without its audit
  entry (nor the other way round).
  """

  alias InternetOfDogs.DB

  alias InternetOfDogs.DB.{
    Alerts,
    CellObservations,
    Deliveries,
    Devices,
    OAuth,
    Owners,
    SafeZones,
    Telemetry
  }

  alias InternetOfDogs.Domain.{
    Admin,
    Alert,
    Battery,
    Community,
    Delivery,
    Device,
    DeviceConfig,
    Owner,
    Sharing,
    Time
  }

  @typedoc "Why a role change was refused, beyond a database error."
  @type role_error :: :not_found | :last_admin | :forbidden | DB.error()

  @typedoc "Why a delivery could not be retried, beyond a database error."
  @type retry_error :: :not_found | :not_dead_letter | DB.error()

  @typedoc """
  A cleared lost report: the device before and after, how other owners'
  view of it changed, and its owner (`nil` for a legacy ownerless device).
  """
  @type cleared :: %{
          before: Device.t(),
          after: Device.t(),
          community: Community.diff(),
          owner_id: String.t() | nil
        }

  # Operational status ---------------------------------------------------------

  @doc """
  The SQL expression of `InternetOfDogs.Domain.Admin.operational_status/3` for a
  `devices` row aliased `d`, with `now` as parameter `$1`: `'never_seen'`,
  `'online'`, `'stale'` or `'offline'`. Ages are whole seconds, floored on
  both sides like `InternetOfDogs.Domain.Time.to_unix_seconds/1`.
  """
  @spec status_sql() :: String.t()
  def status_sql do
    t = Admin.status_thresholds()

    effective =
      "(CASE d.tracking_mode WHEN 'live' THEN d.live_interval_s " <>
        "WHEN 'eco' THEN d.eco_interval_s " <>
        "ELSE GREATEST(d.normal_interval_s, d.stationary_max_interval_s) END)"

    age =
      "GREATEST(0, floor(extract(epoch FROM $1::timestamptz))::bigint" <>
        " - floor(extract(epoch FROM d.last_recorded_at))::bigint)"

    "(CASE WHEN d.last_recorded_at IS NULL THEN 'never_seen'" <>
      " WHEN #{age} <= GREATEST(#{t.online_factor} * #{effective}, #{t.online_floor_s})" <>
      " THEN 'online'" <>
      " WHEN #{age} <= GREATEST(#{t.stale_factor} * #{effective}, #{t.stale_floor_s})" <>
      " THEN 'stale'" <>
      " ELSE 'offline' END)"
  end

  # A lost report in force at `$1`.
  @effectively_lost "COALESCE(d.is_lost AND d.lost_expires_at > $1, FALSE)"

  # Overview -----------------------------------------------------------------

  @doc "Platform totals at `now`, in one statement."
  @spec overview(Time.t()) :: {:ok, map()} | {:error, DB.error()}
  def overview(now) do
    sql = """
    WITH fleet AS (
      SELECT #{status_sql()} AS operational_status,
             #{@effectively_lost} AS effectively_lost,
             d.battery_tier
      FROM devices d
    )
    SELECT
      (SELECT count(*)::int FROM owners),
      (SELECT count(*)::int FROM owners WHERE role = 'admin'),
      (SELECT count(*)::int FROM owner_sessions WHERE expires_at > NOW()),
      count(*)::int,
      (count(*) FILTER (WHERE operational_status = 'online'))::int,
      (count(*) FILTER (WHERE operational_status = 'stale'))::int,
      (count(*) FILTER (WHERE operational_status = 'offline'))::int,
      (count(*) FILTER (WHERE operational_status = 'never_seen'))::int,
      (count(*) FILTER (WHERE effectively_lost))::int,
      (count(*) FILTER (WHERE battery_tier = 'normal'))::int,
      (count(*) FILTER (WHERE battery_tier = 'low'))::int,
      (count(*) FILTER (WHERE battery_tier = 'critical'))::int,
      (SELECT count(*)::int FROM alerts WHERE acknowledged_at IS NULL),
      (SELECT count(*)::int FROM alert_deliveries WHERE status = 'pending'),
      (SELECT count(*)::int FROM alert_deliveries WHERE status = 'dead_letter')
    FROM fleet\
    """

    with {:ok, row} <- DB.one(DB.query(sql, [DB.timestamp_param(now)]), :not_found) do
      [
        owners_total,
        admins_total,
        active_sessions_total,
        devices_total,
        online,
        stale,
        offline,
        never_seen,
        devices_lost_total,
        normal,
        low,
        critical,
        alerts_unacknowledged_total,
        deliveries_pending_total,
        deliveries_dead_letter_total
      ] = row

      {:ok,
       %{
         generated_at: now,
         owners_total: owners_total,
         admins_total: admins_total,
         active_sessions_total: active_sessions_total,
         devices_total: devices_total,
         devices_by_status: %{
           online: online,
           stale: stale,
           offline: offline,
           never_seen: never_seen
         },
         devices_lost_total: devices_lost_total,
         devices_by_battery_tier: %{normal: normal, low: low, critical: critical},
         alerts_unacknowledged_total: alerts_unacknowledged_total,
         deliveries_pending_total: deliveries_pending_total,
         deliveries_dead_letter_total: deliveries_dead_letter_total
       }}
    end
  end

  # Owners -------------------------------------------------------------------

  @doc """
  One page of owners matching `query`, newest first, with their device,
  active session, lost device and unacknowledged alert counts and their
  newest fix (`last_seen_at`). Lost devices are those whose report is in
  force at `now`.
  """
  @spec list_owners(Admin.owners_query(), Time.t()) ::
          {:ok, %{owners: [map()], total: non_neg_integer()}} | {:error, DB.error()}
  def list_owners(query, now \\ Time.now()) do
    sql = """
    WITH filtered AS (
      SELECT o.id AS owner_uuid, o.id::text AS id, o.email, o.display_name,
             o.community_handle, o.role, o.created_at
      FROM owners o
      WHERE ($2::text IS NULL
             OR o.email ILIKE $2::text ESCAPE '\\'
             OR o.display_name ILIKE $2::text ESCAPE '\\'
             OR o.community_handle ILIKE $2::text ESCAPE '\\')
        AND ($3::text IS NULL OR o.role = $3::text)
    ),
    page AS (
      SELECT * FROM filtered ORDER BY created_at DESC, owner_uuid LIMIT $4 OFFSET $5
    )
    SELECT total.n,
           page.id, page.email, page.display_name, page.created_at,
           page.community_handle, page.role,
           (SELECT count(*)::int FROM devices d WHERE d.owner_id = page.owner_uuid),
           (SELECT count(*)::int FROM owner_sessions s
             WHERE s.owner_id = page.owner_uuid AND s.expires_at > NOW()),
           (SELECT count(*)::int FROM devices d
             WHERE d.owner_id = page.owner_uuid AND #{@effectively_lost}),
           (SELECT count(*)::int FROM alerts a JOIN devices d ON d.id = a.device_id
             WHERE d.owner_id = page.owner_uuid AND a.acknowledged_at IS NULL),
           (SELECT max(d.last_recorded_at) FROM devices d WHERE d.owner_id = page.owner_uuid)
    FROM (SELECT count(*)::int AS n FROM filtered) AS total
    LEFT JOIN page ON TRUE
    ORDER BY page.created_at DESC, page.owner_uuid\
    """

    params = [
      DB.timestamp_param(now),
      like_pattern(query.q),
      query.role && Owner.role_to_string(query.role),
      query.limit,
      query.offset
    ]

    with {:ok, {owners, total}} <- paged(DB.query(sql, params), &decode_owner_summary/1),
         do: {:ok, %{owners: owners, total: total}}
  end

  defp decode_owner_summary(row) do
    {owner_columns, counts} = Enum.split(row, 6)

    [device_count, active_session_count, lost_device_count, unacknowledged, last_seen_at] =
      counts

    owner_columns
    |> Owners.decode_row()
    |> Map.merge(%{
      device_count: device_count,
      active_session_count: active_session_count,
      lost_device_count: lost_device_count,
      unacknowledged_alerts_count: unacknowledged,
      last_seen_at: DB.timestamp(last_seen_at)
    })
  end

  @doc """
  An owner with the summary fields of `list_owners/2`, when their newest
  active session expires, how many webhooks (and active ones) and push
  subscriptions they have, the Google and Apple identities linked to them
  (`InternetOfDogs.DB.OAuth.list_identities_for_owner/1`, oldest first), and
  all their devices (as `list_devices/2` rows, newest first). `:not_found`
  if there is no such owner.
  """
  @spec get_owner_detail(String.t(), Time.t()) :: {:ok, map()} | {:error, DB.error()}
  def get_owner_detail(owner_id, now) do
    sql = """
    SELECT #{Owners.qualified_columns("o")},
           (SELECT count(*)::int FROM owner_sessions s
             WHERE s.owner_id = o.id AND s.expires_at > NOW()),
           (SELECT max(s.expires_at) FROM owner_sessions s
             WHERE s.owner_id = o.id AND s.expires_at > NOW()),
           (SELECT count(*)::int FROM webhooks w WHERE w.owner_id = o.id),
           (SELECT count(*)::int FROM webhooks w WHERE w.owner_id = o.id AND w.active),
           (SELECT count(*)::int FROM push_subscriptions p WHERE p.owner_id = o.id)
    FROM owners o
    WHERE o.id = $1\
    """

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(owner_id)]), :not_found),
         {:ok, identities} <- OAuth.list_identities_for_owner(owner_id),
         {:ok, {devices, _total}} <-
           device_rows(now, %{owner_id: owner_id}, nil, 0) do
      {owner_columns, counts} = Enum.split(row, 6)
      [sessions, latest_expiry, webhooks, active_webhooks, push_subscriptions] = counts

      {:ok,
       owner_columns
       |> Owners.decode_row()
       |> Map.merge(%{
         device_count: length(devices),
         active_session_count: sessions,
         lost_device_count: Enum.count(devices, & &1.is_lost),
         unacknowledged_alerts_count:
           Enum.sum(Enum.map(devices, & &1.unacknowledged_alerts_count)),
         last_seen_at: last_seen_at(devices),
         latest_session_expires_at: DB.timestamp(latest_expiry),
         webhooks_count: webhooks,
         active_webhooks_count: active_webhooks,
         push_subscriptions_count: push_subscriptions,
         identities: identities,
         devices: devices
       })}
    end
  end

  defp last_seen_at(devices) do
    devices
    |> Enum.flat_map(fn
      %{last_location: %{recorded_at: recorded_at}} -> [recorded_at]
      _ -> []
    end)
    |> Enum.max(fn -> nil end)
  end

  # Devices ------------------------------------------------------------------

  @doc """
  One page of devices matching `query` at `now`, across every owner:
  effectively lost pets first, then by newest fix (devices never seen
  last), then newest registration.
  """
  @spec list_devices(Admin.devices_query(), Time.t()) ::
          {:ok, %{devices: [map()], total: non_neg_integer()}} | {:error, DB.error()}
  def list_devices(query, now) do
    with {:ok, {devices, total}} <- device_rows(now, query, query.limit, query.offset),
         do: {:ok, %{devices: devices, total: total}}
  end

  @doc """
  A device with its summary fields, configuration, newest telemetry point,
  safe zones, and 20 most recent alerts and deliveries. `operational_status`
  is recomputed here with `InternetOfDogs.Domain.Admin.operational_status/3`
  (the listing computes it in SQL; the end-to-end checks compare both).
  `:not_found` if there is no such device.
  """
  @spec get_device_detail(String.t(), Time.t()) :: {:ok, map()} | {:error, DB.error()}
  def get_device_detail(device_id, now) do
    with {:ok, {[device], _total}} <- device_rows(now, %{device_id: device_id}, 1, 0),
         {:ok, latest_telemetry} <- latest_telemetry(device_id),
         {:ok, safe_zones} <- SafeZones.list_for_device(device_id),
         {:ok, recent_alerts} <- Alerts.list_for_device(device_id, 20),
         {:ok, {recent_deliveries, _total}} <-
           delivery_rows(%{device_id: device_id}, 20, 0) do
      last_recorded_at = device.last_location && device.last_location.recorded_at
      status = Admin.operational_status(last_recorded_at, device.config, now)

      {:ok,
       %{
         device: %{device | operational_status: status},
         latest_telemetry: latest_telemetry,
         safe_zones: safe_zones,
         recent_alerts: recent_alerts,
         recent_deliveries: recent_deliveries
       }}
    else
      {:ok, {[], _total}} -> {:error, :not_found}
      {:error, _} = error -> error
    end
  end

  defp latest_telemetry(device_id) do
    case Telemetry.latest(device_id) do
      {:ok, point} -> {:ok, point}
      {:error, :not_found} -> {:ok, nil}
      {:error, _} = error -> error
    end
  end

  # The device rows matching `filters` (any `Admin.devices_query()` keys,
  # plus `device_id`), paged. A `nil` limit returns every row.
  defp device_rows(now, filters, limit, offset) do
    sql = """
    WITH filtered AS (
      SELECT d.id AS device_uuid, d.id::text AS id, d.name, d.hardware_id,
             d.owner_id::text AS owner_id, o.email AS owner_email,
             o.display_name AS owner_display_name,
             o.community_handle AS owner_community_handle, o.role AS owner_role,
             #{status_sql()} AS operational_status,
             d.token_hash IS NOT NULL AS has_token, d.battery_tier,
             d.config_version, d.tracking_mode, d.normal_interval_s, d.live_interval_s,
             d.eco_interval_s, d.stationary_max_interval_s, d.stationary_radius_m,
             d.gnss_timeout_warm_s, d.gnss_timeout_cold_s, d.max_batches_per_wake,
             d.map_visibility, d.approximate_location,
             #{@effectively_lost} AS effectively_lost, d.lost_since, d.lost_expires_at,
             d.last_lat, d.last_lng, d.last_recorded_at, d.created_at
      FROM devices d
      LEFT JOIN owners o ON o.id = d.owner_id
      WHERE ($2::text IS NULL
             OR d.name ILIKE $2::text ESCAPE '\\'
             OR d.hardware_id ILIKE $2::text ESCAPE '\\'
             OR o.email ILIKE $2::text ESCAPE '\\'
             OR o.display_name ILIKE $2::text ESCAPE '\\')
        AND ($3::uuid IS NULL OR d.owner_id = $3::uuid)
        AND ($4::text IS NULL OR d.battery_tier = $4::text)
        AND (NOT $5::boolean OR #{@effectively_lost})
        AND ($6::uuid IS NULL OR d.id = $6::uuid)
        AND ($7::text IS NULL OR #{status_sql()} = $7::text)
    ),
    page AS (
      SELECT * FROM filtered
      ORDER BY effectively_lost DESC, last_recorded_at DESC NULLS LAST,
               created_at DESC, device_uuid
      LIMIT $8 OFFSET $9
    )
    SELECT total.n,
           page.id, page.name, page.hardware_id, page.owner_id, page.owner_email,
           page.owner_display_name, page.owner_community_handle, page.owner_role,
           page.operational_status, page.has_token, page.battery_tier,
           page.config_version, page.tracking_mode, page.normal_interval_s,
           page.live_interval_s, page.eco_interval_s, page.stationary_max_interval_s,
           page.stationary_radius_m, page.gnss_timeout_warm_s, page.gnss_timeout_cold_s,
           page.max_batches_per_wake, page.map_visibility, page.approximate_location,
           page.effectively_lost, page.lost_since, page.lost_expires_at,
           page.last_lat, page.last_lng, page.last_recorded_at, page.created_at,
           (SELECT count(*)::int FROM safe_zones z
             WHERE z.device_id = page.device_uuid AND z.active),
           (SELECT count(*)::int FROM alerts a
             WHERE a.device_id = page.device_uuid AND a.acknowledged_at IS NULL),
           (SELECT count(*)::int FROM alert_deliveries ad JOIN alerts a ON a.id = ad.alert_id
             WHERE a.device_id = page.device_uuid AND ad.status = 'dead_letter')
    FROM (SELECT count(*)::int AS n FROM filtered) AS total
    LEFT JOIN page ON TRUE
    ORDER BY page.effectively_lost DESC, page.last_recorded_at DESC NULLS LAST,
             page.created_at DESC, page.device_uuid\
    """

    status = Map.get(filters, :status)
    battery_tier = Map.get(filters, :battery_tier)

    params = [
      DB.timestamp_param(now),
      like_pattern(Map.get(filters, :q)),
      DB.uuid_param(Map.get(filters, :owner_id)),
      battery_tier && Battery.tier_to_string(battery_tier),
      Map.get(filters, :lost_only, false),
      DB.uuid_param(Map.get(filters, :device_id)),
      status && Admin.status_to_string(status),
      limit,
      offset
    ]

    paged(DB.query(sql, params), &decode_device/1)
  end

  defp decode_device([
         id,
         name,
         hardware_id,
         owner_id,
         owner_email,
         owner_display_name,
         owner_community_handle,
         owner_role,
         operational_status,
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
         map_visibility,
         approximate_location,
         effectively_lost,
         lost_since,
         lost_expires_at,
         last_lat,
         last_lng,
         last_recorded_at,
         created_at,
         active_safe_zones_count,
         unacknowledged_alerts_count,
         dead_letter_deliveries_count
       ]) do
    {:ok, operational_status} = Admin.status_from_string(operational_status)
    {:ok, battery_tier} = Battery.tier_from_string(battery_tier)
    {:ok, tracking_mode} = DeviceConfig.mode_from_string(tracking_mode)
    {:ok, map_visibility} = Sharing.visibility_from_string(map_visibility)

    owner =
      if owner_id do
        {:ok, role} = Owner.role_from_string(owner_role)

        %{
          id: owner_id,
          email: owner_email,
          display_name: owner_display_name,
          community_handle: owner_community_handle,
          role: role
        }
      end

    last_location =
      if last_lat && last_lng && last_recorded_at,
        do: %{
          latitude: last_lat,
          longitude: last_lng,
          recorded_at: DB.timestamp(last_recorded_at)
        }

    %{
      id: id,
      name: name,
      hardware_id: hardware_id,
      owner: owner,
      operational_status: operational_status,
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
      map_visibility: map_visibility,
      approximate_location: approximate_location,
      is_lost: effectively_lost,
      lost_since: DB.timestamp(lost_since),
      lost_expires_at: DB.timestamp(lost_expires_at),
      last_location: last_location,
      active_safe_zones_count: active_safe_zones_count,
      unacknowledged_alerts_count: unacknowledged_alerts_count,
      dead_letter_deliveries_count: dead_letter_deliveries_count,
      created_at: DB.timestamp(created_at)
    }
  end

  # Deliveries ---------------------------------------------------------------

  @doc """
  One page of alert deliveries matching `query`, across every owner, newest
  first, with the owner's email and display name and the alert and device
  they carry.
  """
  @spec list_deliveries(Admin.deliveries_query()) ::
          {:ok, %{deliveries: [map()], total: non_neg_integer()}} | {:error, DB.error()}
  def list_deliveries(query) do
    with {:ok, {deliveries, total}} <- delivery_rows(query, query.limit, query.offset),
         do: {:ok, %{deliveries: deliveries, total: total}}
  end

  # The delivery rows matching `filters` (`status`, `channel`, `device_id`,
  # `delivery_id`), paged.
  defp delivery_rows(filters, limit, offset) do
    sql = """
    WITH filtered AS (
      SELECT d.id AS delivery_uuid, d.id::text AS id, d.owner_id::text AS owner_id,
             d.alert_id::text AS alert_id, d.channel, d.target_id::text AS target_id,
             d.idempotency_key, d.status, d.attempts, d.max_attempts, d.next_attempt_at,
             d.last_status_code, d.last_error, d.created_at, d.delivered_at,
             d.dead_lettered_at,
             o.email AS owner_email, o.display_name AS owner_display_name,
             a.device_id::text AS device_id, dev.name AS device_name,
             a.alert_type, a.message AS alert_message
      FROM alert_deliveries d
      JOIN owners o ON o.id = d.owner_id
      JOIN alerts a ON a.id = d.alert_id
      JOIN devices dev ON dev.id = a.device_id
      WHERE ($1::text IS NULL OR d.status = $1::text)
        AND ($2::text IS NULL OR d.channel = $2::text)
        AND ($3::uuid IS NULL OR a.device_id = $3::uuid)
        AND ($4::uuid IS NULL OR d.id = $4::uuid)
    ),
    page AS (
      SELECT * FROM filtered ORDER BY created_at DESC, delivery_uuid LIMIT $5 OFFSET $6
    )
    SELECT total.n,
           page.id, page.owner_id, page.alert_id, page.channel, page.target_id,
           page.idempotency_key, page.status, page.attempts, page.max_attempts,
           page.next_attempt_at, page.last_status_code, page.last_error, page.created_at,
           page.delivered_at, page.dead_lettered_at,
           page.owner_email, page.owner_display_name, page.device_id, page.device_name,
           page.alert_type, page.alert_message
    FROM (SELECT count(*)::int AS n FROM filtered) AS total
    LEFT JOIN page ON TRUE
    ORDER BY page.created_at DESC, page.delivery_uuid\
    """

    status = Map.get(filters, :status)
    channel = Map.get(filters, :channel)

    params = [
      status && Delivery.status_to_string(status),
      channel && Delivery.channel_to_string(channel),
      DB.uuid_param(Map.get(filters, :device_id)),
      DB.uuid_param(Map.get(filters, :delivery_id)),
      limit,
      offset
    ]

    paged(DB.query(sql, params), &decode_delivery/1)
  end

  defp decode_delivery(row) do
    {delivery_columns, rest} = Enum.split(row, 15)
    [owner_email, owner_display_name, device_id, device_name, alert_type, alert_message] = rest
    {:ok, alert_type} = Alert.type_from_string(alert_type)

    %{
      delivery: Deliveries.decode_row(delivery_columns),
      owner_email: owner_email,
      owner_display_name: owner_display_name,
      device_id: device_id,
      device_name: device_name,
      alert_type: alert_type,
      alert_message: alert_message
    }
  end

  # Cells --------------------------------------------------------------------

  @doc """
  One page of the cells collars reported, across every owner: the
  `cell_observations` matching `query`, grouped by `(rat, mcc, mnc, tac,
  cell_id)`, the most recently seen first. `summary` totals every matching
  observation, not only this page's.

  The filters select observations, so a cell's figures only cover the
  matching ones: with a `device_id`, what that collar saw of it.

  An observation is located by the fix it was stored with (the `telemetry`
  row of the same device and time). `centroid_lat`/`centroid_lng` is the mean
  of those fixes weighted by RSRP (stronger counts more), and
  `spread_radius_m` the distance from it to the farthest one.
  """
  @spec list_cells(Admin.cells_query()) ::
          {:ok, %{summary: map(), cells: [map()], total: non_neg_integer()}}
          | {:error, DB.error()}
  def list_cells(query) do
    with {:ok, {cells, summary}} <- cell_rows(query, query.limit, query.offset),
         do: {:ok, %{summary: summary, cells: cells, total: summary.unique_cells}}
  end

  @doc """
  The cell `key` as `list_cells/1` summarizes it, every collar that reported
  it (the most recent first) and its newest `limit` observations.
  `:not_found` if no collar reported it.
  """
  @spec get_cell_detail(Admin.cell_key(), pos_integer()) :: {:ok, map()} | {:error, DB.error()}
  def get_cell_detail(key, limit) do
    with {:ok, {[cell], _summary}} <- cell_rows(%{key: key}, 1, 0),
         {:ok, devices} <- cell_devices(key),
         {:ok, observations} <- cell_observations(key, limit) do
      {:ok, %{cell: cell, devices: devices, observations: observations}}
    else
      {:ok, {[], _summary}} -> {:error, :not_found}
      {:error, _} = error -> error
    end
  end

  # The cells of the observations matching `filters` (any
  # `Admin.cells_query()` keys, plus `key`), paged, and the totals of all of
  # them. The totals are one row left-joined to the page, as in `paged/2`.
  defp cell_rows(filters, limit, offset) do
    sql = """
    WITH samples AS (
      SELECT c.id, c.rat, c.mcc, c.mnc, c.tac, c.cell_id, c.device_id, c.observed_at,
             c.pci, c.earfcn, c.rsrp, c.rsrq, c.rssi, c.sinr,
             jsonb_array_length(c.neighbors) > 0 AS has_neighbors,
             t.latitude, t.longitude, t.location,
             GREATEST(1.0, (COALESCE(c.rsrp, -110) + 160)::float8) AS weight
      FROM cell_observations c
      LEFT JOIN telemetry t ON t.device_id = c.device_id AND t.recorded_at = c.observed_at
      WHERE ($1::text IS NULL OR c.rat = $1::text)
        AND ($2::uuid IS NULL OR c.device_id = $2::uuid)
        AND ($3::text IS NULL
             OR c.cell_id::text ILIKE $3::text ESCAPE '\\'
             OR c.tac::text ILIKE $3::text ESCAPE '\\'
             OR c.mcc::text ILIKE $3::text ESCAPE '\\'
             OR c.mnc::text ILIKE $3::text ESCAPE '\\'
             OR c.mcc::text || '-' || c.mnc::text ILIKE $3::text ESCAPE '\\'
             OR COALESCE(c.pci::text, '') ILIKE $3::text ESCAPE '\\'
             OR COALESCE(c.earfcn::text, '') ILIKE $3::text ESCAPE '\\')
        AND ($4::int IS NULL OR c.mcc = $4::int)
        AND ($5::int IS NULL OR c.mnc = $5::int)
        AND ($6::int IS NULL OR c.tac = $6::int)
        AND ($7::int IS NULL OR c.cell_id = $7::int)
    ),
    cells AS (
      SELECT rat, mcc, mnc, tac, cell_id,
             COALESCE(ARRAY_AGG(DISTINCT pci ORDER BY pci)
                        FILTER (WHERE pci IS NOT NULL), '{}') AS pcis,
             COALESCE(ARRAY_AGG(DISTINCT earfcn ORDER BY earfcn)
                        FILTER (WHERE earfcn IS NOT NULL), '{}') AS earfcns,
             (ARRAY_AGG(earfcn ORDER BY observed_at DESC, id DESC)
                FILTER (WHERE earfcn IS NOT NULL))[1] AS primary_earfcn,
             count(*)::int AS observations_count,
             count(DISTINCT device_id)::int AS devices_count,
             (count(*) FILTER (WHERE has_neighbors))::int AS neighbors_observations,
             min(observed_at) AS first_seen_at, max(observed_at) AS last_seen_at,
             min(rsrp) AS rsrp_min, round(avg(rsrp), 1)::float8 AS rsrp_avg, max(rsrp) AS rsrp_max,
             min(rsrq) AS rsrq_min, round(avg(rsrq), 1)::float8 AS rsrq_avg, max(rsrq) AS rsrq_max,
             min(rssi) AS rssi_min, round(avg(rssi), 1)::float8 AS rssi_avg, max(rssi) AS rssi_max,
             min(sinr) AS sinr_min, round(avg(sinr), 1)::float8 AS sinr_avg, max(sinr) AS sinr_max,
             count(latitude)::int AS gnss_samples,
             SUM(latitude * weight) FILTER (WHERE latitude IS NOT NULL)
               / NULLIF(SUM(weight) FILTER (WHERE latitude IS NOT NULL), 0) AS centroid_lat,
             SUM(longitude * weight) FILTER (WHERE longitude IS NOT NULL)
               / NULLIF(SUM(weight) FILTER (WHERE longitude IS NOT NULL), 0) AS centroid_lng
      FROM samples
      GROUP BY rat, mcc, mnc, tac, cell_id
    ),
    page AS (
      SELECT * FROM cells
      ORDER BY last_seen_at DESC, observations_count DESC, cell_id, rat, mcc, mnc, tac
      LIMIT $8 OFFSET $9
    ),
    spread AS (
      SELECT p.rat, p.mcc, p.mnc, p.tac, p.cell_id,
             MAX(ST_Distance(
               s.location,
               ST_SetSRID(ST_MakePoint(p.centroid_lng, p.centroid_lat), 4326)::geography
             )) AS radius_m
      FROM page p
      JOIN samples s USING (rat, mcc, mnc, tac, cell_id)
      WHERE s.location IS NOT NULL
      GROUP BY p.rat, p.mcc, p.mnc, p.tac, p.cell_id
    ),
    totals AS (
      SELECT (SELECT count(*)::int FROM cells) AS unique_cells,
             count(*)::int AS total_observations,
             count(DISTINCT device_id)::int AS unique_devices,
             (SELECT count(*)::int FROM cells WHERE gnss_samples > 0) AS geolocated_cells,
             round(avg(rsrp), 1)::float8 AS avg_rsrp
      FROM samples
    )
    SELECT totals.unique_cells, totals.total_observations, totals.unique_devices,
           totals.geolocated_cells, totals.avg_rsrp,
           page.rat, page.mcc, page.mnc, page.tac, page.cell_id,
           page.pcis, page.earfcns, page.primary_earfcn,
           page.observations_count, page.devices_count, page.neighbors_observations,
           page.first_seen_at, page.last_seen_at,
           page.rsrp_min, page.rsrp_avg, page.rsrp_max,
           page.rsrq_min, page.rsrq_avg, page.rsrq_max,
           page.rssi_min, page.rssi_avg, page.rssi_max,
           page.sinr_min, page.sinr_avg, page.sinr_max,
           page.gnss_samples,
           round(page.centroid_lat::numeric, 6)::float8,
           round(page.centroid_lng::numeric, 6)::float8,
           round(spread.radius_m::numeric, 1)::float8
    FROM totals
    LEFT JOIN page ON TRUE
    LEFT JOIN spread ON spread.rat = page.rat AND spread.mcc = page.mcc
      AND spread.mnc = page.mnc AND spread.tac = page.tac AND spread.cell_id = page.cell_id
    ORDER BY page.last_seen_at DESC, page.observations_count DESC, page.cell_id,
             page.rat, page.mcc, page.mnc, page.tac\
    """

    key = Map.get(filters, :key, %{})

    params = [
      Map.get(filters, :rat) || Map.get(key, :rat),
      DB.uuid_param(Map.get(filters, :device_id)),
      like_pattern(Map.get(filters, :q)),
      Map.get(key, :mcc),
      Map.get(key, :mnc),
      Map.get(key, :tac),
      Map.get(key, :cell_id),
      limit,
      offset
    ]

    with {:ok, %{rows: [first | _] = rows}} <- DB.query(sql, params) do
      {totals, _cell} = Enum.split(first, 5)

      cells =
        for row <- rows, {_totals, [rat | _] = cell} = Enum.split(row, 5), rat != nil do
          decode_cell(cell)
        end

      {:ok, {cells, decode_cells_summary(totals)}}
    end
  end

  defp decode_cells_summary([
         unique_cells,
         total_observations,
         unique_devices,
         geolocated_cells,
         avg_rsrp
       ]) do
    %{
      unique_cells: unique_cells,
      total_observations: total_observations,
      unique_devices: unique_devices,
      geolocated_cells: geolocated_cells,
      avg_rsrp: avg_rsrp
    }
  end

  defp decode_cell([
         rat,
         mcc,
         mnc,
         tac,
         cell_id,
         pcis,
         earfcns,
         primary_earfcn,
         observations_count,
         devices_count,
         neighbors_observations,
         first_seen_at,
         last_seen_at,
         rsrp_min,
         rsrp_avg,
         rsrp_max,
         rsrq_min,
         rsrq_avg,
         rsrq_max,
         rssi_min,
         rssi_avg,
         rssi_max,
         sinr_min,
         sinr_avg,
         sinr_max,
         gnss_samples,
         centroid_lat,
         centroid_lng,
         spread_radius_m
       ]) do
    %{
      rat: rat,
      mcc: mcc,
      mnc: mnc,
      tac: tac,
      cell_id: cell_id,
      pcis: pcis,
      earfcns: earfcns,
      primary_earfcn: primary_earfcn,
      observations_count: observations_count,
      devices_count: devices_count,
      neighbors_observations: neighbors_observations,
      first_seen_at: DB.timestamp(first_seen_at),
      last_seen_at: DB.timestamp(last_seen_at),
      rsrp: %{min: rsrp_min, avg: rsrp_avg, max: rsrp_max},
      rsrq: %{min: rsrq_min, avg: rsrq_avg, max: rsrq_max},
      rssi: %{min: rssi_min, avg: rssi_avg, max: rssi_max},
      sinr: %{min: sinr_min, avg: sinr_avg, max: sinr_max},
      gnss_samples: gnss_samples,
      centroid_lat: centroid_lat,
      centroid_lng: centroid_lng,
      spread_radius_m: spread_radius_m
    }
  end

  # Selects the observations `c` of one cell; its parameters come first.
  @cell_key_sql "c.rat = $1 AND c.mcc = $2 AND c.mnc = $3 AND c.tac = $4 AND c.cell_id = $5"

  defp cell_key_params(key), do: [key.rat, key.mcc, key.mnc, key.tac, key.cell_id]

  defp cell_devices(key) do
    sql = """
    SELECT d.id::text, d.name, d.hardware_id, o.id::text, o.display_name, o.email,
           count(*)::int, round(avg(c.rsrp), 1)::float8, max(c.observed_at)
    FROM cell_observations c
    JOIN devices d ON d.id = c.device_id
    LEFT JOIN owners o ON o.id = d.owner_id
    WHERE #{@cell_key_sql}
    GROUP BY d.id, o.id
    ORDER BY max(c.observed_at) DESC, d.id\
    """

    DB.all(DB.query(sql, cell_key_params(key)), &decode_cell_device/1)
  end

  defp decode_cell_device([
         id,
         name,
         hardware_id,
         owner_id,
         owner_name,
         owner_email,
         observations_count,
         avg_rsrp,
         last_seen_at
       ]) do
    %{
      id: id,
      name: name,
      hardware_id: hardware_id,
      owner_id: owner_id,
      owner_name: owner_name,
      owner_email: owner_email,
      observations_count: observations_count,
      avg_rsrp: avg_rsrp,
      last_seen_at: DB.timestamp(last_seen_at)
    }
  end

  defp cell_observations(key, limit) do
    sql = """
    SELECT c.id::text, c.device_id::text, d.name, c.observed_at, c.received_at,
           c.pci, c.earfcn, c.rsrp, c.rsrq, c.rssi, c.sinr, c.neighbors,
           t.latitude, t.longitude, t.accuracy_m
    FROM cell_observations c
    JOIN devices d ON d.id = c.device_id
    LEFT JOIN telemetry t ON t.device_id = c.device_id AND t.recorded_at = c.observed_at
    WHERE #{@cell_key_sql}
    ORDER BY c.observed_at DESC, c.id DESC
    LIMIT $6\
    """

    DB.all(DB.query(sql, cell_key_params(key) ++ [limit]), &decode_cell_observation/1)
  end

  defp decode_cell_observation([
         id,
         device_id,
         device_name,
         observed_at,
         received_at,
         pci,
         earfcn,
         rsrp,
         rsrq,
         rssi,
         sinr,
         neighbors,
         latitude,
         longitude,
         accuracy_m
       ]) do
    %{
      id: id,
      device_id: device_id,
      device_name: device_name,
      observed_at: DB.timestamp(observed_at),
      received_at: DB.timestamp(received_at),
      pci: pci,
      earfcn: earfcn,
      rsrp: rsrp,
      rsrq: rsrq,
      rssi: rssi,
      sinr: sinr,
      neighbors: Enum.map(neighbors, &CellObservations.decode_neighbor/1),
      latitude: latitude,
      longitude: longitude,
      accuracy_m: accuracy_m
    }
  end

  # Audit log ----------------------------------------------------------------

  @doc "One page of the audit log, newest first, optionally of one action."
  @spec list_audit_logs(Admin.audit_query()) ::
          {:ok, %{audit_logs: [map()], total: non_neg_integer()}} | {:error, DB.error()}
  def list_audit_logs(query) do
    sql = """
    WITH filtered AS (
      SELECT l.id AS log_uuid, l.id::text AS id, l.actor_owner_id::text AS actor_owner_id,
             l.actor_email, l.action, l.target_type, l.target_id::text AS target_id,
             l.metadata, l.created_at
      FROM admin_audit_logs l
      WHERE $1::text IS NULL OR l.action = $1::text
    ),
    page AS (
      SELECT * FROM filtered ORDER BY created_at DESC, log_uuid LIMIT $2 OFFSET $3
    )
    SELECT total.n,
           page.id, page.actor_owner_id, page.actor_email, page.action, page.target_type,
           page.target_id, page.metadata, page.created_at
    FROM (SELECT count(*)::int AS n FROM filtered) AS total
    LEFT JOIN page ON TRUE
    ORDER BY page.created_at DESC, page.log_uuid\
    """

    params = [query.action && Admin.action_to_string(query.action), query.limit, query.offset]

    with {:ok, {entries, total}} <- paged(DB.query(sql, params), &decode_audit_log/1),
         do: {:ok, %{audit_logs: entries, total: total}}
  end

  defp decode_audit_log([
         id,
         actor_owner_id,
         actor_email,
         action,
         target_type,
         target_id,
         metadata,
         created_at
       ]) do
    {:ok, action} = Admin.action_from_string(action)
    {:ok, target_type} = Admin.target_type_from_string(target_type)

    %{
      id: id,
      actor_owner_id: actor_owner_id,
      actor_email: actor_email,
      action: action,
      target_type: target_type,
      target_id: target_id,
      metadata: metadata,
      created_at: DB.timestamp(created_at)
    }
  end

  # Support actions ----------------------------------------------------------

  @doc """
  Make the owner `target_id` an admin or a plain owner, as `actor`.

  Locks every admin row first (in id order, so concurrent role changes
  queue instead of deadlocking), then the target's. Under those locks:
  `:forbidden` unless `actor` is still an admin (an admin demoted after
  the request was authorized cannot change roles), and demoting refuses
  with `:last_admin` unless another admin remains: two admins demoting
  each other at once leave one admin, never zero. Setting the role an
  owner already has changes nothing and writes no audit entry.
  `:not_found` if there is no such owner.
  """
  @spec set_owner_role(Owner.t(), String.t(), Owner.role()) ::
          {:ok, Owner.t()} | {:error, role_error()}
  def set_owner_role(actor, target_id, new_role) do
    DB.transaction(fn ->
      with {:ok, admin_ids} <- lock_admins(),
           :ok <- check_still_admin(actor, admin_ids),
           {:ok, target} <- lock_owner(target_id),
           :ok <- check_not_last_admin(target, new_role, admin_ids) do
        if target.role == new_role,
          do: {:ok, target},
          else: change_role(actor, target, new_role)
      end
    end)
  end

  defp lock_admins do
    sql = "SELECT id::text FROM owners WHERE role = 'admin' ORDER BY id FOR UPDATE"
    DB.all(DB.query(sql, []), fn [id] -> id end)
  end

  defp check_still_admin(actor, admin_ids),
    do: if(actor.id in admin_ids, do: :ok, else: {:error, :forbidden})

  defp lock_owner(owner_id) do
    sql =
      "SELECT " <> Owners.qualified_columns("o") <> " FROM owners o WHERE o.id = $1 FOR UPDATE"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(owner_id)]), :not_found),
         do: {:ok, Owners.decode_row(row)}
  end

  # Demoting an admin needs another admin, locked by `lock_admins/1`, to stay.
  defp check_not_last_admin(%{role: :admin} = target, :owner, admin_ids) do
    if Enum.any?(admin_ids, &(&1 != target.id)), do: :ok, else: {:error, :last_admin}
  end

  defp check_not_last_admin(_target, _new_role, _admin_ids), do: :ok

  defp change_role(actor, target, new_role) do
    sql =
      "UPDATE owners o SET role = $2 WHERE o.id = $1 RETURNING " <>
        Owners.qualified_columns("o")

    params = [DB.uuid_param(target.id), Owner.role_to_string(new_role)]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found),
         :ok <-
           audit(actor, :owner_role_changed, :owner, target.id, %{
             previous_role: Owner.role_to_string(target.role),
             new_role: Owner.role_to_string(new_role),
             target_email: target.email
           }) do
      {:ok, Owners.decode_row(row)}
    end
  end

  @doc """
  Delete every session of the owner `target_id` (expired ones included), as
  `actor`: their tokens stop working at once. `:not_found` if there is no
  such owner.
  """
  @spec revoke_owner_sessions(Owner.t(), String.t()) ::
          {:ok, %{owner_id: String.t(), revoked_sessions: non_neg_integer()}}
          | {:error, DB.error()}
  def revoke_owner_sessions(actor, target_id) do
    DB.transaction(fn ->
      with {:ok, target} <- get_owner(target_id),
           {:ok, %{num_rows: revoked}} <-
             DB.query("DELETE FROM owner_sessions WHERE owner_id = $1", [
               DB.uuid_param(target_id)
             ]),
           :ok <-
             audit(actor, :owner_sessions_revoked, :owner, target_id, %{
               revoked_sessions: revoked,
               target_email: target.email
             }) do
        {:ok, %{owner_id: target_id, revoked_sessions: revoked}}
      end
    end)
  end

  defp get_owner(owner_id) do
    sql = "SELECT " <> Owners.qualified_columns("o") <> " FROM owners o WHERE o.id = $1"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(owner_id)]), :not_found),
         do: {:ok, Owners.decode_row(row)}
  end

  @doc """
  Clear the lost report of any owner's device, as `actor`, with exactly the
  rules of the owner's own `DELETE /api/v1/devices/:id/lost`
  (`InternetOfDogs.DB.Devices.clear_lost_locked/3`): the report is cleared, a
  pet still in `live` cadence goes back to `normal` (bumping
  `config_version`), and the community projection is recomputed.

  The audit entry is written only when the device changed: clearing a pet
  that is not lost succeeds without one. Returns the device before and
  after, how the community map changed, and the owner to notify.
  `:not_found` if there is no such device.
  """
  @spec clear_device_lost(Owner.t(), String.t(), Time.t(), String.t()) ::
          {:ok, cleared()} | {:error, DB.error()}
  def clear_device_lost(actor, device_id, now, secret_key_base) do
    DB.transaction(fn ->
      with {:ok, locked} <- Devices.lock(device_id),
           {:ok, updated} <- Devices.clear_lost_locked(locked, now, secret_key_base),
           :ok <- audit_lost_cleared(actor, updated, now) do
        {:ok, Map.put(updated, :owner_id, locked.device.owner_id)}
      end
    end)
  end

  defp audit_lost_cleared(_actor, %{before: same, after: same}, _now), do: :ok

  defp audit_lost_cleared(actor, %{before: before, after: changed}, now) do
    audit(actor, :device_lost_cleared, :device, before.id, %{
      device_name: before.name,
      owner_id: before.owner_id,
      was_lost: before.is_lost,
      was_effectively_lost:
        Community.effectively_lost?(before.is_lost, before.lost_expires_at, now),
      lost_expires_at: before.lost_expires_at && Time.to_rfc3339(before.lost_expires_at),
      tracking_mode_reverted: before.config.tracking_mode != changed.config.tracking_mode
    })
  end

  @doc """
  Requeue a `dead_letter` delivery, as `actor`: it becomes `pending` and due
  now, with its attempts, error and status code reset (it keeps its
  `max_attempts`). The caller then wakes the delivery worker.
  `:not_dead_letter` for a pending or delivered delivery, `:not_found` if
  there is no such delivery.
  """
  @spec retry_delivery(Owner.t(), String.t()) :: {:ok, map()} | {:error, retry_error()}
  def retry_delivery(actor, delivery_id) do
    DB.transaction(fn ->
      lock_sql =
        "SELECT status, attempts, alert_id::text, channel, owner_id::text " <>
          "FROM alert_deliveries WHERE id = $1 FOR UPDATE"

      retry_sql = """
      UPDATE alert_deliveries
           SET status = 'pending', attempts = 0, next_attempt_at = NOW(),
               dead_lettered_at = NULL, last_error = NULL, last_status_code = NULL
           WHERE id = $1 AND status = 'dead_letter'
           RETURNING id\
      """

      id = DB.uuid_param(delivery_id)

      with {:ok, [status, attempts, alert_id, channel, owner_id]} <-
             DB.one(DB.query(lock_sql, [id]), :not_found),
           :ok <- if(status == "dead_letter", do: :ok, else: {:error, :not_dead_letter}),
           {:ok, _} <- DB.one(DB.query(retry_sql, [id]), :not_dead_letter),
           :ok <-
             audit(actor, :delivery_retried, :delivery, delivery_id, %{
               alert_id: alert_id,
               channel: channel,
               owner_id: owner_id,
               previous_attempts: attempts
             }),
           {:ok, {[retried], _total}} <- delivery_rows(%{delivery_id: delivery_id}, 1, 0) do
        {:ok, retried}
      end
    end)
  end

  # Shared -------------------------------------------------------------------

  @doc """
  Write the audit entry of a support action by `actor`. Call it in the
  transaction of the action.
  """
  @spec audit(Owner.t(), Admin.audit_action(), Admin.target_type(), String.t(), map()) ::
          :ok | {:error, DB.error()}
  def audit(actor, action, target_type, target_id, metadata) do
    sql =
      "INSERT INTO admin_audit_logs " <>
        "(actor_owner_id, actor_email, action, target_type, target_id, metadata) " <>
        "VALUES ($1, $2, $3, $4, $5, $6)"

    params = [
      DB.uuid_param(actor.id),
      actor.email,
      Admin.action_to_string(action),
      Admin.target_type_to_string(target_type),
      DB.uuid_param(target_id),
      metadata
    ]

    with {:ok, _} <- DB.query(sql, params), do: :ok
  end

  # A case-insensitive substring pattern for `ILIKE ... ESCAPE '\'`, with
  # the pattern characters of the search text escaped.
  defp like_pattern(nil), do: nil

  defp like_pattern(text),
    do: "%" <> String.replace(text, ["\\", "%", "_"], &("\\" <> &1)) <> "%"

  @doc """
  A listing statement's rows: the filtered total, then a page row per
  item. The total comes from a one-row subquery left-joined to the page,
  so an empty page still yields one row, whose page columns are `NULL`.
  """
  @spec paged({:ok, Postgrex.Result.t()} | {:error, DB.error()}, (list() -> item)) ::
          {:ok, {[item], non_neg_integer()}} | {:error, DB.error()}
        when item: var
  def paged({:ok, %{rows: [[total, nil | _]]}}, _decode), do: {:ok, {[], total}}

  def paged({:ok, %{rows: rows}}, decode) do
    [[total | _] | _] = rows
    {:ok, {Enum.map(rows, fn [_total | row] -> decode.(row) end), total}}
  end

  def paged({:error, _} = error, _decode), do: error
end
