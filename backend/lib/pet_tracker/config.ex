defmodule PetTracker.Config do
  @moduledoc """
  Runtime configuration read from environment variables, with the same
  variables, defaults, bounds, error messages and production guards as the
  original Gleam backend, plus `ADMIN_EMAILS` (the platform admin
  accounts, see `PetTracker.AdminBootstrap`).

  `from_lookup/1` is pure (it takes the variable lookup as a function), so
  every rule is unit-tested without touching the process environment.
  Variables set to an empty string count as unset.
  """

  alias PetTracker.Domain.{Owner, Validation, Vapid}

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
    :admin_emails
  ]
  defstruct @enforce_keys

  @typedoc """
  Where the VAPID key pair comes from: both keys set (`{:configured, keypair}`),
  neither set outside production (`:ephemeral`, a random pair per start), or
  neither set in production (`:disabled`, Web Push off).
  """
  @type vapid :: {:configured, Vapid.keypair()} | :ephemeral | :disabled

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
          admin_emails: [String.t()]
        }

  @type lookup :: (String.t() -> {:ok, String.t()} | :error)

  @doc """
  The `SECRET_KEY_BASE` shipped in `docker-compose.yml` for local development.
  Production refuses to start with it.
  """
  def insecure_development_secret, do: @insecure_development_secret

  @doc "Shortest `SECRET_KEY_BASE` accepted in production."
  def min_production_secret_length, do: @min_production_secret_length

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
         {:ok, admin_emails} <- admin_emails(lookup.("ADMIN_EMAILS")) do
      {:ok,
       %__MODULE__{
         port: port,
         db_host: string.("DB_HOST", "localhost"),
         db_port: db_port,
         db_name: string.("DB_NAME", "pet_tracker"),
         db_user: string.("DB_USER", "pet_tracker"),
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
         admin_emails: admin_emails
       }}
    end
  end

  # `ADMIN_EMAILS`: a comma-separated list of the platform admin accounts.
  # Entries are trimmed and empty ones skipped (so `", "` means no admins);
  # each must be a valid email, which is normalised like registration does
  # (`Owner.validate_email/1`), and duplicates are dropped, keeping the first.
  defp admin_emails(:error), do: {:ok, []}

  defp admin_emails({:ok, raw}) do
    raw
    |> String.split(",")
    |> Enum.map(&Validation.trim/1)
    |> Enum.reject(&(&1 == ""))
    |> Enum.reduce_while({:ok, []}, fn entry, {:ok, emails} ->
      case Owner.validate_email(entry) do
        {:ok, email} -> {:cont, {:ok, [email | emails]}}
        {:error, _} -> {:halt, {:error, "ADMIN_EMAILS contains an invalid email: " <> entry}}
      end
    end)
    |> case do
      {:ok, emails} -> {:ok, emails |> Enum.reverse() |> Enum.uniq()}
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
  Refuse to run in production with a missing, short, or development
  `SECRET_KEY_BASE`, or with `DEMO_MODE=true`. The key seeds the community
  map's location fuzzing, so a guessable key would let anyone undo it. Other
  environments always pass.
  """
  @spec check_production(t()) :: :ok | {:error, String.t()}
  def check_production(%__MODULE__{} = config) do
    with :ok <- check_production_secret(config) do
      if config.app_env == "production" and config.demo_mode,
        do: {:error, "DEMO_MODE must not be enabled when APP_ENV=production"},
        else: :ok
    end
  end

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
