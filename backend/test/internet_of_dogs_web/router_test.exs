defmodule InternetOfDogsWeb.RouterTest do
  @moduledoc """
  Route table and HTTP edge behaviour that needs no database, through the
  whole endpoint (logging, HEAD, path normalisation, router, handlers).
  Unit tests run without PostgreSQL, so a request that reached the database
  would fail with 500 (or 503 for `/health`).
  """

  use ExUnit.Case, async: true

  import Phoenix.ConnTest
  import Plug.Conn

  @endpoint InternetOfDogsWeb.Endpoint

  @device "0f8fad5b-d9cb-469f-a165-70867728950e"
  @other "7c9e6679-7425-40de-944b-e07fc1f90ae7"
  @base "/api/v1/devices/" <> @device
  @reports "/api/v1/community/reports"
  @report @reports <> "/" <> @device
  @session_cookie {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}
  @json "application/json; charset=utf-8"

  defp send_json(method, path, body) do
    build_conn()
    |> put_req_header("content-type", "application/json")
    |> dispatch(@endpoint, method, path, body)
  end

  defp error_message(conn) do
    assert get_resp_header(conn, "content-type") == [@json]
    Jason.decode!(conn.resp_body)["error"]
  end

  # A request with these headers; POST and PATCH carry an empty JSON object.
  # `put_req_header/3` refuses `host` (Plug.Test sets `conn.host` instead),
  # but Bandit passes the `Host` header through in `req_headers`, which is
  # what the same-origin check reads.
  defp send_request(method, path, headers \\ []) do
    conn =
      Enum.reduce(headers, build_conn(), fn
        {"host", v}, conn -> %{conn | req_headers: [{"host", v} | conn.req_headers]}
        {k, v}, conn -> put_req_header(conn, k, v)
      end)

    if method in [:post, :patch] do
      conn
      |> put_req_header("content-type", "application/json")
      |> dispatch(@endpoint, method, path, "{}")
    else
      dispatch(conn, @endpoint, method, path)
    end
  end

  defp assert_unauthorized(method, path, headers) do
    label = "#{method} #{path} #{inspect(headers)}"
    conn = send_request(method, path, headers)
    assert conn.status == 401, label
    assert error_message(conn) == "Authentication required", label
    assert get_resp_header(conn, "www-authenticate") == ["Bearer"], label
  end

  # Every route that requires an owner session.
  defp owner_routes do
    [
      {:get, "/api/v1/devices"},
      {:post, "/api/v1/devices"},
      {:get, @base},
      {:delete, @base},
      {:get, @base <> "/safe-zones"},
      {:post, @base <> "/safe-zones"},
      {:patch, @base <> "/safe-zones/" <> @other},
      {:delete, @base <> "/safe-zones/" <> @other},
      {:get, @base <> "/config"},
      {:patch, @base <> "/config"},
      {:patch, @base <> "/sharing"},
      {:post, @base <> "/lost"},
      {:delete, @base <> "/lost"},
      {:patch, @base <> "/favorite"},
      {:post, @base <> "/ring"},
      {:post, @base <> "/rotate-token"},
      {:get, @base <> "/latest"},
      {:get, @base <> "/history"},
      {:get, @base <> "/cells"},
      {:get, @base <> "/alerts"},
      {:post, @base <> "/alerts/" <> @other <> "/ack"},
      # A malformed id is not even validated before authentication.
      {:get, "/api/v1/devices/not-a-uuid"},
      {:patch, "/api/v1/devices/not-a-uuid/favorite"},
      {:post, "/api/v1/devices/not-a-uuid/ring"},
      {:get, "/api/v1/community/pets"},
      # Neither are query parameters.
      {:get, "/api/v1/community/pets?limit=nope"},
      {:get, @base <> "/history?limit=0"},
      {:get, @base <> "/cells?limit=0"},
      {:post, "/api/v1/auth/logout"},
      {:get, "/api/v1/auth/me"},
      {:patch, "/api/v1/auth/me"}
    ] ++ delivery_routes()
  end

  # The alert delivery routes (Web Push, mobile push, webhooks, deliveries).
  defp delivery_routes do
    delivery_write_routes() ++
      [
        {:get, "/api/v1/push/vapid-public-key"},
        {:get, "/api/v1/push/subscriptions"},
        {:get, "/api/v1/push/mobile-tokens"},
        {:get, "/api/v1/webhooks"},
        {:get, "/api/v1/deliveries"},
        # Query parameters are not validated before authentication.
        {:get, "/api/v1/deliveries?status=nope&limit=0"}
      ]
  end

  # The state changing alert delivery routes.
  defp delivery_write_routes do
    [
      {:post, "/api/v1/push/subscriptions"},
      {:delete, "/api/v1/push/subscriptions/" <> @other},
      {:post, "/api/v1/push/mobile-tokens"},
      {:delete, "/api/v1/push/mobile-tokens/" <> @other},
      {:post, "/api/v1/webhooks"},
      {:patch, "/api/v1/webhooks/" <> @other},
      {:delete, "/api/v1/webhooks/" <> @other},
      {:post, "/api/v1/webhooks/" <> @other <> "/rotate-secret"},
      # Malformed ids are not validated before authentication either.
      {:delete, "/api/v1/push/subscriptions/not-a-uuid"},
      {:delete, "/api/v1/push/mobile-tokens/not-a-uuid"},
      {:patch, "/api/v1/webhooks/not-a-uuid"}
    ]
  end

  defp point(fields \\ %{}) do
    Map.merge(%{"latitude" => -34.6037, "longitude" => -58.3816}, fields)
  end

  # Routes and methods ------------------------------------------------------------

  test "every route answers 405 with an allow header for other methods" do
    for {path, methods, allow} <- [
          {"/", [:post, :put, :patch, :delete, :options], "GET"},
          {"/app", [:post, :put, :patch, :delete, :options], "GET"},
          {"/admin", [:post, :put, :patch, :delete, :options], "GET"},
          {"/static/app.js", [:post, :put, :patch, :delete], "GET"},
          {"/health", [:post, :put, :patch, :delete, :options], "GET"},
          {@reports, [:put, :patch, :delete, :options], "GET, POST"},
          {@report, [:post, :put, :delete, :options], "GET, PATCH"},
          {@report <> "/photos/" <> @other, [:post, :put, :patch, :delete, :options], "GET"},
          {@report <> "/resolve", [:get, :put, :patch, :delete, :options, :head], "POST"},
          {@report <> "/updates", [:get, :put, :patch, :delete, :options, :head], "POST"},
          {@report <> "/flag", [:get, :put, :patch, :delete, :options, :head], "POST"},
          {"/api/v1/telemetry", [:get, :put, :patch, :delete, :head], "POST"},
          {"/api/v1/telemetry/batch", [:get, :put, :patch, :delete, :head], "POST"}
        ],
        method <- methods do
      label = "#{method} #{path}"
      conn = dispatch(build_conn(), @endpoint, method, path)
      assert conn.status == 405, label
      assert get_resp_header(conn, "allow") == [allow], label
      if method != :head, do: assert(error_message(conn) == "Method not allowed", label)
    end
  end

  test "unknown paths are 404 with a JSON error" do
    for path <- [
          "/nope",
          "/api",
          "/api/v1",
          "/api/v1/telemetry/batch/extra",
          "/api/v1/community",
          @report <> "/photos",
          @report <> "/nope",
          @report <> "/updates/" <> @other,
          "/healthz",
          "/app/nope",
          "/application",
          "/admin/nope",
          "/administrator"
        ],
        method <- [:get, :post] do
      conn = dispatch(build_conn(), @endpoint, method, path)
      assert conn.status == 404, path
      assert error_message(conn) == "Not found", path
    end
  end

  test "paths are matched raw, after dot-segment resolution" do
    # Dot segments and empty segments are resolved...
    # (A leading `//` is covered by the live checks: Plug.Test would parse it
    # as a network-path reference.)
    for path <- [
          "/health/",
          "/health//",
          "/./health",
          "/api/../health",
          "/../health",
          "/api//..//health"
        ] do
      conn = get(build_conn(), path)
      assert conn.status == 503, path
    end

    # ...but percent escapes are not decoded before matching, and a malformed
    # one is just an unknown path.
    for path <- ["/heal%74h", "/%zz", "/api/v1/telemetr%79"] do
      conn = get(build_conn(), path)
      assert conn.status == 404, path
      assert error_message(conn) == "Not found", path
    end
  end

  test "HEAD is answered as GET" do
    assert head(build_conn(), "/").status == 302
    assert head(build_conn(), "/app").status == 200
    assert head(build_conn(), "/admin").status == 200
    assert head(build_conn(), "/static/styles.css").status == 200
    assert head(build_conn(), "/health").status == 503
    assert head(build_conn(), "/nope").status == 404
  end

  test "responses carry no default cache-control header" do
    assert get_resp_header(get(build_conn(), "/health"), "cache-control") == []
    assert get_resp_header(get(build_conn(), "/nope"), "cache-control") == []
  end

  test "the dashboard routes answer 405 with their allow header for other methods" do
    for {path, methods, allow} <- [
          {"/api/v1/auth/logout", [:get, :put, :patch, :delete], "POST"},
          {"/api/v1/auth/me", [:post, :put, :delete], "GET, PATCH"},
          {"/api/v1/auth/demo-accounts", [:post, :put, :patch, :delete], "GET"},
          {"/api/v1/auth/demo-login", [:get, :put, :patch, :delete, :head], "POST"},
          {"/api/v1/auth/dev-session", [:get, :put, :patch, :delete, :head], "POST"},
          {"/api/v1/community/pets", [:post, :put, :patch, :delete], "GET"},
          {"/api/v1/devices", [:put, :patch, :delete], "GET, POST"},
          {@base, [:post, :put, :patch], "DELETE, GET"},
          {"/api/v1/devices/not-a-uuid", [:post], "DELETE, GET"},
          {@base <> "/safe-zones", [:put, :patch, :delete], "GET, POST"},
          {@base <> "/safe-zones/" <> @other, [:get, :post, :put], "DELETE, PATCH"},
          {@base <> "/config", [:post, :put, :delete], "GET, PATCH"},
          {@base <> "/sharing", [:get, :post, :put, :delete], "PATCH"},
          {@base <> "/lost", [:get, :put, :patch], "DELETE, POST"},
          {@base <> "/favorite", [:get, :post, :put, :delete, :options, :head], "PATCH"},
          {@base <> "/ring", [:get, :put, :patch, :delete, :options, :head], "POST"},
          # The id is not validated before the method.
          {"/api/v1/devices/not-a-uuid/favorite", [:get, :post], "PATCH"},
          {"/api/v1/devices/not-a-uuid/ring", [:get, :patch], "POST"},
          {@base <> "/rotate-token", [:get, :put, :patch, :delete], "POST"},
          {@base <> "/latest", [:post, :put, :patch, :delete], "GET"},
          {@base <> "/history", [:post, :put, :patch, :delete], "GET"},
          {@base <> "/cells", [:post, :put, :patch, :delete], "GET"},
          {@base <> "/alerts", [:post, :put, :patch, :delete], "GET"},
          {@base <> "/alerts/" <> @other <> "/ack", [:get, :put, :patch, :delete], "POST"}
        ],
        method <- methods do
      label = "#{method} #{path}"
      # Even with a session: the method is checked first.
      conn = send_request(method, path, [@session_cookie])
      assert conn.status == 405, label
      assert get_resp_header(conn, "allow") == [allow], label
      if method != :head, do: assert(error_message(conn) == "Method not allowed", label)
    end
  end

  test "the cells of a device are never cacheable, not even their 401" do
    conn = send_request(:get, @base <> "/cells")
    assert conn.status == 401
    assert get_resp_header(conn, "cache-control") == ["no-store"]
  end

  test "the delivery routes answer 405 with their allow header for other methods" do
    webhook = "/api/v1/webhooks/" <> @other
    subscription = "/api/v1/push/subscriptions/" <> @other
    mobile_token = "/api/v1/push/mobile-tokens/" <> @other

    for {path, methods, allow} <- [
          {"/api/v1/push/vapid-public-key", [:post, :put, :patch, :delete], "GET"},
          {"/api/v1/push/subscriptions", [:put, :patch, :delete], "GET, POST"},
          {subscription, [:get, :post, :put, :patch], "DELETE"},
          {"/api/v1/push/mobile-tokens", [:put, :patch, :delete, :options], "GET, POST"},
          {mobile_token, [:get, :post, :put, :patch, :options], "DELETE"},
          # The id is not validated before the method.
          {"/api/v1/push/mobile-tokens/not-a-uuid", [:get, :post], "DELETE"},
          {"/api/v1/webhooks", [:put, :patch, :delete], "GET, POST"},
          {webhook, [:get, :post, :put], "DELETE, PATCH"},
          {webhook <> "/rotate-secret", [:get, :put, :patch, :delete], "POST"},
          {"/api/v1/deliveries", [:post, :put, :patch, :delete], "GET"}
        ],
        method <- methods,
        headers <- [[], [@session_cookie]] do
      label = "#{method} #{path} #{inspect(headers)}"
      conn = send_request(method, path, headers)
      assert conn.status == 405, label
      assert get_resp_header(conn, "allow") == [allow], label
      assert error_message(conn) == "Method not allowed", label
    end
  end

  test "delivery routes reject cross-origin cookie writes" do
    # Checked before the session is looked up, so no database is needed.
    for {method, path} <- delivery_write_routes() do
      label = "#{method} #{path}"
      conn = send_request(method, path, [@session_cookie, {"origin", "https://evil.example"}])
      assert conn.status == 403, label
      assert error_message(conn) == "Cross-origin request rejected", label
    end
  end

  test "unknown API paths are 404" do
    for path <- [
          "/api/v1/devices/" <> @device <> "/nope",
          "/api/v1/devices/" <> @device <> "/alerts/" <> @other,
          "/api/v1/devices/" <> @device <> "/favorite/nope",
          "/api/v1/devices/" <> @device <> "/ring/nope",
          "/api/v1/auth",
          "/api/v1/push",
          "/api/v1/push/subscriptions/" <> @other <> "/keys",
          "/api/v1/push/mobile-token",
          "/api/v1/push/mobile-tokens/" <> @other <> "/nope",
          "/api/v1/webhooks/" <> @other <> "/nope",
          "/api/v1/deliveries/" <> @other
        ] do
      conn = send_request(:get, path)
      assert conn.status == 404, path
      assert error_message(conn) == "Not found", path
    end
  end

  test "mobile apps authenticate the mobile token routes with Bearer tokens" do
    # A Bearer token is never attached by a browser on its own, so neither a
    # missing nor a foreign Origin stops it: the session lookup is reached
    # (and crashes, as no database runs). A malformed one is a 401 like any
    # other route's.
    bearer = {"authorization", "Bearer pts_" <> String.duplicate("a", 64)}

    for {method, path} <- [
          {:get, "/api/v1/push/mobile-tokens"},
          {:post, "/api/v1/push/mobile-tokens"},
          {:delete, "/api/v1/push/mobile-tokens/" <> @other}
        ],
        origin <- [[], [{"origin", "https://evil.example"}]] do
      assert_error_sent(500, fn -> send_request(method, path, [bearer | origin]) end)

      assert_unauthorized(method, path, [{"authorization", "Bearer pts_short"} | origin])
    end
  end

  # Owner sessions ----------------------------------------------------------------
  # Unit tests start no database, so a request that reached it would crash
  # with a 500 instead of the 401/403/404 asserted here.

  test "owner routes require a session" do
    for {method, path} <- owner_routes(), do: assert_unauthorized(method, path, [])
  end

  test "collar tokens are not owner sessions" do
    collar = "ptk_" <> String.duplicate("a", 64)

    for {method, path} <- owner_routes(),
        headers <- [
          [{"authorization", "Bearer " <> collar}],
          [{"x-device-token", collar}],
          [{"cookie", "pt_session=" <> collar}]
        ] do
      assert_unauthorized(method, path, headers)
    end
  end

  test "malformed session tokens are rejected" do
    for token <- [
          "pts_",
          "pts_" <> String.duplicate("a", 63),
          "pts_" <> String.duplicate("Z", 64),
          "pts_" <> String.duplicate("a", 65),
          # Bytes that are not UTF-8: a `401` like any other bad token.
          <<0xFF>>,
          "pts_" <> String.duplicate("a", 63) <> <<0xFF>>,
          "pts_e" <> <<0xCC, 0x81, 0xFF>> <> String.duplicate("a", 60)
        ],
        headers <- [
          [{"authorization", "Bearer " <> token}],
          [{"cookie", "pt_session=" <> token}]
        ] do
      assert_unauthorized(:get, "/api/v1/devices", headers)
    end
  end

  test "cookie sessions reject cross-origin writes" do
    # Checked before the session is looked up, so no database is needed.
    conn = send_request(:delete, @base, [@session_cookie, {"origin", "https://evil.example"}])
    assert conn.status == 403
    assert error_message(conn) == "Cross-origin request rejected"

    conn = send_request(:post, "/api/v1/auth/logout", [@session_cookie, {"origin", "null"}])
    assert conn.status == 403

    for {method, path} <- owner_routes(), method != :get do
      conn =
        send_request(method, path, [
          @session_cookie,
          {"origin", "http://localhost:3000"},
          {"host", "localhost:8080"}
        ])

      assert conn.status == 403, path
      assert error_message(conn) == "Cross-origin request rejected", path
    end

    # Bearer tokens are not sent by browsers on their own, so the origin
    # does not matter for them: the session lookup is reached (and crashes,
    # as no database runs).
    assert_error_sent(500, fn ->
      send_request(:delete, @base, [
        {"authorization", "Bearer pts_" <> String.duplicate("a", 64)},
        {"origin", "https://evil.example"}
      ])
    end)
  end

  test "public routes need no session" do
    # Collar telemetry keeps its own authentication: a malformed body is
    # rejected as such, not with an owner 401.
    assert send_request(:post, "/api/v1/telemetry").status == 400
    assert send_request(:post, "/api/v1/telemetry/batch").status == 400

    # The web app page stays public.
    assert send_request(:get, "/app").status == 200
  end

  test "password registration and login are gone: 404 for every method" do
    # Unknown paths now, so no method gets a 405 and no body is ever read.
    for path <- ["/api/v1/auth/register", "/api/v1/auth/login"],
        method <- [:get, :post, :put, :patch, :delete, :options],
        headers <- [[], [@session_cookie]] do
      label = "#{method} #{path} #{inspect(headers)}"
      conn = send_request(method, path, headers)
      assert conn.status == 404, label
      assert error_message(conn) == "Not found", label
      assert get_resp_header(conn, "allow") == [], label
      assert get_resp_header(conn, "set-cookie") == [], label
    end

    for {path, body} <- [
          {"/api/v1/auth/register",
           ~s({"email":"ana@example.com","password":"long enough pw","display_name":"Ana"})},
          {"/api/v1/auth/login", ~s({"email":"ana@example.com","password":"long enough pw"})},
          {"/api/v1/auth/register", "{"}
        ] do
      conn = send_json(:post, path, body)
      assert conn.status == 404, body
      assert error_message(conn) == "Not found", body
    end

    assert send_request(:head, "/api/v1/auth/login").status == 404
  end

  test "development sessions are hidden without DEV_AUTH_ENABLED, before the body or the database" do
    # `DEV_AUTH_ENABLED` is off in tests and no database runs: a 404 (rather
    # than a crash) shows the handler never queried it. It comes before the
    # origin and body checks. (With it on: DevSessionTest.)
    for {label, conn} <- [
          {"valid body",
           send_json(:post, "/api/v1/auth/dev-session", ~s({"email":"ana@example.com"}))},
          {"admin role",
           send_json(
             :post,
             "/api/v1/auth/dev-session",
             ~s({"email":"ana@example.com","role":"admin"})
           )},
          {"no email", send_json(:post, "/api/v1/auth/dev-session", "{}")},
          {"invalid JSON", send_json(:post, "/api/v1/auth/dev-session", "{")},
          {"with a session", send_request(:post, "/api/v1/auth/dev-session", [@session_cookie])},
          {"cross-origin",
           send_request(:post, "/api/v1/auth/dev-session", [
             {"origin", "https://evil.example"},
             {"host", "localhost:8080"}
           ])}
        ] do
      assert conn.status == 404, label
      assert error_message(conn) == "Not found", label
      assert get_resp_header(conn, "cache-control") == ["no-store"], label
      assert get_resp_header(conn, "set-cookie") == [], label
    end

    conn =
      build_conn()
      |> put_req_header("content-type", "text/plain")
      |> post("/api/v1/auth/dev-session", ~s({"email":"ana@example.com"}))

    assert conn.status == 404
    assert get_resp_header(conn, "cache-control") == ["no-store"]
  end

  test "demo accounts are hidden outside demo mode" do
    # `DEMO_MODE` is off in tests and no database runs: a 404 (rather than a
    # crash) shows the handler never queried it. Neither a session nor HEAD
    # changes that.
    conn = send_request(:get, "/api/v1/auth/demo-accounts")
    assert conn.status == 404
    assert error_message(conn) == "Not found"
    assert send_request(:get, "/api/v1/auth/demo-accounts", [@session_cookie]).status == 404
    assert send_request(:head, "/api/v1/auth/demo-accounts").status == 404
  end

  test "demo accounts reject other methods" do
    conn = send_request(:post, "/api/v1/auth/demo-accounts")
    assert conn.status == 405
    assert get_resp_header(conn, "allow") == ["GET"]
    assert error_message(conn) == "Method not allowed"
  end

  test "demo login is hidden outside demo mode, before the body or the database" do
    # `DEMO_MODE` is off in tests and no database runs: a 404 (rather than a
    # crash) shows the handler never queried it. It comes before the origin
    # and body checks, so not even a malformed request learns more. (With
    # demo mode on: DemoLoginTest.)
    for {label, conn} <- [
          {"demo email",
           send_json(:post, "/api/v1/auth/demo-login", ~s({"email":"sofia@demo.local"}))},
          {"real email",
           send_json(:post, "/api/v1/auth/demo-login", ~s({"email":"ana@example.com"}))},
          {"no email", send_json(:post, "/api/v1/auth/demo-login", "{}")},
          {"invalid JSON", send_json(:post, "/api/v1/auth/demo-login", "{")},
          {"with a session", send_request(:post, "/api/v1/auth/demo-login", [@session_cookie])},
          {"cross-origin",
           send_request(:post, "/api/v1/auth/demo-login", [
             {"origin", "https://evil.example"},
             {"host", "localhost:8080"}
           ])}
        ] do
      assert conn.status == 404, label
      assert error_message(conn) == "Not found", label
      assert get_resp_header(conn, "cache-control") == ["no-store"], label
      assert get_resp_header(conn, "set-cookie") == [], label
    end
  end

  # Live-update WebSockets: the checks before the upgrade --------------------------

  @public_ws "/api/v1/community/ws"

  test "WebSocket routes accept only GET, before any other check" do
    for path <- ["/api/v1/ws", @base <> "/ws", "/api/v1/devices/not-a-uuid/ws", @public_ws],
        method <- [:post, :put, :patch, :delete, :options, :head] do
      label = "#{method} #{path}"
      # A cross-origin request without a session: the method still comes first.
      conn = send_request(method, path, [{"origin", "https://evil.example"}])
      assert conn.status == 405, label
      assert get_resp_header(conn, "allow") == ["GET"], label
      if method != :head, do: assert(error_message(conn) == "Method not allowed", label)
    end
  end

  test "WebSocket handshakes must be same-origin" do
    for path <- ["/api/v1/ws", @base <> "/ws", "/api/v1/devices/not-a-uuid/ws", @public_ws],
        origin <- ["https://evil.example", "null", "http://localhost:3000"] do
      # Checked before the session, so a valid-looking cookie changes nothing.
      conn =
        send_request(:get, path, [
          @session_cookie,
          {"origin", origin},
          {"host", "localhost:8080"},
          {"upgrade", "websocket"}
        ])

      assert conn.status == 403, "#{path} #{origin}"
      assert error_message(conn) == "Cross-origin WebSocket connections are not allowed"
    end
  end

  test "the public WebSocket takes anyone, but only as a WebSocket" do
    for headers <- [[], [@session_cookie]] do
      conn = send_request(:get, @public_ws, headers)
      assert conn.status == 426
      assert get_resp_header(conn, "upgrade") == ["websocket"]
      assert error_message(conn) == "Expected a WebSocket upgrade request"
    end
  end

  test "WebSocket handshakes require an owner session" do
    collar = "ptk_" <> String.duplicate("a", 64)

    for path <- ["/api/v1/ws", @base <> "/ws", "/api/v1/devices/not-a-uuid/ws"],
        headers <- [
          [],
          [{"upgrade", "websocket"}],
          [{"origin", "http://localhost:8080"}, {"host", "localhost:8080"}],
          [{"authorization", "Bearer " <> collar}],
          [{"cookie", "pt_session=pts_"}]
        ] do
      assert_unauthorized(:get, path, headers)
    end
  end

  # Platform admin ----------------------------------------------------------------
  # Every check here happens before the session lookup, so no database is
  # needed; the 403 for owners who are not admins is covered by the auth
  # tests and scripts/verify_admin.py.

  @admin "/api/v1/admin"

  # The 16 admin routes: method, path and the allow header of the path.
  defp admin_routes do
    [
      {:get, @admin <> "/overview", "GET"},
      {:get, @admin <> "/owners", "GET"},
      {:get, @admin <> "/owners/" <> @other, "GET"},
      {:patch, @admin <> "/owners/" <> @other <> "/role", "PATCH"},
      {:post, @admin <> "/owners/" <> @other <> "/revoke-sessions", "POST"},
      {:get, @admin <> "/devices", "GET"},
      {:get, @admin <> "/devices/" <> @device, "GET"},
      {:get, @admin <> "/devices/" <> @device <> "/cells", "GET"},
      {:delete, @admin <> "/devices/" <> @device <> "/lost", "DELETE"},
      {:get, @admin <> "/cells", "GET"},
      {:get, @admin <> "/cells/lte_cat_m/999/901/4660/1000001", "GET"},
      {:get, @admin <> "/deliveries", "GET"},
      {:post, @admin <> "/deliveries/" <> @other <> "/retry", "POST"},
      {:get, @admin <> "/community-reports", "GET"},
      {:post, @admin <> "/community-reports/" <> @other <> "/remove", "POST"},
      {:get, @admin <> "/audit-logs", "GET"}
    ]
  end

  # Authentication comes before path ids and query parameters are validated.
  defp admin_unvalidated_routes do
    [
      {:get, @admin <> "/owners/not-a-uuid"},
      {:patch, @admin <> "/owners/not-a-uuid/role"},
      {:delete, @admin <> "/devices/not-a-uuid/lost"},
      {:get, @admin <> "/devices/not-a-uuid/cells"},
      {:get, @admin <> "/devices/" <> @device <> "/cells?limit=0"},
      {:get, @admin <> "/owners?limit=0&role=root"},
      {:get, @admin <> "/devices?status=lost&owner_id=nope"},
      {:get, @admin <> "/cells?rat=5g&device_id=nope"},
      {:get, @admin <> "/cells/5g/mcc/mnc/tac/id"},
      {:get, @admin <> "/cells/lte_cat_m/999/901/4660/1000001?limit=0"},
      {:get, @admin <> "/deliveries?channel=email"},
      {:get, @admin <> "/community-reports?status=nope"},
      {:post, @admin <> "/community-reports/not-a-uuid/remove"},
      {:get, @admin <> "/audit-logs?action=nope"}
    ]
  end

  defp assert_no_store(conn, label) do
    assert get_resp_header(conn, "cache-control") == ["no-store"], label
  end

  test "admin routes answer 405 with their allow header, not cacheable" do
    for {_method, path, allow} <- admin_routes(),
        method <-
          [:get, :post, :put, :patch, :delete, :options] --
            [String.to_atom(String.downcase(allow))],
        headers <- [[], [@session_cookie]] do
      label = "#{method} #{path} #{inspect(headers)}"
      conn = send_request(method, path, headers)
      assert conn.status == 405, label
      assert get_resp_header(conn, "allow") == [allow], label
      assert error_message(conn) == "Method not allowed", label
      assert_no_store(conn, label)
    end
  end

  test "admin routes require a session" do
    collar = "ptk_" <> String.duplicate("a", 64)

    for {method, path} <-
          Enum.map(admin_routes(), fn {m, p, _} -> {m, p} end) ++ admin_unvalidated_routes(),
        headers <- [
          [],
          [{"authorization", "Bearer " <> collar}],
          [{"cookie", "pt_session=" <> collar}],
          [{"authorization", "Bearer pts_" <> String.duplicate("Z", 64)}],
          [{"cookie", "pt_session=pts_"}]
        ] do
      label = "#{method} #{path} #{inspect(headers)}"
      assert_unauthorized(method, path, headers)
      assert_no_store(send_request(method, path, headers), label)
    end
  end

  test "admin writes reject cross-origin cookies" do
    for {method, path, _allow} <- admin_routes(),
        method != :get,
        origin <- ["https://evil.example", "null", "http://localhost:3000"] do
      label = "#{method} #{path} #{origin}"

      conn =
        send_request(method, path, [
          @session_cookie,
          {"origin", origin},
          {"host", "localhost:8080"}
        ])

      assert conn.status == 403, label
      assert error_message(conn) == "Cross-origin request rejected", label
      assert_no_store(conn, label)
    end
  end

  test "admin reads and bearer writes reach the session lookup" do
    # GET is never subject to the origin check, and bearer tokens are not
    # sent by browsers on their own: both reach the session lookup (which
    # crashes, as no database runs) instead of a 403.
    assert_error_sent(500, fn ->
      send_request(:get, @admin <> "/overview", [
        @session_cookie,
        {"origin", "https://evil.example"},
        {"host", "localhost:8080"}
      ])
    end)

    assert_error_sent(500, fn ->
      send_request(:delete, @admin <> "/devices/" <> @device <> "/lost", [
        {"authorization", "Bearer pts_" <> String.duplicate("a", 64)},
        {"origin", "https://evil.example"}
      ])
    end)
  end

  test "unknown admin paths are 404, not cacheable" do
    for path <- [
          @admin,
          @admin <> "/",
          @admin <> "/nope",
          @admin <> "/owners/" <> @other <> "/nope",
          @admin <> "/devices/" <> @device <> "/config",
          @admin <> "/cells/lte_cat_m",
          @admin <> "/cells/lte_cat_m/999/901/4660",
          @admin <> "/cells/lte_cat_m/999/901/4660/1000001/nope",
          @admin <> "/deliveries/" <> @other,
          @admin <> "/audit-logs/" <> @other
        ],
        method <- [:get, :post] do
      label = "#{method} #{path}"
      conn = send_request(method, path)
      assert conn.status == 404, label
      assert error_message(conn) == "Not found", label
    end

    # Under /api/v1/admin/, the 404 is not cacheable either.
    assert_no_store(send_request(:get, @admin <> "/nope"), "/nope")
  end

  # Sign in with Google and Apple ----------------------------------------------------
  # No provider is configured in unit tests (see OAuthControllerTest for the
  # configured paths).

  @oauth_routes [
    {"/api/v1/auth/providers", "GET"},
    {"/api/v1/auth/oauth/google/start", "GET"},
    {"/api/v1/auth/oauth/apple/start", "GET"},
    {"/api/v1/auth/oauth/facebook/start", "GET"},
    {"/api/v1/auth/oauth/google/callback", "GET"},
    {"/api/v1/auth/oauth/apple/callback", "POST"},
    {"/api/v1/auth/oauth/mobile-exchange", "POST"}
  ]

  test "sign-in routes answer 405 with their allow header, not cacheable" do
    for {path, allow} <- @oauth_routes,
        method <-
          [:get, :post, :put, :patch, :delete, :options] --
            [String.to_atom(String.downcase(allow))],
        headers <- [[], [@session_cookie]] do
      label = "#{method} #{path} #{inspect(headers)}"
      conn = send_request(method, path, headers)
      assert conn.status == 405, label
      assert get_resp_header(conn, "allow") == [allow], label
      assert error_message(conn) == "Method not allowed", label
      assert_no_store(conn, label)
    end
  end

  test "GET /api/v1/auth/providers lists no provider when none is configured" do
    conn = send_request(:get, "/api/v1/auth/providers")
    assert conn.status == 200
    assert get_resp_header(conn, "content-type") == [@json]
    assert conn.resp_body == ~s({"providers":[],"demo_mode":false,"dev_auth_enabled":false})
    assert_no_store(conn, "providers")
    assert send_request(:head, "/api/v1/auth/providers").status == 200
  end

  test "sign-in of an unconfigured or unknown provider is 404, not cacheable" do
    for {method, path} <- [
          {:get, "/api/v1/auth/oauth/google/start"},
          {:get, "/api/v1/auth/oauth/apple/start?return_to=/admin"},
          {:get, "/api/v1/auth/oauth/facebook/start"},
          {:get, "/api/v1/auth/oauth/Google/start"},
          # Before return_to is even looked at.
          {:get, "/api/v1/auth/oauth/google/start?return_to=https://evil.example"},
          {:get, "/api/v1/auth/oauth/google/callback?code=c&state=s"},
          {:post, "/api/v1/auth/oauth/apple/callback"}
        ] do
      label = "#{method} #{path}"
      conn = send_request(method, path)
      assert conn.status == 404, label
      assert error_message(conn) == "OAuth provider is not configured", label
      assert_no_store(conn, label)
      assert get_resp_header(conn, "set-cookie") == [], label
    end
  end

  test "other sign-in paths are plain 404s" do
    for path <- [
          "/api/v1/auth/oauth",
          "/api/v1/auth/oauth/google",
          "/api/v1/auth/oauth/google/start/extra",
          "/api/v1/auth/oauth/facebook/callback",
          "/api/v1/auth/oauth/google/callback/extra",
          "/api/v1/auth/oauth/mobile-exchange/extra",
          "/api/v1/auth/providers/google"
        ] do
      conn = send_request(:get, path)
      assert conn.status == 404, path
      assert error_message(conn) == "Not found", path
    end
  end

  # Health ------------------------------------------------------------------------

  test "GET /health without a database is 503 degraded" do
    conn = get(build_conn(), "/health")
    assert conn.status == 503
    assert get_resp_header(conn, "content-type") == [@json]
    assert conn.resp_body == ~s({"status":"degraded","database":"disconnected"})
  end

  # Web app -----------------------------------------------------------------------

  test "GET / redirects to the web app at /app, with an empty body" do
    for conn <- [get(build_conn(), "/"), head(build_conn(), "/")] do
      assert conn.status == 302
      assert get_resp_header(conn, "location") == ["/app"]
      assert conn.resp_body == ""
    end

    # The target is a constant: nothing of the request ends up in it.
    conn = get(build_conn(), "/?return_to=https://evil.example")
    assert conn.status == 302
    assert get_resp_header(conn, "location") == ["/app"]

    conn = post(build_conn(), "/")
    assert conn.status == 405
    assert get_resp_header(conn, "allow") == ["GET"]
    assert get_resp_header(conn, "location") == []
  end

  test "GET /app serves index.html" do
    # A trailing slash resolves to the same page.
    for path <- ["/app", "/app/"] do
      conn = get(build_conn(), path)
      assert conn.status == 200, path
      assert get_resp_header(conn, "content-type") == ["text/html; charset=utf-8"], path
      assert [etag] = get_resp_header(conn, "etag")
      assert etag =~ ~r/^[0-9A-F]+-[0-9A-F]+$/, path
      assert conn.resp_body =~ "<html", path
      assert conn.resp_body =~ ~s(src="/static/app.js"), path
      # The page is the same bytes as /static/index.html.
      assert conn.resp_body == get(build_conn(), "/static/index.html").resp_body, path
    end
  end

  test "HEAD /app answers like GET without a body; other methods are 405" do
    conn = head(build_conn(), "/app")
    assert conn.status == 200
    assert conn.resp_body == ""
    assert get_resp_header(conn, "content-type") == ["text/html; charset=utf-8"]

    conn = post(build_conn(), "/app")
    assert conn.status == 405
    assert get_resp_header(conn, "allow") == ["GET"]
    assert error_message(conn) == "Method not allowed"
  end

  test "the web app and the admin console link to /app, never to /" do
    # In production / is the website, so a link to it would leave the app.
    sources =
      for path <- Path.wildcard(Path.join(InternetOfDogs.Context.get().static_dir, "*.{html,js}")) do
        {Path.basename(path), File.read!(path)}
      end

    for {name, source} <- sources do
      refute source =~ ~s(href="/"), name
      refute source =~ ~s(returnTo: "/"), name
      refute source =~ ~s(returnTo = "/"), name
    end

    {_, admin} = List.keyfind(sources, "admin.html", 0)
    assert length(Regex.scan(~r/href="\/app"/, admin)) == 3

    manifest = Jason.decode!(get(build_conn(), "/static/manifest.webmanifest").resp_body)
    assert %{"start_url" => "/app", "scope" => "/app"} = manifest
    # The id stays: it is what makes an installed app the same app after the move.
    assert manifest["id"] == "/"
  end

  test "GET /admin serves the admin console page" do
    conn = get(build_conn(), "/admin")
    assert conn.status == 200
    assert get_resp_header(conn, "content-type") == ["text/html; charset=utf-8"]
    assert [etag] = get_resp_header(conn, "etag")
    assert etag =~ ~r/^[0-9A-F]+-[0-9A-F]+$/
    assert conn.resp_body =~ "<html"
    assert conn.resp_body =~ ~s(http-equiv="Content-Security-Policy")
    assert conn.resp_body =~ ~s(src="/static/admin.js")
    # The page is the same bytes as /static/admin.html, and is not the web app.
    assert conn.resp_body == get(build_conn(), "/static/admin.html").resp_body
    refute conn.resp_body == get(build_conn(), "/app").resp_body
    # Trailing and duplicate slashes resolve to the same page.
    assert get(build_conn(), "/admin/").status == 200
  end

  # The strict policy both pages carry (index.html, admin.html).
  @csp "default-src 'self'; script-src 'self' https://unpkg.com; style-src 'self' https://unpkg.com; " <>
         "img-src 'self' data: https://unpkg.com https://tile.openstreetmap.org; " <>
         "connect-src 'self' ws: wss:; manifest-src 'self'; object-src 'none'; base-uri 'none'; " <>
         "form-action 'none'"

  # tile.openstreetmap.org answers 403 "Access blocked" to tile requests with
  # no Referer, so neither page may use same-origin or no-referrer.
  test "both map pages send an origin-only Referer cross-origin" do
    for path <- ["/app", "/admin"] do
      page = get(build_conn(), path).resp_body
      assert page =~ ~s(<meta name="referrer" content="strict-origin-when-cross-origin" />), path
      refute page =~ ~s(content="same-origin"), path
      refute page =~ ~s(content="no-referrer"), path
    end
  end

  test "the sign-in pages offer only Google, Apple and demo sign-in, under the strict CSP" do
    for {path, providers, gone} <- [
          {"/app", ~w(auth-providers auth-providers-empty auth-error auth-demo),
           ~w(auth-login auth-register auth-tab-login auth-tab-register login-email login-password register-password)},
          {"/admin", ~w(gate-providers gate-providers-empty gate-error gate-demo),
           ~w(gate-login gate-email gate-password gate-submit)}
        ] do
      page = get(build_conn(), path).resp_body
      assert page =~ ~s(content="#{@csp}"), path
      assert page =~ ~s(class="auth-providers" role="group" aria-label="Sign in options"), path

      for id <- providers, do: assert(page =~ ~s(id="#{id}"), "#{path} lacks ##{id}")
      for id <- gone, do: refute(page =~ ~s(id="#{id}"), "#{path} still has ##{id}")

      # No password field, password copy or inline script anywhere.
      refute page =~ ~r/type="password"/i, path
      refute page =~ "demo-pet-tracker", path
      refute page =~ "demo-internet-of-dogs", path
      refute page =~ ~r/<script(?![^>]*\bsrc=)[^>]*>/i, path
      refute page =~ ~r/\son[a-z]+\s*=/i, path
    end
  end

  test "the web app is pet-first: My Pets, then the map, Lost & Found and alerts" do
    page = get(build_conn(), "/app").resp_body
    assert page =~ "<title>Internet of Dogs · My Pets</title>"

    # My Pets is the view the page starts on; the others are one tap away.
    assert page =~ ~r/<section id="pets-view"(?![^>]*\bhidden\b)[^>]*>/
    assert page =~ ~r/<section id="map-area"[^>]*\bhidden\b[^>]*>/
    assert page =~ ~r/<section id="alerts-view"[^>]*\bhidden\b[^>]*>/
    assert page =~ ~r/<section id="lostfound-view"[^>]*\bhidden\b[^>]*>/

    for view <- ~w(pets map community alerts) do
      assert page =~ ~s(data-nav="#{view}"), view
    end

    assert page =~ ~r/data-start-screen="pets"/
    assert page =~ ~r/data-start-screen="map"/
    assert page =~ ~r/id="pet-sheet"/
    assert page =~ "Add Pet"
    assert page =~ "Remove Pet"
    assert page =~ "Collar pairing token"

    # Owners add pets, not devices, and see Power Saving on or off instead of
    # the collar's "normal" tracking mode.
    for gone <- ["Add device", "Delete device", ~s(data-mode="normal"), ">Normal<"] do
      refute page =~ gone, "index.html still has #{gone}"
    end
  end

  test "visitors get the public Lost & Found, not a sign-in wall" do
    page = get(build_conn(), "/app").resp_body

    # Both screens start hidden: app.js shows the sign-in one only on request.
    assert page =~ ~r/<div id="auth-screen"[^>]*\bhidden\b[^>]*>/
    assert page =~ ~r/<button id="sign-in"[^>]*>Sign in</
    assert page =~ ~r/<button id="auth-close"[^>]*aria-label="Continue without signing in"/

    assert page =~ ~r/<button id="report-found"[^>]*>\s*I found a lost dog\s*</
    assert page =~ ~r/<button id="report-lost"[^>]*>\s*My dog is lost\s*</

    for filter <- ~w(all lost found collar) do
      assert page =~ ~s(data-lf-filter="#{filter}"), filter
    end

    # Nobody posts without being told what becomes public.
    assert page =~ "Everything here is public"
    assert page =~ "nearby corner instead of your door"
    assert page =~ "This link is shown only once."

    admin = get(build_conn(), "/admin").resp_body
    assert admin =~ ~s(data-tab="reports")
    assert admin =~ ~s(data-tab="cells")
    assert admin =~ ~s(<option value="community_report_removed">)
  end

  test "the app says that a lost pet's position is public" do
    app = get(build_conn(), "/static/app.js").resp_body
    assert app =~ "anyone will see ${name}'s exact location on the public Lost & Found map"
    refute app =~ "other users see its exact location"
    refute app =~ "other users can see its exact location"
  end

  test "ring copy says the request is queued, never that the collar is sounding" do
    # Nothing delivers a ring request to the collar yet (POST .../ring answers
    # 202 with delivery "queued").
    sources =
      for path <- ["/app", "/static/app.js", "/static/pets-view.js", "/static/pet-status.js"] do
        get(build_conn(), path).resp_body
      end

    source = Enum.join(sources, "\n")
    assert source =~ "Ring requested — queued for the collar's next check-in"
    refute source =~ ~r/collar is (now )?(ringing|beeping|sounding|playing)/i
  end

  test "the frontend modules sign in without passwords and never build HTML from strings" do
    files = Path.wildcard(Path.join(InternetOfDogs.Context.get().static_dir, "*.js"))
    names = Enum.map(files, &Path.basename/1)

    assert Enum.all?(
             ~w(api.js app.js auth.js admin.js admin-api.js dom.js lost-found.js nearby.js pet-status.js) ++
               ~w(pets-view.js report-form.js),
             &(&1 in names)
           )

    for name <- names do
      conn = get(build_conn(), "/static/" <> name)
      assert conn.status == 200, name
      source = conn.resp_body

      for sink <- ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] do
        refute String.contains?(source, sink), "#{name} uses #{sink}"
      end

      # Password sign-in and registration are gone from the UI (the API
      # routes stay until the scripts move to OAuth).
      for needle <- [
            "DEMO_PASSWORD",
            "demo-pet-tracker",
            "demo-internet-of-dogs",
            "/api/v1/auth/login",
            "/api/v1/auth/register"
          ] do
        refute String.contains?(source, needle), "#{name} still references #{needle}"
      end
    end

    auth = get(build_conn(), "/static/auth.js").resp_body
    assert auth =~ "/api/v1/auth/oauth/"
    assert get(build_conn(), "/static/api.js").resp_body =~ "/api/v1/auth/demo-login"
    assert get(build_conn(), "/static/admin-api.js").resp_body =~ "/api/v1/auth/demo-login"
  end

  test "HEAD /admin answers like GET without a body; other methods are 405" do
    conn = head(build_conn(), "/admin")
    assert conn.status == 200
    assert conn.resp_body == ""
    assert get_resp_header(conn, "content-type") == ["text/html; charset=utf-8"]

    conn = post(build_conn(), "/admin")
    assert conn.status == 405
    assert get_resp_header(conn, "allow") == ["GET"]
    assert error_message(conn) == "Method not allowed"
  end

  test "static files get their MIME type and an ETag" do
    for {path, type} <- [
          {"/static/app.js", "text/javascript; charset=utf-8"},
          {"/static/styles.css", "text/css; charset=utf-8"},
          {"/static/index.html", "text/html; charset=utf-8"},
          {"/static/admin.html", "text/html; charset=utf-8"},
          {"/static/admin.js", "text/javascript; charset=utf-8"},
          {"/static/admin-api.js", "text/javascript; charset=utf-8"},
          {"/static/admin.css", "text/css; charset=utf-8"},
          {"/static/manifest.webmanifest", "application/manifest+json"}
        ] do
      conn = get(build_conn(), path)
      assert conn.status == 200, path
      assert get_resp_header(conn, "content-type") == [type], path
      assert [etag] = get_resp_header(conn, "etag")
      # The ETag: uppercase hex size, a dash, uppercase hex mtime.
      assert etag =~ ~r/^[0-9A-F]+-[0-9A-F]+$/, path
    end
  end

  test "a matching If-None-Match is 304 with only the ETag" do
    [etag] = get_resp_header(get(build_conn(), "/static/app.js"), "etag")
    conn = build_conn() |> put_req_header("if-none-match", etag) |> get("/static/app.js")
    assert conn.status == 304
    assert conn.resp_body == ""
    assert get_resp_header(conn, "etag") == [etag]
    assert get_resp_header(conn, "content-type") == []
  end

  test "ranges" do
    full = get(build_conn(), "/static/app.js").resp_body
    size = byte_size(full)

    conn = build_conn() |> put_req_header("range", "bytes=0-9") |> get("/static/app.js")
    assert conn.status == 206
    assert conn.resp_body == binary_part(full, 0, 10)
    assert get_resp_header(conn, "accept-ranges") == ["bytes"]
    assert get_resp_header(conn, "content-range") == ["bytes 0-9/#{size}"]

    conn = build_conn() |> put_req_header("range", "bytes=-5") |> get("/static/app.js")
    assert conn.status == 206
    assert conn.resp_body == binary_part(full, size - 5, 5)

    conn = build_conn() |> put_req_header("range", "bytes=#{size + 10}-") |> get("/static/app.js")
    assert conn.status == 416
    assert get_resp_header(conn, "range") == ["bytes=*"]
    assert error_message(conn) == "Request failed"

    conn = build_conn() |> put_req_header("range", "lines=1-2") |> get("/static/app.js")
    assert conn.status == 400
    assert error_message(conn) == "Bad request: Invalid range"
  end

  test "missing static files and traversal attempts are 404" do
    for path <- [
          "/static/missing.js",
          "/static/",
          "/static",
          "/static/../mix.exs",
          "/static/..%2F..%2Fmix.exs",
          "/static/%2e%2e/%2e%2e/mix.exs"
        ] do
      conn = get(build_conn(), path)
      assert conn.status == 404, path
      assert error_message(conn) == "Not found", path
    end
  end

  # Collar telemetry: everything decided before the database ------------------------

  test "telemetry requires application/json" do
    for path <- ["/api/v1/telemetry", "/api/v1/telemetry/batch"],
        content_type <- [nil, "text/plain", "application/jsonx", "application/json-patch+json"] do
      # Phoenix.ConnTest insists on a content type for a binary body, so build
      # the request with Plug.Test and call the endpoint directly.
      conn = Plug.Test.conn(:post, path, "{}")

      conn =
        if content_type, do: put_req_header(conn, "content-type", content_type), else: conn

      conn = @endpoint.call(conn, @endpoint.init([]))
      assert conn.status == 415, "#{path} #{inspect(content_type)}"
      assert get_resp_header(conn, "accept") == ["application/json"]
      assert error_message(conn) == "Unsupported media type"
    end

    # Parameters after `;` are fine.
    conn =
      build_conn()
      |> put_req_header("content-type", "application/json; charset=utf-8")
      |> post("/api/v1/telemetry", "{}")

    assert conn.status == 400
  end

  test "telemetry rejects bodies over 8,000,000 bytes" do
    body = ~s({"pad":") <> String.duplicate("a", 8_000_000) <> ~s("})
    conn = send_json(:post, "/api/v1/telemetry", body)
    assert conn.status == 413
    assert error_message(conn) == "Request body is too large"
  end

  test "telemetry rejects invalid JSON and reports the first decode error" do
    cases = [
      {"/api/v1/telemetry", "{", "Request body must be valid JSON"},
      {"/api/v1/telemetry", "", "Request body must be valid JSON"},
      {"/api/v1/telemetry", "[]", "Request body must be a JSON object"},
      {"/api/v1/telemetry", "{}", "Missing required field: device_id"},
      {"/api/v1/telemetry", ~s({"device_id":1}),
       "Invalid field device_id: expected string, got integer"},
      {"/api/v1/telemetry", ~s({"device_id":"x","latitude":"1"}),
       "Invalid field latitude: expected number, got string"},
      {"/api/v1/telemetry", ~s({"device_id":"x","latitude":1,"longitude":2,"battery_pct":50.5}),
       "Invalid field battery_pct: expected integer, got number"},
      {"/api/v1/telemetry/batch", "[]", "Request body must be a JSON object"},
      {"/api/v1/telemetry/batch", ~s({"device_id":"x"}), "Missing required field: points"},
      {"/api/v1/telemetry/batch", ~s({"device_id":"x","points":{}}),
       "Invalid field points: expected array, got object"},
      {"/api/v1/telemetry/batch", ~s({"device_id":"x","points":[1]}),
       "Invalid field points.0: expected object, got integer"},
      {"/api/v1/telemetry/batch", ~s({"device_id":"x","points":[{"latitude":1}]}),
       "Missing required field: points.0.longitude"}
    ]

    for {path, body, message} <- cases do
      conn = send_json(:post, path, body)
      assert conn.status == 400, body
      assert error_message(conn) == message, body
    end
  end

  test "telemetry answers 400 to numbers too large for a float, before any collar token check" do
    # These bodies are decoded before the collar's token is looked up, so
    # anyone can send them: they must not crash the request.
    huge = String.duplicate("9", 400)

    cases = [
      {"/api/v1/telemetry", ~s({"device_id":"#{@device}","latitude":#{huge},"longitude":2}),
       "Invalid field latitude: expected number, got a number out of range"},
      {"/api/v1/telemetry", ~s({"device_id":"#{@device}","latitude":1,"longitude":-#{huge}}),
       "Invalid field longitude: expected number, got a number out of range"},
      {"/api/v1/telemetry/batch",
       ~s({"device_id":"#{@device}","points":[{"latitude":#{huge},"longitude":2}]}),
       "Invalid field points.0.latitude: expected number, got a number out of range"},
      # A decimal that overflows is not JSON this server can read at all.
      {"/api/v1/telemetry", ~s({"device_id":"#{@device}","latitude":1.0e999,"longitude":2}),
       "Request body must be valid JSON"}
    ]

    for {path, body, message} <- cases do
      conn = send_json(:post, path, body)
      assert conn.status == 400, body
      assert error_message(conn) == message, body
    end
  end

  test "telemetry validation errors are 400 before any database access" do
    single = fn fields -> Jason.encode!(Map.merge(%{"device_id" => @device}, point(fields))) end

    cases = [
      {"/api/v1/telemetry", single.(%{"device_id" => "nope"}), "device_id must be a valid UUID"},
      {"/api/v1/telemetry", single.(%{"latitude" => 91}),
       "latitude must be between -90.0 and 90.0"},
      {"/api/v1/telemetry", single.(%{"recorded_at" => "yesterday"}),
       "recorded_at must be an RFC 3339 timestamp with timezone, e.g. 2026-01-01T12:00:00Z"},
      {"/api/v1/telemetry", single.(%{"recorded_at" => "2999-01-01T00:00:00Z"}),
       "recorded_at must not be in the future"},
      {"/api/v1/telemetry", single.(%{"battery_pct" => 101}),
       "battery_pct must be between 0 and 100"},
      {"/api/v1/telemetry/batch", Jason.encode!(%{"device_id" => @device, "points" => []}),
       "points must contain between 1 and 100 items"},
      {"/api/v1/telemetry/batch",
       Jason.encode!(%{"device_id" => @device, "points" => List.duplicate(point(), 101)}),
       "points must contain between 1 and 100 items"},
      {"/api/v1/telemetry/batch",
       Jason.encode!(%{
         "device_id" => @device,
         "points" => [point(), point(%{"longitude" => 181})]
       }), "points[1]: longitude must be between -180.0 and 180.0"}
    ]

    for {path, body, message} <- cases do
      conn = send_json(:post, path, body)
      assert conn.status == 400, message
      assert error_message(conn) == message
    end
  end

  test "a crash is a JSON 500" do
    # A valid upload reaches the database, which unit tests do not start.
    body = Jason.encode!(Map.merge(%{"device_id" => @device}, point()))

    {status, headers, response} =
      assert_error_sent(500, fn -> send_json(:post, "/api/v1/telemetry", body) end)

    assert status == 500
    assert {"content-type", @json} in headers
    assert response == ~s({"error":"Internal server error"})
  end
end
