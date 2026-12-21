defmodule InternetOfDogs.OAuth.Client do
  @moduledoc """
  The provider-facing half of the OpenID Connect authorization code flow
  with PKCE, for Google and Sign in with Apple:

  - `authorize_url/4`: where `GET /api/v1/auth/oauth/:provider/start`
    sends the browser;
  - `exchange_code/7`: the back-channel `POST` to the token endpoint that
    trades the authorization code (and the PKCE verifier) for the
    `id_token`;
  - `parse_apple_user/1` and `derive_display_name/2`: the display name of
    an account created by a sign-in.

  Google gets `scope=openid email profile` and `prompt=select_account` and
  answers with a `GET` redirect. Apple gets `scope=name email` and
  `response_mode=form_post` (Apple requires it whenever `name` or `email`
  is requested), so it answers with a cross-site `POST`; its token
  requests authenticate with a fresh ES256 `client_secret`
  (`InternetOfDogs.OAuth.AppleSecret`).
  """

  alias InternetOfDogs.Domain.Validation
  alias InternetOfDogs.OAuth.{AppleSecret, Http, Pkce}

  @max_display_name_length 60
  @fallback_display_name "Pet Owner"
  @apple_private_relay_domain "privaterelay.appleid.com"

  @type provider :: :google | :apple

  @typedoc "The values of one sign-in that go into the authorization URL."
  @type transaction :: %{state: String.t(), nonce: String.t(), code_verifier: String.t()}

  @typedoc "Sends a form `POST` (`InternetOfDogs.OAuth.Http.post_form/2` outside tests)."
  @type post_form :: (String.t(), [{String.t(), String.t()}] ->
                        {:ok, Http.response()} | {:error, String.t()})

  @doc "The provider of a path segment, for the configured-provider check."
  @spec provider_from_string(String.t()) :: {:ok, provider()} | :error
  def provider_from_string("google"), do: {:ok, :google}
  def provider_from_string("apple"), do: {:ok, :apple}
  def provider_from_string(_), do: :error

  @doc "The callback path of a provider (relative to `PUBLIC_BASE_URL`)."
  @spec callback_path(provider()) :: String.t()
  def callback_path(provider), do: "/api/v1/auth/oauth/#{provider}/callback"

  @doc """
  The issuers an id_token of the provider may name. Google documents both
  `https://accounts.google.com` and `accounts.google.com`.
  """
  @spec accepted_issuers(provider(), %{issuer: String.t()}) :: [String.t()]
  def accepted_issuers(:google, %{issuer: "https://accounts.google.com" = issuer}),
    do: [issuer, "accounts.google.com"]

  def accepted_issuers(_provider, %{issuer: issuer}), do: [issuer]

  @doc """
  The authorization URL of a sign-in: the provider's `authorize_url` with
  the client id, the redirect URI, the scopes, `state`, `nonce` and the
  PKCE S256 challenge of the transaction's code verifier.
  """
  @spec authorize_url(provider(), map(), String.t(), transaction()) :: String.t()
  def authorize_url(provider, config, redirect_uri, tx) do
    common = [
      {"response_type", "code"},
      {"client_id", config.client_id},
      {"redirect_uri", redirect_uri}
    ]

    pkce = [
      {"state", tx.state},
      {"nonce", tx.nonce},
      {"code_challenge", Pkce.challenge_s256(tx.code_verifier)},
      {"code_challenge_method", "S256"}
    ]

    params =
      case provider do
        :google ->
          common ++ [{"scope", "openid email profile"}] ++ pkce ++ [{"prompt", "select_account"}]

        :apple ->
          [hd(common), {"response_mode", "form_post"} | tl(common)] ++
            [{"scope", "name email"}] ++ pkce
      end

    separator = if String.contains?(config.authorize_url, "?"), do: "&", else: "?"
    config.authorize_url <> separator <> URI.encode_query(params, :rfc3986)
  end

  @doc """
  Exchange an authorization code for the provider's `id_token` (not
  verified yet). `post_form` defaults to `InternetOfDogs.OAuth.Http.post_form/2`.

  Errors never carry the code, the verifier or a secret: a transport
  failure, `{:http_status, status, oauth_error}` (the OAuth `error` code of
  the body, when it has one), `:missing_id_token` or `:client_secret`.
  """
  @spec exchange_code(
          provider(),
          map(),
          String.t(),
          String.t(),
          String.t(),
          integer(),
          post_form()
        ) ::
          {:ok, String.t()} | {:error, term()}
  def exchange_code(
        provider,
        config,
        redirect_uri,
        code,
        code_verifier,
        now_unix_s,
        post_form \\ &Http.post_form/2
      ) do
    with {:ok, client_secret} <- client_secret(provider, config, now_unix_s) do
      fields = [
        {"grant_type", "authorization_code"},
        {"code", code},
        {"redirect_uri", redirect_uri},
        {"client_id", config.client_id},
        {"client_secret", client_secret},
        {"code_verifier", code_verifier}
      ]

      case post_form.(config.token_url, fields) do
        {:ok, %{status: 200, body: body}} ->
          id_token(body)

        {:ok, %{status: status, body: body}} ->
          {:error, {:http_status, status, oauth_error(body)}}

        {:error, reason} ->
          {:error, {:transport, reason}}
      end
    end
  end

  defp client_secret(:google, config, _now), do: {:ok, config.client_secret}

  defp client_secret(:apple, config, now) do
    case AppleSecret.client_secret(config, now) do
      {:ok, jwt} -> {:ok, jwt}
      :error -> {:error, :client_secret}
    end
  end

  defp id_token(body) do
    case Jason.decode(body) do
      {:ok, %{"id_token" => id_token}} when is_binary(id_token) and id_token != "" ->
        {:ok, id_token}

      _ ->
        {:error, :missing_id_token}
    end
  end

  # The OAuth error code of a failed token response (RFC 6749 section 5.2),
  # when it is a short token; never the free-text description.
  defp oauth_error(body) do
    case Jason.decode(body) do
      {:ok, %{"error" => error}} when is_binary(error) ->
        if Regex.match?(~r/\A[a-z_]{1,64}\z/, error), do: error

      _ ->
        nil
    end
  end

  @doc """
  The display name in the `user` form field Apple posts on the first
  sign-in only (`{"name": {"firstName": "...", "lastName": "..."}, ...}`):
  first and last name joined by a space, trimmed, or `nil` when the field
  is missing, malformed or has no name. Never raises.
  """
  @spec parse_apple_user(String.t() | nil) :: String.t() | nil
  def parse_apple_user(raw) when is_binary(raw) do
    with {:ok, %{"name" => %{} = name}} <- Jason.decode(raw) do
      [Map.get(name, "firstName"), Map.get(name, "lastName")]
      |> Enum.filter(&is_binary/1)
      |> Enum.map(&clean_name/1)
      |> Enum.reject(&(&1 == ""))
      |> case do
        [] -> nil
        parts -> Enum.join(parts, " ")
      end
    else
      _ -> nil
    end
  end

  def parse_apple_user(_raw), do: nil

  @doc """
  The display name of an account created by a sign-in: the name the
  provider gave (trimmed, control characters removed, cut to 60
  characters), else the local part of the email, else `"Pet Owner"`.
  Apple Private Relay addresses (`...@privaterelay.appleid.com`) have a
  random local part, so they fall back to `"Pet Owner"` too.
  """
  @spec derive_display_name(String.t() | nil, String.t() | nil) :: String.t()
  def derive_display_name(preferred_name, email) do
    with nil <- usable_name(preferred_name),
         nil <- email_local_part(email) do
      @fallback_display_name
    end
  end

  defp usable_name(name) when is_binary(name) do
    case name |> clean_name() |> truncate(@max_display_name_length) do
      "" -> nil
      cleaned -> cleaned
    end
  end

  defp usable_name(_name), do: nil

  defp email_local_part(email) when is_binary(email) do
    case String.split(email, "@") do
      [local, @apple_private_relay_domain] when local != "" -> nil
      [local, domain] when local != "" and domain != "" -> usable_name(local)
      _ -> nil
    end
  end

  defp email_local_part(_email), do: nil

  # Control characters (C0, DEL and C1) become spaces; the result is trimmed.
  defp clean_name(name) do
    if String.valid?(name) do
      name
      |> String.replace(~r/[\x{0000}-\x{001F}\x{007F}-\x{009F}]/u, " ")
      |> Validation.trim()
    else
      ""
    end
  end

  # At most `max` code points (PostgreSQL's `char_length`), trimmed again
  # in case the cut left trailing whitespace.
  defp truncate(name, max) do
    chars = String.to_charlist(name)

    if length(chars) <= max,
      do: name,
      else: chars |> Enum.take(max) |> List.to_string() |> Validation.trim()
  end
end
