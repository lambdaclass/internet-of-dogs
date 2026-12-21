defmodule InternetOfDogsWeb.AlertsController do
  @moduledoc """
  A device's alerts and their acknowledgement, ported from the original
  Gleam backend.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.Events
  alias InternetOfDogs.DB.Alerts
  alias InternetOfDogs.Domain.{Alert, QueryParams}
  alias InternetOfDogsWeb.{Auth, Guards, Responses}

  @doc "`GET /api/v1/devices/:id/alerts?limit=`"
  def index(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, limit} <-
           Guards.valid(conn, QueryParams.parse_alerts_limit(Guards.query_params(conn))),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case Alerts.list_for_device(device_id, limit) do
        {:ok, alerts} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([
              {"device_id", device_id},
              {"alerts", Enum.map(alerts, &Alert.to_json/1)}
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
  `POST /api/v1/devices/:id/alerts/:alert_id/ack`

  Idempotent: acknowledging again keeps the first `acknowledged_at`. An
  alert of a device the caller does not own is `404 Alert not found`, like
  an alert that does not exist, so the endpoint keeps a single not-found
  message.
  """
  def acknowledge(conn, %{"id" => raw_device_id, "alert_id" => raw_alert_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_device_id, "Device id"),
         {:ok, alert_id} <- Guards.uuid(conn, raw_alert_id, "Alert id"),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id, "Alert not found") do
      case Alerts.acknowledge(device_id, alert_id) do
        {:ok, acknowledged} ->
          Events.publish({:alert_acknowledged, owner.id, acknowledged})
          Responses.json(conn, 200, Alert.to_json(acknowledged))

        {:error, :not_found} ->
          Responses.not_found(conn, "Alert not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end
end
