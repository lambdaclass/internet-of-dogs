defmodule InternetOfDogs.OAuth.JwksCache do
  @moduledoc """
  Caches the JWK Sets (the id_token signing keys) of Google and Apple.

  A `GenServer` owns a protected ETS table, so cached keys are read straight
  from the table by any request process, and fetches are serialised through
  the server (concurrent sign-ins after an expiry trigger one fetch, not
  many).

  - **Expiry:** a fetched set is kept for the `Cache-Control: max-age` the
    provider sends, clamped to 60 s..86,400 s (3600 s without one).
  - **Key rotation:** when an id_token names a `kid` the cached set lacks,
    the caller asks for `refresh_keys/3`, a forced fetch. Forced fetches are
    rate-limited per provider (one per 10 s by default): a flood of
    tokens with made-up `kid`s cannot turn this server into a request
    amplifier against the provider. A rate-limited refresh returns the
    cached keys.
  - **Failures** are not cached: the next sign-in tries again. A fetcher
    that raises is a failed fetch, never a crash of the server.

  The fetcher and the clock are options of `start_link/1`, so tests run the
  cache against in-memory key sets and a fake clock.
  """

  use GenServer

  require Logger

  alias InternetOfDogs.OAuth.{Http, Jwt}

  @default_ttl_s 3600
  @min_ttl_s 60
  @max_ttl_s 86_400
  @default_min_refresh_interval_ms 10_000
  @call_timeout_ms 30_000

  @typedoc "The JWK Set of a provider and how long to keep it."
  @type fetched :: %{keys: [Jwt.jwk()], max_age_s: non_neg_integer() | nil}

  @typedoc "Fetches a JWK Set URL."
  @type fetcher :: (String.t() -> {:ok, fetched()} | {:error, term()})

  @doc """
  Options: `:name` (default `#{inspect(__MODULE__)}`, also the ETS table
  name), `:fetcher` (default `fetch/1`), `:clock` (a function returning
  milliseconds, default monotonic time) and `:min_refresh_interval_ms`
  (default #{@default_min_refresh_interval_ms}).
  """
  def start_link(opts \\ []) do
    name = Keyword.get(opts, :name, __MODULE__)
    GenServer.start_link(__MODULE__, Keyword.put(opts, :name, name), name: name)
  end

  @doc """
  The keys of `provider`, from the cache while they are fresh, else fetched
  from `jwks_url`. `opts`: `:server` (the `:name` the cache was started
  with).
  """
  @spec get_keys(atom(), String.t(), keyword()) :: {:ok, [Jwt.jwk()]} | {:error, term()}
  def get_keys(provider, jwks_url, opts \\ []) do
    server = Keyword.get(opts, :server, __MODULE__)

    case lookup(server, provider, jwks_url) do
      {:fresh, keys} -> {:ok, keys}
      _stale_or_missing -> GenServer.call(server, {:get, provider, jwks_url}, @call_timeout_ms)
    end
  end

  @doc """
  Fetch the keys of `provider` again, even if the cached ones are fresh
  (an id_token named an unknown `kid`). Rate-limited: within the minimum
  refresh interval of the previous forced refresh, the cached keys are
  returned without a request.
  """
  @spec refresh_keys(atom(), String.t(), keyword()) :: {:ok, [Jwt.jwk()]} | {:error, term()}
  def refresh_keys(provider, jwks_url, opts \\ []) do
    server = Keyword.get(opts, :server, __MODULE__)
    GenServer.call(server, {:refresh, provider, jwks_url}, @call_timeout_ms)
  end

  @doc "Forget every cached key set (tests)."
  @spec clear(keyword()) :: :ok
  def clear(opts \\ []) do
    GenServer.call(Keyword.get(opts, :server, __MODULE__), :clear)
  end

  # Server -----------------------------------------------------------------------

  @impl true
  def init(opts) do
    table =
      :ets.new(Keyword.fetch!(opts, :name), [:named_table, :protected, read_concurrency: true])

    clock = Keyword.get(opts, :clock, &monotonic_ms/0)
    :ets.insert(table, {:clock, clock})

    state = %{
      table: table,
      fetcher: Keyword.get(opts, :fetcher, &fetch/1),
      clock: clock,
      min_refresh_interval_ms:
        Keyword.get(opts, :min_refresh_interval_ms, @default_min_refresh_interval_ms),
      # provider => when its last forced refresh ran (clock milliseconds).
      last_forced: %{}
    }

    {:ok, state}
  end

  @impl true
  def handle_call({:get, provider, url}, _from, state) do
    # Another caller may have refreshed the set while this one waited.
    case lookup(state.table, provider, url, state.clock.()) do
      {:fresh, keys} -> {:reply, {:ok, keys}, state}
      _stale_or_missing -> {:reply, fetch_and_store(state, provider, url), state}
    end
  end

  def handle_call({:refresh, provider, url}, _from, state) do
    now = state.clock.()

    case Map.get(state.last_forced, provider) do
      last when is_integer(last) and now - last < state.min_refresh_interval_ms ->
        {:reply, cached_or_error(state.table, provider, url), state}

      _ ->
        state = put_in(state.last_forced[provider], now)
        {:reply, fetch_and_store(state, provider, url), state}
    end
  end

  def handle_call(:clear, _from, state) do
    :ets.match_delete(state.table, {{:keys, :_}, :_, :_, :_})
    {:reply, :ok, %{state | last_forced: %{}}}
  end

  defp monotonic_ms, do: System.monotonic_time(:millisecond)

  defp fetch_and_store(state, provider, url) do
    case safe_fetch(state.fetcher, url) do
      {:ok, %{keys: keys} = fetched} when is_list(keys) ->
        expires_at = state.clock.() + ttl_s(Map.get(fetched, :max_age_s)) * 1000
        :ets.insert(state.table, {{:keys, provider}, url, keys, expires_at})
        {:ok, keys}

      {:error, reason} = error ->
        Logger.warning("Could not fetch the #{provider} JWK Set: " <> inspect(reason))
        error

      other ->
        {:error, {:unexpected_fetch_result, other}}
    end
  end

  # A failing fetch must never crash the server: restarts would empty the
  # cache, and repeated ones would exhaust the supervisor's restart budget.
  defp safe_fetch(fetcher, url) do
    fetcher.(url)
  catch
    kind, reason -> {:error, {:fetch_crashed, kind, reason}}
  end

  defp cached_or_error(table, provider, url) do
    case :ets.lookup(table, {:keys, provider}) do
      [{_key, ^url, keys, _expires_at}] -> {:ok, keys}
      _ -> {:error, :rate_limited}
    end
  end

  # Any process reads the table directly. The clock is stored in the table
  # too, so readers compare `expires_at` against the clock it was set with.
  defp lookup(table, provider, url) do
    [{:clock, clock}] = :ets.lookup(table, :clock)
    lookup(table, provider, url, clock.())
  rescue
    # The server is not running (yet): let the call report it.
    ArgumentError -> :missing
  end

  defp lookup(table, provider, url, now) do
    case :ets.lookup(table, {:keys, provider}) do
      [{_key, ^url, keys, expires_at}] when expires_at > now -> {:fresh, keys}
      [_entry] -> :stale
      [] -> :missing
    end
  end

  @doc """
  The clamped cache lifetime, in seconds, of a `max-age` (`nil`: none
  sent).
  """
  @spec ttl_s(non_neg_integer() | nil) :: pos_integer()
  def ttl_s(nil), do: @default_ttl_s
  def ttl_s(max_age) when is_integer(max_age), do: max_age |> max(@min_ttl_s) |> min(@max_ttl_s)

  @doc """
  The `max-age` of a `Cache-Control` header value, or `nil` when it has
  none (or an unparsable one).
  """
  @spec parse_max_age(String.t() | nil) :: non_neg_integer() | nil
  def parse_max_age(nil), do: nil

  def parse_max_age(cache_control) do
    cache_control
    |> String.split(",")
    |> Enum.find_value(fn directive ->
      case directive |> String.trim() |> String.downcase() |> String.split("=", parts: 2) do
        ["max-age", value] ->
          case Integer.parse(String.trim(value, "\"")) do
            {seconds, ""} when seconds >= 0 -> seconds
            _ -> nil
          end

        _ ->
          nil
      end
    end)
  end

  @doc """
  The default fetcher: `GET jwks_url`, which must answer `200` with a JSON
  object whose `keys` is a list; its `Cache-Control: max-age` sets the
  cache lifetime.
  """
  @spec fetch(String.t()) :: {:ok, fetched()} | {:error, term()}
  def fetch(url) do
    with {:ok, response} <- Http.get(url, "application/json") do
      case {response.status, Jason.decode(response.body)} do
        {200, {:ok, %{"keys" => keys}}} when is_list(keys) ->
          {:ok,
           %{
             keys: Enum.filter(keys, &is_map/1),
             max_age_s: parse_max_age(Http.header(response, "cache-control"))
           }}

        {200, _} ->
          {:error, :invalid_jwks}

        {status, _} ->
          {:error, {:http_status, status}}
      end
    end
  end
end
