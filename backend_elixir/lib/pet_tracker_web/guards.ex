defmodule PetTrackerWeb.Guards do
  @moduledoc """
  Request checks shared by the dashboard handlers (the request helpers of
  `backend/src/pet_tracker/web.gleam`). Each returns `{:ok, value}` or
  `{:halt, conn}` with the error response already sent, for use in `with`.
  """

  alias PetTracker.DB.Devices
  alias PetTracker.Domain.{Device, Owner, QueryParams, Uuid}
  alias PetTrackerWeb.Responses

  @doc """
  Parse a path segment as a UUID, halting with `400 "<name> must be a valid
  UUID"` when it is malformed.
  """
  @spec uuid(Plug.Conn.t(), String.t(), String.t()) :: {:ok, String.t()} | {:halt, Plug.Conn.t()}
  def uuid(conn, raw, name) do
    case Uuid.parse(raw) do
      {:ok, id} -> {:ok, id}
      :error -> {:halt, Responses.bad_request(conn, name <> " must be a valid UUID")}
    end
  end

  @doc """
  Load a device of `owner`, halting with `404 Device not found` when it does
  not exist or belongs to another owner, so device ids of other owners
  cannot be probed.
  """
  @spec owned_device(Plug.Conn.t(), Owner.t(), String.t()) ::
          {:ok, Device.t()} | {:halt, Plug.Conn.t()}
  def owned_device(conn, owner, id), do: owned_device(conn, owner, id, "Device not found")

  @doc "`owned_device/3` with another not-found message."
  @spec owned_device(Plug.Conn.t(), Owner.t(), String.t(), String.t()) ::
          {:ok, Device.t()} | {:halt, Plug.Conn.t()}
  def owned_device(conn, owner, id, not_found_message) do
    case Devices.get_owned(id, owner.id) do
      {:ok, device} -> {:ok, device}
      {:error, :not_found} -> {:halt, Responses.not_found(conn, not_found_message)}
      {:error, error} -> {:halt, Responses.database_error(conn, error)}
    end
  end

  @doc "Continue with a validated value, or halt with `400` and the message."
  @spec valid(Plug.Conn.t(), {:ok, value} | {:error, String.t()}) ::
          {:ok, value} | {:halt, Plug.Conn.t()}
        when value: var
  def valid(_conn, {:ok, value}), do: {:ok, value}
  def valid(conn, {:error, message}), do: {:halt, Responses.bad_request(conn, message)}

  @doc """
  The query parameters of a request, as `wisp.get_query` reads them: every
  pair in order (the first of a repeated key wins), percent-decoded; a
  malformed query string counts as empty.
  """
  @spec query_params(Plug.Conn.t()) :: QueryParams.params()
  def query_params(conn), do: QueryParams.from_query_string(conn.query_string)
end
