defmodule PetTracker.Application do
  @moduledoc """
  Loads configuration, starts the PostgreSQL pool, applies pending migrations
  and only then starts PubSub and the HTTP endpoint, in the same order as the
  Gleam backend's `main`.

  Invalid configuration (or a production check failing) prints
  `Invalid configuration: <reason>` and halts with status 1.

  With `config :pet_tracker, start_database: false` (the test environment) the
  pool, the migrations and the HTTP listener are skipped, so `mix test` needs
  no database, like `gleam test`.
  """

  use Application

  require Logger

  alias PetTracker.{Config, Context}
  alias PetTracker.Domain.Vapid

  @impl true
  def start(_type, _args) do
    start_database = Application.get_env(:pet_tracker, :start_database, true)
    config = load_config(start_database)

    Context.put(Context.new(config, secret_key_base(config), vapid_public_key(config.vapid)))

    # IPv4 on PORT, like the Gleam backend. No response compression: wisp
    # never compresses (nor sends `vary: accept-encoding`).
    Application.put_env(
      :pet_tracker,
      PetTrackerWeb.Endpoint,
      Keyword.merge(Application.get_env(:pet_tracker, PetTrackerWeb.Endpoint, []),
        http: [ip: {0, 0, 0, 0}, port: config.port, http_options: [compress: false]]
      )
    )

    database =
      if start_database,
        do: [{PetTracker.Repo, PetTracker.Repo.options(config)}, PetTracker.DB.Migrator],
        else: []

    children =
      database ++
        [
          {Phoenix.PubSub, name: PetTracker.PubSub},
          PetTrackerWeb.Endpoint
        ]

    Supervisor.start_link(children, strategy: :one_for_one, name: PetTracker.Supervisor)
  end

  @impl true
  def config_change(changed, _new, removed) do
    PetTrackerWeb.Endpoint.config_change(changed, removed)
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

  defp vapid_public_key({:configured, keypair}), do: Vapid.public_key_base64url(keypair)

  defp vapid_public_key(:ephemeral) do
    Logger.warning(
      "VAPID_PUBLIC_KEY and VAPID_PRIVATE_KEY are not set; using a random VAPID key pair " <>
        "(browsers must subscribe to Web Push again after every restart)"
    )

    Vapid.public_key_base64url(Vapid.generate())
  end

  defp vapid_public_key(:disabled) do
    Logger.warning(
      "VAPID_PUBLIC_KEY and VAPID_PRIVATE_KEY are not set; Web Push alert delivery is " <>
        "disabled (webhooks still work)"
    )

    nil
  end
end
