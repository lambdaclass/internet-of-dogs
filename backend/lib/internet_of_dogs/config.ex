defmodule InternetOfDogs.Config do
  @moduledoc """
  Runtime configuration read from environment variables, with their
  defaults, bounds, error messages and production guards. It includes
  `ADMIN_EMAILS` (the platform admin accounts, see
  `InternetOfDogs.AdminBootstrap`) and the settings of sign-in and of native
  mobile push:

  - `PUBLIC_BASE_URL`: the external origin the OAuth `redirect_uri`s are
    built on (`http://localhost:<PORT>` by default outside production);
  - `GOOGLE_CLIENT_ID` + `GOOGLE_CLIENT_SECRET` (both or neither);
  - `APPLE_CLIENT_ID` + `APPLE_TEAM_ID` + `APPLE_KEY_ID` +
    `APPLE_PRIVATE_KEY` (all four or none; the key is a P-256 PEM, see
    `InternetOfDogs.OAuth.AppleSecret.decode_private_key/1`);
  - `GOOGLE_OIDC_BASE_URL` / `APPLE_OIDC_BASE_URL`: development and test
    overrides of the provider endpoints (`<base>/authorize`, `/token`,
    `/jwks`, issuer `<base>`), so `scripts/verify_oauth.py` can run a fake
    provider; production refuses them;
  - `DEV_AUTH_ENABLED` (default `false`): the development sign-in of local
    scripts (`POST /api/v1/auth/dev-session`), reported by
    `GET /api/v1/auth/providers`; production refuses it;
  - `EXPO_PUSH_URL` (default `https://exp.host/--/api/v2/push/send`): where
    native mobile push messages are posted (the Expo Push API, or a test
    receiver). It follows the delivery URL rules of
    `InternetOfDogs.Domain.Webhook.validate_url_field/3`, so it must be
    `https://` unless `ALLOW_INSECURE_DELIVERY_URLS` is on;
  - `EXPO_ACCESS_TOKEN` (optional): sent as `Authorization: Bearer <token>`
    to the Expo Push API, for projects with enhanced push security on;
  - `COMMUNITY_REPORTS_PER_HOUR` (default 10), `COMMUNITY_UPDATES_PER_HOUR`
    (60) and `COMMUNITY_FLAGS_PER_HOUR` (30): how much one visitor or owner
    can post to the public Lost & Found;
  - `TELEMETRY_UPLOADS_PER_MINUTE` (default 1200): how many uploads one
    collar token may send, and `AUTH_REQUESTS_PER_MINUTE` (300): how many
    sign-in requests one address, and account requests one owner, may send;
  - `CORS_ALLOWED_ORIGINS` (none by default): the comma-separated origins
    whose pages may read the API's responses
    (`InternetOfDogsWeb.Plugs.Cors`);
  - `TRUSTED_PROXY_COUNT`: how many reverse proxies append to
    `X-Forwarded-For` in front of the API
    (`InternetOfDogsWeb.ClientIp`). `1` by default in production, which
    needs a proxy for TLS, and `0` (ignore the header) elsewhere.

  Google and Apple are the only way to sign in, so production also
  requires at least one of them (see `check_production/1`).

  `from_lookup/1` is pure (it takes the variable lookup as a function), so
  every rule is unit-tested without touching the process environment.
  Variables set to an empty string count as unset.
  """

  alias InternetOfDogs.Domain.{Owner, Url, Validation, Vapid, Webhook}
  alias InternetOfDogs.OAuth.AppleSecret

  @insecure_development_secret "dev-only-insecure-secret-key-base-0123456789abcdef0123456789abcdef"
  @min_production_secret_length 32

  @enforce_keys [
    :port,
    :db_host,
    :db_port,
    :db_name,
    :db_user,
    :db_password,
    :db_pool_size,
    :secret_key_base,
    :app_env,
    :demo_mode,
    :cookie_secure,
    :vapid,
    :vapid_subject,
    :delivery_retry_base_ms,
    :delivery_max_attempts,
    :delivery_poll_ms,
    :allow_insecure_delivery_urls,
    :admin_emails,
    :public_base_url,
    :google_oauth,
    :apple_oauth,
    :google_oidc_base_url,
    :apple_oidc_base_url,
    :dev_auth_enabled,
    :expo_push_url,
    :expo_access_token,
    :community_rate_limits,
    :request_rate_limits,
    :cors_allowed_origins,
    :trusted_proxy_count
  ]
  defstruct @enforce_keys

  @default_expo_push_url "https://exp.host/--/api/v2/push/send"

  @google_endpoints %{
    authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    jwks_url: "https://www.googleapis.com/oauth2/v3/certs",
    issuer: "https://accounts.google.com"
  }

  @apple_endpoints %{
    authorize_url: "https://appleid.apple.com/auth/authorize",
    token_url: "https://appleid.apple.com/auth/token",
    jwks_url: "https://appleid.apple.com/auth/keys",
    issuer: "https://appleid.apple.com"
  }

  @apple_variables ["APPLE_CLIENT_ID", "APPLE_TEAM_ID", "APPLE_KEY_ID", "APPLE_PRIVATE_KEY"]

  @typedoc """
  Where the VAPID key pair comes from: both keys set (`{:configured, keypair}`),
  neither set outside production (`:ephemeral`, a random pair per start), or
  neither set in production (`:disabled`, Web Push off).
  """
  @type vapid :: {:configured, Vapid.keypair()} | :ephemeral | :disabled

  @typedoc "Sign in with Google: the OAuth web client credentials and the endpoints."
  @type google_oauth :: %{
          client_id: String.t(),
          client_secret: String.t(),
          authorize_url: String.t(),
          token_url: String.t(),
          jwks_url: String.t(),
          issuer: String.t()
        }

  @typedoc """
  Sign in with Apple: the Services ID (`client_id`), Team ID, key id, the
  key's 32-byte P-256 private scalar, and the endpoints.
  """
  @type apple_oauth :: %{
          client_id: String.t(),
          team_id: String.t(),
          key_id: String.t(),
          private_key: <<_::256>>,
          authorize_url: String.t(),
          token_url: String.t(),
          jwks_url: String.t(),
          issuer: String.t()
        }

  @typedoc "How often one client may write to the public Lost & Found, per hour."
  @type community_rate_limits :: %{
          create_report: pos_integer(),
          create_update: pos_integer(),
          flag_report: pos_integer()
        }

  @typedoc """
  How many requests one client may send per minute: uploads per collar
  (`telemetry`), and sign-in and account requests per address or owner
  (`auth`).
  """
  @type request_rate_limits :: %{telemetry: pos_integer(), auth: pos_integer()}

  @type t :: %__MODULE__{
          port: 1..65_535,
          db_host: String.t(),
          db_port: 1..65_535,
          db_name: String.t(),
          db_user: String.t(),
          db_password: String.t() | nil,
          db_pool_size: 1..1000,
          secret_key_base: String.t() | nil,
          app_env: String.t(),
          demo_mode: boolean(),
          cookie_secure: boolean(),
          vapid: vapid(),
          vapid_subject: String.t(),
          delivery_retry_base_ms: 50..60_000,
          delivery_max_attempts: 1..20,
          delivery_poll_ms: 50..60_000,
          allow_insecure_delivery_urls: boolean(),
          admin_emails: [String.t()],
          public_base_url: String.t() | nil,
          google_oauth: google_oauth() | nil,
          apple_oauth: apple_oauth() | nil,
          google_oidc_base_url: String.t() | nil,
          apple_oidc_base_url: String.t() | nil,
          dev_auth_enabled: boolean(),
          expo_push_url: String.t(),
          expo_access_token: String.t() | nil,
          community_rate_limits: community_rate_limits(),
          request_rate_limits: request_rate_limits(),
          cors_allowed_origins: [String.t()],
          trusted_proxy_count: 0..10
        }

  @type lookup :: (String.t() -> {:ok, String.t()} | :error)

  @doc """
  The `SECRET_KEY_BASE` shipped in `docker-compose.yml` for local development.
  Production refuses to start with it.
  """
  def insecure_development_secret, do: @insecure_development_secret

  @doc "The Expo Push API's send endpoint, the default `EXPO_PUSH_URL`."
  def default_expo_push_url, do: @default_expo_push_url

  @doc "Load configuration from the process environment."
  @spec load() :: {:ok, t()} | {:error, String.t()}
  def load do
    from_lookup(fn name ->
      case System.get_env(name) do
        nil -> :error
        value -> {:ok, value}
      end
    end)
  end

  @doc """
  Build configuration from an arbitrary variable lookup function. Variables
  set to an empty string are treated as unset.
  """
  @spec from_lookup(lookup()) :: {:ok, t()} | {:error, String.t()}
  def from_lookup(lookup) do
    lookup = fn name ->
      case lookup.(name) do
        {:ok, ""} -> :error
        other -> other
      end
    end

    string = fn name, default ->
      case lookup.(name) do
        {:ok, value} -> value
        :error -> default
      end
    end

    optional = fn name -> string.(name, nil) end
    app_env = string.("APP_ENV", "development")
    production = app_env == "production"

    with {:ok, port} <- int_var(lookup, "PORT", 8080, 1, 65_535),
         {:ok, db_port} <- int_var(lookup, "DB_PORT", 5432, 1, 65_535),
         {:ok, db_pool_size} <- int_var(lookup, "DB_POOL_SIZE", 10, 1, 1000),
         {:ok, demo_mode} <- bool_var(lookup, "DEMO_MODE", false),
         {:ok, cookie_secure} <- bool_var(lookup, "COOKIE_SECURE", production),
         {:ok, vapid} <-
           vapid_setting(lookup.("VAPID_PUBLIC_KEY"), lookup.("VAPID_PRIVATE_KEY"), production),
         {:ok, vapid_subject} <-
           Vapid.validate_subject(string.("VAPID_SUBJECT", Vapid.default_subject())),
         {:ok, delivery_retry_base_ms} <-
           int_var(lookup, "DELIVERY_RETRY_BASE_MS", 2000, 50, 60_000),
         {:ok, delivery_max_attempts} <- int_var(lookup, "DELIVERY_MAX_ATTEMPTS", 5, 1, 20),
         {:ok, delivery_poll_ms} <- int_var(lookup, "DELIVERY_POLL_MS", 1000, 50, 60_000),
         {:ok, allow_insecure_delivery_urls} <-
           bool_var(lookup, "ALLOW_INSECURE_DELIVERY_URLS", not production),
         {:ok, admin_emails} <- admin_emails(lookup.("ADMIN_EMAILS")),
         {:ok, public_base_url} <-
           public_base_url(lookup.("PUBLIC_BASE_URL"), port, production),
         {:ok, google_oidc_base_url} <- oidc_base_url(lookup, "GOOGLE_OIDC_BASE_URL"),
         {:ok, apple_oidc_base_url} <- oidc_base_url(lookup, "APPLE_OIDC_BASE_URL"),
         {:ok, google_oauth} <- google_oauth(lookup, google_oidc_base_url),
         {:ok, apple_oauth} <- apple_oauth(lookup, apple_oidc_base_url),
         {:ok, dev_auth_enabled} <- bool_var(lookup, "DEV_AUTH_ENABLED", false),
         {:ok, expo_push_url} <-
           expo_push_url(lookup.("EXPO_PUSH_URL"), allow_insecure_delivery_urls),
         {:ok, expo_access_token} <- expo_access_token(lookup),
         {:ok, reports_per_hour} <-
           int_var(lookup, "COMMUNITY_REPORTS_PER_HOUR", 10, 1, 1_000_000),
         {:ok, updates_per_hour} <-
           int_var(lookup, "COMMUNITY_UPDATES_PER_HOUR", 60, 1, 1_000_000),
         {:ok, flags_per_hour} <- int_var(lookup, "COMMUNITY_FLAGS_PER_HOUR", 30, 1, 1_000_000),
         {:ok, uploads_per_minute} <-
           int_var(lookup, "TELEMETRY_UPLOADS_PER_MINUTE", 1200, 1, 1_000_000),
         {:ok, auth_per_minute} <-
           int_var(lookup, "AUTH_REQUESTS_PER_MINUTE", 300, 1, 1_000_000),
         {:ok, cors_allowed_origins} <-
           cors_allowed_origins(lookup.("CORS_ALLOWED_ORIGINS")),
         {:ok, trusted_proxy_count} <-
           int_var(lookup, "TRUSTED_PROXY_COUNT", if(production, do: 1, else: 0), 0, 10) do
      {:ok,
       %__MODULE__{
         port: port,
         db_host: string.("DB_HOST", "localhost"),
         db_port: db_port,
         db_name: string.("DB_NAME", "internet_of_dogs"),
         db_user: string.("DB_USER", "internet_of_dogs"),
         db_password: optional.("DB_PASSWORD"),
         db_pool_size: db_pool_size,
         secret_key_base: optional.("SECRET_KEY_BASE"),
         app_env: app_env,
         demo_mode: demo_mode,
         cookie_secure: cookie_secure,
         vapid: vapid,
         vapid_subject: vapid_subject,
         delivery_retry_base_ms: delivery_retry_base_ms,
         delivery_max_attempts: delivery_max_attempts,
         delivery_poll_ms: delivery_poll_ms,
         allow_insecure_delivery_urls: allow_insecure_delivery_urls,
         admin_emails: admin_emails,
         public_base_url: public_base_url,
         google_oauth: google_oauth,
         apple_oauth: apple_oauth,
         google_oidc_base_url: google_oidc_base_url,
         apple_oidc_base_url: apple_oidc_base_url,
         dev_auth_enabled: dev_auth_enabled,
         expo_push_url: expo_push_url,
         expo_access_token: expo_access_token,
         community_rate_limits: %{
           create_report: reports_per_hour,
           create_update: updates_per_hour,
           flag_report: flags_per_hour
         },
         request_rate_limits: %{telemetry: uploads_per_minute, auth: auth_per_minute},
         cors_allowed_origins: cors_allowed_origins,
         trusted_proxy_count: trusted_proxy_count
       }}
    end
  end

  # Native mobile push (Expo) ------------------------------------------------------

  # `EXPO_PUSH_URL`, trimmed, under the rules the delivery worker checks
  # again before every attempt: refusing it here beats dead lettering every
  # mobile push delivery.
  defp expo_push_url(:error, _allow_insecure), do: {:ok, @default_expo_push_url}

  defp expo_push_url({:ok, raw}, allow_insecure) do
    case Webhook.validate_url_field(Validation.trim(raw), "EXPO_PUSH_URL", allow_insecure) do
      {:ok, url} -> {:ok, url}
      {:error, message} -> {:error, message <> ", got: " <> raw}
    end
  end

  # `EXPO_ACCESS_TOKEN`, trimmed; blank counts as unset. It becomes a header
  # value, so only visible ASCII is accepted, and errors never echo it.
  defp expo_access_token(lookup) do
    case credential(lookup, "EXPO_ACCESS_TOKEN") do
      nil ->
        {:ok, nil}

      token ->
        if Regex.match?(~r/\A[\x21-\x7E]+\z/, token),
          do: {:ok, token},
          else:
            {:error,
             "EXPO_ACCESS_TOKEN must be printable ASCII without whitespace or control characters"}
    end
  end

  # Sign in with Google and Apple ------------------------------------------------

  # `PUBLIC_BASE_URL`, without trailing slashes. Unset, it is the local
  # listener outside production and `nil` in production (where
  # `check_production/1` requires an https:// one).
  defp public_base_url(:error, port, false), do: {:ok, "http://localhost:#{port}"}
  defp public_base_url(:error, _port, true), do: {:ok, nil}

  defp public_base_url({:ok, raw}, _port, _production) do
    case base_url(raw) do
      {:ok, url} ->
        {:ok, url}

      :error ->
        {:error,
         "PUBLIC_BASE_URL must be an absolute http:// or https:// URL without a path, " <>
           "query, fragment or credentials, got: " <> raw}
    end
  end

  # A development/test override of a provider's endpoints: an absolute
  # http(s) URL without query, fragment or credentials (a path is allowed:
  # one fake provider serves both at /google and /apple).
  defp oidc_base_url(lookup, name) do
    case lookup.(name) do
      :error ->
        {:ok, nil}

      {:ok, raw} ->
        case base_url(raw, allow_path: true) do
          {:ok, url} ->
            {:ok, url}

          :error ->
            {:error,
             name <>
               " must be an absolute http:// or https:// URL without query, fragment or " <>
               "credentials, got: " <> raw}
        end
    end
  end

  # An absolute http(s) URL with a host and nothing but (optionally) a path,
  # with trailing slashes removed.
  defp base_url(raw, opts \\ []) do
    url = raw |> Validation.trim() |> String.trim_trailing("/")

    case Url.parse(url) do
      {:ok, %{scheme: scheme, host: host, userinfo: nil, query: nil, fragment: nil, path: path}}
      when scheme in ["http", "https"] and is_binary(host) and host != "" ->
        # The scheme as written, lowercase: the production https:// check
        # compares the stored string.
        if String.starts_with?(url, ["http://", "https://"]) and
             (path == "" or Keyword.get(opts, :allow_path, false)),
           do: {:ok, url},
           else: :error

      _ ->
        :error
    end
  end

  defp endpoints(defaults, nil), do: defaults

  defp endpoints(_defaults, base) do
    %{
      authorize_url: base <> "/authorize",
      token_url: base <> "/token",
      jwks_url: base <> "/jwks",
      issuer: base
    }
  end

  # Both Google credentials, or neither: one without the other is an error.
  defp google_oauth(lookup, base) do
    case {credential(lookup, "GOOGLE_CLIENT_ID"), credential(lookup, "GOOGLE_CLIENT_SECRET")} do
      {nil, nil} ->
        {:ok, nil}

      {_client_id, nil} ->
        {:error, "GOOGLE_CLIENT_SECRET must be set together with GOOGLE_CLIENT_ID"}

      {nil, _client_secret} ->
        {:error, "GOOGLE_CLIENT_ID must be set together with GOOGLE_CLIENT_SECRET"}

      {client_id, client_secret} ->
        {:ok,
         Map.merge(endpoints(@google_endpoints, base), %{
           client_id: client_id,
           client_secret: client_secret
         })}
    end
  end

  # All four Apple variables, or none: the error names the first missing one.
  defp apple_oauth(lookup, base) do
    values = Map.new(@apple_variables, &{&1, credential(lookup, &1)})

    case Enum.filter(@apple_variables, &is_nil(values[&1])) do
      [] ->
        apple_oauth_settings(values, base)

      @apple_variables ->
        {:ok, nil}

      [missing | _] ->
        {:error,
         missing <>
           " must be set together with " <>
           Enum.join(@apple_variables -- [missing], ", ") <>
           " (Sign in with Apple needs all four)"}
    end
  end

  defp apple_oauth_settings(values, base) do
    case AppleSecret.decode_private_key(values["APPLE_PRIVATE_KEY"]) do
      {:ok, private_key} ->
        {:ok,
         Map.merge(endpoints(@apple_endpoints, base), %{
           client_id: values["APPLE_CLIENT_ID"],
           team_id: values["APPLE_TEAM_ID"],
           key_id: values["APPLE_KEY_ID"],
           private_key: private_key
         })}

      :error ->
        {:error,
         "APPLE_PRIVATE_KEY must be a P-256 private key in PEM format (the .p8 file; " <>
           "newlines may be written as \\n, or the whole PEM base64-encoded)"}
    end
  end

  # A credential, trimmed; blank counts as unset.
  defp credential(lookup, name) do
    case lookup.(name) do
      {:ok, raw} ->
        case Validation.trim(raw) do
          "" -> nil
          value -> value
        end

      :error ->
        nil
    end
  end

  # `ADMIN_EMAILS`: a comma-separated list of the platform admin accounts.
  # Entries are trimmed and empty ones skipped (so `", "` means no admins);
  # each must be a valid email, which is normalised like account emails are
  # (`Owner.validate_email/1`), and duplicates are dropped, keeping the first.
  defp admin_emails(:error), do: {:ok, []}

  defp admin_emails({:ok, raw}) do
    comma_separated(raw, fn entry ->
      with {:error, _} <- Owner.validate_email(entry),
           do: {:error, "ADMIN_EMAILS contains an invalid email: " <> entry}
    end)
  end

  # `CORS_ALLOWED_ORIGINS`: a comma-separated list of web origins, empty by
  # default. Each is stored exactly as browsers write it in `Origin`, which is
  # what `InternetOfDogsWeb.Plugs.Cors` compares it with.
  defp cors_allowed_origins(:error), do: {:ok, []}

  defp cors_allowed_origins({:ok, raw}) do
    comma_separated(raw, fn entry ->
      with :error <- web_origin(entry),
           do:
             {:error,
              "CORS_ALLOWED_ORIGINS must list http:// or https:// origins " <>
                "(scheme://host[:port], without a path or wildcard), got: " <> entry}
    end)
  end

  # `scheme://host[:port]`, with the host in lowercase and without the
  # scheme's default port. A wildcard or a host that is not ASCII is an error:
  # no browser ever sends one, so it would silently match nothing.
  defp web_origin(entry) do
    with {:ok, url} <- base_url(entry),
         {:ok, %{scheme: scheme, host: host, port: port}} <- Url.parse(url),
         true <- Regex.match?(~r/\A([A-Za-z0-9._-]+|[0-9A-Fa-f:.]+)\z/, host),
         true <- port == nil or port in 1..65_535 do
      host = String.downcase(host, :ascii)
      host = if String.contains?(host, ":"), do: "[" <> host <> "]", else: host
      default_port = if scheme == "https", do: 443, else: 80

      if port in [nil, default_port],
        do: {:ok, scheme <> "://" <> host},
        else: {:ok, "#{scheme}://#{host}:#{port}"}
    else
      _ -> :error
    end
  end

  # The entries of a comma-separated list, trimmed, without blanks and
  # duplicates (the first one stays), each parsed by `parse`; or the first
  # error.
  defp comma_separated(raw, parse) do
    raw
    |> String.split(",")
    |> Enum.map(&Validation.trim/1)
    |> Enum.reject(&(&1 == ""))
    |> Enum.reduce_while({:ok, []}, fn entry, {:ok, values} ->
      case parse.(entry) do
        {:ok, value} -> {:cont, {:ok, [value | values]}}
        {:error, _} = error -> {:halt, error}
      end
    end)
    |> case do
      {:ok, values} -> {:ok, values |> Enum.reverse() |> Enum.uniq()}
      error -> error
    end
  end

  # Both VAPID keys, or neither: one without the other is an error.
  defp vapid_setting({:ok, public_key}, {:ok, private_key}, _production) do
    with {:ok, keypair} <- Vapid.from_env(public_key, private_key) do
      {:ok, {:configured, keypair}}
    end
  end

  defp vapid_setting({:ok, _}, :error, _production),
    do: {:error, "VAPID_PRIVATE_KEY must be set together with VAPID_PUBLIC_KEY"}

  defp vapid_setting(:error, {:ok, _}, _production),
    do: {:error, "VAPID_PUBLIC_KEY must be set together with VAPID_PRIVATE_KEY"}

  defp vapid_setting(:error, :error, true), do: {:ok, :disabled}
  defp vapid_setting(:error, :error, false), do: {:ok, :ephemeral}

  @doc """
  Refuse to run in production, in this order, with a missing, short, or
  development `SECRET_KEY_BASE`, with `DEMO_MODE=true` or
  `DEV_AUTH_ENABLED=true`, with an OIDC endpoint override
  (`GOOGLE_OIDC_BASE_URL`, `APPLE_OIDC_BASE_URL`), with neither Google nor
  Apple sign-in configured (they are the only way to sign in, so nobody
  could), or without an `https://` `PUBLIC_BASE_URL` (the origin of the
  OAuth redirect URIs). The key seeds the community map's location
  fuzzing, so a guessable key would let anyone undo it. Other environments
  always pass.
  """
  @spec check_production(t()) :: :ok | {:error, String.t()}
  def check_production(%__MODULE__{app_env: "production"} = config) do
    with :ok <- check_production_secret(config) do
      cond do
        config.demo_mode ->
          {:error, "DEMO_MODE must not be enabled when APP_ENV=production"}

        config.dev_auth_enabled ->
          {:error, "DEV_AUTH_ENABLED must not be enabled when APP_ENV=production"}

        config.google_oidc_base_url != nil ->
          {:error, "GOOGLE_OIDC_BASE_URL must not be set when APP_ENV=production"}

        config.apple_oidc_base_url != nil ->
          {:error, "APPLE_OIDC_BASE_URL must not be set when APP_ENV=production"}

        config.google_oauth == nil and config.apple_oauth == nil ->
          {:error,
           "At least one OAuth provider (Google or Apple) must be configured " <>
             "when APP_ENV=production"}

        not https?(config.public_base_url) ->
          {:error, "PUBLIC_BASE_URL must be set to an https:// URL when APP_ENV=production"}

        true ->
          :ok
      end
    end
  end

  def check_production(%__MODULE__{}), do: :ok

  defp https?("https://" <> _), do: true
  defp https?(_url), do: false

  defp check_production_secret(%__MODULE__{app_env: "production", secret_key_base: nil}),
    do: {:error, "SECRET_KEY_BASE must be set when APP_ENV=production"}

  defp check_production_secret(%__MODULE__{
         app_env: "production",
         secret_key_base: @insecure_development_secret
       }),
       do:
         {:error,
          "SECRET_KEY_BASE is the insecure development default; set a long random value when APP_ENV=production"}

  defp check_production_secret(%__MODULE__{app_env: "production", secret_key_base: key}) do
    if String.length(key) < @min_production_secret_length,
      do:
        {:error,
         "SECRET_KEY_BASE must be at least #{@min_production_secret_length} characters long when APP_ENV=production"},
      else: :ok
  end

  defp check_production_secret(_config), do: :ok

  # `true`/`1` and `false`/`0` (case-insensitive); anything else is an error.
  defp bool_var(lookup, name, default) do
    case lookup.(name) do
      :error ->
        {:ok, default}

      {:ok, raw} ->
        case raw |> Validation.trim() |> :string.lowercase() do
          value when value in ["true", "1"] -> {:ok, true}
          value when value in ["false", "0"] -> {:ok, false}
          _ -> {:error, "#{name} must be true, false, 1 or 0, got: #{raw}"}
        end
    end
  end

  defp int_var(lookup, name, default, min, max) do
    case lookup.(name) do
      :error ->
        {:ok, default}

      {:ok, raw} ->
        case Validation.parse_int(raw) do
          {:ok, value} when value >= min and value <= max ->
            {:ok, value}

          _ ->
            {:error, "#{name} must be an integer between #{min} and #{max}, got: #{raw}"}
        end
    end
  end
end
