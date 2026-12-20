defmodule PetTrackerWeb.Responses do
  @moduledoc """
  JSON responses shared by all handlers (`web.gleam` in the Gleam backend).
  Every body is `application/json; charset=utf-8`; every error body is
  `{"error": "<message>"}`.
  """

  import Plug.Conn

  require Logger

  @spec json(Plug.Conn.t(), pos_integer(), term()) :: Plug.Conn.t()
  def json(conn, status, body) do
    conn
    |> put_resp_content_type("application/json")
    |> send_resp(status, Jason.encode_to_iodata!(body))
  end

  @spec error(Plug.Conn.t(), pos_integer(), String.t()) :: Plug.Conn.t()
  def error(conn, status, message), do: json(conn, status, %{"error" => message})

  @spec bad_request(Plug.Conn.t(), String.t()) :: Plug.Conn.t()
  def bad_request(conn, message), do: error(conn, 400, message)

  @spec not_found(Plug.Conn.t(), String.t()) :: Plug.Conn.t()
  def not_found(conn, message), do: error(conn, 404, message)

  @spec conflict(Plug.Conn.t(), String.t()) :: Plug.Conn.t()
  def conflict(conn, message), do: error(conn, 409, message)

  @doc "`405` with an `allow` header listing the accepted methods."
  @spec method_not_allowed(Plug.Conn.t(), String.t()) :: Plug.Conn.t()
  def method_not_allowed(conn, allow) do
    conn
    |> put_resp_header("allow", allow)
    |> error(405, "Method not allowed")
  end

  @doc """
  Fallback for database failures a handler did not handle itself: logged,
  and reported as an opaque `500`.
  """
  @spec database_error(Plug.Conn.t(), term()) :: Plug.Conn.t()
  def database_error(conn, :not_found), do: not_found(conn, "Not found")
  def database_error(conn, :conflict), do: conflict(conn, "Conflict")

  def database_error(conn, reason) do
    Logger.error("Database query failed: " <> inspect(reason))
    error(conn, 500, "Internal server error")
  end
end
