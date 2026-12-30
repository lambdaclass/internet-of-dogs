defmodule InternetOfDogsWeb.DemoLoginTest do
  @moduledoc """
  `POST /api/v1/auth/demo-login` with `DEMO_MODE` on, through the whole
  endpoint: every check that runs before the database (unit tests start
  none, so a request that reached it would crash with a 500). Signing in to
  a seeded demo account, and the `404` of an unknown one,
  need PostgreSQL: `scripts/verify_oauth.py` covers them end to end. With
  `DEMO_MODE` off (the default), see `InternetOfDogsWeb.RouterTest`.

  Not async: the request context is global (`:persistent_term`), so it is
  swapped for one with demo mode on and restored afterwards.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Config, Context, RateLimiter}

  @endpoint InternetOfDogsWeb.Endpoint
  @json "application/json; charset=utf-8"
  @path "/api/v1/auth/demo-login"
  @only_demo "Demo login is only allowed for @demo.local accounts"

  setup_all do
    original = Context.get()
    on_exit(fn -> Context.put(original) end)
    :ok
  end

  setup do
    {:ok, config} = Config.from_lookup(&Map.fetch(%{"DEMO_MODE" => "true"}, &1))
    Context.put(Context.new(config, "key", nil))
    # Every request here comes from one address.
    RateLimiter.reset()
  end

  # A JSON POST with these headers. `put_req_header/3` refuses `host`
  # (Plug.Test sets `conn.host` instead), but Bandit passes the `Host` header
  # through in `req_headers`, which is what the same-origin check reads.
  defp demo_login(body, headers \\ []) do
    headers
    |> Enum.reduce(build_conn(), fn
      {"host", value}, conn -> %{conn | req_headers: [{"host", value} | conn.req_headers]}
      {name, value}, conn -> put_req_header(conn, name, value)
    end)
    |> put_req_header("content-type", "application/json")
    |> post(@path, body)
  end

  defp email_body(email), do: Jason.encode!(%{"email" => email})

  defp assert_error(conn, status, message, label) do
    assert conn.status == status, label
    assert get_resp_header(conn, "content-type") == [@json], label
    assert Jason.decode!(conn.resp_body) == %{"error" => message}, label
    assert get_resp_header(conn, "cache-control") == ["no-store"], label
    assert get_resp_header(conn, "set-cookie") == [], label
  end

  test "demo mode is reported to the sign-in pages" do
    conn = get(build_conn(), "/api/v1/auth/providers")

    assert conn.resp_body ==
             ~s({"providers":[],"demo_mode":true,"dev_auth_enabled":false})
  end

  test "browser requests from another origin are refused before the body is read" do
    for origin <- ["https://evil.example", "null", "http://localhost:3000"],
        body <- [email_body("sofia@demo.local"), "{"] do
      conn = demo_login(body, [{"origin", origin}, {"host", "localhost:8080"}])
      assert_error(conn, 403, "Cross-origin request rejected", "#{origin} #{body}")
    end

    # An Origin without a Host to compare it with is refused too.
    conn = demo_login(email_body("sofia@demo.local"), [{"origin", "http://localhost:8080"}])
    assert_error(conn, 403, "Cross-origin request rejected", "no host")
  end

  test "the body must be a JSON object with a string email" do
    for {body, message} <- [
          {"{}", "Missing required field: email"},
          {~s({"password":"long enough pw"}), "Missing required field: email"},
          {~s({"email":1}), "Invalid field email: expected string, got integer"},
          {~s({"email":null}), "Invalid field email: expected string, got null"},
          {"[]", "Request body must be a JSON object"},
          {"{", "Request body must be valid JSON"},
          {"", "Request body must be valid JSON"}
        ] do
      assert_error(demo_login(body), 400, message, body)
    end

    conn =
      build_conn()
      |> put_req_header("content-type", "text/plain")
      |> post(@path, email_body("sofia@demo.local"))

    assert_error(conn, 415, "Unsupported media type", "text/plain")
  end

  test "only @demo.local accounts, refused before the database" do
    # A 403 (rather than a crash) shows the account was never looked up.
    for email <- [
          "ana@example.com",
          "ci-admin@example.com",
          "sofia@demo.local.evil.example",
          "sofia@demo.localhost",
          "sofia@demo-local",
          "demo.local@example.com",
          "x7k2p9qq4m@privaterelay.appleid.com",
          "",
          "   "
        ] do
      assert_error(demo_login(email_body(email)), 403, @only_demo, inspect(email))
    end

    # Same-origin browser requests get the same answer.
    conn =
      demo_login(email_body("ana@example.com"), [
        {"origin", "http://localhost:8080"},
        {"host", "localhost:8080"}
      ])

    assert_error(conn, 403, @only_demo, "same origin")
  end

  test "a demo email, once normalised, reaches the account lookup" do
    # The database is next: with none running, the request crashes. Scripts
    # (no Origin) and same-origin browsers both get there.
    for {email, headers} <- [
          {"sofia@demo.local", []},
          {"  Sofia@Demo.LOCAL ", []},
          {"admin@demo.local", [{"origin", "http://localhost:8080"}, {"host", "localhost:8080"}]},
          {"mateo@demo.local", [{"origin", "http://LOCALHOST:8080"}, {"host", "localhost:8080"}]}
        ] do
      assert_error_sent(500, fn -> demo_login(email_body(email), headers) end)
    end
  end
end
