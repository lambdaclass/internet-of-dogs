defmodule PetTrackerWeb.TelemetryController do
  @moduledoc """
  Collar uploads: `POST /api/v1/telemetry` and `POST /api/v1/telemetry/batch`
  (sections 3.1 and 3.2 of `protocol/README.md`), a port of
  `backend/src/pet_tracker/handlers/telemetry.gleam`.
  """

  use Phoenix.Controller, formats: [:json]

  alias PetTracker.{Context, Ingest}
  alias PetTracker.Domain.{Alert, DeviceConfig, DeviceToken, Telemetry, TelemetryBatch, Time}
  alias PetTracker.Domain.Geofence
  alias PetTrackerWeb.{JsonBody, Responses}

  @doc "`POST /api/v1/telemetry`"
  def create(conn, _params) do
    with {:ok, conn, payload} <- JsonBody.read(conn, &Telemetry.decode_request/1),
         now = Time.now(),
         {:ok, point} <- validate(conn, Telemetry.validate(payload, now)),
         {:ok, outcome} <- ingest(conn, point.device_id, [point], now) do
      config = {"config", DeviceConfig.to_json(outcome.config)}

      case outcome.accepted do
        [ingested | _] ->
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
    with {:ok, conn, payload} <- JsonBody.read(conn, &TelemetryBatch.decode_request/1),
         now = Time.now(),
         {:ok, batch} <- validate(conn, TelemetryBatch.validate(payload, now)),
         points = TelemetryBatch.in_chronological_order(batch.points, now),
         {:ok, outcome} <- ingest(conn, batch.device_id, points, now) do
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

  defp validate(_conn, {:ok, value}), do: {:ok, value}
  defp validate(conn, {:error, message}), do: {:halt, Responses.bad_request(conn, message)}

  defp ingest(conn, device_id, points, now) do
    context = Context.get()

    result =
      Ingest.ingest(device_id, points, DeviceToken.from_headers(conn.req_headers),
        secret_key_base: context.secret_key_base,
        now: now,
        delivery_max_attempts: context.delivery_max_attempts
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

  defp ordered(pairs), do: Jason.OrderedObject.new(pairs)
end
