defmodule InternetOfDogsWeb.CorsTest do
  @moduledoc """
  The CORS allowlist (`InternetOfDogsWeb.Plugs.Cors`) through the whole
  endpoint: who gets CORS headers, how preflights are answered, and that being
  listed lifts no other check.

  Not async: the request context is global (`:persistent_term`), so it is
  swapped for one with an allowlist and restored afterwards.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.Context

  @endpoint InternetOfDogsWeb.Endpoint
  @listed "https://app.example.com"
  @also_listed "http://localhost:5173"
  @host "api.example.com"
  @session_cookie {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}
  @reports "/api/v1/community/reports"

  # Origins that are not listed, some of them close to one that is.
  @not_listed [
    "https://evil.example",
    "null",
    "*",
    "",
    "http://app.example.com",
    "https://app.example.com:8443",
    "https://app.example.com.evil.example",
    "https://evil.example/https://app.example.com",
    "https://sub.app.example.com",
    "https://APP.example.com",
    "https://app.example.com/",
    "https://app.example.com, https://evil.example",
    <<0xFF>>
  ]

  setup do
    original = Context.get()
    on_exit(fn -> Context.put(original) end)
    allowlist([@listed, @also_listed])
  end

  defp allowlist(origins), do: Context.put(%{Context.get() | cors_allowed_origins: origins})

  # `put_req_header/3` refuses `host`, and would replace a repeated header.
  defp request(method, path, headers, body \\ nil) do
    conn = build_conn()
    dispatch(%{conn | req_headers: headers ++ conn.req_headers}, @endpoint, method, path, body)
  end

  defp preflight(path, origin, method \\ "POST") do
    request(:options, path, [
      {"origin", origin},
      {"access-control-request-method", method},
      {"access-control-request-headers", "authorization,content-type"}
    ])
  end

  defp cors_headers(conn),
    do: for({"access-control-" <> name, value} <- conn.resp_headers, into: %{}, do: {name, value})

  defp error(conn), do: {conn.status, Jason.decode!(conn.resp_body)["error"]}

  @readable %{
    "allow-credentials" => "true",
    "expose-headers" => "retry-after"
  }

  defp assert_readable_by(conn, origin, label) do
    assert cors_headers(conn) == Map.put(@readable, "allow-origin", origin), label
    assert get_resp_header(conn, "vary") == ["Origin"], label
  end

  # Requests with a normal answer --------------------------------------------------

  test "a listed origin may read every response, errors included" do
    for origin <- [@listed, @also_listed],
        {method, path, status} <- [
          {:get, "/api/v1/auth/providers", 200},
          {:get, "/static/app.js", 200},
          {:get, "/", 302},
          {:get, "/api/v1/devices", 401},
          {:get, "/api/v1/admin/overview", 401},
          {:get, "/nope", 404},
          {:post, "/health", 405},
          {:post, "/api/v1/telemetry", 415},
          {:get, "/health", 503}
        ] do
      conn = request(method, path, [{"origin", origin}])
      assert conn.status == status, path
      assert_readable_by(conn, origin, "#{path} #{origin}")
    end
  end

  test "a listed origin may read the response of a crash" do
    # Without a database, a session lookup crashes the request.
    {500, headers, _body} =
      assert_error_sent(500, fn ->
        request(:get, "/api/v1/devices", [@session_cookie, {"origin", @listed}])
      end)

    assert {"access-control-allow-origin", @listed} in headers
  end

  test "an origin that is not listed gets the usual answer without CORS headers" do
    for origin <- @not_listed do
      label = inspect(origin)
      conn = request(:get, "/api/v1/auth/providers", [{"origin", origin}])
      assert conn.status == 200, label
      assert cors_headers(conn) == %{}, label
    end
  end

  test "a repeated Origin header is nobody's, even with a listed one in it" do
    for others <- [["https://evil.example"], [@also_listed]],
        origins <- [[@listed | others], others ++ [@listed]] do
      headers = Enum.map(origins, &{"origin", &1})
      assert cors_headers(request(:get, "/api/v1/auth/providers", headers)) == %{}

      conn =
        request(:options, @reports, [{"access-control-request-method", "POST"} | headers])

      assert conn.status == 403
      assert cors_headers(conn) == %{}
    end
  end

  test "with an allowlist every response varies by Origin, so no cache mixes them up" do
    for headers <- [[], [{"origin", "https://evil.example"}], [{"origin", @listed}]] do
      conn = request(:get, "/static/app.js", headers)
      assert get_resp_header(conn, "vary") == ["Origin"], inspect(headers)
    end
  end

  test "the default denies everyone and changes no response" do
    allowlist([])

    for origin <- [@listed, "https://evil.example", "http://#{@host}", "null"] do
      conn = request(:get, "/api/v1/auth/providers", [{"origin", origin}, {"host", @host}])
      assert conn.status == 200, origin
      assert cors_headers(conn) == %{}, origin
      assert get_resp_header(conn, "vary") == [], origin

      conn = preflight("/api/v1/devices", origin)
      assert error(conn) == {403, "Origin is not allowed"}, origin
      assert cors_headers(conn) == %{}, origin
    end
  end

  # Preflights ---------------------------------------------------------------------

  test "a listed origin's preflight is 204 with the allowed methods and headers" do
    for origin <- [@listed, @also_listed],
        path <- ["/api/v1/devices", "/api/v1/telemetry", @reports, "/api/v1/auth/me", "/nope"],
        method <- ["GET", "POST", "PATCH", "DELETE"] do
      label = "#{method} #{path} #{origin}"
      conn = preflight(path, origin, method)
      assert conn.status == 204, label
      assert conn.resp_body == "", label
      assert get_resp_header(conn, "vary") == ["Origin"], label

      assert cors_headers(conn) ==
               Map.merge(@readable, %{
                 "allow-origin" => origin,
                 "allow-methods" => "GET, HEAD, POST, PATCH, DELETE",
                 "allow-headers" => "authorization, content-type, x-management-token"
               }),
             label
    end
  end

  test "the allowed methods are the ones the router takes" do
    allowed =
      preflight("/api/v1/devices", @listed)
      |> get_resp_header("access-control-allow-methods")
      |> hd()
      |> String.split(", ")

    routed =
      for {verb, _path} <- InternetOfDogsWeb.RouteTable.handled_routes(),
          uniq: true,
          do: verb |> Atom.to_string() |> String.upcase()

    # HEAD is answered as GET.
    assert Enum.sort(allowed) == Enum.sort(["HEAD" | routed])
  end

  test "any other origin's preflight is 403 without CORS headers" do
    for origin <- @not_listed, path <- ["/api/v1/devices", @reports, "/nope"] do
      conn = preflight(path, origin)
      assert error(conn) == {403, "Origin is not allowed"}, "#{path} #{inspect(origin)}"
      assert cors_headers(conn) == %{}, "#{path} #{inspect(origin)}"
    end
  end

  test "an OPTIONS request that is not a preflight goes to the router" do
    # No `access-control-request-method`, or no `origin`: `405`, or `404` for an
    # unknown path, like without an allowlist.
    for headers <- [
          [],
          [{"origin", "https://evil.example"}],
          [{"access-control-request-method", "POST"}]
        ] do
      conn = request(:options, "/api/v1/devices", headers)
      assert error(conn) == {405, "Method not allowed"}, inspect(headers)
      assert get_resp_header(conn, "allow") == ["GET, POST"], inspect(headers)
      assert cors_headers(conn) == %{}, inspect(headers)
      assert request(:options, "/nope", headers).status == 404, inspect(headers)
    end

    conn = request(:options, "/api/v1/devices", [{"origin", @listed}])
    assert conn.status == 405
    assert_readable_by(conn, @listed, "OPTIONS without a preflight")
  end

  # Being listed lifts no other check ----------------------------------------------

  test "a listed origin still cannot write with the session cookie" do
    for {method, path} <- [
          {:post, "/api/v1/devices"},
          {:delete, "/api/v1/devices/0f8fad5b-d9cb-469f-a165-70867728950e"},
          {:post, "/api/v1/auth/logout"},
          # The public writes check the origin with or without a session.
          {:post, @reports}
        ] do
      conn = request(method, path, [@session_cookie, {"origin", @listed}, {"host", @host}])
      assert error(conn) == {403, "Cross-origin request rejected"}, path
      assert_readable_by(conn, @listed, path)
    end
  end

  test "a listed origin writes with a bearer token" do
    # Past the origin check: the session lookup crashes, as no database runs.
    assert_error_sent(500, fn ->
      request(:post, "/api/v1/devices", [
        {"authorization", "Bearer pts_" <> String.duplicate("a", 64)},
        {"origin", @listed},
        {"host", @host}
      ])
    end)
  end

  test "a listed origin still cannot open a WebSocket" do
    for path <- ["/api/v1/ws", "/api/v1/community/ws"] do
      conn =
        request(:get, path, [
          @session_cookie,
          {"origin", @listed},
          {"host", @host},
          {"upgrade", "websocket"}
        ])

      assert error(conn) == {403, "Cross-origin WebSocket connections are not allowed"}, path
    end
  end
end
