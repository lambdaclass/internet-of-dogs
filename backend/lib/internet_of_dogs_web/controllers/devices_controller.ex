defmodule InternetOfDogsWeb.DevicesController do
  @moduledoc """
  Device endpoints. Every route requires an owner session and only ever
  touches the caller's own devices: another owner's device answers `404`,
  exactly like one that does not exist.
  """

  use Phoenix.Controller, formats: [:json]

  import Plug.Conn, only: [put_resp_header: 3]

  alias InternetOfDogs.{Context, Events}
  alias InternetOfDogs.DB.Devices
  alias InternetOfDogs.Domain.{Device, DeviceConfig, DeviceToken, Sharing, Time}
  alias InternetOfDogsWeb.{Auth, Guards, JsonBody, LinkedReports, Responses}

  @doc """
  `POST /api/v1/devices`

  The response is the only place the new collar token ever appears: only
  its SHA-256 digest is stored, and the `device_created` event carries the
  device without it.
  """
  def create(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, conn, payload} <- JsonBody.read(conn, &Device.decode_request/1),
         {:ok, new} <- Guards.valid(conn, Device.validate(payload)) do
      token = DeviceToken.generate()

      case Devices.create(owner.id, new, DeviceToken.hash(token)) do
        {:ok, created} ->
          Events.publish({:device_created, owner.id, created})

          conn
          |> Responses.no_store()
          |> Responses.json(201, Device.with_token_to_json(created, token))

        {:error, :conflict} ->
          Responses.conflict(conn, "A device with this hardware_id already exists")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/devices`: the caller's devices only, favorites first, then
  newest first.
  """
  def index(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn) do
      case Devices.list_for_owner(owner.id) do
        {:ok, devices} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"devices", Enum.map(devices, &Device.to_json/1)}])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/devices/:id`"
  def show(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, device} <- Guards.owned_device(conn, owner, id) do
      Responses.json(conn, 200, Device.to_json(device))
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`DELETE /api/v1/devices/:id`"
  def delete(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id") do
      case Devices.delete(id, owner.id) do
        {:ok, %{was_published: was_published}} ->
          Events.publish({:device_deleted, owner.id, id})
          if was_published, do: Events.publish({:community_pet_removed, owner.id, id})
          Responses.no_content(conn)

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/devices/:id/rotate-token`

  Replaces the collar token; the previous one stops working immediately.
  Nothing is broadcast, so the new token only reaches the caller.
  """
  def rotate_token(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id") do
      token = DeviceToken.generate()

      case Devices.set_token_hash(id, owner.id, DeviceToken.hash(token)) do
        :ok ->
          conn
          |> Responses.no_store()
          |> Responses.json(
            200,
            Jason.OrderedObject.new([{"device_id", id}, {"device_token", token}])
          )

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/devices/:id/config`"
  def show_config(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, device} <- Guards.owned_device(conn, owner, id) do
      Responses.json(conn, 200, DeviceConfig.to_json(device.config))
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `PATCH /api/v1/devices/:id/config`

  The configuration, including `tracking_mode`, is private: `live` is only
  the collar's wake cadence, so no change here ever affects or publishes
  anything on the community map. Reporting a pet lost is
  `POST /api/v1/devices/:id/lost`.
  """
  def update_config(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &DeviceConfig.decode_patch/1),
         {:ok, patch} <- Guards.valid(conn, DeviceConfig.validate_patch(payload)) do
      case Devices.update_config(id, owner.id, patch) do
        {:ok, %{after: updated}} ->
          Events.publish({:config_updated, owner.id, updated.config})
          Responses.json(conn, 200, DeviceConfig.to_json(updated.config))

        {:error, {:invalid_config, message}} ->
          Responses.bad_request(conn, message)

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`PATCH /api/v1/devices/:id/sharing`"
  def update_sharing(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &Sharing.decode_patch/1),
         {:ok, patch} <- Guards.valid(conn, Sharing.validate_patch(payload)) do
      context = Context.get()

      id
      |> Devices.update_sharing(owner.id, patch, Time.now(), context.secret_key_base)
      |> respond_updated(conn, owner, true)
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/devices/:id/lost` with an optional body
  `{"ttl_hours": 1..168}` (default 24).

  Reports the pet lost: other owners see it at its exact position for
  `ttl_hours` (unless it is `private`), and the collar switches to `live`
  cadence. Reporting a pet that is already lost renews the report.
  """
  def mark_lost(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, conn, payload} <-
           JsonBody.read_optional(
             conn,
             &Device.decode_lost_request/1,
             Device.empty_lost_request()
           ),
         {:ok, ttl_hours} <- Guards.valid(conn, Device.validate_lost_request(payload)) do
      context = Context.get()

      id
      |> Devices.mark_lost(owner.id, Time.now(), ttl_hours, context.secret_key_base)
      |> respond_updated(conn, owner, false)
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `DELETE /api/v1/devices/:id/lost`: the pet was found. Clears the lost
  report, takes the exact position off the community map, and puts a pet
  that was reported lost back into `normal` cadence. The Lost & Found
  reports linked to the device are marked as reunited. Succeeds (and
  changes nothing) for a pet that is not lost.
  """
  def clear_lost(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id") do
      cleared = Devices.clear_lost(id, owner.id, Time.now(), Context.get().secret_key_base)
      with {:ok, _cleared} <- cleared, do: LinkedReports.resolve(id)
      respond_updated(cleared, conn, owner, false)
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `PATCH /api/v1/devices/:id/favorite` with `{"is_favorite": boolean}`

  Favorites come first in `GET /api/v1/devices`; other owners never see the
  flag. Always publishes `device_updated` to the owner, even when the value
  does not change.
  """
  def update_favorite(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &Device.decode_favorite_patch/1),
         {:ok, is_favorite} <- Guards.valid(conn, Device.validate_favorite_patch(payload)) do
      case Devices.set_favorite(id, owner.id, is_favorite) do
        {:ok, updated} ->
          Events.publish({:device_updated, owner.id, updated})
          Responses.json(conn, 200, Device.to_json(updated))

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/devices/:id/ring`

  Records a request to ring the collar and answers `202`: it is stored
  (`ring_requested_at`) and published to the owner (`device_updated`), and
  nothing tells the caller whether the collar has rung. `429` with
  `retry-after` while the cooldown of the previous request
  (`Device.ring_cooldown_seconds/0`) runs. A request body is ignored.
  """
  def ring(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Device id") do
      case Devices.request_ring(id, owner.id, Time.now()) do
        {:ok, updated} ->
          Events.publish({:device_updated, owner.id, updated})

          conn
          |> Responses.no_store()
          |> Responses.json(
            202,
            Jason.OrderedObject.new([
              {"device", Device.to_json(updated)},
              {"ring_requested_at", Time.to_rfc3339(updated.ring_requested_at)},
              {"delivery", "queued"},
              {"cooldown_seconds", Device.ring_cooldown_seconds()}
            ])
          )

        {:error, {:rate_limited, retry_after}} ->
          conn
          |> put_resp_header("retry-after", Integer.to_string(retry_after))
          |> Responses.no_store()
          |> Responses.error(
            429,
            "Collar was rung recently; wait #{retry_after}s before ringing again"
          )

        {:error, :not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  # Publish a committed sharing or lost update and answer with the device:
  # `device_updated` (always for sharing, otherwise only if the device
  # changed), then `config_updated` if its configuration changed, both to
  # the owner only; then the community event, if what other owners see
  # changed.
  defp respond_updated({:ok, updated}, conn, owner, always_publish) do
    %{before: before, after: changed, community: community} = updated

    if always_publish or before != changed,
      do: Events.publish({:device_updated, owner.id, changed})

    if before.config != changed.config,
      do: Events.publish({:config_updated, owner.id, changed.config})

    Events.publish_community(owner.id, changed.id, community)
    Responses.json(conn, 200, Device.to_json(changed))
  end

  defp respond_updated({:error, :not_found}, conn, _owner, _always_publish),
    do: Responses.not_found(conn, "Device not found")

  defp respond_updated({:error, error}, conn, _owner, _always_publish),
    do: Responses.database_error(conn, error)
end
