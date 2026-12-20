defmodule PetTrackerWeb.SafeZonesController do
  @moduledoc """
  Safe zone endpoints, scoped to the caller's own devices (`404` for any
  other device). A port of `backend/src/pet_tracker/handlers/safe_zones.gleam`.
  """

  use Phoenix.Controller, formats: [:json]

  alias PetTracker.Events
  alias PetTracker.DB.SafeZones
  alias PetTracker.Domain.SafeZone
  alias PetTrackerWeb.{Auth, Guards, JsonBody, Responses}

  @doc "`POST /api/v1/devices/:id/safe-zones`"
  def create(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &SafeZone.decode_request/1),
         {:ok, new} <- Guards.valid(conn, SafeZone.validate(payload)),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case SafeZones.create(device_id, new) do
        {:ok, zone} ->
          Events.publish({:safe_zone_created, owner.id, zone})
          Responses.json(conn, 201, SafeZone.to_json(zone))

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/devices/:id/safe-zones`"
  def index(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case SafeZones.list_for_device(device_id) do
        {:ok, zones} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"safe_zones", Enum.map(zones, &SafeZone.to_json/1)}])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`PATCH /api/v1/devices/:id/safe-zones/:zone_id`"
  def update(conn, %{"id" => raw_device_id, "zone_id" => raw_zone_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_device_id, "Device id"),
         {:ok, zone_id} <- Guards.uuid(conn, raw_zone_id, "Safe zone id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &SafeZone.decode_patch/1),
         {:ok, patch} <- Guards.valid(conn, SafeZone.validate_patch(payload)),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case SafeZones.update(device_id, zone_id, patch) do
        {:ok, zone} ->
          Events.publish({:safe_zone_updated, owner.id, zone})
          Responses.json(conn, 200, SafeZone.to_json(zone))

        {:error, :not_found} ->
          Responses.not_found(conn, "Safe zone not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`DELETE /api/v1/devices/:id/safe-zones/:zone_id`"
  def delete(conn, %{"id" => raw_device_id, "zone_id" => raw_zone_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, device_id} <- Guards.uuid(conn, raw_device_id, "Device id"),
         {:ok, zone_id} <- Guards.uuid(conn, raw_zone_id, "Safe zone id"),
         {:ok, _device} <- Guards.owned_device(conn, owner, device_id) do
      case SafeZones.delete(device_id, zone_id) do
        :ok ->
          Events.publish({:safe_zone_deleted, owner.id, device_id, zone_id})
          Responses.no_content(conn)

        {:error, :not_found} ->
          Responses.not_found(conn, "Safe zone not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end
end
