defmodule InternetOfDogsWeb.Responses do
  @moduledoc """
  JSON responses shared by all handlers.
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

  @doc """
  `401 {"error": "Authentication required"}` with `www-authenticate:
  Bearer`, the response for a request without a valid owner session.
  """
  @spec unauthorized(Plug.Conn.t()) :: Plug.Conn.t()
  def unauthorized(conn) do
    conn
    |> put_resp_header("www-authenticate", "Bearer")
    |> error(401, "Authentication required")
  end

  @doc """
  `429` with `retry-after`, for a client over a rate limit for another
  `seconds`. Never cacheable (RFC 6585): it is about this client only.
  """
  @spec too_many_requests(Plug.Conn.t(), pos_integer()) :: Plug.Conn.t()
  def too_many_requests(conn, seconds) do
    conn
    |> put_resp_header("retry-after", Integer.to_string(seconds))
    |> no_store()
    |> error(429, "Too many requests, try again later")
  end

  @doc """
  Mark a response that carries a secret (a collar or session token, or the
  account) as not cacheable: `cache-control: no-store`. Call before sending.
  """
  @spec no_store(Plug.Conn.t()) :: Plug.Conn.t()
  def no_store(conn), do: put_resp_header(conn, "cache-control", "no-store")

  @doc "`204 No Content` with an empty body."
  @spec no_content(Plug.Conn.t()) :: Plug.Conn.t()
  def no_content(conn), do: send_resp(conn, 204, "")

  @doc "`405` with an `allow` header listing the accepted methods."
  @spec method_not_allowed(Plug.Conn.t(), String.t()) :: Plug.Conn.t()
  def method_not_allowed(conn, allow) do
    conn
    |> put_resp_header("allow", allow)
    |> error(405, "Method not allowed")
  end

  @doc """
  Fallback for database failures a handler did not handle itself:
  `:not_found` is `404`, `:conflict` `409`, a rejected geometry `400` with
  its message; anything else is logged and reported as an opaque `500`.
  """
  @spec database_error(Plug.Conn.t(), term()) :: Plug.Conn.t()
  def database_error(conn, :not_found), do: not_found(conn, "Not found")
  def database_error(conn, :conflict), do: conflict(conn, "Conflict")
  def database_error(conn, {:invalid_geometry, message}), do: bad_request(conn, message)

  def database_error(conn, reason) do
    Logger.error("Database query failed: " <> inspect(reason))
    error(conn, 500, "Internal server error")
  end
end
