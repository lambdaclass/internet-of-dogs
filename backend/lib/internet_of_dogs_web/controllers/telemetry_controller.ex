defmodule InternetOfDogsWeb.TelemetryController do
  @moduledoc """
  Collar uploads, `POST /api/v1/telemetry` and `POST /api/v1/telemetry/batch`
  (sections 3.1 to 3.3 of `protocol/README.md`), and the owner's reads of
  them, `GET /api/v1/devices/:id/latest`, `GET /api/v1/devices/:id/history` and
  `GET /api/v1/devices/:id/cells`.

  The cell of an upload is stored privately: only `cells/2` (and the admin
  API) returns it, never the answer to the upload or a live event.

  Uploads are rate limited (`429` with `retry-after`, a transient failure to
  the collar, which keeps its points): by collar token before the body is
  read, or, for a request without one, by the device its body names. Every
  upload counts, also one that is refused.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.{Context, DeliveryWorker, Events, Ingest}
  alias InternetOfDogs.DB.CellObservations
  alias InternetOfDogs.DB.Telemetry, as: TelemetryDB

  alias InternetOfDogs.Domain.{
    Alert,
    CellObservation,
    DeviceConfig,
    DeviceToken,
    QueryParams,
    Telemetry,
    TelemetryBatch,
    Time
  }

  alias InternetOfDogs.Domain.Geofence
  alias InternetOfDogsWeb.{Auth, Guards, JsonBody, Responses}

  @doc "`POST /api/v1/telemetry`"
  def create(conn, _params) do
    token = DeviceToken.from_headers(conn.req_headers)

    with :ok <- limit_token(conn, token),
         {:ok, conn, payload} <- JsonBody.read(conn, &Telemetry.decode_request/1),
         now = Time.now(),
         {:ok, point} <- validate(conn, Telemetry.validate(payload, now)),
         :ok <- limit_device(conn, token, point.device_id),
         {:ok, outcome} <- ingest(conn, token, point.device_id, [point], point.cell, now) do
      config = {"config", DeviceConfig.to_json(outcome.config)}

      case outcome.accepted do
        [ingested | _] ->
          # The transaction has committed, so the point is safe to broadcast.
          publish(outcome, point.device_id)
          Responses.json(conn, 201, ordered(Ingest.to_json_fields(ingested) ++ [config]))

        [] ->
          Responses.json(
            conn,
            409,
            ordered([
              {"error", "Telemetry for this device and recorded_at has already been received"},
              config
            ])
          )
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`POST /api/v1/telemetry/batch`"
  def create_batch(conn, _params) do
    token = DeviceToken.from_headers(conn.req_headers)

    with :ok <- limit_token(conn, token),
         {:ok, conn, payload} <- JsonBody.read(conn, &TelemetryBatch.decode_request/1),
         now = Time.now(),
         {:ok, batch} <- validate(conn, TelemetryBatch.validate(payload, now)),
         :ok <- limit_device(conn, token, batch.device_id),
         points = TelemetryBatch.in_chronological_order(batch.points, now),
         {:ok, outcome} <- ingest(conn, token, batch.device_id, points, batch.cell, now) do
      counts = [
        {"accepted", length(outcome.accepted)},
        {"duplicates", outcome.duplicates}
      ]

      config = {"config", DeviceConfig.to_json(outcome.config)}

      case List.last(outcome.accepted) do
        nil ->
          Responses.json(
            conn,
            409,
            ordered(
              [{"error", "All telemetry points in batch have already been received"}] ++
                counts ++ [config]
            )
          )

        newest ->
          publish(outcome, batch.device_id)

          Responses.json(
            conn,
            201,
            ordered(
              counts ++
                [
                  {"telemetry", Enum.map(outcome.accepted, &Telemetry.to_json(&1.telemetry))},
                  {"geofence_status",
                   Enum.map(newest.geofence_status, &Geofence.status_to_json/1)},
                  {"alerts_triggered",
                   outcome.accepted
                   |> Enum.flat_map(& &1.alerts_triggered)
                   |> Enum.map(&Alert.to_json/1)},
                  config
                ]
            )
          )
      end
    else
      {:halt, conn} -> conn
    end
  end

  # Broadcast a committed upload: one private `telemetry` event per stored
  # point (oldest first, so live clients draw the trail and alerts in order)
  # to the device's owner, then the community event, if the upload changed
  # what other owners see (`community_pet_updated` with the stored, sanitized
  # projection, or `community_pet_removed`). A non-lost pet that stays in its
  # cell publishes no community event at all. Devices without an owner
  # publish nothing.
  #
  # If the upload raised alerts, the delivery worker is woken up to send
  # their Web Push and webhook deliveries, enqueued by the same transaction.
  defp publish(%{owner_id: nil}, _device_id), do: :ok

  defp publish(outcome, device_id) do
    owner_id = outcome.owner_id

    if Enum.any?(outcome.accepted, &(&1.alerts_triggered != [])),
      do: DeliveryWorker.notify()

    Enum.each(outcome.accepted, &Events.publish({:telemetry_ingested, owner_id, &1}))
    Events.publish_community(owner_id, device_id, outcome.community)
  end

  defp validate(_conn, {:ok, value}), do: {:ok, value}
  defp validate(conn, {:error, message}), do: {:halt, Responses.bad_request(conn, message)}

  # The limiter keeps the digest of a token, never the token.
  defp limit_token(_conn, nil), do: :ok
  defp limit_token(conn, token), do: Guards.limit_uploads(conn, {:token, DeviceToken.hash(token)})

  defp limit_device(conn, nil, device_id), do: Guards.limit_uploads(conn, {:device, device_id})
  defp limit_device(_conn, _token, _device_id), do: :ok

  defp ingest(conn, token, device_id, points, cell, now) do
    context = Context.get()

    result =
      Ingest.ingest(device_id, points, token,
        secret_key_base: context.secret_key_base,
        now: now,
        delivery_max_attempts: context.delivery_max_attempts,
        cell: cell
      )

    case result do
      {:ok, outcome} -> {:ok, outcome}
      {:error, error} -> {:halt, ingest_error_response(conn, error)}
    end
  end

  @doc """
  The response for an ingestion failure. The device is checked before the
  token, so an unknown device is `404` whether or not a token was sent. The
  status codes are part of the collar protocol
  (`protocol/vectors/status_outcomes.json`).
  """
  @spec ingest_error_response(Plug.Conn.t(), Ingest.error() | term()) :: Plug.Conn.t()
  def ingest_error_response(conn, :unknown_device),
    do: Responses.not_found(conn, "Device not found")

  def ingest_error_response(conn, :missing_token) do
    conn
    |> put_resp_header("www-authenticate", "Bearer")
    |> Responses.error(401, "Missing device token")
  end

  def ingest_error_response(conn, :invalid_token),
    do: Responses.error(conn, 403, "Invalid device token")

  def ingest_error_response(conn, {:database, error}), do: Responses.database_error(conn, error)
  def ingest_error_response(conn, other), do: Responses.database_error(conn, other)

  @doc "`GET /api/v1/devices/:id/latest`"
  def latest(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case TelemetryDB.latest(device_id) do
        {:ok, point} ->
          Responses.json(conn, 200, ordered([{"telemetry", Telemetry.to_json(point)}]))

        {:error, :not_found} ->
          Responses.not_found(conn, "No telemetry found for device")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/devices/:id/history?from=&to=&limit=`"
  def history(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, query} <- Guards.valid(conn, QueryParams.parse_history(Guards.query_params(conn))),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case TelemetryDB.history(device_id, query) do
        {:ok, points} ->
          Responses.json(
            conn,
            200,
            ordered([
              {"device_id", device_id},
              {"count", length(points)},
              {"points", Enum.map(points, &Telemetry.to_json/1)}
            ])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/devices/:id/cells?from=&to=&limit=`: the cells the collar
  reported, newest first. Not cacheable: a cell identity is a coarse location.
  """
  def cells(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, query} <- Guards.valid(conn, QueryParams.parse_history(Guards.query_params(conn))),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case CellObservations.list(device_id, query) do
        {:ok, observations} ->
          Responses.json(conn, 200, CellObservation.list_to_json(device_id, observations))

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  defp ordered(pairs), do: Jason.OrderedObject.new(pairs)
end
