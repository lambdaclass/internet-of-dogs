defmodule PetTrackerWeb.RouterTest do
  @moduledoc """
  Route table and HTTP edge behaviour that needs no database, through the
  whole endpoint (logging, HEAD, path normalisation, router, handlers).
  Unit tests run without PostgreSQL, so a request that reached the database
  would fail with 500 (or 503 for `/health`).
  """

  use ExUnit.Case, async: true

  import Phoenix.ConnTest
  import Plug.Conn

  @endpoint PetTrackerWeb.Endpoint

  @device "0f8fad5b-d9cb-469f-a165-70867728950e"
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

  defp point(fields \\ %{}) do
    Map.merge(%{"latitude" => -34.6037, "longitude" => -58.3816}, fields)
  end

  # Routes and methods ------------------------------------------------------------

  test "every route answers 405 with an allow header for other methods" do
    for {path, methods, allow} <- [
          {"/", [:post, :put, :patch, :delete, :options], "GET"},
          {"/static/app.js", [:post, :put, :patch, :delete], "GET"},
          {"/health", [:post, :put, :patch, :delete, :options], "GET"},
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
    for path <- ["/nope", "/api", "/api/v1", "/api/v1/telemetry/batch/extra", "/healthz"],
        method <- [:get, :post] do
      conn = dispatch(build_conn(), @endpoint, method, path)
      assert conn.status == 404, path
      assert error_message(conn) == "Not found", path
    end
  end

  test "paths are matched raw, after dot-segment resolution, like wisp.path_segments" do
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
    assert head(build_conn(), "/").status == 200
    assert head(build_conn(), "/static/styles.css").status == 200
    assert head(build_conn(), "/health").status == 503
    assert head(build_conn(), "/nope").status == 404
  end

  test "responses carry no default cache-control header" do
    assert get_resp_header(get(build_conn(), "/health"), "cache-control") == []
    assert get_resp_header(get(build_conn(), "/nope"), "cache-control") == []
  end

  # Health ------------------------------------------------------------------------

  test "GET /health without a database is 503 degraded" do
    conn = get(build_conn(), "/health")
    assert conn.status == 503
    assert get_resp_header(conn, "content-type") == [@json]
    assert conn.resp_body == ~s({"status":"degraded","database":"disconnected"})
  end

  # Live map ----------------------------------------------------------------------

  test "GET / serves index.html" do
    conn = get(build_conn(), "/")
    assert conn.status == 200
    assert get_resp_header(conn, "content-type") == ["text/html; charset=utf-8"]
    assert conn.resp_body =~ "<html"
    assert [_etag] = get_resp_header(conn, "etag")
  end

  test "static files get their MIME type and an ETag" do
    for {path, type} <- [
          {"/static/app.js", "text/javascript; charset=utf-8"},
          {"/static/styles.css", "text/css; charset=utf-8"},
          {"/static/index.html", "text/html; charset=utf-8"},
          {"/static/manifest.webmanifest", "application/octet-stream"}
        ] do
      conn = get(build_conn(), path)
      assert conn.status == 200, path
      assert get_resp_header(conn, "content-type") == [type], path
      assert [etag] = get_resp_header(conn, "etag")
      # wisp's ETag: uppercase hex size, a dash, uppercase hex mtime.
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
