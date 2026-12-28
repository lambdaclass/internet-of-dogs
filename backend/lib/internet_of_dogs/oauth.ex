defmodule InternetOfDogs.OAuth do
  @moduledoc """
  Sign in with Google and Sign in with Apple: the OpenID Connect
  authorization code flow with PKCE, from the start of a sign-in to the
  owner session it ends with. `InternetOfDogsWeb.OAuthController` handles the
  HTTP side (cookies, redirects, request parsing).

  1. `begin/5` stores a single-use transaction (`state` digest, `nonce`,
     PKCE verifier, `return_to`, the mobile app's own PKCE challenge; 10
     minutes) and returns the provider's authorization URL.
  2. The provider calls back with the `state` and an authorization code;
     the controller consumes the transaction
     (`InternetOfDogs.DB.OAuth.consume_transaction/2`).
  3. `complete/6` exchanges the code (with the verifier) for an
     `id_token`, verifies it against the provider's cached JWK Set (one
     forced refresh when it names an unknown key), and resolves it to an
     owner with a new session (`InternetOfDogs.DB.OAuth.resolve_or_create_owner/1`).
     A mobile sign-in (`return_to` `mobile`) gets a single-use code
     instead of the session (`InternetOfDogs.OAuth.MobileCode`), which the
     app trades for one with `exchange_mobile_code/1`, proving with its PKCE
     verifier that it started the sign-in.

  Failures come back as reasons for the server log; `error_code/1` maps
  them to the few fixed codes the browser sees (`?auth_error=...`).
  """

  alias InternetOfDogs.Context
  alias InternetOfDogs.DB.OAuth, as: Store
  alias InternetOfDogs.Domain.SessionToken
  alias InternetOfDogs.OAuth.{Client, JwksCache, Jwt, MobileCode, Pkce}

  @transaction_ttl_s 600
  @clock_skew_s 60
  @providers [:google, :apple]

  @type provider :: Client.provider()

  @typedoc """
  A finished sign-in: the owner, how it was resolved, and its new session
  token (`session_token`), or for a mobile sign-in the code that the app
  exchanges for one (`mobile_code`).
  """
  @type signed_in :: %{
          required(:owner) => InternetOfDogs.Domain.Owner.t(),
          required(:created) => boolean(),
          required(:linked) => boolean(),
          optional(:session_token) => String.t(),
          optional(:mobile_code) => String.t()
        }

  @typedoc "A session started by exchanging a mobile sign-in code."
  @type exchanged :: %{owner: InternetOfDogs.Domain.Owner.t(), session_token: String.t()}

  @doc "How long a started sign-in stays valid, in seconds."
  @spec transaction_ttl_seconds() :: pos_integer()
  def transaction_ttl_seconds, do: @transaction_ttl_s

  @doc "The providers configured in `context`, in a fixed order (Google, then Apple)."
  @spec configured_providers(Context.t()) :: [provider()]
  def configured_providers(context),
    do: Enum.filter(@providers, &match?({:ok, _}, provider_config(context, &1)))

  @doc "The settings of a provider, or `:error` when it is not configured."
  @spec provider_config(Context.t(), provider()) :: {:ok, map()} | :error
  def provider_config(%Context{google_oauth: %{} = config}, :google), do: {:ok, config}
  def provider_config(%Context{apple_oauth: %{} = config}, :apple), do: {:ok, config}
  def provider_config(_context, _provider), do: :error

  @doc "The `redirect_uri` of a provider: `PUBLIC_BASE_URL` and the callback path."
  @spec redirect_uri(Context.t(), provider()) :: String.t()
  def redirect_uri(context, provider),
    do: context.public_base_url <> Client.callback_path(provider)

  @doc """
  Start a sign-in: store its transaction and return the authorization URL
  and the state digest (for the `pt_oauth_tx` cookie).
  `mobile_code_challenge` is the mobile app's PKCE challenge, or `nil`.
  """
  @spec begin(provider(), map(), String.t(), String.t(), String.t() | nil) ::
          {:ok, %{authorize_url: String.t(), state_hash: String.t()}}
          | {:error, InternetOfDogs.DB.error()}
  def begin(provider, config, redirect_uri, return_to, mobile_code_challenge) do
    state = Pkce.generate_state()

    tx = %{
      state:
        if(return_to == MobileCode.return_to(), do: MobileCode.mark_state(state), else: state),
      nonce: Pkce.generate_nonce(),
      code_verifier: Pkce.generate_verifier()
    }

    state_hash = Pkce.hash_state(tx.state)

    stored = %{
      state_hash: state_hash,
      provider: provider,
      nonce: tx.nonce,
      code_verifier: tx.code_verifier,
      return_to: return_to,
      mobile_code_challenge: mobile_code_challenge,
      ttl_seconds: @transaction_ttl_s
    }

    with :ok <- Store.create_transaction(stored) do
      {:ok,
       %{
         authorize_url: Client.authorize_url(provider, config, redirect_uri, tx),
         state_hash: state_hash
       }}
    end
  end

  @doc """
  Finish a sign-in whose transaction was consumed: exchange `code`, verify
  the id_token, and resolve the owner (creating it, with
  `preferred_name` or the id_token's `name` as display name, if needed)
  with a new session, or with a new mobile code when the sign-in was
  started with `return_to=mobile`.
  """
  @spec complete(
          provider(),
          map(),
          Context.t(),
          Store.transaction(),
          String.t(),
          String.t() | nil
        ) ::
          {:ok, signed_in()} | {:error, term()}
  def complete(provider, config, context, tx, code, preferred_name) do
    now = System.os_time(:second)
    redirect_uri = redirect_uri(context, provider)

    expected = %{
      issuers: Client.accepted_issuers(provider, config),
      audience: config.client_id,
      nonce: tx.nonce,
      now_unix_s: now,
      clock_skew_s: @clock_skew_s
    }

    with {:ok, id_token} <-
           tag(
             Client.exchange_code(provider, config, redirect_uri, code, tx.code_verifier, now),
             :token_exchange
           ),
         {:ok, identity} <- tag(verify(provider, config, id_token, expected), :id_token) do
      {grant, credential} = new_credential(tx)

      sign_in = %{
        provider: provider,
        subject: identity.sub,
        email: identity.email,
        email_verified: identity.email_verified,
        display_name: Client.derive_display_name(preferred_name || identity.name, identity.email),
        admin_emails: context.admin_emails,
        grant: grant
      }

      with {:ok, resolution} <- Store.resolve_or_create_owner(sign_in) do
        {:ok, Map.merge(resolution, credential)}
      end
    end
  end

  # A web sign-in starts a session; a mobile one gets a code to exchange,
  # bound to the challenge the app started the sign-in with.
  defp new_credential(tx) do
    if tx.return_to == MobileCode.return_to() do
      code = MobileCode.generate()

      new_code = %{
        code_hash: MobileCode.hash(code),
        code_challenge: tx.mobile_code_challenge,
        ttl_seconds: MobileCode.ttl_seconds()
      }

      {{:mobile_code, new_code}, %{mobile_code: code}}
    else
      token = SessionToken.generate()
      {{:session, SessionToken.hash(token)}, %{session_token: token}}
    end
  end

  @doc """
  Trade a mobile sign-in code for a new session of its owner. The code
  works once and only for `MobileCode.ttl_seconds/0`; a malformed code is
  `:invalid_code` without a database lookup, like a replayed, unknown or
  expired one. `:invalid_verifier` is a valid code without the PKCE verifier
  of its sign-in (`Pkce.verify_code_verifier/2`).
  """
  @spec exchange_mobile_code(MobileCode.exchange()) ::
          {:ok, exchanged()}
          | {:error, :invalid_code | :invalid_verifier | InternetOfDogs.DB.error()}
  def exchange_mobile_code(%{code: code, code_verifier: code_verifier}) do
    if MobileCode.well_formed?(code) do
      token = SessionToken.generate()

      with {:ok, owner} <-
             Store.exchange_mobile_code(
               MobileCode.hash(code),
               code_verifier,
               SessionToken.hash(token)
             ) do
        {:ok, %{owner: owner, session_token: token}}
      end
    else
      {:error, :invalid_code}
    end
  end

  defp tag({:error, reason}, step), do: {:error, {step, reason}}
  defp tag(ok, _step), do: ok

  # Verify against the cached keys; an unknown `kid` means the provider
  # rotated its keys, so refresh once (rate-limited) and try again.
  defp verify(provider, config, id_token, expected) do
    with {:ok, keys} <- jwks(:get_keys, provider, config.jwks_url) do
      case Jwt.verify_id_token(id_token, keys, expected) do
        {:error, :unknown_kid} ->
          with {:ok, keys} <- jwks(:refresh_keys, provider, config.jwks_url),
               do: Jwt.verify_id_token(id_token, keys, expected)

        result ->
          result
      end
    end
  end

  defp jwks(function, provider, url) do
    case apply(JwksCache, function, [provider, url]) do
      {:ok, keys} -> {:ok, keys}
      {:error, reason} -> {:error, {:jwks, reason}}
    end
  catch
    :exit, reason -> {:error, {:jwks_unavailable, reason}}
  end

  @doc """
  The `auth_error` code the browser sees for a failed sign-in:
  `unverified_email` (no verified email to create or link an account
  with), `account_conflict` (the email's account already has another
  identity of this provider) or `provider_error` (anything else: the
  token exchange, the id_token, the database).
  """
  @spec error_code(term()) :: String.t()
  def error_code(:unverified_email), do: "unverified_email"
  def error_code(:missing_email), do: "unverified_email"
  def error_code(:provider_conflict), do: "account_conflict"
  def error_code(:account_conflict), do: "account_conflict"
  def error_code(_reason), do: "provider_error"

  @doc """
  The `auth_error` code of an `error` the provider sent to the callback:
  `cancelled` when the user declined (`access_denied` from Google,
  `user_cancelled_authorize` from Apple), `provider_error` otherwise.
  """
  @spec provider_error_code(String.t()) :: String.t()
  def provider_error_code(error) when error in ["access_denied", "user_cancelled_authorize"],
    do: "cancelled"

  def provider_error_code(_error), do: "provider_error"
end
