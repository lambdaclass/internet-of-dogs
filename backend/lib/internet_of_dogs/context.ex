defmodule InternetOfDogs.Context do
  @moduledoc """
  Request-independent settings resolved once at startup, stored in
  `:persistent_term` so handlers read them without copying.
  """

  alias InternetOfDogs.Config
  alias InternetOfDogs.Domain.Vapid

  @key {__MODULE__, :context}

  @enforce_keys [
    :static_dir,
    :secret_key_base,
    :app_env,
    :demo_mode,
    :cookie_secure,
    :vapid,
    :vapid_public_key,
    :allow_insecure_delivery_urls,
    :delivery_max_attempts,
    :admin_emails,
    :public_base_url,
    :google_oauth,
    :apple_oauth,
    :dev_auth_enabled,
    :community_rate_limits,
    :request_rate_limits,
    :cors_allowed_origins,
    :trusted_proxy_count
  ]
  defstruct @enforce_keys

  @typedoc """
  `static_dir` is the absolute path of `priv/static`; `secret_key_base` keys
  the community map's location fuzzing; `app_env` is `APP_ENV`
  (`development` by default), so development-only routes can refuse
  production on their own too; `vapid` is the VAPID key pair Web
  Push messages are signed with (resolved once at startup, so the key
  browsers subscribe with is the key the delivery worker signs with) and
  `vapid_public_key` its unpadded base64url public key, both `nil` when Web
  Push is disabled; `delivery_max_attempts` is given to every enqueued alert
  delivery; `admin_emails` holds the normalised `ADMIN_EMAILS`, the accounts
  a first Google or Apple sign-in (or a development session) creates as
  platform admins. `public_base_url` is the origin OAuth `redirect_uri`s are built
  on; `google_oauth` and `apple_oauth` are the configured sign-in
  providers (`nil` when off); `dev_auth_enabled` mirrors
  `DEV_AUTH_ENABLED`. `community_rate_limits` are the hourly limits of
  public Lost & Found writes, `request_rate_limits` the per-minute limits of
  collar uploads and of the sign-in and account routes, and
  `trusted_proxy_count` how many reverse proxies stand in front of the API.
  `cors_allowed_origins` are the web origins whose pages may read responses.
  """
  @type t :: %__MODULE__{
          static_dir: String.t(),
          secret_key_base: String.t(),
          app_env: String.t(),
          demo_mode: boolean(),
          cookie_secure: boolean(),
          vapid: Vapid.keypair() | nil,
          vapid_public_key: String.t() | nil,
          allow_insecure_delivery_urls: boolean(),
          delivery_max_attempts: pos_integer(),
          admin_emails: MapSet.t(String.t()),
          public_base_url: String.t() | nil,
          google_oauth: Config.google_oauth() | nil,
          apple_oauth: Config.apple_oauth() | nil,
          dev_auth_enabled: boolean(),
          community_rate_limits: Config.community_rate_limits(),
          request_rate_limits: Config.request_rate_limits(),
          cors_allowed_origins: [String.t()],
          trusted_proxy_count: non_neg_integer()
        }

  @spec new(Config.t(), String.t(), Vapid.keypair() | nil) :: t()
  def new(%Config{} = config, secret_key_base, vapid) do
    %__MODULE__{
      static_dir: Application.app_dir(:internet_of_dogs, "priv/static"),
      secret_key_base: secret_key_base,
      app_env: config.app_env,
      demo_mode: config.demo_mode,
      cookie_secure: config.cookie_secure,
      vapid: vapid,
      vapid_public_key: vapid && Vapid.public_key_base64url(vapid),
      allow_insecure_delivery_urls: config.allow_insecure_delivery_urls,
      delivery_max_attempts: config.delivery_max_attempts,
      admin_emails: MapSet.new(config.admin_emails),
      public_base_url: config.public_base_url,
      google_oauth: config.google_oauth,
      apple_oauth: config.apple_oauth,
      dev_auth_enabled: config.dev_auth_enabled,
      community_rate_limits: config.community_rate_limits,
      request_rate_limits: config.request_rate_limits,
      cors_allowed_origins: config.cors_allowed_origins,
      trusted_proxy_count: config.trusted_proxy_count
    }
  end

  @spec put(t()) :: :ok
  def put(%__MODULE__{} = context), do: :persistent_term.put(@key, context)

  @spec get() :: t()
  def get, do: :persistent_term.get(@key)

  @doc """
  Whether a normalised email is listed in `ADMIN_EMAILS` (of the stored
  context, or of `context`).
  """
  @spec admin_email?(String.t()) :: boolean()
  def admin_email?(email), do: admin_email?(get(), email)

  @spec admin_email?(t(), String.t()) :: boolean()
  def admin_email?(%__MODULE__{admin_emails: admin_emails}, email),
    do: MapSet.member?(admin_emails, email)
end
