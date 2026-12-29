defmodule InternetOfDogsWeb.TelemetryControllerTest do
  @moduledoc """
  Collar authentication and the upload rate limit of both ingestion routes,
  through the whole endpoint and the real ingestion transaction.
  `InternetOfDogs.FakeDatabase` answers the queries; storing points needs
  PostgreSQL and is covered by `scripts/simulate_collar.py`.

  Not async: the repo name, the request context and the rate limiter are
  global.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Context, FakeDatabase, RateLimiter}
  alias InternetOfDogs.Domain.DeviceToken
  alias InternetOfDogsWeb.RouteTable

  @endpoint InternetOfDogsWeb.Endpoint
  @json "application/json; charset=utf-8"
  @device "0f8fad5b-d9cb-469f-a165-70867728950e"
  @other "7c9e6679-7425-40de-944b-e07fc1f90ae7"
  @owner "a0000000-0000-4000-8000-00000000000a"
  @token "ptk_" <> String.duplicate("a", 64)
  @wrong_token "ptk_" <> String.duplicate("b", 64)

  @lock "FROM devices WHERE id = $1"
  @insert "INSERT INTO telemetry"

  setup do
    context = Context.get()
    RateLimiter.reset()

    on_exit(fn ->
      Context.put(context)
      RateLimiter.reset()
    end)

    FakeDatabase.start()
  end

  defp limit(uploads) do
    context = Context.get()

    Context.put(%{
      context
      | request_rate_limits: %{context.request_rate_limits | telemetry: uploads}
    })
  end

  # The database holds one device, with this stored token digest (`nil` for one
  # registered before collar tokens). Its points are all duplicates already, so
  # an authorized upload is a `409` that stores nothing.
  defp stored(token_hash) do
    device =
      [@device, "Luna", "collar-001", ~U[2026-01-01 00:00:00Z], token_hash != nil, "normal"] ++
        [1, "normal", 300, 30, 900, 1800, 25, 75, 90, 8] ++
        [@owner, "lost_only", true, false, nil, nil, false, nil]

    private = [token_hash, nil, nil, nil, nil, nil, nil, nil, nil, nil, nil]
    FakeDatabase.allow([{@lock, [device ++ private]}, {@insert, []}])
  end

  defp no_device, do: FakeDatabase.allow([{@lock, []}])

  # A body both routes accept: each one ignores the other's fields.
  defp body(device_id) do
    point = %{"latitude" => -34.6, "longitude" => -58.4, "recorded_at" => "2026-01-01T00:00:00Z"}
    Map.merge(point, %{"device_id" => device_id, "points" => [point]})
  end

  defp upload(path, headers, body \\ body(@device)) do
    headers
    |> Enum.reduce(build_conn(), fn {name, value}, conn -> put_req_header(conn, name, value) end)
    |> put_req_header("content-type", "application/json")
    |> post(path, if(is_binary(body), do: body, else: Jason.encode!(body)))
  end

  defp bearer(token), do: [{"authorization", "Bearer " <> token}]

  defp error(conn) do
    assert get_resp_header(conn, "content-type") == [@json]
    {conn.status, Jason.decode!(conn.resp_body)["error"]}
  end

  defp assert_limited(conn, label) do
    assert error(conn) == {429, "Too many requests, try again later"}, label
    assert [seconds] = get_resp_header(conn, "retry-after")
    assert String.to_integer(seconds) in 1..60, label
    assert get_resp_header(conn, "cache-control") == ["no-store"], label
  end

  # Every route the route table classifies as a collar upload.
  defp paths do
    paths = for {:post, path} <- RouteTable.collar_routes(), do: path
    assert Enum.sort(paths) == ["/api/v1/telemetry", "/api/v1/telemetry/batch"]
    paths
  end

  # Collar authentication -----------------------------------------------------------

  test "a device registered before collar tokens is cut off: 401, with or without a token" do
    for path <- paths(),
        headers <- [
          [],
          bearer(@token),
          [{"x-device-token", @token}],
          bearer("pts_" <> String.duplicate("a", 64))
        ] do
      label = "#{path} #{inspect(headers)}"
      stored(nil)
      conn = upload(path, headers)
      assert error(conn) == {401, "Missing device token"}, label
      assert get_resp_header(conn, "www-authenticate") == ["Bearer"], label

      # Refused before anything is stored, and rolled back.
      assert_received {:query, lock, _}
      assert lock =~ "FOR NO KEY UPDATE"
      assert_received :rollback
      refute_received {:query, _, _}
      refute_received :commit
    end
  end

  test "every collar route authenticates the collar by its own token" do
    for path <- paths() do
      stored(DeviceToken.hash(@token))

      conn = upload(path, [])
      assert error(conn) == {401, "Missing device token"}, path
      assert get_resp_header(conn, "www-authenticate") == ["Bearer"], path

      # Neither another collar's token nor an owner session will do.
      for token <- [@wrong_token, "pts_" <> String.duplicate("a", 64)],
          do: assert(error(upload(path, bearer(token))) == {403, "Invalid device token"}, path)

      refute_received :commit

      for headers <- [bearer(@token), [{"x-device-token", @token}]] do
        assert {409, _already_received} = error(upload(path, headers)), path
        assert_received :commit
      end

      no_device()
      assert error(upload(path, bearer(@token))) == {404, "Device not found"}, path
    end
  end

  # Rate limit ---------------------------------------------------------------------

  test "uploads over the limit of a token are 429 with retry-after, before the body is read" do
    for path <- paths() do
      RateLimiter.reset()
      limit(2)
      stored(DeviceToken.hash(@token))

      for _ <- 1..2, do: assert(upload(path, bearer(@token)).status == 409)
      flush()
      assert_limited(upload(path, bearer(@token)), path)
      # Either header is the same token, and a body it could not parse is not
      # even looked at.
      assert_limited(upload(path, [{"x-device-token", @token}], "{"), path)
      refute_received {:query, _, _}

      # Another collar is not affected.
      assert upload(path, bearer(@wrong_token)).status == 403
    end
  end

  test "both routes count together, and a refused upload counts" do
    limit(3)
    stored(DeviceToken.hash(@token))
    assert upload("/api/v1/telemetry", bearer(@token)).status == 409
    assert upload("/api/v1/telemetry/batch", bearer(@token)).status == 409
    assert upload("/api/v1/telemetry", bearer(@token), "{").status == 400
    assert_limited(upload("/api/v1/telemetry/batch", bearer(@token)), "batch")
  end

  test "without a token the limit is the named device's, and does not touch its collar" do
    for path <- paths() do
      RateLimiter.reset()
      limit(1)
      stored(DeviceToken.hash(@token))

      assert upload(path, []).status == 401
      assert_limited(upload(path, []), path)
      # The same device, written differently.
      assert_limited(upload(path, [], body(String.upcase(@device))), path)

      # Someone who knows the id cannot use up the collar's own limit.
      assert upload(path, bearer(@token)).status == 409

      assert upload(path, [], body(@other)).status == 401
    end
  end

  test "a cut-off collar that keeps trying is limited too" do
    limit(1)
    stored(nil)
    assert upload("/api/v1/telemetry", bearer(@token)).status == 401
    assert_limited(upload("/api/v1/telemetry", bearer(@token)), "with a token")
    assert upload("/api/v1/telemetry", []).status == 401
    assert_limited(upload("/api/v1/telemetry", []), "without one")
  end

  test "the limiter never holds a collar token" do
    stored(DeviceToken.hash(@token))
    assert upload("/api/v1/telemetry", bearer(@token)).status == 409
    entries = inspect(:ets.tab2list(RateLimiter), limit: :infinity, printable_limit: :infinity)
    assert entries =~ DeviceToken.hash(@token)
    refute entries =~ @token
  end

  defp flush do
    receive do
      _ -> flush()
    after
      0 -> :ok
    end
  end
end
