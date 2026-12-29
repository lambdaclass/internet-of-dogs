defmodule InternetOfDogsWeb.AuthController do
  @moduledoc """
  Owner sessions: log out, who am I (and its profile update), the demo
  account list and demo login of `DEMO_MODE`, and the development session
  of `DEV_AUTH_ENABLED`. Accounts have no password: people sign in with
  Google or Apple (`InternetOfDogsWeb.OAuthController`), which creates the
  account on first sign-in. There is no password registration or login
  (`/api/v1/auth/register` and `/api/v1/auth/login` are `404`).

  Demo and development sign-in are rate limited by client address, together
  with the OAuth routes, and `me` by owner: `429` with `retry-after`
  (`InternetOfDogsWeb.Guards`). Logging out is not: it ends the session it
  presents, so it cannot be repeated.
  """

  use Phoenix.Controller, formats: [:json]

  require Logger

  alias InternetOfDogs.{Context, Events}
  alias InternetOfDogs.DB.{Community, Owners}
  alias InternetOfDogs.Domain.{Owner, SessionToken}
  alias InternetOfDogsWeb.{Auth, Guards, JsonBody, Responses}

  @doc """
  `POST /api/v1/auth/logout`: ends the presented session and clears the
  cookie. Other sessions of the same owner stay valid.
  """
  def logout(conn, _params) do
    with {:ok, session} <- Auth.require_session(conn) do
      case Owners.delete_session(session.token_hash) do
        :ok ->
          conn
          |> put_resp_header("set-cookie", SessionToken.clear_cookie(Context.get().cookie_secure))
          |> Responses.no_store()
          |> Responses.no_content()

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`GET /api/v1/auth/me`"
  def me(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         :ok <- Guards.limit_account(conn, owner) do
      me_response(conn, owner)
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `PATCH /api/v1/auth/me` with `{"community_handle": "..." | null}`.

  Sets or clears the owner's optional public handle. When it changes, every
  pet of the owner currently on the community map is re-broadcast
  (`community_pet_updated`) so other owners' maps show the new handle.
  """
  def update_me(conn, _params) do
    with {:ok, current} <- Auth.require_owner(conn),
         :ok <- Guards.limit_account(conn, current),
         {:ok, conn, payload} <- JsonBody.read(conn, &Owner.decode_profile_patch/1),
         {:ok, patch} <- Guards.valid(conn, Owner.validate_profile_patch(payload)) do
      case Owners.update_community_handle(current.id, patch.community_handle) do
        {:ok, updated} ->
          if updated.community_handle != current.community_handle, do: republish_pets(updated)
          me_response(conn, updated)

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  # Re-broadcast the owner's published pets after a handle change. The
  # update itself has committed, so a failed lookup only skips the broadcast.
  defp republish_pets(owner) do
    case Community.list_published_for_owner(owner.id) do
      {:ok, pets} ->
        Enum.each(pets, &Events.publish({:community_pet_updated, owner.id, &1}))

      {:error, error} ->
        Logger.warning(
          "Could not re-broadcast community pets after a handle change: " <> describe(error)
        )
    end
  end

  defp describe(:not_found), do: "not found"
  defp describe(:conflict), do: "conflict"
  defp describe({:invalid_geometry, message}), do: "invalid geometry: " <> message
  defp describe({:query_failed, _}), do: "query failed"

  defp me_response(conn, owner) do
    body =
      Jason.OrderedObject.new([
        {"owner", Owner.to_json(owner)},
        {"demo_mode", Context.get().demo_mode}
      ])

    conn
    |> Responses.no_store()
    |> Responses.json(200, body)
  end

  @doc """
  `GET /api/v1/auth/demo-accounts`: the seeded `@demo.local` accounts, so
  the dashboard can offer one-click demo logins.

  Exists only while `DEMO_MODE` is on (which the configuration forbids in
  production): otherwise it answers `404` without touching the database.
  The dashboard signs in to a demo account with
  `POST /api/v1/auth/demo-login` (`demo_login/2`).
  """
  def demo_accounts(conn, _params) do
    with :ok <- require_demo_mode(conn),
         :ok <- Guards.limit_sign_in(conn) do
      case Owners.list_demo_accounts() do
        {:ok, accounts} ->
          body =
            Jason.OrderedObject.new([
              {"demo_mode", true},
              {"accounts", Enum.map(accounts, &Owner.demo_account_to_json/1)}
            ])

          conn
          |> Responses.no_store()
          |> Responses.json(200, body)

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/auth/demo-login` with `{"email": "...@demo.local"}`: the
  one-click sign-in to a seeded demo account of the dashboard and the admin
  console. Takes no password. Answers like every sign-in: `200` with
  `owner` and `session_token`, and the `pt_session` cookie.

  Every response is `cache-control: no-store`. In order:

  1. without `DEMO_MODE` (which the configuration forbids in production),
     `404 Not found` before anything else: the body is not read and the
     database is never touched;
  2. a browser request from another origin (an `Origin` header that is not
     this host, `InternetOfDogsWeb.Auth.same_origin?/2`) is `403`, so another
     site cannot sign a visitor in to a demo account;
  3. the sign-in rate limit of the client's address (`429`);
  4. the usual JSON body checks (`415`, `413`, `400`);
  5. an email that does not end with `Owner.demo_email_suffix/0` (after
     normalisation) is `403`, before the database: this never signs in to a
     real account;
  6. an unknown demo email is `404 Demo account not found`: accounts are
     never created here.
  """
  def demo_login(conn, _params) do
    conn = Responses.no_store(conn)

    with :ok <- require_demo_mode(conn),
         :ok <- require_same_origin(conn),
         :ok <- Guards.limit_sign_in(conn),
         {:ok, conn, payload} <- JsonBody.read(conn, &Owner.decode_demo_login/1),
         {:ok, email} <- require_demo_email(conn, Owner.normalize_email(payload.email)) do
      case Owners.find_by_email(email) do
        {:ok, owner} -> start_demo_session(conn, owner)
        {:error, :not_found} -> Responses.not_found(conn, "Demo account not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/auth/dev-session` with `{"email": "...", "display_name":
  "..."}` (`display_name` optional): the development sign-in of local
  scripts (`backend/scripts/*.py`) and the VOPR (`host-sim vopr`), which
  cannot go through Google or Apple. Signs in to the account with this
  email, creating it without a password when there is none. Answers like
  every sign-in: `200` with `owner` and `session_token`, and the
  `pt_session` cookie.

  Every response is `cache-control: no-store`. In order:

  1. without `DEV_AUTH_ENABLED` (which the configuration forbids in
     production), or with `APP_ENV=production` regardless, `404 Not found`
     before anything else: the body is not read and the database is never
     touched;
  2. a browser request from another origin (an `Origin` header that is not
     this host, `InternetOfDogsWeb.Auth.same_origin?/2`) is `403`, so a web page
     cannot sign a visitor of a development server in to an account of its
     choosing; scripts send no `Origin` and pass;
  3. the sign-in rate limit of the client's address (`429`);
  4. the usual JSON body checks (`415`, `413`, `400`);
  5. the email must be valid (`400`), and so must `display_name` when given
     (`400`); without one, a new account is named after the email's local
     part (`InternetOfDogs.Domain.Owner.validate_dev_session/1`);
  6. an existing account is signed in to unchanged (role, display name,
     community handle, devices and identities); a new one is created as a
     platform admin only when its email is in `ADMIN_EMAILS`. A `role` in
     the body is ignored: callers never choose their own role.
  """
  def dev_session(conn, _params) do
    conn = Responses.no_store(conn)

    with :ok <- require_dev_auth(conn),
         :ok <- require_same_origin(conn),
         :ok <- Guards.limit_sign_in(conn),
         {:ok, conn, payload} <- JsonBody.read(conn, &Owner.decode_dev_session/1),
         {:ok, request} <- Guards.valid(conn, Owner.validate_dev_session(payload)) do
      token = SessionToken.generate()
      role = if Context.admin_email?(request.email), do: :admin, else: :owner

      case Owners.dev_session(request, SessionToken.hash(token), role) do
        {:ok, owner} ->
          session_response(conn, owner, token, 200)

        {:error, :email_rejected} ->
          Responses.bad_request(conn, "email must be a valid email address")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  defp require_dev_auth(conn) do
    context = Context.get()

    if context.dev_auth_enabled and context.app_env != "production",
      do: :ok,
      else: {:halt, Responses.not_found(conn, "Not found")}
  end

  defp require_demo_mode(conn) do
    if Context.get().demo_mode, do: :ok, else: {:halt, Responses.not_found(conn, "Not found")}
  end

  defp require_same_origin(conn) do
    if Auth.same_origin?(first_header(conn, "origin"), first_header(conn, "host")),
      do: :ok,
      else: {:halt, Responses.error(conn, 403, "Cross-origin request rejected")}
  end

  defp require_demo_email(conn, email) do
    if Owner.demo_email?(email) do
      {:ok, email}
    else
      message = "Demo login is only allowed for " <> Owner.demo_email_suffix() <> " accounts"
      {:halt, Responses.error(conn, 403, message)}
    end
  end

  defp start_demo_session(conn, owner) do
    token = SessionToken.generate()

    case Owners.start_session(owner.id, SessionToken.hash(token)) do
      :ok -> session_response(conn, owner, token, 200)
      {:error, error} -> Responses.database_error(conn, error)
    end
  end

  defp first_header(conn, name) do
    case get_req_header(conn, name) do
      [value | _] -> value
      [] -> nil
    end
  end

  # The body and cookie of a successful demo login or development session.
  # The token is in the body for API clients and in an `HttpOnly` cookie for
  # browsers.
  defp session_response(conn, owner, token, status) do
    body =
      Jason.OrderedObject.new([
        {"owner", Owner.to_json(owner)},
        {"session_token", token}
      ])

    conn
    |> put_resp_header("set-cookie", SessionToken.set_cookie(token, Context.get().cookie_secure))
    |> Responses.no_store()
    |> Responses.json(status, body)
  end
end
