defmodule InternetOfDogsWeb.LiveSocketController do
  @moduledoc """
  WebSocket endpoints for live updates (this module runs the handshake,
  `InternetOfDogsWeb.LiveSocket` the connection):

  - `GET /api/v1/ws`: every event about the owner's devices, plus community
    map events about other owners' pets;
  - `GET /api/v1/devices/:id/ws`: only events about that device of the
    owner;
  - `GET /api/v1/community/ws`: only events about Lost & Found reports, for
    anyone (no session is looked at).

  The router sends every method here; the checks run in this order, each
  answering with the API's JSON error:

  1. the method must be `GET` (`405`, `allow: GET`; HEAD included, it is
     checked before `Plug.Head` rewrote it);
  2. a browser handshake must be same-origin (`403 Cross-origin WebSocket
     connections are not allowed`), against cross-site WebSocket hijacking;
  3. except on the public socket, an owner session is required (the
     `pt_session` cookie, which browsers send with the handshake, or
     `Authorization: Bearer pts_...`; `401`);
  4. for a device socket, a valid id (`400`) of a device the owner has
     (`404`, also for another owner's device);
  5. it must be a WebSocket upgrade (`426`, `upgrade: websocket`) rather
     than a plain HTTP request. A malformed handshake (no key, wrong
     version) then gets a bare `400`.

  On success the connection is handed to `InternetOfDogsWeb.LiveSocket`. Bandit
  writes `101 Switching Protocols` itself after the plug pipeline returns,
  without running `before_send` callbacks, so the request log line is
  written here.
  """

  use Phoenix.Controller, formats: [:json]

  require Logger

  alias InternetOfDogs.DB.Devices
  alias InternetOfDogs.Domain.Uuid
  alias InternetOfDogsWeb.{Auth, LiveSocket, Responses}

  @doc "`GET /api/v1/ws`"
  def account(conn, _params) do
    with :ok <- require_get(conn),
         :ok <- require_same_origin(conn),
         {:ok, owner} <- require_owner(conn),
         :ok <- require_upgrade(conn) do
      upgrade(conn, {:owner_feed, owner.id, true})
    else
      {:halt, conn} -> conn
    end
  end

  # Anyone can open a public socket, so a silent one does not stay open. The
  # web app pings more often than this.
  @public_idle_timeout_ms 120_000

  @doc "`GET /api/v1/community/ws`"
  def community(conn, _params) do
    with :ok <- require_get(conn),
         :ok <- require_same_origin(conn),
         :ok <- require_upgrade(conn) do
      upgrade(conn, :public_reports, @public_idle_timeout_ms)
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/devices/:id/ws`"
  def device(conn, %{"id" => raw_id}) do
    with :ok <- require_get(conn),
         :ok <- require_same_origin(conn),
         {:ok, owner} <- require_owner(conn),
         {:ok, device_id} <- require_device(conn, owner, raw_id),
         :ok <- require_upgrade(conn) do
      upgrade(conn, {:owner_device_only, owner.id, device_id})
    else
      {:halt, conn} -> conn
    end
  end

  defp require_get(conn) do
    case Map.get(conn.private, :internet_of_dogs_method, conn.method) do
      "GET" -> :ok
      _ -> {:halt, Responses.method_not_allowed(conn, "GET")}
    end
  end

  defp require_same_origin(conn) do
    if Auth.same_origin?(header(conn, "origin"), header(conn, "host")),
      do: :ok,
      else:
        {:halt, Responses.error(conn, 403, "Cross-origin WebSocket connections are not allowed")}
  end

  defp require_owner(conn) do
    case Auth.authenticate("GET", conn.req_headers) do
      {:ok, session} -> {:ok, session.owner}
      {:error, respond} -> {:halt, respond.(conn)}
    end
  end

  # Another owner's device is `404`, exactly like a device that does not
  # exist.
  defp require_device(conn, owner, raw_id) do
    case Uuid.parse(raw_id) do
      :error ->
        {:halt, Responses.bad_request(conn, "Device id must be a valid UUID")}

      {:ok, id} ->
        case Devices.get_owned(id, owner.id) do
          {:ok, _device} -> {:ok, id}
          {:error, :not_found} -> {:halt, Responses.not_found(conn, "Device not found")}
          {:error, error} -> {:halt, Responses.database_error(conn, error)}
        end
    end
  end

  # Answer plain HTTP requests to a WebSocket route with a JSON error.
  defp require_upgrade(conn) do
    upgrade? =
      case header(conn, "upgrade") do
        nil -> false
        value -> String.contains?(String.downcase(value, :ascii), "websocket")
      end

    if upgrade?,
      do: :ok,
      else:
        {:halt,
         conn
         |> put_resp_header("upgrade", "websocket")
         |> Responses.error(426, "Expected a WebSocket upgrade request")}
  end

  # No idle timeout for owners by default: browsers keep the socket alive
  # with application-level pings, and quiet scripted clients stay connected.
  defp upgrade(conn, filter, timeout \\ :infinity) do
    case WebSockAdapter.UpgradeValidation.validate_upgrade(conn) do
      :ok ->
        conn =
          WebSockAdapter.upgrade(conn, LiveSocket, filter,
            early_validate_upgrade: false,
            timeout: timeout
          )

        Logger.info("101 GET " <> conn.request_path)
        conn

      {:error, _reason} ->
        send_resp(conn, 400, "")
    end
  end

  # The first header with this (lowercase) name.
  defp header(conn, name) do
    case get_req_header(conn, name) do
      [value | _] -> value
      [] -> nil
    end
  end
end
