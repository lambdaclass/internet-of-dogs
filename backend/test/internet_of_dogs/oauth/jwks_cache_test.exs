defmodule InternetOfDogs.OAuth.JwksCacheTest do
  use ExUnit.Case, async: true

  alias InternetOfDogs.OAuth.JwksCache

  @url "https://idp.example/jwks"

  # A cache with its own name (and ETS table), a fake clock and a fetcher
  # that serves `sets` in order (the last one forever) and counts requests.
  defp start_cache(sets, opts \\ []) do
    name = :"jwks_cache_test_#{System.unique_integer([:positive])}"
    {:ok, clock} = Agent.start_link(fn -> 1_000_000 end)
    {:ok, served} = Agent.start_link(fn -> {sets, []} end)

    fetcher = fn url ->
      Agent.get_and_update(served, fn {[current | rest], urls} ->
        next = if rest == [], do: [current], else: rest
        {current, {next, [url | urls]}}
      end)
    end

    start_supervised!(
      {JwksCache,
       [
         name: name,
         fetcher: fetcher,
         clock: fn -> Agent.get(clock, & &1) end
       ] ++ opts},
      id: name
    )

    %{
      opts: [server: name],
      advance: fn ms -> Agent.update(clock, &(&1 + ms)) end,
      fetches: fn -> served |> Agent.get(fn {_, urls} -> urls end) |> length() end
    }
  end

  defp keys(kid), do: [%{"kid" => kid, "kty" => "RSA"}]

  test "keys are fetched once and served from the cache while fresh" do
    cache = start_cache([{:ok, %{keys: keys("a"), max_age_s: 600}}])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    cache.advance.(599_000)
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    assert cache.fetches.() == 1
  end

  test "an expired set is fetched again" do
    cache =
      start_cache([
        {:ok, %{keys: keys("a"), max_age_s: 600}},
        {:ok, %{keys: keys("b"), max_age_s: 600}}
      ])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    cache.advance.(600_000)
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("b")}
    assert cache.fetches.() == 2
  end

  test "providers are cached separately" do
    cache =
      start_cache([
        {:ok, %{keys: keys("g"), max_age_s: nil}},
        {:ok, %{keys: keys("a"), max_age_s: nil}}
      ])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("g")}
    assert JwksCache.get_keys(:apple, @url <> "/apple", cache.opts) == {:ok, keys("a")}
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("g")}
    assert cache.fetches.() == 2
  end

  test "max-age is clamped to 60 s .. 1 day, 1 hour without one" do
    assert JwksCache.ttl_s(nil) == 3600
    assert JwksCache.ttl_s(0) == 60
    assert JwksCache.ttl_s(59) == 60
    assert JwksCache.ttl_s(21_600) == 21_600
    assert JwksCache.ttl_s(10_000_000) == 86_400

    cache =
      start_cache([
        {:ok, %{keys: keys("a"), max_age_s: 0}},
        {:ok, %{keys: keys("b"), max_age_s: 0}}
      ])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    cache.advance.(59_999)
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    cache.advance.(1)
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("b")}
  end

  test "Cache-Control max-age parsing" do
    assert JwksCache.parse_max_age("public, max-age=21600, must-revalidate, no-transform") ==
             21_600

    assert JwksCache.parse_max_age("max-age=60") == 60
    assert JwksCache.parse_max_age("Max-Age=\"120\"") == 120
    assert JwksCache.parse_max_age("no-cache") == nil
    assert JwksCache.parse_max_age("max-age=-5") == nil
    assert JwksCache.parse_max_age("max-age=abc") == nil
    assert JwksCache.parse_max_age("s-maxage=10") == nil
    assert JwksCache.parse_max_age(nil) == nil
  end

  test "a forced refresh fetches the rotated keys at once" do
    cache =
      start_cache([
        {:ok, %{keys: keys("old"), max_age_s: 3600}},
        {:ok, %{keys: keys("new"), max_age_s: 3600}}
      ])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("old")}
    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("new")}
    # The refreshed set replaces the cached one.
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("new")}
    assert cache.fetches.() == 2
  end

  test "forced refreshes are rate-limited per provider" do
    cache =
      start_cache(
        [
          {:ok, %{keys: keys("1"), max_age_s: 3600}},
          {:ok, %{keys: keys("2"), max_age_s: 3600}},
          {:ok, %{keys: keys("3"), max_age_s: 3600}},
          {:ok, %{keys: keys("4"), max_age_s: 3600}}
        ],
        min_refresh_interval_ms: 10_000
      )

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("1")}
    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("2")}

    # Within 10 s, more forced refreshes (say, tokens with made-up kids)
    # get the cached keys and cause no request.
    for _ <- 1..20 do
      assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("2")}
    end

    cache.advance.(9_999)
    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("2")}
    assert cache.fetches.() == 2

    # Another provider has its own budget.
    assert JwksCache.refresh_keys(:apple, @url <> "/apple", cache.opts) == {:ok, keys("3")}

    cache.advance.(1)
    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("4")}
    assert cache.fetches.() == 4
  end

  test "a rate-limited refresh without cached keys is an error" do
    cache =
      start_cache([{:error, :timeout}, {:ok, %{keys: keys("a"), max_age_s: 3600}}])

    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:error, :timeout}
    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:error, :rate_limited}
    # Plain lookups are not rate-limited.
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
  end

  test "failed fetches are not cached" do
    cache =
      start_cache([
        {:error, {:http_status, 503}},
        {:ok, %{keys: keys("a"), max_age_s: 3600}}
      ])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:error, {:http_status, 503}}
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    assert cache.fetches.() == 2
  end

  test "a fetcher that raises is a failed fetch, not a crash" do
    name = :"jwks_cache_test_raise_#{System.unique_integer([:positive])}"
    start_supervised!({JwksCache, name: name, fetcher: fn _url -> raise "boom" end}, id: name)
    pid = Process.whereis(name)

    assert {:error, {:fetch_crashed, :error, %RuntimeError{message: "boom"}}} =
             JwksCache.get_keys(:google, @url, server: name)

    assert {:error, {:fetch_crashed, :error, _}} =
             JwksCache.refresh_keys(:google, @url, server: name)

    assert Process.whereis(name) == pid
  end

  test "a different JWKS URL for the provider is fetched, not served from the cache" do
    cache =
      start_cache([
        {:ok, %{keys: keys("a"), max_age_s: 3600}},
        {:ok, %{keys: keys("b"), max_age_s: 3600}}
      ])

    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    assert JwksCache.get_keys(:google, @url <> "?v=2", cache.opts) == {:ok, keys("b")}
  end

  test "clear/1 forgets keys and refresh budgets" do
    cache =
      start_cache([
        {:ok, %{keys: keys("a"), max_age_s: 3600}},
        {:ok, %{keys: keys("b"), max_age_s: 3600}},
        {:ok, %{keys: keys("c"), max_age_s: 3600}}
      ])

    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("a")}
    assert JwksCache.clear(cache.opts) == :ok
    assert JwksCache.get_keys(:google, @url, cache.opts) == {:ok, keys("b")}
    assert JwksCache.refresh_keys(:google, @url, cache.opts) == {:ok, keys("c")}
  end

  test "concurrent lookups of an empty cache cause one fetch" do
    cache = start_cache([{:ok, %{keys: keys("a"), max_age_s: 3600}}])

    results =
      1..20
      |> Enum.map(fn _ -> Task.async(fn -> JwksCache.get_keys(:google, @url, cache.opts) end) end)
      |> Enum.map(&Task.await/1)

    assert Enum.uniq(results) == [{:ok, keys("a")}]
    assert cache.fetches.() == 1
  end

  test "the application starts the default cache" do
    assert is_pid(Process.whereis(JwksCache))
  end
end
