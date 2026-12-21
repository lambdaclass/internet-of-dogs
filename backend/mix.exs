defmodule InternetOfDogs.MixProject do
  use Mix.Project

  def project do
    [
      app: :internet_of_dogs,
      version: "0.1.0",
      elixir: "~> 1.18",
      elixirc_paths: elixirc_paths(Mix.env()),
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      releases: [
        internet_of_dogs: [include_executables_for: [:unix]]
      ]
    ]
  end

  def application do
    [
      mod: {InternetOfDogs.Application, []},
      # `:inets` (httpc), `:ssl` and `:public_key` (the OS CA store) send
      # alert deliveries; bundled into the release with no third-party
      # HTTP or crypto dependency.
      extra_applications: [:logger, :crypto, :inets, :ssl, :public_key]
    ]
  end

  defp elixirc_paths(:test), do: ["lib", "test/support"]
  defp elixirc_paths(_), do: ["lib"]

  # Pure JSON API + static PWA + raw WebSockets: no LiveView, no asset
  # pipeline, no Node.
  defp deps do
    [
      {:phoenix, "~> 1.8"},
      {:bandit, "~> 1.6"},
      {:ecto_sql, "~> 3.12"},
      {:postgrex, "~> 0.20"},
      {:phoenix_pubsub, "~> 2.1"},
      {:websock_adapter, "~> 0.5"},
      {:jason, "~> 1.4"}
    ]
  end
end
