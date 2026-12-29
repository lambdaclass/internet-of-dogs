defmodule InternetOfDogsWeb.OAuthController do
  @moduledoc """
  Sign in with Google and Sign in with Apple (`InternetOfDogs.OAuth`).

  - `GET /api/v1/auth/providers`: which providers are configured, and
    whether demo mode and development sign-in are on.
  - `GET /api/v1/auth/oauth/:provider/start?return_to=/app|/admin|mobile`:
    `302` to the provider's authorization page. The mobile app adds its
    PKCE `code_challenge` and `code_challenge_method=S256`.
  - `GET /api/v1/auth/oauth/google/callback` (Google redirects back with
    a `GET`) and `POST /api/v1/auth/oauth/apple/callback` (Apple's
    `form_post`): finish the sign-in, set the `pt_session` cookie and
    redirect to `return_to` (`302` for Google; `303 See Other` for Apple,
    which turns the `POST` into a `GET`). A failed sign-in redirects to
    `return_to` (or, when the sign-in is unknown, `/app`, or the mobile app
    for a state marked as a mobile sign-in's) with
    `?auth_error=<code>`, one of `cancelled`, `invalid_state`,
    `unverified_email`, `provider_error` and `account_conflict`; the
    reason is only logged.
  - A mobile sign-in (`return_to=mobile`, run in the system browser by the
    app) sets no `pt_session` cookie: its callback redirects to
    `internetofdogs://auth/callback?code=ptm_...` with a single-use code
    (valid for 2 minutes), or to
    `internetofdogs://auth/callback?auth_error=<code>` when it fails
    (`InternetOfDogs.OAuth.MobileCode`).
  - `POST /api/v1/auth/oauth/mobile-exchange` with `{"code": "ptm_...",
    "code_verifier": "..."}`: the app trades the code for a session. `200`
    with `owner` and `session_token` (the body of every other sign-in,
    without the cookie), `401` for an invalid, used or expired code, or
    without the verifier of the sign-in's `code_challenge`.

  **CSRF and replay.** Each sign-in's `state` is single-use and stored
  server-side as a digest. Google's callback must also present the
  `pt_oauth_tx` cookie (`HttpOnly; SameSite=Lax`, scoped to the callback
  path) holding that digest, so a callback URL crafted by someone else
  fails in the victim's browser. Apple's callback is a cross-site `POST`,
  which `SameSite=Lax` cookies never reach: there the cookie is
  `SameSite=None; Secure`, and is set and checked only with
  `COOKIE_SECURE` (browsers refuse `SameSite=None` without `Secure`); on
  plain-HTTP development setups the single-use state, the nonce inside the
  signed id_token and PKCE still bind the callback to its sign-in.

  Every response is `cache-control: no-store`, `405`s included.

  **Rate limit.** Start, callback and exchange count together, by client
  address, and answer `429` with `retry-after` over the limit
  (`InternetOfDogsWeb.Guards.limit_sign_in/1`). A callback refused that way
  leaves its state and cookie alone, so loading it again later still finishes
  the sign-in. `providers` is not limited: it answers a constant.

  **Mobile codes.** A code is 256 random bits, stored as a digest, works
  once and expires quickly; its exchange answers only JSON (no cookie), so
  a page that makes a browser post someone else's code signs nobody in.
  The app only exchanges the code its own browser session returned. Another
  Android app that declares the `internetofdogs` scheme can receive the
  redirect, but not exchange its code: that takes the PKCE verifier, which
  stays in the memory of the app that started the sign-in.
  """

  use Phoenix.Controller, formats: [:json]

  require Logger

  alias InternetOfDogs.{Context, OAuth}
  alias InternetOfDogs.DB.OAuth, as: Store
  alias InternetOfDogs.Domain.{Owner, SessionToken}
  alias InternetOfDogs.OAuth.{Client, MobileCode, Pkce}
  alias InternetOfDogsWeb.{Guards, JsonBody, Responses}

  @tx_cookie "pt_oauth_tx"
  @max_form_bytes 65_536
  @not_configured "OAuth provider is not configured"
  @invalid_code "Invalid or expired sign-in code"
  @invalid_challenge "code_challenge must be 43 base64url characters, with code_challenge_method=S256"
  @challenge_not_mobile "code_challenge is only for return_to=mobile"

  @doc "`GET /api/v1/auth/providers`"
  def providers(conn, _params) do
    context = Context.get()

    body =
      Jason.OrderedObject.new([
        {"providers", Enum.map(OAuth.configured_providers(context), &Atom.to_string/1)},
        {"demo_mode", context.demo_mode},
        {"dev_auth_enabled", context.dev_auth_enabled}
      ])

    conn
    |> Responses.no_store()
    |> Responses.json(200, body)
  end

  @doc """
  `GET /api/v1/auth/oauth/:provider/start`: `404` for an unknown or
  unconfigured provider, `400` for a `return_to` other than `/app`,
  `/admin` and `mobile` (`InternetOfDogs.OAuth.Pkce.validate_return_to/1`),
  `400` for a malformed `code_challenge`, a `code_challenge_method` other
  than `S256`, one without the other
  (`InternetOfDogs.OAuth.Pkce.validate_code_challenge/2`) or either without
  `return_to=mobile`, else a new sign-in and `302` to the provider.
  """
  def start(conn, %{"provider" => raw_provider}) do
    conn = Responses.no_store(conn)
    context = Context.get()

    with {:ok, provider, config} <- configured(conn, context, raw_provider),
         :ok <- Guards.limit_sign_in(conn),
         {:ok, return_to} <- return_to(conn),
         {:ok, code_challenge} <- code_challenge(conn, return_to) do
      redirect_uri = OAuth.redirect_uri(context, provider)

      case OAuth.begin(provider, config, redirect_uri, return_to, code_challenge) do
        {:ok, started} ->
          conn
          |> put_tx_cookie(provider, started.state_hash, context.cookie_secure)
          |> redirect_to(302, started.authorize_url)

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/auth/oauth/google/callback?code=...&state=...` (or `error=...`)"
  def google_callback(conn, _params) do
    params = conn |> Guards.query_params() |> first_values()
    callback(conn, :google, params, 302)
  end

  @doc """
  `POST /api/v1/auth/oauth/apple/callback` with Apple's
  `application/x-www-form-urlencoded` form (`code`, `state`, the optional
  `user` JSON of a first sign-in, or `error`), at most 64 KiB (`413`).
  """
  def apple_callback(conn, _params) do
    case Plug.Conn.read_body(conn, length: @max_form_bytes, read_length: @max_form_bytes) do
      {:ok, body, conn} ->
        callback(conn, :apple, decode_form(body), 303)

      {:more, _partial, conn} ->
        conn
        |> Responses.no_store()
        |> Responses.error(413, "Request body is too large")

      {:error, _reason} ->
        conn
        |> Responses.no_store()
        |> Responses.error(413, "Request body is too large")
    end
  end

  @doc """
  `POST /api/v1/auth/oauth/mobile-exchange` with `{"code": "ptm_...",
  "code_verifier": "..."}`: trade the code of a finished mobile sign-in for
  a session. In order:

  1. the usual JSON body checks (`415`, `413`, `400`, also for a missing
     or non-string `code` and a non-string `code_verifier`);
  2. a code that is not `ptm_` and 64 lowercase hex digits is `401`
     before the database;
  3. a used, unknown or expired code is `401` (`Invalid or expired
     sign-in code`);
  4. so is, with the same answer, a code whose sign-in had a
     `code_challenge` when `code_verifier` is missing or does not match it
     (or one that had none when a verifier is sent). The code stays valid
     for the app that has the verifier;
  5. else `200` with `owner` and `session_token`, the `pts_...` token the
     app sends as `Authorization: Bearer`. No cookie is set.

  Every response is `cache-control: no-store`.
  """
  def mobile_exchange(conn, _params) do
    conn = Responses.no_store(conn)

    with :ok <- Guards.limit_sign_in(conn),
         {:ok, conn, exchange} <- JsonBody.read(conn, &MobileCode.decode_exchange/1) do
      case OAuth.exchange_mobile_code(exchange) do
        {:ok, exchanged} ->
          body =
            Jason.OrderedObject.new([
              {"owner", Owner.to_json(exchanged.owner)},
              {"session_token", exchanged.session_token}
            ])

          Responses.json(conn, 200, body)

        {:error, :invalid_code} ->
          Responses.error(conn, 401, @invalid_code)

        # Somebody has a live code but did not start its sign-in: worth a log
        # line, but the answer does not tell them that the code is real.
        {:error, :invalid_verifier} ->
          Logger.warning("Mobile sign-in code refused: missing or wrong code_verifier")
          Responses.error(conn, 401, @invalid_code)

        {:error, error} ->
          Logger.warning("Mobile sign-in code exchange failed: " <> inspect(error))
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`405` with the route's `allow` header, not cacheable."
  def method_not_allowed(conn, _params) do
    conn
    |> Responses.no_store()
    |> Responses.method_not_allowed(conn.assigns.allow)
  end

  # The callback of either provider; `status` is the redirect status.
  defp callback(conn, provider, params, status) do
    context = Context.get()
    conn = Responses.no_store(conn)

    with {:ok, config} <- OAuth.provider_config(context, provider),
         :ok <- Guards.limit_sign_in(conn) do
      conn
      |> clear_tx_cookie(provider, context.cookie_secure)
      |> callback(provider, config, context, params, status)
    else
      :error -> Responses.not_found(conn, @not_configured)
      {:halt, conn} -> conn
    end
  end

  defp callback(conn, provider, config, context, params, status) do
    with {:ok, state} <- required_state(params),
         state_hash = Pkce.hash_state(state),
         :ok <- check_tx_cookie(conn, provider, state_hash, context.cookie_secure),
         {:ok, tx} <- Store.consume_transaction(provider, state_hash) do
      finish(conn, provider, config, context, tx, params, status)
    else
      {:error, reason} when reason in [:missing_state, :cookie_mismatch, :invalid_state] ->
        log_failure(provider, reason)
        auth_error(conn, status, unknown_return_to(params), "invalid_state")

      {:error, error} ->
        log_failure(provider, {:consume_transaction, error})
        auth_error(conn, status, unknown_return_to(params), "provider_error")
    end
  end

  # Where a callback without its transaction reports the failure: the app
  # when the state is marked as a mobile sign-in's, else the dashboard.
  defp unknown_return_to(params) do
    if MobileCode.marked_state?(params["state"]), do: MobileCode.return_to(), else: "/app"
  end

  defp finish(conn, provider, config, context, tx, params, status) do
    case {present(params["error"]), present(params["code"])} do
      {{:ok, error}, _code} ->
        log_failure(provider, {:provider_error, loggable_code(error)})
        auth_error(conn, status, tx.return_to, OAuth.provider_error_code(error))

      {_no_error, {:ok, code}} ->
        preferred_name = if provider == :apple, do: Client.parse_apple_user(params["user"])

        case OAuth.complete(provider, config, context, tx, code, preferred_name) do
          {:ok, %{mobile_code: mobile_code}} ->
            redirect_to(conn, status, MobileCode.callback_url(mobile_code))

          {:ok, %{session_token: session_token}} ->
            conn
            |> add_cookie(SessionToken.set_cookie(session_token, context.cookie_secure))
            |> redirect_to(status, tx.return_to)

          {:error, reason} ->
            log_failure(provider, reason)
            auth_error(conn, status, tx.return_to, OAuth.error_code(reason))
        end

      {_no_error, _no_code} ->
        log_failure(provider, :missing_code)
        auth_error(conn, status, tx.return_to, "provider_error")
    end
  end

  defp present(value) when is_binary(value) and value != "", do: {:ok, value}
  defp present(_value), do: {:error, :missing}

  defp required_state(params) do
    case present(params["state"]) do
      {:ok, state} -> {:ok, state}
      {:error, :missing} -> {:error, :missing_state}
    end
  end

  # The provider's `error` comes from the browser: only a short OAuth error
  # code is worth logging.
  defp loggable_code(error) do
    if Regex.match?(~r/\A[a-z_]{1,64}\z/, error), do: error, else: :unrecognised
  end

  # The double-submit check: the `pt_oauth_tx` cookie must hold the digest
  # of the returned state. Apple's cross-site POST only carries it when
  # cookies are `Secure` (`SameSite=None`), so only then is it required.
  defp check_tx_cookie(_conn, :apple, _state_hash, false), do: :ok

  defp check_tx_cookie(conn, _provider, state_hash, _secure) do
    matches =
      conn.req_headers
      |> Enum.flat_map(fn
        {"cookie", value} -> SessionToken.parse_cookies(value)
        _ -> []
      end)
      |> Enum.any?(fn {name, value} ->
        name == @tx_cookie and Plug.Crypto.secure_compare(value, state_hash)
      end)

    if matches, do: :ok, else: {:error, :cookie_mismatch}
  end

  defp configured(conn, context, raw_provider) do
    with {:ok, provider} <- Client.provider_from_string(raw_provider),
         {:ok, config} <- OAuth.provider_config(context, provider) do
      {:ok, provider, config}
    else
      :error -> {:halt, Responses.not_found(conn, @not_configured)}
    end
  end

  defp return_to(conn) do
    case conn |> query_param("return_to") |> Pkce.validate_return_to() do
      {:ok, return_to} -> {:ok, return_to}
      :error -> {:halt, Responses.bad_request(conn, "return_to must be /app, /admin or mobile")}
    end
  end

  # The mobile app's PKCE challenge, or `nil`. Only a mobile sign-in ends with
  # a code to exchange, so anywhere else a challenge would protect nothing.
  defp code_challenge(conn, return_to) do
    challenge = query_param(conn, "code_challenge")
    method = query_param(conn, "code_challenge_method")

    case Pkce.validate_code_challenge(challenge, method) do
      {:ok, nil} ->
        {:ok, nil}

      {:ok, challenge} ->
        if return_to == MobileCode.return_to(),
          do: {:ok, challenge},
          else: {:halt, Responses.bad_request(conn, @challenge_not_mobile)}

      :error ->
        {:halt, Responses.bad_request(conn, @invalid_challenge)}
    end
  end

  # The first value of a query parameter, or `nil`.
  defp query_param(conn, name) do
    case List.keyfind(Guards.query_params(conn), name, 0) do
      {_, value} -> value
      nil -> nil
    end
  end

  # The first value of each parameter.
  defp first_values(pairs) do
    Enum.reduce(Enum.reverse(pairs), %{}, fn {key, value}, acc -> Map.put(acc, key, value) end)
  end

  # A malformed form decodes to no fields (and so fails as an unknown state).
  defp decode_form(body) do
    URI.decode_query(body)
  rescue
    ArgumentError -> %{}
  end

  # `pt_oauth_tx` -----------------------------------------------------------------

  defp put_tx_cookie(conn, :apple, _state_hash, false), do: conn

  defp put_tx_cookie(conn, provider, state_hash, secure),
    do: add_cookie(conn, tx_cookie(provider, state_hash, OAuth.transaction_ttl_seconds(), secure))

  defp clear_tx_cookie(conn, :apple, false), do: conn

  defp clear_tx_cookie(conn, provider, secure),
    do: add_cookie(conn, tx_cookie(provider, "", 0, secure))

  defp tx_cookie(:google, value, max_age, secure) do
    base =
      @tx_cookie <>
        "=" <>
        value <>
        "; HttpOnly; SameSite=Lax; Path=" <>
        Client.callback_path(:google) <> "; Max-Age=" <> Integer.to_string(max_age)

    if secure, do: base <> "; Secure", else: base
  end

  defp tx_cookie(:apple, value, max_age, true) do
    @tx_cookie <>
      "=" <>
      value <>
      "; HttpOnly; SameSite=None; Secure; Path=" <>
      Client.callback_path(:apple) <> "; Max-Age=" <> Integer.to_string(max_age)
  end

  # Responses ---------------------------------------------------------------------

  # `set-cookie` may repeat, so it is added rather than put.
  defp add_cookie(conn, cookie),
    do: Plug.Conn.prepend_resp_headers(conn, [{"set-cookie", cookie}])

  defp redirect_to(conn, status, location) do
    conn
    |> Plug.Conn.put_resp_header("location", location)
    |> Plug.Conn.send_resp(status, "")
  end

  # A mobile sign-in reports its failure to the app, never to a web page.
  defp auth_error(conn, status, return_to, code) do
    location =
      if return_to == MobileCode.return_to(),
        do: MobileCode.error_url(code),
        else: return_to <> "?auth_error=" <> code

    redirect_to(conn, status, location)
  end

  # The reason is an atom or a tuple of atoms, statuses and OAuth error
  # codes: never a code, token, verifier or secret.
  defp log_failure(provider, reason) do
    Logger.warning("#{provider_name(provider)} sign-in failed: " <> inspect(reason))
  end

  defp provider_name(:google), do: "Google"
  defp provider_name(:apple), do: "Apple"
end
