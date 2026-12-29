defmodule InternetOfDogsWeb.Guards do
  @moduledoc """
  Request checks shared by the handlers. Each returns `{:ok, value}` (or `:ok`)
  or `{:halt, conn}` with the error response already sent, for use in `with`.
  """

  alias InternetOfDogs.{Context, RateLimiter}
  alias InternetOfDogs.DB.Devices
  alias InternetOfDogs.Domain.{Device, Owner, QueryParams, Uuid}
  alias InternetOfDogsWeb.{ClientIp, Responses}

  @minute_ms 60_000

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
  Count this request as one use of `key`, which has `limit` of them per
  `window_ms`, halting with `429` and `retry-after` when they are used up.
  """
  @spec rate_limit(Plug.Conn.t(), term(), pos_integer(), pos_integer()) ::
          :ok | {:halt, Plug.Conn.t()}
  def rate_limit(conn, key, limit, window_ms) do
    case RateLimiter.hit(key, limit, window_ms) do
      :ok -> :ok
      {:limited, seconds} -> {:halt, Responses.too_many_requests(conn, seconds)}
    end
  end

  @doc """
  The `TELEMETRY_UPLOADS_PER_MINUTE` limit of one collar: by the token it
  presents (`{:token, digest}`), or by the device it names when it presents
  none (`{:device, id}`).
  """
  @spec limit_uploads(Plug.Conn.t(), {:token | :device, String.t()}) ::
          :ok | {:halt, Plug.Conn.t()}
  def limit_uploads(conn, collar) do
    rate_limit(
      conn,
      {:telemetry, collar},
      Context.get().request_rate_limits.telemetry,
      @minute_ms
    )
  end

  @doc """
  The `AUTH_REQUESTS_PER_MINUTE` limit of the sign-in routes, all counted
  together for one client address (`InternetOfDogsWeb.ClientIp`): nobody is
  signed in yet.
  """
  @spec limit_sign_in(Plug.Conn.t()) :: :ok | {:halt, Plug.Conn.t()}
  def limit_sign_in(conn) do
    limit_auth(conn, {:address, ClientIp.key(conn, Context.get().trusted_proxy_count)})
  end

  @doc "The `AUTH_REQUESTS_PER_MINUTE` limit of one owner's account routes."
  @spec limit_account(Plug.Conn.t(), Owner.t()) :: :ok | {:halt, Plug.Conn.t()}
  def limit_account(conn, owner), do: limit_auth(conn, {:owner, owner.id})

  defp limit_auth(conn, client),
    do: rate_limit(conn, {:auth, client}, Context.get().request_rate_limits.auth, @minute_ms)

  @doc """
  The query parameters of a request: every pair in order (the first of a
  repeated key wins), percent-decoded; a malformed query string counts as
  empty.
  """
  @spec query_params(Plug.Conn.t()) :: QueryParams.params()
  def query_params(conn), do: QueryParams.from_query_string(conn.query_string)
end
