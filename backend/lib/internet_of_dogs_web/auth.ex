defmodule InternetOfDogsWeb.Auth do
  @moduledoc """
  Owner authentication for dashboard requests.

  The session token comes from `Authorization: Bearer pts_...` or the
  `pt_session` cookie (`InternetOfDogs.Domain.SessionToken.from_headers/1`);
  only its SHA-256 digest is looked up, and only unexpired sessions count.
  Missing, malformed, unknown and expired tokens, and collar `ptk_` tokens,
  all get the same `401 {"error": "Authentication required"}` with
  `www-authenticate: Bearer`.

  Browsers attach the cookie to every same-site request, so a state
  changing request authenticated by the cookie must also come from this
  origin when it has an `Origin` header (`403 Cross-origin request
  rejected` otherwise). Bearer tokens are never sent automatically, so they
  need no such check.

  Platform admin routes (`/api/v1/admin/*`) use `require_admin/1`: the same
  checks, then `403 {"error": "Admin access required"}` for an owner whose
  `role` is not `admin`. Every response it sends is `cache-control:
  no-store`.

  Every check returns `{:ok, value}` or `{:halt, conn}` with the error
  response already sent, for use in `with`.
  """

  alias InternetOfDogs.DB.Owners
  alias InternetOfDogs.Domain.{Owner, SessionToken, Url}
  alias InternetOfDogsWeb.Responses

  @typedoc "An authenticated request: the owner and the digest of its session token."
  @type session :: %{owner: Owner.t(), token_hash: String.t()}

  @doc "Continue with the authenticated owner, or halt with `401`/`403`."
  @spec require_owner(Plug.Conn.t()) :: {:ok, Owner.t()} | {:halt, Plug.Conn.t()}
  def require_owner(conn) do
    with {:ok, session} <- require_session(conn), do: {:ok, session.owner}
  end

  @doc """
  Continue with the authenticated platform admin, or halt: `401` and the
  cross-origin `403` exactly like `require_owner/1`, then `403 Admin access
  required` for an owner who is not an admin. Every halt is `cache-control:
  no-store`.
  """
  @spec require_admin(Plug.Conn.t()) :: {:ok, Owner.t()} | {:halt, Plug.Conn.t()}
  def require_admin(conn) do
    conn = Responses.no_store(conn)
    with {:ok, owner} <- require_owner(conn), do: authorize_admin(conn, owner)
  end

  @doc """
  The role check of `require_admin/1`, for an owner already authenticated:
  `{:ok, owner}` for an admin, else `{:halt, conn}` with `403 Admin access
  required` (`cache-control: no-store`).
  """
  @spec authorize_admin(Plug.Conn.t(), Owner.t()) :: {:ok, Owner.t()} | {:halt, Plug.Conn.t()}
  def authorize_admin(conn, owner) do
    if Owner.admin?(owner) do
      {:ok, owner}
    else
      {:halt, conn |> Responses.no_store() |> Responses.error(403, "Admin access required")}
    end
  end

  @doc "Continue with the authenticated session, or halt with the error of `authenticate/3`."
  @spec require_session(Plug.Conn.t()) :: {:ok, session()} | {:halt, Plug.Conn.t()}
  def require_session(conn) do
    case authenticate(conn.method, conn.req_headers) do
      {:ok, session} -> {:ok, session}
      {:error, respond} -> {:halt, respond.(conn)}
    end
  end

  @doc """
  The session of a request to a public route, or `nil` for a visitor.

  A cookie whose session expired is a visitor's: a browser keeps sending
  it, and the page cannot delete it. A bearer token was sent on purpose, so
  one that does not work gets the usual `401`. A write authenticated by the
  cookie must still come from this origin (`403`).
  """
  @spec optional_session(Plug.Conn.t()) :: {:ok, session() | nil} | {:halt, Plug.Conn.t()}
  def optional_session(conn) do
    case resolve(conn.method, conn.req_headers) do
      {:ok, session} -> {:ok, session}
      {:error, :no_session} -> {:ok, nil}
      {:error, {:unknown_session, :cookie}} -> {:ok, nil}
      {:error, reason} -> {:halt, respond(conn, reason)}
    end
  end

  @doc """
  Resolve the owner session presented in request headers. On failure,
  returns the function that sends the error response (`401`, `403`, or the
  database error), so WebSocket handshakes can reuse it.
  """
  @spec authenticate(String.t(), [{String.t(), String.t()}]) ::
          {:ok, session()} | {:error, (Plug.Conn.t() -> Plug.Conn.t())}
  def authenticate(method, headers) do
    with {:error, reason} <- resolve(method, headers), do: {:error, &respond(&1, reason)}
  end

  defp respond(conn, :no_session), do: Responses.unauthorized(conn)
  defp respond(conn, {:unknown_session, _source}), do: Responses.unauthorized(conn)

  defp respond(conn, :cross_origin),
    do: Responses.error(conn, 403, "Cross-origin request rejected")

  defp respond(conn, {:database, error}), do: Responses.database_error(conn, error)

  defp resolve(method, headers) do
    case SessionToken.from_headers(headers) do
      nil ->
        {:error, :no_session}

      {token, source} ->
        safe_method = method in ["GET", "HEAD"]

        if source == :cookie and not safe_method and
             not same_origin?(header(headers, "origin"), header(headers, "host")) do
          {:error, :cross_origin}
        else
          token_hash = SessionToken.hash(token)

          case Owners.find_by_session(token_hash) do
            {:ok, owner} -> {:ok, %{owner: owner, token_hash: token_hash}}
            {:error, :not_found} -> {:error, {:unknown_session, source}}
            {:error, error} -> {:error, {:database, error}}
          end
        end
    end
  end

  @doc """
  Whether a browser request may proceed, given its `Origin` and `Host`
  headers (`nil` when absent).

  Browsers do not apply CORS to WebSockets or to cookies on simple
  requests, so without this check another web page could act with the
  owner's session cookie (cross-site WebSocket hijacking, CSRF). Browsers
  always send `Origin` on WebSocket handshakes and state changing requests;
  requests without it come from scripts and other non-browser clients and
  are allowed. The origin's `host[:port]` must equal the `Host` header,
  case-insensitively; a port is only compared when the origin spells it
  out (no default port is filled in).
  """
  @spec same_origin?(String.t() | nil, String.t() | nil) :: boolean()
  def same_origin?(nil, _host), do: true
  def same_origin?(_origin, nil), do: false

  def same_origin?(origin, host) do
    case origin_authority(origin) do
      # Host names compare without ASCII case; both headers are raw bytes.
      {:ok, authority} -> String.downcase(authority, :ascii) == String.downcase(host, :ascii)
      :error -> false
    end
  end

  # `host` or `host:port` of an origin, with IPv6 literals in brackets as
  # they appear in a `Host` header.
  defp origin_authority(origin) do
    case Url.parse(origin) do
      {:ok, %{host: host, port: port}} when is_binary(host) ->
        host = if String.contains?(host, ":"), do: "[" <> host <> "]", else: host

        case port do
          nil -> {:ok, host}
          port -> {:ok, host <> ":" <> Integer.to_string(port)}
        end

      _ ->
        :error
    end
  end

  # The first header with this (lowercase) name.
  defp header(headers, name) do
    case List.keyfind(headers, name, 0) do
      {_, value} -> value
      nil -> nil
    end
  end
end
