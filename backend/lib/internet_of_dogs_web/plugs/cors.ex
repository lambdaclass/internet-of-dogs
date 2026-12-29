defmodule InternetOfDogsWeb.Plugs.Cors do
  @moduledoc """
  Cross-origin resource sharing, by an explicit allowlist.

  The web app is served by this API, so its pages need no CORS. Pages of
  other origins can only read a response when their origin is listed in
  `CORS_ALLOWED_ORIGINS`: none is by default, and there is no wildcard.

  - A listed origin gets itself back in `access-control-allow-origin`, with
    `access-control-allow-credentials: true`, on every response, errors
    included. `retry-after` is exposed, so a page can obey a `429`.
  - Any other origin gets no CORS header, and the browser keeps the response
    from its page. The request itself is handled as usual.
  - A preflight (`OPTIONS` with `origin` and
    `access-control-request-method`) is answered here, whatever the path:
    `204` for a listed origin, else `403`. Other `OPTIONS` requests go on to
    the router, which answers `405`.

  With a non-empty allowlist every response has `vary: Origin`, also those
  without CORS headers: a cache must not give a listed origin the copy it
  stored for another one.

  This only decides who may *read* responses. Being listed does not lift the
  same-origin check on writes with a session cookie, on the public Lost &
  Found writes or on WebSocket handshakes
  (`InternetOfDogsWeb.Auth.same_origin?/2`): a page of another origin writes
  with a bearer token.
  """

  @behaviour Plug

  import Plug.Conn

  alias InternetOfDogs.Context
  alias InternetOfDogsWeb.Responses

  # The methods the router takes, and the request headers a web client sends
  # that are not allowed without asking.
  @allow_methods "GET, HEAD, POST, PATCH, DELETE"
  @allow_headers "authorization, content-type, x-management-token"

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    allowlist = Context.get().cors_allowed_origins
    allowed = allowed_origin(conn, allowlist)
    conn = conn |> put_vary(allowlist) |> put_origin(allowed)

    if preflight?(conn), do: answer_preflight(conn, allowed), else: conn
  end

  # The request's origin when it is listed, else `nil`. The allowlist holds
  # origins the way browsers write them, so they are compared byte for byte.
  defp allowed_origin(conn, allowlist) do
    case get_req_header(conn, "origin") do
      [origin] -> if origin in allowlist, do: origin
      _ -> nil
    end
  end

  defp put_vary(conn, []), do: conn
  defp put_vary(conn, _allowlist), do: put_resp_header(conn, "vary", "Origin")

  defp put_origin(conn, nil), do: conn

  defp put_origin(conn, origin) do
    conn
    |> put_resp_header("access-control-allow-origin", origin)
    |> put_resp_header("access-control-allow-credentials", "true")
    |> put_resp_header("access-control-expose-headers", "retry-after")
  end

  defp preflight?(conn) do
    conn.method == "OPTIONS" and get_req_header(conn, "origin") != [] and
      get_req_header(conn, "access-control-request-method") != []
  end

  defp answer_preflight(conn, nil),
    do: conn |> Responses.error(403, "Origin is not allowed") |> halt()

  defp answer_preflight(conn, _origin) do
    conn
    |> put_resp_header("access-control-allow-methods", @allow_methods)
    |> put_resp_header("access-control-allow-headers", @allow_headers)
    |> Responses.no_content()
    |> halt()
  end
end
