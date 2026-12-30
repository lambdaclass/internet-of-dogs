defmodule InternetOfDogsWeb.DevSessionTest do
  @moduledoc """
  `POST /api/v1/auth/dev-session` with `DEV_AUTH_ENABLED` on, through the
  whole endpoint: every check that runs before the database (unit tests
  start none, so a request that reached it would crash with a 500), and
  the removed password routes with every development switch on. Creating
  and re-signing in to accounts needs PostgreSQL: `scripts/verify_oauth.py`
  covers it end to end. With `DEV_AUTH_ENABLED` off (the default), see
  `InternetOfDogsWeb.RouterTest`.

  Not async: the request context is global (`:persistent_term`), so it is
  swapped for one with development sign-in on and restored afterwards.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Config, Context, RateLimiter}

  @endpoint InternetOfDogsWeb.Endpoint
  @json "application/json; charset=utf-8"
  @path "/api/v1/auth/dev-session"
  @session_cookie {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}

  setup_all do
    original = Context.get()
    on_exit(fn -> Context.put(original) end)
    :ok
  end

  setup do
    put_context(%{"DEV_AUTH_ENABLED" => "true", "DEMO_MODE" => "true"})
    # Every request here comes from one address.
    RateLimiter.reset()
  end

  # `Config.from_lookup/1` does not run the production checks, so a context
  # that production would refuse to start with can still be built here.
  defp put_context(env) do
    {:ok, config} = Config.from_lookup(&Map.fetch(env, &1))
    Context.put(Context.new(config, "key", nil))
  end

  # A POST with these headers (JSON unless a content type is given).
  # `put_req_header/3` refuses `host` (Plug.Test sets `conn.host` instead),
  # but Bandit passes the `Host` header through in `req_headers`, which is
  # what the same-origin check reads.
  defp dev_session(body, headers \\ []) do
    headers = [{"content-type", "application/json"} | headers]

    headers
    |> Enum.reverse()
    |> Enum.uniq_by(&elem(&1, 0))
    |> Enum.reduce(build_conn(), fn
      {"host", value}, conn -> %{conn | req_headers: [{"host", value} | conn.req_headers]}
      {name, value}, conn -> put_req_header(conn, name, value)
    end)
    |> post(@path, body)
  end

  defp body(fields), do: Jason.encode!(fields)

  defp assert_error(conn, status, message, label) do
    assert conn.status == status, label
    assert get_resp_header(conn, "content-type") == [@json], label
    assert Jason.decode!(conn.resp_body) == %{"error" => message}, label
    assert get_resp_header(conn, "cache-control") == ["no-store"], label
    assert get_resp_header(conn, "set-cookie") == [], label
  end

  test "development sign-in is reported to the sign-in pages" do
    conn = get(build_conn(), "/api/v1/auth/providers")
    assert conn.resp_body == ~s({"providers":[],"demo_mode":true,"dev_auth_enabled":true})
  end

  test "password registration and login stay gone with every development switch on" do
    for path <- ["/api/v1/auth/register", "/api/v1/auth/login"],
        method <- [:get, :post, :put, :patch, :delete],
        headers <- [[], [@session_cookie]] do
      label = "#{method} #{path} #{inspect(headers)}"

      conn =
        headers
        |> Enum.reduce(build_conn(), fn {k, v}, conn -> put_req_header(conn, k, v) end)
        |> put_req_header("content-type", "application/json")
        |> dispatch(
          @endpoint,
          method,
          path,
          body(%{"email" => "ana@example.com", "password" => "long enough pw"})
        )

      assert conn.status == 404, label
      assert Jason.decode!(conn.resp_body) == %{"error" => "Not found"}, label
      assert get_resp_header(conn, "set-cookie") == [], label
    end
  end

  test "other methods are 405 with allow: POST" do
    for method <- [:get, :put, :patch, :delete, :options, :head] do
      conn = dispatch(build_conn(), @endpoint, method, @path)
      assert conn.status == 405, "#{method}"
      assert get_resp_header(conn, "allow") == ["POST"], "#{method}"
    end
  end

  test "browser requests from another origin are refused before the body is read" do
    for origin <- ["https://evil.example", "null", "http://localhost:3000"],
        request_body <- [body(%{"email" => "ana@example.com"}), "{"] do
      conn = dev_session(request_body, [{"origin", origin}, {"host", "localhost:8080"}])
      assert_error(conn, 403, "Cross-origin request rejected", "#{origin} #{request_body}")
    end

    # Before the content type is checked, too.
    conn =
      dev_session("{", [
        {"content-type", "text/plain"},
        {"origin", "https://evil.example"},
        {"host", "localhost:8080"}
      ])

    assert_error(conn, 403, "Cross-origin request rejected", "text/plain")

    # An Origin without a Host to compare it with is refused too.
    conn =
      dev_session(body(%{"email" => "ana@example.com"}), [{"origin", "http://localhost:8080"}])

    assert_error(conn, 403, "Cross-origin request rejected", "no host")
  end

  test "the body must be a JSON object with a string email" do
    for {request_body, message} <- [
          {"{}", "Missing required field: email"},
          {~s({"display_name":"Ana"}), "Missing required field: email"},
          {~s({"password":"long enough pw"}), "Missing required field: email"},
          {~s({"email":1}), "Invalid field email: expected string, got integer"},
          {~s({"email":null}), "Invalid field email: expected string, got null"},
          {~s({"email":"ana@example.com","display_name":7}),
           "Invalid field display_name: expected string, got integer"},
          {"[]", "Request body must be a JSON object"},
          {"{", "Request body must be valid JSON"},
          {"", "Request body must be valid JSON"}
        ] do
      assert_error(dev_session(request_body), 400, message, request_body)
    end

    conn = dev_session(body(%{"email" => "ana@example.com"}), [{"content-type", "text/plain"}])
    assert_error(conn, 415, "Unsupported media type", "text/plain")

    conn = dev_session(String.duplicate(" ", InternetOfDogsWeb.JsonBody.max_body_bytes() + 1))
    assert_error(conn, 413, "Request body is too large", "too large")
  end

  test "the email and the display name are validated before the database" do
    # A 400 (rather than a crash) shows the account was never looked up.
    for email <- ["", "   ", "ana", "ana@example", "two words@example.com", "a@b@example.com"] do
      assert_error(
        dev_session(body(%{"email" => email, "role" => "admin"})),
        400,
        "email must be a valid email address",
        inspect(email)
      )
    end

    for name <- ["", "   ", String.duplicate("a", 61)] do
      assert_error(
        dev_session(body(%{"email" => "ana@example.com", "display_name" => name})),
        400,
        "display_name must be between 1 and 60 characters long",
        inspect(name)
      )
    end

    # The email is checked first.
    assert_error(
      dev_session(body(%{"email" => "nope", "display_name" => ""})),
      400,
      "email must be a valid email address",
      "both invalid"
    )
  end

  test "a valid request reaches the database, whatever role it asks for" do
    # The database is next: with none running, the request crashes. Scripts
    # (no Origin) and same-origin browsers both get there; a `role` in the
    # body neither stops nor changes anything before it.
    for {fields, headers} <- [
          {%{"email" => "ana@example.com"}, []},
          {%{"email" => "  Ana@Example.COM ", "display_name" => nil}, []},
          {%{"email" => "ops@example.com", "display_name" => "Ops", "role" => "admin"}, []},
          {%{"email" => "sofia@demo.local"},
           [{"origin", "http://localhost:8080"}, {"host", "localhost:8080"}]},
          {%{"email" => "mateo@demo.local", "role" => "admin"},
           [{"origin", "http://LOCALHOST:8080"}, {"host", "localhost:8080"}]}
        ] do
      assert_error_sent(500, fn -> dev_session(body(fields), headers) end)
    end
  end

  test "production never serves development sessions, even if the switch is on" do
    # Configuration refuses to start like this (`Config.check_production/1`);
    # the handler refuses on its own as well, before the body or database.
    put_context(%{
      "APP_ENV" => "production",
      "DEV_AUTH_ENABLED" => "true",
      "SECRET_KEY_BASE" => String.duplicate("k", 64)
    })

    for {label, conn} <- [
          {"valid", dev_session(body(%{"email" => "ana@example.com"}))},
          {"invalid JSON", dev_session("{")},
          {"cross-origin",
           dev_session(body(%{"email" => "ana@example.com"}), [
             {"origin", "https://evil.example"},
             {"host", "localhost:8080"}
           ])}
        ] do
      assert_error(conn, 404, "Not found", label)
    end
  end

  test "without DEV_AUTH_ENABLED, demo mode alone does not enable development sessions" do
    put_context(%{"DEMO_MODE" => "true"})
    assert_error(dev_session(body(%{"email" => "sofia@demo.local"})), 404, "Not found", "demo")
  end
end
