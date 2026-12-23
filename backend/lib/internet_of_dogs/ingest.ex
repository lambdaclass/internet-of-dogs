defmodule InternetOfDogs.Ingest do
  @moduledoc """
  Telemetry ingestion pipeline, shared by single and batch uploads.

  Everything an upload does happens in one transaction: lock the device row,
  check the collar token, then for each point (in the given order) store it,
  evaluate it against the device's safe zones and battery tier, and record
  any alerts, enqueueing one delivery per push subscription and active
  webhook of the device's owner for each (the `alert_deliveries` outbox).
  Finally the newest stored point becomes the device's `last_location` if it
  is newer than the current one, and the community projection
  (`devices.community_*`) is recomputed from it; the projection is only
  rewritten when what other owners see changes
  (`InternetOfDogs.Domain.Community.needs_update?/2`). If the upload named the
  collar's serving cell, that is stored too, with the newest stored point. The
  telemetry rows, per-zone state, battery tier, alerts, their deliveries, last
  location, projection and cell observation are committed together or not at
  all.

  The outcome says how the upload changed what other owners see
  (`community`), so the telemetry handler can publish exactly the right live
  events once the transaction has committed, and wake
  `InternetOfDogs.DeliveryWorker` when an alert fired. The worker also polls the
  outbox, so committed deliveries are sent even without that wake-up.

  The cell observation is private and deliberately not part of the outcome,
  so no response, live event or delivery built from one can carry it.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.{Alerts, CellObservations, Deliveries, Devices, Geofence, Telemetry}

  alias InternetOfDogs.Domain.{
    Alert,
    Battery,
    CellObservation,
    Community,
    DeviceConfig,
    DeviceToken
  }

  alias InternetOfDogs.Domain.Geofence, as: GeofenceDomain
  alias InternetOfDogs.Repo

  @typedoc "One stored telemetry point and what it triggered."
  @type ingested :: %{
          telemetry: InternetOfDogs.Domain.Telemetry.t(),
          geofence_status: [GeofenceDomain.zone_status()],
          alerts_triggered: [Alert.t()]
        }

  @typedoc """
  The result of a committed upload. `accepted` is oldest first;
  `duplicates` counts points skipped because the device already reported
  that `recorded_at` (geofences and battery are not evaluated for them);
  `owner_id` is `nil` for devices registered before owners existed (live
  events go to this owner only); `community` is `:unchanged` unless the
  upload advanced the device's last location *and* that changed the
  published projection.
  """
  @type outcome :: %{
          accepted: [ingested()],
          duplicates: non_neg_integer(),
          config: DeviceConfig.t(),
          owner_id: String.t() | nil,
          community: Community.diff()
        }

  @type error :: :unknown_device | :missing_token | :invalid_token | {:database, DB.error()}

  @doc """
  The JSON fields describing an ingested point, in the order the REST
  responses carry them.
  """
  @spec to_json_fields(ingested()) :: [{String.t(), term()}]
  def to_json_fields(ingested) do
    [
      {"telemetry", InternetOfDogs.Domain.Telemetry.to_json(ingested.telemetry)},
      {"geofence_status", Enum.map(ingested.geofence_status, &GeofenceDomain.status_to_json/1)},
      {"alerts_triggered", Enum.map(ingested.alerts_triggered, &Alert.to_json/1)}
    ]
  end

  @doc """
  Store points uploaded by a collar and evaluate geofences and battery tier
  for each of them.

  `points` must all belong to `device_id` and are processed in the given
  order; batch uploads sort them oldest first beforehand. `token` is the
  collar token presented with the request, if any. Options:
  `:secret_key_base` keys the approximate community positions, `:now`
  decides whether a lost report has expired, every alert's deliveries get
  `:delivery_max_attempts` attempts, and `:cell` (default `nil`) is the
  validated cell observation of the upload, stored unless every point is a
  duplicate.
  """
  @spec ingest(
          String.t(),
          [InternetOfDogs.Domain.Telemetry.new_point()],
          String.t() | nil,
          keyword()
        ) ::
          {:ok, outcome()} | {:error, error()}
  def ingest(device_id, points, token, opts) do
    secret_key_base = Keyword.fetch!(opts, :secret_key_base)
    now = Keyword.fetch!(opts, :now)
    max_attempts = Keyword.fetch!(opts, :delivery_max_attempts)
    cell = Keyword.get(opts, :cell)

    Repo.transaction(fn ->
      # Locking the device row serialises ingestion per device, which makes
      # the read-decide-write cycles on `safe_zone_states` and the battery
      # tier race free.
      with {:ok, locked} <- lock(device_id),
           :ok <- authorize(locked, token),
           {:ok, outcome} <- store_all(locked, points, secret_key_base, now, max_attempts),
           :ok <- save_cell(device_id, outcome.accepted, cell) do
        outcome
      else
        {:error, error} -> Repo.rollback(error)
      end
    end)
  rescue
    error in [DBConnection.ConnectionError, Postgrex.Error] ->
      {:error, {:database, {:query_failed, error}}}
  end

  defp lock(device_id) do
    case Devices.lock(device_id) do
      {:ok, locked} -> {:ok, locked}
      {:error, :not_found} -> {:error, :unknown_device}
      {:error, error} -> {:error, {:database, error}}
    end
  end

  defp authorize(locked, token) do
    case DeviceToken.authorize(locked.token_hash, token) do
      :authorized -> :ok
      :missing_token -> {:error, :missing_token}
      :invalid_token -> {:error, :invalid_token}
    end
  end

  defp store_all(locked, points, secret_key_base, now, max_attempts) do
    device = locked.device
    initial = %{tier: device.battery_tier, updated_at: locked.battery_tier_updated_at}

    result =
      Enum.reduce_while(points, {:ok, {initial, [], 0}}, fn point,
                                                            {:ok, {battery, accepted, duplicates}} ->
        case store_point(device, battery, point, max_attempts) do
          {:ok, :duplicate} ->
            {:cont, {:ok, {battery, accepted, duplicates + 1}}}

          {:ok, {ingested, battery}} ->
            {:cont, {:ok, {battery, [ingested | accepted], duplicates}}}

          {:error, error} ->
            {:halt, {:error, error}}
        end
      end)

    # `accepted` is newest first, so its head is the newest stored point.
    with {:ok, {battery, accepted, duplicates}} <- result,
         :ok <- save_battery(device, initial, battery),
         {:ok, community} <- advance_last_location(locked, accepted, secret_key_base, now) do
      {:ok,
       %{
         accepted: Enum.reverse(accepted),
         duplicates: duplicates,
         config: device.config,
         owner_id: device.owner_id,
         community: community
       }}
    else
      {:error, error} -> {:error, {:database, error}}
    end
  end

  # At most one observation per upload, at the time of the newest stored point
  # (`accepted` is oldest first). When every point was a duplicate, the cell
  # is too: the collar is re-sending an upload it did not see acknowledged.
  @spec save_cell(String.t(), [ingested()], CellObservation.new_observation() | nil) ::
          :ok | {:error, error()}
  defp save_cell(_device_id, _accepted, nil), do: :ok
  defp save_cell(_device_id, [], _cell), do: :ok

  defp save_cell(device_id, accepted, cell) do
    %{telemetry: newest} = List.last(accepted)

    case CellObservations.insert(device_id, newest.recorded_at, cell) do
      {:ok, _stored} -> :ok
      {:error, error} -> {:error, {:database, error}}
    end
  end

  # The tier is written once per upload, after the last point moved it.
  defp save_battery(_device, initial, initial), do: :ok
  defp save_battery(_device, _initial, %{updated_at: nil}), do: :ok

  defp save_battery(device, _initial, battery),
    do: Devices.save_battery_tier(device.id, battery.tier, battery.updated_at)

  # Make the newest stored point the device's last location unless it
  # already has a newer one, and if it moved, refresh what other owners see
  # of the device. The projection is stored only when it changes what other
  # owners see, so a non-lost pet that stays in its cell keeps its stored
  # projection (including `community_recorded_at`) and the upload publishes
  # nothing. An expired lost report counts as not lost, so the first fix
  # after expiry also takes the exact position down.
  defp advance_last_location(_locked, [], _secret_key_base, _now), do: {:ok, :unchanged}

  defp advance_last_location(locked, [%{telemetry: point} | _], secret_key_base, now) do
    device = locked.device

    case Devices.advance_last_location(
           device.id,
           point.latitude,
           point.longitude,
           point.recorded_at
         ) do
      {:ok, :unchanged} ->
        {:ok, :unchanged}

      {:ok, :advanced} ->
        moved = %{
          locked
          | last_location: %{
              latitude: point.latitude,
              longitude: point.longitude,
              recorded_at: point.recorded_at
            }
        }

        next = Devices.project(moved, device, now, secret_key_base)

        with :ok <- save_projection(device.id, locked.community, next),
             do: Devices.diff(device.id, locked.community, next)

      {:error, _} = error ->
        error
    end
  end

  defp save_projection(device_id, before, next) do
    if Community.needs_update?(before, next),
      do: Devices.save_community_projection(device_id, next),
      else: :ok
  end

  # Store one point and evaluate it. `{:ok, :duplicate}` for a point the
  # device already reported.
  defp store_point(device, battery, point, max_attempts) do
    case Telemetry.insert(point) do
      {:error, :conflict} ->
        {:ok, :duplicate}

      {:error, _} = error ->
        error

      {:ok, stored} ->
        with {:ok, evaluations} <- Geofence.evaluate(stored.device_id, stored.recorded_at),
             {:ok, zone_alerts} <- apply_evaluations(device, stored, evaluations, max_attempts),
             {:ok, battery_alert, battery} <- apply_battery(device, battery, stored, max_attempts) do
          ingested = %{
            telemetry: stored,
            geofence_status: Enum.map(evaluations, & &1.status),
            alerts_triggered: zone_alerts ++ List.wrap(battery_alert)
          }

          {:ok, {ingested, battery}}
        end
    end
  end

  defp apply_evaluations(device, point, evaluations, max_attempts) do
    evaluations
    |> Enum.reduce_while({:ok, []}, fn evaluation, {:ok, alerts} ->
      case apply_evaluation(device, point, evaluation, max_attempts) do
        {:ok, nil} -> {:cont, {:ok, alerts}}
        {:ok, alert} -> {:cont, {:ok, [alert | alerts]}}
        {:error, _} = error -> {:halt, error}
      end
    end)
    |> case do
      {:ok, alerts} -> {:ok, Enum.reverse(alerts)}
      error -> error
    end
  end

  defp apply_evaluation(device, point, evaluation, max_attempts) do
    status = evaluation.status

    save_state = fn ->
      Geofence.save_state(device.id, status.safe_zone_id, %{
        is_inside: status.inside,
        updated_at: point.recorded_at
      })
    end

    case GeofenceDomain.decide(evaluation.prior, status.inside, point.recorded_at) do
      :ignore_stale ->
        {:ok, nil}

      {:advance, nil} ->
        with :ok <- save_state.(), do: {:ok, nil}

      :record_initial ->
        with :ok <- save_state.(), do: {:ok, nil}

      {:advance, alert_type} ->
        distance =
          case evaluation.shape do
            :circle -> {:from_center, status.distance_m}
            :polygon -> {:from_boundary, status.distance_m}
          end

        with :ok <- save_state.() do
          insert_alert(device, max_attempts, %{
            device_id: device.id,
            safe_zone_id: status.safe_zone_id,
            alert_type: alert_type,
            message: Alert.message(alert_type, device.name, status.name, distance),
            latitude: point.latitude,
            longitude: point.longitude,
            recorded_at: point.recorded_at
          })
        end
    end
  end

  # Advance the in-memory battery tier for a stored point, recording an
  # alert when the battery got worse. The tier itself is persisted by
  # `store_all/5`.
  defp apply_battery(device, battery, point, max_attempts) do
    case Battery.decide(battery.tier, battery.updated_at, point.battery_pct, point.recorded_at) do
      :keep ->
        {:ok, nil, battery}

      {:advance, tier, alert_type} ->
        next = %{tier: tier, updated_at: point.recorded_at}

        # `decide/4` keeps the tier for a point without `battery_pct`, so
        # an advance always has one.
        if alert_type != nil do
          new = %{
            device_id: device.id,
            safe_zone_id: nil,
            alert_type: alert_type,
            message: Battery.alert_message(tier, device.name, point.battery_pct),
            latitude: point.latitude,
            longitude: point.longitude,
            recorded_at: point.recorded_at
          }

          with {:ok, created} <- insert_alert(device, max_attempts, new), do: {:ok, created, next}
        else
          {:ok, nil, next}
        end
    end
  end

  # Store an alert and, for a device with an owner, enqueue its external
  # deliveries in the same transaction.
  defp insert_alert(device, max_attempts, new) do
    with {:ok, created} <- Alerts.insert(new) do
      case device.owner_id do
        nil ->
          {:ok, created}

        owner_id ->
          with {:ok, _count} <- Deliveries.enqueue_for_alert(owner_id, created.id, max_attempts),
               do: {:ok, created}
      end
    end
  end
end
