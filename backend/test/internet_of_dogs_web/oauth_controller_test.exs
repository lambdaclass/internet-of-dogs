defmodule InternetOfDogsWeb.OAuthControllerTest do
  @moduledoc """
  Sign-in with Google and Apple configured, through the whole endpoint: the
  checks that run before the database (unit tests start none, so a request
  that reached it would crash with a 500). The flows that need PostgreSQL
  and a provider are covered end to end by `scripts/verify_oauth.py`.

  Not async: the request context is global (`:persistent_term`), so it is
  swapped for one with both providers configured and restored afterwards.
  """

  use ExUnit.Case, async: false

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogs.{Config, Context, RateLimiter}
  alias InternetOfDogs.OAuth.Pkce

  @endpoint InternetOfDogsWeb.Endpoint
  @json "application/json; charset=utf-8"

  setup_all do
    original = Context.get()
    on_exit(fn -> Context.put(original) end)
    :ok
  end

  defp configure(overrides) do
    pem = InternetOfDogs.OidcFixtures.p256_pem().pkcs8

    vars =
      Map.merge(
        %{
          "GOOGLE_CLIENT_ID" => "google-client",
          "GOOGLE_CLIENT_SECRET" => "google-secret",
          "APPLE_CLIENT_ID" => "com.example.web",
          "APPLE_TEAM_ID" => "ABCDE12345",
          "APPLE_KEY_ID" => "KEY1234567",
          "APPLE_PRIVATE_KEY" => pem,
          "GOOGLE_OIDC_BASE_URL" => "http://127.0.0.1:9/google",
          "APPLE_OIDC_BASE_URL" => "http://127.0.0.1:9/apple"
        },
        overrides
      )

    {:ok, config} = Config.from_lookup(&Map.fetch(vars, &1))
    Context.put(Context.new(config, "key", nil))
  end

  setup do
    configure(%{})
    # Every request here comes from one address.
    RateLimiter.reset()
  end

  defp error_message(conn) do
    assert get_resp_header(conn, "content-type") == [@json]
    Jason.decode!(conn.resp_body)["error"]
  end

  defp with_cookie(conn, value), do: put_req_header(conn, "cookie", value)

  defp apple_post(conn, body) do
    conn
    |> put_req_header("content-type", "application/x-www-form-urlencoded")
    |> post("/api/v1/auth/oauth/apple/callback", body)
  end

  defp assert_redirect(conn, status, location) do
    assert conn.status == status
    assert get_resp_header(conn, "location") == [location]
    assert get_resp_header(conn, "cache-control") == ["no-store"]
    assert conn.resp_body == ""
  end

  @google_clear "pt_oauth_tx=; HttpOnly; SameSite=Lax; Path=/api/v1/auth/oauth/google/callback; Max-Age=0"

  test "the configured providers are listed in a fixed order" do
    conn = get(build_conn(), "/api/v1/auth/providers")
    assert conn.status == 200

    assert conn.resp_body ==
             ~s({"providers":["google","apple"],"demo_mode":false,"dev_auth_enabled":false})

    configure(%{
      "GOOGLE_CLIENT_ID" => "",
      "GOOGLE_CLIENT_SECRET" => "",
      "DEV_AUTH_ENABLED" => "1"
    })

    conn = get(build_conn(), "/api/v1/auth/providers")
    assert conn.resp_body == ~s({"providers":["apple"],"demo_mode":false,"dev_auth_enabled":true})
  end

  test "start refuses any return_to but /app, /admin and mobile, before the database" do
    for provider <- ["google", "apple"],
        return_to <- [
          "https://evil.example",
          "//evil.example",
          "//app",
          "/other",
          "/app/",
          "/app/evil",
          "/app?x=1",
          "/admin/x",
          "%2Fadmin",
          "MOBILE",
          "/mobile",
          "internetofdogs://auth/callback",
          "evilapp://auth/callback"
        ] do
      path = "/api/v1/auth/oauth/#{provider}/start?return_to=" <> URI.encode_www_form(return_to)
      conn = get(build_conn(), path)
      assert conn.status == 400, path
      assert error_message(conn) == "return_to must be /app, /admin or mobile"
      assert get_resp_header(conn, "cache-control") == ["no-store"]
      assert get_resp_header(conn, "set-cookie") == []
    end
  end

  test "start accepts every allowed return_to: the sign-in reaches the transaction store" do
    # The last three are the default (/app): none, empty, and the / that a
    # page loaded before the move to /app still sends.
    for provider <- ["google", "apple"],
        query <- [
          "?return_to=/app",
          "?return_to=%2Fapp",
          "?return_to=/admin",
          "?return_to=mobile",
          "",
          "?return_to=",
          "?return_to=/"
        ] do
      # The database is next: with none running, the request crashes.
      assert_error_sent(500, fn ->
        get(build_conn(), "/api/v1/auth/oauth/#{provider}/start" <> query)
      end)
    end
  end

  @challenge Pkce.challenge_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
  @invalid_challenge "code_challenge must be 43 base64url characters, with code_challenge_method=S256"
  @challenge_not_mobile "code_challenge is only for return_to=mobile"

  defp start_with_challenge(provider, params) do
    get(build_conn(), "/api/v1/auth/oauth/#{provider}/start?" <> URI.encode_query(params))
  end

  test "start accepts the mobile app's S256 code_challenge" do
    for provider <- ["google", "apple"] do
      # The database is next: with none running, the request crashes.
      assert_error_sent(500, fn ->
        start_with_challenge(provider,
          return_to: "mobile",
          code_challenge: @challenge,
          code_challenge_method: "S256"
        )
      end)
    end
  end

  test "start refuses a malformed code_challenge or method, before the database" do
    for provider <- ["google", "apple"],
        params <- [
          [code_challenge: "", code_challenge_method: "S256"],
          [code_challenge: String.slice(@challenge, 0, 42), code_challenge_method: "S256"],
          [code_challenge: @challenge <> "A", code_challenge_method: "S256"],
          [code_challenge: @challenge <> "=", code_challenge_method: "S256"],
          [code_challenge: @challenge <> "\n", code_challenge_method: "S256"],
          [code_challenge: String.slice(@challenge, 0, 42) <> "+", code_challenge_method: "S256"],
          [code_challenge: @challenge],
          [code_challenge: @challenge, code_challenge_method: ""],
          [code_challenge: @challenge, code_challenge_method: "plain"],
          [code_challenge: @challenge, code_challenge_method: "s256"],
          [code_challenge_method: "S256"],
          # The first value of a repeated parameter counts.
          [code_challenge: "x", code_challenge: @challenge, code_challenge_method: "S256"]
        ] do
      conn = start_with_challenge(provider, [return_to: "mobile"] ++ params)
      assert conn.status == 400, inspect(params)
      assert error_message(conn) == @invalid_challenge
      assert get_resp_header(conn, "cache-control") == ["no-store"]
      assert get_resp_header(conn, "location") == []
      assert get_resp_header(conn, "set-cookie") == []
    end
  end

  test "start refuses a code_challenge without return_to=mobile" do
    pkce = [code_challenge: @challenge, code_challenge_method: "S256"]

    for provider <- ["google", "apple"],
        return_to <- [[], [return_to: ""], [return_to: "/app"], [return_to: "/admin"]] do
      conn = start_with_challenge(provider, return_to ++ pkce)
      assert conn.status == 400, inspect(return_to)
      assert error_message(conn) == @challenge_not_mobile
      assert get_resp_header(conn, "set-cookie") == []
    end
  end

  test "an unknown provider is still 404 when others are configured" do
    conn = get(build_conn(), "/api/v1/auth/oauth/github/start")
    assert conn.status == 404
    assert error_message(conn) == "OAuth provider is not configured"
  end

  test "a Google callback without a state is invalid, and clears the transaction cookie" do
    for query <- ["", "?code=abc", "?state=&code=abc", "?error=access_denied"] do
      conn = get(build_conn(), "/api/v1/auth/oauth/google/callback" <> query)
      assert_redirect(conn, 302, "/app?auth_error=invalid_state")
      assert get_resp_header(conn, "set-cookie") == [@google_clear]
    end
  end

  test "a Google callback must present the pt_oauth_tx cookie of its state" do
    state = Pkce.generate_state()
    path = "/api/v1/auth/oauth/google/callback?code=abc&state=" <> state

    for cookie <- [
          nil,
          "pt_oauth_tx=" <> Pkce.hash_state(Pkce.generate_state()),
          "pt_oauth_tx=" <> state,
          "pt_oauth_tx=" <> String.upcase(Pkce.hash_state(state)),
          "other=" <> Pkce.hash_state(state),
          "pt_session=pts_" <> String.duplicate("a", 64)
        ] do
      conn = if cookie, do: with_cookie(build_conn(), cookie), else: build_conn()
      conn = get(conn, path)
      assert_redirect(conn, 302, "/app?auth_error=invalid_state")
      assert get_resp_header(conn, "set-cookie") == [@google_clear], inspect(cookie)
    end
  end

  test "a Google callback with the right cookie reaches the transaction store" do
    state = Pkce.generate_state()

    # The database is next: with none running, the request crashes.
    assert_error_sent(500, fn ->
      build_conn()
      |> with_cookie("a=b; pt_oauth_tx=" <> Pkce.hash_state(state))
      |> get("/api/v1/auth/oauth/google/callback?code=abc&state=" <> state)
    end)
  end

  test "a mobile sign-in's callback without its transaction reports to the app" do
    alias InternetOfDogs.OAuth.MobileCode

    state = MobileCode.mark_state(Pkce.generate_state())
    app_error = "internetofdogs://auth/callback?auth_error=invalid_state"

    # No (or another sign-in's) pt_oauth_tx cookie: refused before the
    # transaction store, and the failure goes to the app, not the dashboard.
    for cookie <- [nil, "pt_oauth_tx=" <> Pkce.hash_state(Pkce.generate_state())] do
      conn = if cookie, do: with_cookie(build_conn(), cookie), else: build_conn()
      conn = get(conn, "/api/v1/auth/oauth/google/callback?code=abc&state=" <> state)
      assert_redirect(conn, 302, app_error)
      assert get_resp_header(conn, "set-cookie") == [@google_clear]
    end

    # Only a state that starts with the exact marker counts.
    for other <- ["mobile", "MOBILE." <> Pkce.generate_state(), "x" <> state] do
      conn =
        get(
          build_conn(),
          "/api/v1/auth/oauth/google/callback?state=" <> URI.encode_www_form(other)
        )

      assert_redirect(conn, 302, "/app?auth_error=invalid_state")
    end

    # The marker never skips the cookie check: with it, the state goes on to
    # the transaction store, which alone decides whether the sign-in is mobile.
    assert_error_sent(500, fn ->
      build_conn()
      |> with_cookie("pt_oauth_tx=" <> Pkce.hash_state(state))
      |> get("/api/v1/auth/oauth/google/callback?code=abc&state=" <> state)
    end)

    # Apple (303), with COOKIE_SECURE so the cookie is checked.
    configure(%{"COOKIE_SECURE" => "true"})
    conn = apple_post(build_conn(), "code=abc&state=" <> state)
    assert_redirect(conn, 303, app_error)
  end

  test "an Apple callback without a state is invalid (303, so the browser GETs)" do
    for body <- ["", "code=abc", "state=", "error=user_cancelled_authorize", "%zz=%zz"] do
      conn = apple_post(build_conn(), body)
      assert_redirect(conn, 303, "/app?auth_error=invalid_state")
      # Without COOKIE_SECURE there is no SameSite=None cookie to clear.
      assert get_resp_header(conn, "set-cookie") == [], body
    end
  end

  test "without COOKIE_SECURE, an Apple callback relies on the single-use state" do
    # No cookie check: the state goes straight to the transaction store.
    assert_error_sent(500, fn ->
      apple_post(build_conn(), "code=abc&state=" <> Pkce.generate_state())
    end)
  end

  test "with COOKIE_SECURE, an Apple callback must present its SameSite=None cookie" do
    configure(%{"COOKIE_SECURE" => "true"})
    state = Pkce.generate_state()

    clear =
      "pt_oauth_tx=; HttpOnly; SameSite=None; Secure; Path=/api/v1/auth/oauth/apple/callback; Max-Age=0"

    for cookie <- [nil, "pt_oauth_tx=" <> Pkce.hash_state("other")] do
      conn = if cookie, do: with_cookie(build_conn(), cookie), else: build_conn()
      conn = apple_post(conn, "code=abc&state=" <> state)
      assert_redirect(conn, 303, "/app?auth_error=invalid_state")
      assert get_resp_header(conn, "set-cookie") == [clear]
    end

    assert_error_sent(500, fn ->
      build_conn()
      |> with_cookie("pt_oauth_tx=" <> Pkce.hash_state(state))
      |> apple_post("code=abc&state=" <> state)
    end)

    # Google's cookie gets Secure as well.
    conn = get(build_conn(), "/api/v1/auth/oauth/google/callback")
    assert get_resp_header(conn, "set-cookie") == [@google_clear <> "; Secure"]
  end

  test "Apple callback bodies over 64 KiB are refused" do
    conn = apple_post(build_conn(), "state=" <> String.duplicate("a", 65_537))
    assert conn.status == 413
    assert error_message(conn) == "Request body is too large"
    assert get_resp_header(conn, "cache-control") == ["no-store"]
  end

  # POST /api/v1/auth/oauth/mobile-exchange ----------------------------------------

  @exchange "/api/v1/auth/oauth/mobile-exchange"
  @invalid_code "Invalid or expired sign-in code"

  defp exchange(body, content_type \\ "application/json") do
    build_conn()
    |> put_req_header("content-type", content_type)
    |> post(@exchange, body)
  end

  defp assert_exchange_error(conn, status, message, label) do
    assert conn.status == status, label
    assert error_message(conn) == message, label
    assert get_resp_header(conn, "cache-control") == ["no-store"], label
    assert get_resp_header(conn, "set-cookie") == [], label
  end

  test "the mobile exchange takes a JSON object with a string code (and code_verifier)" do
    for {body, message} <- [
          {~s({"code":"ptm_x","code_verifier":1}),
           "Invalid field code_verifier: expected string, got integer"},
          {~s({"code":"ptm_x","code_verifier":["x"]}),
           "Invalid field code_verifier: expected string, got array"},
          {~s({"code_verifier":"x"}), "Missing required field: code"},
          {"{}", "Missing required field: code"},
          {~s({"state":"x"}), "Missing required field: code"},
          {~s({"code":1}), "Invalid field code: expected string, got integer"},
          {~s({"code":null}), "Invalid field code: expected string, got null"},
          {~s({"code":["ptm_"]}), "Invalid field code: expected string, got array"},
          {"[]", "Request body must be a JSON object"},
          {"{", "Request body must be valid JSON"},
          {"", "Request body must be valid JSON"}
        ] do
      assert_exchange_error(exchange(body), 400, message, body)
    end

    for content_type <- ["text/plain", "application/x-www-form-urlencoded"] do
      conn = exchange(Jason.encode!(%{"code" => "ptm_x"}), content_type)
      assert_exchange_error(conn, 415, "Unsupported media type", content_type)
      assert get_resp_header(conn, "accept") == ["application/json"]
    end
  end

  test "a malformed code is 401, before the database" do
    hex = String.duplicate("0f", 32)

    # A 401 (rather than a crash) shows the code was never looked up.
    for code <- [
          "",
          "ptm_",
          "ptm_" <> String.slice(hex, 1..-1//1),
          "ptm_" <> String.upcase(hex),
          "pts_" <> hex,
          "ptk_" <> hex,
          "ptm_" <> hex <> "\n",
          "ptm_" <> hex <> "'; DROP TABLE oauth_mobile_codes; --",
          "code"
        ] do
      for body <- [%{"code" => code}, %{"code" => code, "code_verifier" => @challenge}] do
        assert_exchange_error(exchange(Jason.encode!(body)), 401, @invalid_code, inspect(code))
      end
    end
  end

  test "a well-formed code reaches the code store" do
    code = InternetOfDogs.OAuth.MobileCode.generate()

    # The database is next: with none running, the request crashes. Whether
    # the code needs a verifier is only known there.
    for body <- [%{"code" => code}, %{"code" => code, "code_verifier" => @challenge}] do
      assert_error_sent(500, fn -> exchange(Jason.encode!(body)) end)
    end
  end

  test "the mobile exchange is POST only, every answer not cacheable" do
    for method <- [:get, :put, :patch, :delete, :options] do
      conn = dispatch(build_conn(), @endpoint, method, @exchange)
      assert conn.status == 405, "#{method}"
      assert get_resp_header(conn, "allow") == ["POST"]
      assert get_resp_header(conn, "cache-control") == ["no-store"]
    end
  end

  test "the sign-in routes keep their 405s with providers configured" do
    conn = post(build_conn(), "/api/v1/auth/oauth/google/callback")
    assert conn.status == 405
    assert get_resp_header(conn, "allow") == ["GET"]

    conn = get(build_conn(), "/api/v1/auth/oauth/apple/callback?state=x")
    assert conn.status == 405
    assert get_resp_header(conn, "allow") == ["POST"]
    assert get_resp_header(conn, "cache-control") == ["no-store"]
  end
end
