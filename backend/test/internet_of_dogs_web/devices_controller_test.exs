defmodule InternetOfDogsWeb.DevicesControllerTest do
  @moduledoc """
  `PATCH /api/v1/devices/:id/favorite` and `POST /api/v1/devices/:id/ring`
  with a session, through the whole endpoint: the `400`s and `415` of a bad
  request, which come after authentication, and what a favorite toggle
  answers and publishes. `InternetOfDogsWeb.RouterTest` covers everything
  before the session lookup; ring requests need a transaction, so
  `scripts/simulate_collar.py` covers them (and real SQL) end to end.

  Unit tests run without PostgreSQL, so `StubSQL` stands in for the connection
  pool. It is registered the way `Ecto.Adapters.SQL` registers a started repo
  (`Ecto.Repo.Registry`, internal to Ecto), and answers the session lookup
  plus the queries a test allows; any other query fails the request.

  Not async: the repo name is global, and the async tests rely on no
  database running.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Events, Repo}

  @endpoint InternetOfDogsWeb.Endpoint
  @json "application/json; charset=utf-8"
  @owner "a0000000-0000-4000-8000-00000000000a"
  @device "0f8fad5b-d9cb-469f-a165-70867728950e"
  @base "/api/v1/devices/" <> @device

  defmodule StubSQL do
    @moduledoc false

    # The `query/4` of an `Ecto.Adapters.SQL.Connection`, given the registered
    # `pid`. The test process also runs the request, so its dictionary holds
    # the rows of each allowed query, by the start of its SQL.
    def query(_pool, sql, params, _opts) do
      sql = IO.iodata_to_binary(sql)
      answers = Process.get(__MODULE__, [])

      case Enum.find(answers, fn {prefix, _rows} -> String.starts_with?(sql, prefix) end) do
        {_prefix, rows} ->
          send(self(), {:query, sql, params})
          {:ok, %Postgrex.Result{rows: rows, num_rows: length(rows)}}

        nil ->
          raise "unexpected query: " <> sql
      end
    end
  end

  setup do
    pool = start_supervised!({Agent, fn -> nil end})
    true = Process.register(pool, Repo)

    meta = %{
      pid: pool,
      sql: StubSQL,
      telemetry: {Repo, :debug, [:internet_of_dogs, :repo, :query]},
      opts: [],
      log_stacktrace_mfa: nil
    }

    :ok = Ecto.Repo.Registry.associate(pool, Repo, meta)
    allow([])
  end

  # The queries this test allows besides the session lookup.
  defp allow(answers) do
    owner = [@owner, "ana@example.com", "Ana", ~U[2026-01-01 00:00:00.000000Z], nil, "owner"]
    Process.put(StubSQL, [{"SELECT o.id::text", [owner]} | answers])
    :ok
  end

  defp request(method, path, body, content_type \\ "application/json") do
    build_conn()
    |> put_req_header("authorization", "Bearer pts_" <> String.duplicate("a", 64))
    |> put_req_header("content-type", content_type)
    |> dispatch(@endpoint, method, path, body)
  end

  defp assert_error(conn, status, message, label) do
    assert conn.status == status, label
    assert get_resp_header(conn, "content-type") == [@json], label
    assert Jason.decode!(conn.resp_body) == %{"error" => message}, label
  end

  # A `devices` row, in the order of the columns `Devices` selects.
  defp device_row(is_favorite) do
    [@device, "Luna", "collar-001", ~U[2026-01-01 00:00:00.123456Z], true, "normal"] ++
      [1, "normal", 300, 30, 900, 1800, 25, 75, 90, 8] ++
      [@owner, "lost_only", true, false, nil, nil, is_favorite, nil]
  end

  test "a malformed device id is 400" do
    for {method, path, body} <- [
          {:patch, "/api/v1/devices/not-a-uuid/favorite", ~s({"is_favorite": true})},
          # Before the body is even read.
          {:patch, "/api/v1/devices/not-a-uuid/favorite", "{"},
          {:post, "/api/v1/devices/not-a-uuid/ring", "{}"},
          {:post, "/api/v1/devices/#{@device}0/ring", "{}"}
        ] do
      conn = request(method, path, body)
      assert_error(conn, 400, "Device id must be a valid UUID", "#{method} #{path} #{body}")
    end
  end

  test "a bad favorite body is 400, and changes nothing" do
    for {body, message} <- [
          {"", "Request body must be valid JSON"},
          {"{", "Request body must be valid JSON"},
          {"[]", "Request body must be a JSON object"},
          {"{}", "Missing required field: is_favorite"},
          {~s({"is_favorite": null}), "Invalid field is_favorite: expected boolean, got null"},
          {~s({"is_favorite": "yes"}), "Invalid field is_favorite: expected boolean, got string"},
          {~s({"is_favorite": 1}), "Invalid field is_favorite: expected boolean, got integer"},
          {~s({"is_favorite": true, "colour": "red"}),
           "Unknown field: colour (allowed: is_favorite)"}
        ] do
      assert_error(request(:patch, @base <> "/favorite", body), 400, message, body)
    end

    conn = request(:patch, @base <> "/favorite", ~s({"is_favorite": true}), "text/plain")
    assert_error(conn, 415, "Unsupported media type", "text/plain")
  end

  test "a favorite toggle answers with the device and publishes it to its owner" do
    Events.subscribe({:owner_feed, @owner, true})

    for is_favorite <- [true, false] do
      allow([{"UPDATE devices SET is_favorite", [device_row(is_favorite)]}])

      conn = request(:patch, @base <> "/favorite", ~s({"is_favorite": #{is_favorite}}))
      assert conn.status == 200
      device = Jason.decode!(conn.resp_body)
      assert %{"id" => @device, "is_favorite" => ^is_favorite} = device
      assert device["ring_requested_at"] == nil

      # Scoped to the owner, not just the id.
      ids = Enum.map([@device, @owner], &Ecto.UUID.dump!/1)
      assert_received {:query, "UPDATE devices" <> sql, params}
      assert sql =~ "WHERE id = $1 AND owner_id = $2"
      assert params == ids ++ [is_favorite]

      assert_received {:internet_of_dogs_event, {:device_updated, @owner, published} = event}
      assert published.is_favorite == is_favorite
      assert Jason.decode!(Jason.encode!(Events.to_json(event)))["device"] == device
    end
  end

  test "favoriting a device the owner does not have is 404, and publishes nothing" do
    Events.subscribe({:owner_feed, @owner, true})
    allow([{"UPDATE devices SET is_favorite", []}])

    conn = request(:patch, @base <> "/favorite", ~s({"is_favorite": true}))
    assert_error(conn, 404, "Device not found", "unknown device")
    refute_received {:internet_of_dogs_event, _}
  end
end
