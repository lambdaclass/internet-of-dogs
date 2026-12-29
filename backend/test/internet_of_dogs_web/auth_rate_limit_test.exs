defmodule InternetOfDogsWeb.AuthRateLimitTest do
  @moduledoc """
  `AUTH_REQUESTS_PER_MINUTE` through the whole endpoint: by client address on
  the sign-in routes, by owner on the account ones.

  `InternetOfDogs.FakeDatabase` answers the session lookup; a request that got
  past its limit to any other query would crash.

  Not async: the repo name, the request context and the rate limiter are
  global.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Config, Context, FakeDatabase, RateLimiter}

  @endpoint InternetOfDogsWeb.Endpoint
  @json "application/json; charset=utf-8"
  @ana "a0000000-0000-4000-8000-00000000000a"
  @ben "b0000000-0000-4000-8000-00000000000b"
  @start "/api/v1/auth/oauth/google/start"
  @google_callback "/api/v1/auth/oauth/google/callback"

  # Every sign-in route, with a request that is refused before the database,
  # and the status of that refusal.
  @sign_in [
    {:get, @start <> "?return_to=/nope", nil, 400},
    {:get, "/api/v1/auth/oauth/apple/start?return_to=/nope", nil, 400},
    {:get, @google_callback, nil, 302},
    {:post, "/api/v1/auth/oauth/apple/callback", "", 303},
    {:post, "/api/v1/auth/oauth/mobile-exchange", "{}", 400},
    {:post, "/api/v1/auth/demo-login", "{}", 400},
    {:post, "/api/v1/auth/dev-session", "{}", 400}
  ]

  setup do
    original = Context.get()
    RateLimiter.reset()

    on_exit(fn ->
      Context.put(original)
      RateLimiter.reset()
    end)

    FakeDatabase.start()
  end

  # A context with every way to sign in switched on.
  defp configure(limit, overrides \\ %{}) do
    vars =
      Map.merge(
        %{
          "AUTH_REQUESTS_PER_MINUTE" => "#{limit}",
          "DEMO_MODE" => "true",
          "DEV_AUTH_ENABLED" => "true",
          "GOOGLE_CLIENT_ID" => "google-client",
          "GOOGLE_CLIENT_SECRET" => "google-secret",
          "APPLE_CLIENT_ID" => "com.example.web",
          "APPLE_TEAM_ID" => "ABCDE12345",
          "APPLE_KEY_ID" => "KEY1234567",
          "APPLE_PRIVATE_KEY" => InternetOfDogs.OidcFixtures.p256_pem().pkcs8
        },
        overrides
      )

    {:ok, config} = Config.from_lookup(&Map.fetch(vars, &1))
    Context.put(Context.new(config, "key", nil))
  end

  defp request(method, path, body \\ nil, opts \\ []) do
    conn = %{build_conn() | remote_ip: Keyword.get(opts, :ip, {192, 0, 2, 1})}

    conn =
      Enum.reduce(Keyword.get(opts, :headers, []), conn, fn {k, v}, c ->
        put_req_header(c, k, v)
      end)

    if body,
      do:
        conn
        |> put_req_header("content-type", "application/json")
        |> dispatch(@endpoint, method, path, body),
      else: dispatch(conn, @endpoint, method, path)
  end

  defp session(owner_id) do
    row = [owner_id, "ana@example.com", "Ana", ~U[2026-01-01 00:00:00Z], nil, "owner"]
    FakeDatabase.allow([{"owner_sessions", [row]}])
  end

  @bearer [{"authorization", "Bearer pts_" <> String.duplicate("a", 64)}]

  defp assert_limited(conn, label) do
    assert conn.status == 429, "#{label} answered #{conn.status}"
    assert get_resp_header(conn, "content-type") == [@json], label
    assert Jason.decode!(conn.resp_body) == %{"error" => "Too many requests, try again later"}
    assert [seconds] = get_resp_header(conn, "retry-after")
    assert String.to_integer(seconds) in 1..60, label
    assert get_resp_header(conn, "cache-control") == ["no-store"], label
    assert get_resp_header(conn, "set-cookie") == [], label
    assert get_resp_header(conn, "location") == [], label
  end

  test "each sign-in route is limited by address" do
    configure(2)

    for {method, path, body, status} <- @sign_in do
      RateLimiter.reset()
      label = "#{method} #{path}"
      for _ <- 1..2, do: assert(request(method, path, body).status == status, label)
      assert_limited(request(method, path, body), label)

      # Another address still gets in.
      assert request(method, path, body, ip: {192, 0, 2, 2}).status == status, label
    end
  end

  test "the demo account list is limited like a sign-in" do
    configure(1)
    FakeDatabase.allow([{"FROM owners", []}])
    assert request(:get, "/api/v1/auth/demo-accounts").status == 200
    assert_limited(request(:get, "/api/v1/auth/demo-accounts"), "demo-accounts")
  end

  test "the sign-in routes share one limit, so spreading requests over them gains nothing" do
    configure(length(@sign_in))

    for {method, path, body, status} <- @sign_in,
        do: assert(request(method, path, body).status == status)

    for {method, path, body, _status} <- @sign_in,
        do: assert_limited(request(method, path, body), path)
  end

  test "a limited callback leaves the sign-in intact, to be finished later" do
    configure(1)
    cookie = [{"cookie", "pt_oauth_tx=" <> String.duplicate("a", 64)}]
    path = @google_callback <> "?state=s&code=c"

    # A callback that runs clears the transaction cookie...
    assert [_cleared] =
             get_resp_header(request(:get, path, nil, headers: cookie), "set-cookie")

    # ...one over the limit neither does (`assert_limited/2`) nor reaches the
    # stored transaction (any query would crash).
    assert_limited(request(:get, path, nil, headers: cookie), path)
  end

  test "routes that are switched off stay 404, over the limit or not" do
    configure(1, %{
      "DEMO_MODE" => "false",
      "DEV_AUTH_ENABLED" => "false",
      "GOOGLE_CLIENT_ID" => "",
      "GOOGLE_CLIENT_SECRET" => ""
    })

    for {method, path, body} <- [
          {:get, @start, nil},
          {:get, @google_callback, nil},
          {:get, "/api/v1/auth/demo-accounts", nil},
          {:post, "/api/v1/auth/demo-login", "{}"},
          {:post, "/api/v1/auth/dev-session", "{}"}
        ],
        _ <- 1..3 do
      assert request(method, path, body).status == 404, path
    end
  end

  test "the list of providers is not limited" do
    configure(1)
    for _ <- 1..5, do: assert(request(:get, "/api/v1/auth/providers").status == 200)
  end

  test "the address is the one the trusted proxies report" do
    configure(1, %{"TRUSTED_PROXY_COUNT" => "1"})
    from = fn header -> [headers: [{"x-forwarded-for", header}]] end
    path = @start <> "?return_to=/nope"

    assert request(:get, path, nil, from.("203.0.113.7")).status == 400
    # What the client writes in the header itself does not make it another one.
    assert_limited(request(:get, path, nil, from.("198.51.100.1, 203.0.113.7")), "spoofed")
    assert request(:get, path, nil, from.("203.0.113.8")).status == 400

    # Without a trusted proxy the header is ignored.
    RateLimiter.reset()
    configure(1)
    assert request(:get, path, nil, from.("203.0.113.7")).status == 400
    assert_limited(request(:get, path, nil, from.("203.0.113.8")), "no proxy")
  end

  test "the account routes are limited by owner, whatever the address" do
    configure(2)
    session(@ana)

    assert request(:get, "/api/v1/auth/me", nil, headers: @bearer).status == 200

    # An invalid change counts too; it is refused before the database.
    assert request(:patch, "/api/v1/auth/me", "{}", headers: @bearer).status == 400

    for {method, body} <- [{:get, nil}, {:patch, "{}"}],
        ip <- [{192, 0, 2, 1}, {192, 0, 2, 2}] do
      assert_limited(
        request(method, "/api/v1/auth/me", body, headers: @bearer, ip: ip),
        "#{method} me"
      )
    end

    # Another owner at the same address is not affected, and neither is
    # signing in from it.
    session(@ben)
    assert request(:get, "/api/v1/auth/me", nil, headers: @bearer).status == 200
    assert request(:get, @start <> "?return_to=/nope").status == 400
  end

  test "an owner over the limit can still log out" do
    configure(1)
    session(@ana)
    assert request(:get, "/api/v1/auth/me", nil, headers: @bearer).status == 200
    assert_limited(request(:get, "/api/v1/auth/me", nil, headers: @bearer), "me")
    assert request(:post, "/api/v1/auth/logout", nil, headers: @bearer).status == 204
  end
end
