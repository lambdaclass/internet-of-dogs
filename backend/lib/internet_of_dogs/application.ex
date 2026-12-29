defmodule InternetOfDogs.Application do
  @moduledoc """
  Loads configuration, starts the PostgreSQL pool, applies pending migrations,
  promotes the `ADMIN_EMAILS` accounts to platform admins
  (`InternetOfDogs.AdminBootstrap`, only when the list is not empty) and only
  then starts PubSub, the JWK Set cache of Google and Apple sign-in
  (`InternetOfDogs.OAuth.JwksCache`), the rate limiter of uploads, sign-in and
  public writes (`InternetOfDogs.RateLimiter`), the alert delivery worker and
  the HTTP endpoint, in that order.

  Invalid configuration (or a production check failing) prints
  `Invalid configuration: <reason>` and halts with status 1.

  The VAPID key pair is resolved once here (configured, random per start, or
  none) and shared by the request context (`GET
  /api/v1/push/vapid-public-key`) and the delivery worker, so browsers always
  subscribe with the key messages are signed with.

  `:one_for_one`: a PubSub restart does not drop HTTP connections, and a
  delivery worker restart loses nothing either: the outbox lives in the
  database, and leased deliveries become due again when their lease runs
  out.

  With `config :internet_of_dogs, start_database: false` (the test environment) the
  pool, the migrations, the delivery worker and the HTTP listener are
  skipped, so `mix test` needs no database.
  """

  use Application

  require Logger

  alias InternetOfDogs.{Config, Context, DeliveryWorker}
  alias InternetOfDogs.Domain.Vapid

  @impl true
  def start(_type, _args) do
    start_database = Application.get_env(:internet_of_dogs, :start_database, true)
    config = load_config(start_database)

    vapid = resolve_vapid(config.vapid)
    Context.put(Context.new(config, secret_key_base(config), vapid))

    # IPv4 on PORT. No response compression, so Bandit does not add
    # `vary: accept-encoding` to responses either.
    Application.put_env(
      :internet_of_dogs,
      InternetOfDogsWeb.Endpoint,
      Keyword.merge(Application.get_env(:internet_of_dogs, InternetOfDogsWeb.Endpoint, []),
        http: [ip: {0, 0, 0, 0}, port: config.port, http_options: [compress: false]]
      )
    )

    database =
      if start_database,
        do: [
          {InternetOfDogs.Repo, InternetOfDogs.Repo.options(config)},
          InternetOfDogs.DB.Migrator
        ],
        else: []

    # After the migrations (which add owners.role), before the endpoint.
    admin_bootstrap =
      if start_database and config.admin_emails != [],
        do: [{InternetOfDogs.AdminBootstrap, emails: config.admin_emails}],
        else: []

    # The worker polls the database, so it only runs with one.
    delivery_worker =
      if start_database,
        do: [{InternetOfDogs.DeliveryWorker, settings: DeliveryWorker.settings(config, vapid)}],
        else: []

    # The JWK Set cache of Google and Apple sign-in and the rate limiter
    # need no database, so they run in every environment (unit tests start
    # their own instances too).
    children =
      database ++
        admin_bootstrap ++
        [
          {Phoenix.PubSub, name: InternetOfDogs.PubSub},
          InternetOfDogs.OAuth.JwksCache,
          InternetOfDogs.RateLimiter
        ] ++
        delivery_worker ++
        [InternetOfDogsWeb.Endpoint]

    Supervisor.start_link(children, strategy: :one_for_one, name: InternetOfDogs.Supervisor)
  end

  @impl true
  def config_change(changed, _new, removed) do
    InternetOfDogsWeb.Endpoint.config_change(changed, removed)
    :ok
  end

  # Tests never read the process environment: they get the defaults.
  defp load_config(false) do
    {:ok, config} = Config.from_lookup(fn _ -> :error end)
    config
  end

  defp load_config(true) do
    with {:ok, config} <- Config.load(),
         :ok <- Config.check_production(config) do
      config
    else
      {:error, message} ->
        IO.puts(:stderr, "Invalid configuration: " <> message)
        System.halt(1)
    end
  end

  defp secret_key_base(%Config{secret_key_base: key}) when is_binary(key), do: key

  defp secret_key_base(_config) do
    Logger.warning(
      "SECRET_KEY_BASE is not set; using a random key (community map positions will change " <>
        "on every restart)"
    )

    48 |> :crypto.strong_rand_bytes() |> Base.url_encode64(padding: false)
  end

  # The VAPID key pair Web Push messages are signed with, if any.
  defp resolve_vapid({:configured, keypair}), do: keypair

  defp resolve_vapid(:ephemeral) do
    Logger.warning(
      "VAPID_PUBLIC_KEY and VAPID_PRIVATE_KEY are not set; using a random VAPID key pair " <>
        "(browsers must subscribe to Web Push again after every restart)"
    )

    Vapid.generate()
  end

  defp resolve_vapid(:disabled) do
    Logger.warning(
      "VAPID_PUBLIC_KEY and VAPID_PRIVATE_KEY are not set; Web Push alert delivery is " <>
        "disabled (webhooks still work)"
    )

    nil
  end
end
