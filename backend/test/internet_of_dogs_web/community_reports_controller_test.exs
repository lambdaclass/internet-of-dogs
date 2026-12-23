defmodule InternetOfDogsWeb.CommunityReportsControllerTest do
  @moduledoc """
  The public Lost & Found routes through the whole endpoint: what a visitor,
  an owner and another site can do, and what they get back.

  `StubSQL` stands in for the connection pool like in
  `InternetOfDogsWeb.DevicesControllerTest`: it answers the queries a test
  allows and fails the request on any other. Transactions need PostgreSQL,
  so `scripts/verify_community_reports.py` covers the writes themselves.

  Not async: the repo name and the rate limiter are global.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Context, RateLimiter, Repo}
  alias InternetOfDogs.PhotoFixtures

  @endpoint InternetOfDogsWeb.Endpoint
  @reports "/api/v1/community/reports"
  @id "0f8fad5b-d9cb-469f-a165-70867728950e"
  @other "7c9e6679-7425-40de-944b-e07fc1f90ae7"
  @owner "a0000000-0000-4000-8000-00000000000a"
  @report @reports <> "/" <> @id
  @bearer {"authorization", "Bearer pts_" <> String.duplicate("a", 64)}
  @cookie {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}
  @evil {"origin", "https://evil.example"}

  # Every write, with a body each would accept as JSON.
  @writes [
    {:post, @reports},
    {:patch, @report},
    {:post, @report <> "/resolve"},
    {:post, @report <> "/updates"},
    {:post, @report <> "/flag"}
  ]

  defmodule StubSQL do
    @moduledoc false

    def query(_pool, sql, params, _opts) do
      sql = IO.iodata_to_binary(sql)

      case Enum.find(Process.get(__MODULE__, []), fn {part, _rows} -> sql =~ part end) do
        {_part, rows} ->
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

    :ok =
      Ecto.Repo.Registry.associate(pool, Repo, %{
        pid: pool,
        sql: StubSQL,
        telemetry: {Repo, :debug, [:internet_of_dogs, :repo, :query]},
        opts: [],
        log_stacktrace_mfa: nil
      })

    RateLimiter.reset()
    context = Context.get()

    on_exit(fn ->
      Context.put(context)
      RateLimiter.reset()
    end)
  end

  defp allow(answers), do: Process.put(StubSQL, answers)

  defp session(
         rows \\ [[@owner, "ana@example.com", "Ana", ~U[2026-01-01 00:00:00Z], nil, "owner"]]
       ),
       do: {"owner_sessions", rows}

  defp limit(limits), do: Context.put(%{Context.get() | community_rate_limits: limits})

  defp request(method, path, body \\ nil, headers \\ []) do
    conn = Enum.reduce(headers, build_conn(), fn {k, v}, c -> put_req_header(c, k, v) end)

    if body,
      do:
        conn
        |> put_req_header("content-type", "application/json")
        |> dispatch(@endpoint, method, path, Jason.encode!(body)),
      else: dispatch(conn, @endpoint, method, path)
  end

  defp error(conn), do: {conn.status, Jason.decode!(conn.resp_body)["error"]}

  # A `community_reports` row, in the order the queries select it.
  defp report_row(fields \\ []) do
    row = [
      id: @id,
      kind: "lost",
      status: "active",
      owner_id: @owner,
      linked_device_id: @other,
      linked_pet_public: false,
      pet_name: "Luna",
      size: "medium",
      colors: "black",
      breed: nil,
      has_collar: "yes",
      custody_state: nil,
      description: "<script>alert(1)</script>",
      lat: -34.6,
      lng: -58.4,
      location_note: nil,
      observed_at: ~U[2026-01-01 00:00:00Z],
      expires_at: ~U[2026-02-01 00:00:00Z],
      contact_name: "Ana",
      contact_info: "ana@example.com",
      flag_count: 7,
      created_at: ~U[2026-01-01 00:00:00Z],
      updated_at: ~U[2026-01-01 00:00:00Z],
      photo_ids: [@other],
      photo_types: ["image/png"],
      update_count: 0
    ]

    row |> Keyword.merge(fields) |> then(&Enum.map(row, fn {key, _} -> &1[key] end))
  end

  @details "r.management_token_hash"
  @updates "community_report_updates u"

  test "anyone can read the feed: reports, and pets reported lost with a collar" do
    pet = [@other, "Milo", "handle", true, -34.5, -58.5, false, nil, ~U[2026-01-01 00:00:00Z]]
    allow([{"FROM community_reports", [report_row()]}, {"FROM devices d", [[pet]] |> hd()}])

    conn = request(:get, @reports)
    assert conn.status == 200
    assert get_resp_header(conn, "cache-control") == ["no-store"]
    assert %{"reports" => [report], "lost_pets" => [lost]} = Jason.decode!(conn.resp_body)
    assert report["description"] == "<script>alert(1)</script>"
    assert %{"pet_id" => @other, "name" => "Milo", "latitude" => -34.5} = lost

    for secret <- ["ana@example.com", @owner, "handle", "flag_count", "contact"],
        do: refute(conn.resp_body =~ secret, secret)

    # No query reads a collar's real position, and only lost pets are listed.
    assert_received {:query, reports_sql, _}
    assert_received {:query, pets_sql, _}
    refute reports_sql <> pets_sql =~ "last_"
    assert pets_sql =~ "WHERE d.community_is_lost AND"
    assert pets_sql =~ "d.lost_expires_at > NOW()"
  end

  test "found or reunited reports come without lost pets, and nobody's session is read" do
    allow([{"FROM community_reports", []}])

    for query <- ["?kind=found", "?status=reunited"] do
      conn = request(:get, @reports <> query, nil, [@cookie])
      assert Jason.decode!(conn.resp_body) == %{"reports" => [], "lost_pets" => []}
    end

    assert error(request(:get, @reports <> "?kind=cat")) ==
             {400, "kind must be one of: lost, found"}
  end

  test "a report's detail says whether the caller manages it" do
    token = InternetOfDogs.Domain.CommunityReport.generate_token()
    hash = InternetOfDogs.Domain.CommunityReport.hash_token(token)
    guest = [hash | report_row(owner_id: nil)]
    owned = [nil | report_row()]

    detail = fn row, headers ->
      allow([session(), {@details, [row]}, {@updates, []}])
      conn = request(:get, @report, nil, headers)
      assert conn.status == 200
      assert get_resp_header(conn, "cache-control") == ["no-store"]
      refute conn.resp_body =~ Base.encode16(hash, case: :lower)
      Jason.decode!(conn.resp_body)["report"]
    end

    assert detail.(guest, [])["can_manage"] == false
    assert detail.(guest, [])["contact_info"] == "ana@example.com"
    assert detail.(guest, [{"x-management-token", token}])["can_manage"] == true
    assert detail.(guest, [{"x-management-token", token <> "x"}])["can_manage"] == false
    assert detail.(owned, [@bearer])["can_manage"] == true
    assert detail.(owned, [@cookie])["can_manage"] == true
    assert detail.(owned, [])["can_manage"] == false
    assert detail.(owned, [])["linked_pet_id"] == nil
  end

  test "an expired cookie is a visitor; an unknown bearer token is a 401" do
    allow([session([]), {@details, [[nil | report_row()]]}, {@updates, []}])
    assert request(:get, @report, nil, [@cookie]).status == 200
    assert error(request(:get, @report, nil, [@bearer])) == {401, "Authentication required"}
  end

  test "unknown and malformed ids" do
    allow([{@details, []}, {"community_report_photos p JOIN", []}])
    assert error(request(:get, @report)) == {404, "Report not found"}
    assert error(request(:get, @report <> "/photos/" <> @other)) == {404, "Photo not found"}

    assert error(request(:get, @reports <> "/nope")) == {400, "Report id must be a valid UUID"}

    assert error(request(:get, @report <> "/photos/nope")) ==
             {400, "Photo id must be a valid UUID"}
  end

  test "a photo is served with its checked type, cacheable, never sniffed" do
    data = PhotoFixtures.png()
    allow([{"p.data", [["image/png", byte_size(data), data]]}])
    conn = request(:get, @report <> "/photos/" <> @other)
    assert {conn.status, conn.resp_body} == {200, data}
    assert get_resp_header(conn, "content-type") == ["image/png"]
    assert get_resp_header(conn, "cache-control") == ["public, max-age=86400"]
    assert get_resp_header(conn, "x-content-type-options") == ["nosniff"]
    assert_received {:query, sql, _}
    assert sql =~ "r.status <> 'removed'"
  end

  test "no write is accepted from another site, with or without a session" do
    allow([])

    for {method, path} <- @writes, headers <- [[], [@cookie], [@bearer]] do
      conn = request(method, path, %{}, [@evil | headers])
      assert error(conn) == {403, "Cross-origin request rejected"}, "#{method} #{path}"
      assert get_resp_header(conn, "cache-control") == ["no-store"]
    end
  end

  test "a visitor's report is validated before anything is stored" do
    allow([])
    assert error(request(:post, @reports, %{})) == {400, "Missing required field: kind"}

    body = %{
      kind: "lost",
      pet_name: "Luna",
      size: "small",
      colors: "brown",
      description: "x",
      latitude: 1,
      longitude: 1,
      observed_at: InternetOfDogs.Domain.Time.to_rfc3339(InternetOfDogs.Domain.Time.now())
    }

    assert {400, "contact_info is required" <> _} = error(request(:post, @reports, body))

    linked = Map.merge(body, %{contact_info: "555 0100", linked_device_id: @other})

    assert error(request(:post, @reports, linked)) ==
             {400, "linked_device_id requires signing in"}

    svg = %{content_type: "image/svg+xml", data_base64: Base.encode64("<svg/>")}
    photo = Map.merge(body, %{contact_info: "555 0100", photos: [svg]})
    assert {400, "photos.0: content_type must be" <> _} = error(request(:post, @reports, photo))
  end

  test "report bodies over the limit are 413" do
    allow([])

    big = %{
      padding: String.duplicate("a", InternetOfDogs.Domain.CommunityReport.max_body_bytes())
    }

    assert error(request(:post, @reports, big)) == {413, "Request body is too large"}
  end

  test "each kind of write has its own limit, answered with 429 and retry-after" do
    limit(%{create_report: 1, create_update: 2, flag_report: 3})
    allow([{"flag_count = flag_count + 1", [[]]}])

    for {path, limit} <- [{@reports, 1}, {@report <> "/updates", 2}, {@report <> "/flag", 3}] do
      for _ <- 1..limit, do: assert(request(:post, path, %{}).status in [200, 400])
      conn = request(:post, path, %{})
      assert error(conn) == {429, "Too many requests, try again later"}
      assert [seconds] = get_resp_header(conn, "retry-after")
      assert String.to_integer(seconds) in 1..3600
    end

    # Another address, and an owner, have limits of their own.
    other = %{build_conn() | remote_ip: {203, 0, 113, 9}}
    assert dispatch(other, @endpoint, :post, @report <> "/flag").status == 200
    allow([session(), {"flag_count = flag_count + 1", [[]]}])
    assert request(:post, @report <> "/flag", %{}, [@bearer]).status == 200
  end

  test "X-Forwarded-For only picks the limit behind a trusted proxy" do
    limit(%{create_report: 1, create_update: 1, flag_report: 1})
    allow([])
    from = fn ip -> request(:post, @reports, %{}, [{"x-forwarded-for", ip}]).status end

    assert from.("203.0.113.1") == 400
    assert from.("203.0.113.2") == 429

    Context.put(%{Context.get() | trusted_proxy_count: 1})
    assert from.("203.0.113.3") == 400
    assert from.("203.0.113.4") == 400
    assert from.("203.0.113.3") == 429
    assert from.("9.9.9.9, 203.0.113.3") == 429
  end

  test "flagging twice counts once" do
    allow([{"flag_count = flag_count + 1", [[]]}])

    for _ <- 1..2 do
      conn = request(:post, @report <> "/flag")
      assert Jason.decode!(conn.resp_body) == %{"flagged" => true}
    end

    assert_received {:query, _, _}
    refute_received {:query, _, _}

    allow([{"flag_count = flag_count + 1", []}])
    missing = @reports <> "/" <> @other <> "/flag"
    assert error(request(:post, missing)) == {404, "Report not found"}
  end
end
