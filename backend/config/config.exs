import Config

# Runtime settings (port, database, secrets) come from environment variables
# read by `InternetOfDogs.Config` at startup, exactly like the original Gleam
# backend, so there is no `runtime.exs`. These are only the framework wiring.

config :internet_of_dogs, InternetOfDogsWeb.Endpoint,
  adapter: Bandit.PhoenixAdapter,
  render_errors: [formats: [json: InternetOfDogsWeb.ErrorJSON], layout: false],
  pubsub_server: InternetOfDogs.PubSub,
  server: true

config :internet_of_dogs, ecto_repos: [InternetOfDogs.Repo]

config :phoenix, :json_library, Jason
# Requests are logged by `InternetOfDogsWeb.Plugs.RequestLog` in the Gleam
# backend's format.
config :phoenix, :logger, false

config :logger, :default_formatter, format: "$time [$level] $message\n"
config :logger, level: :info

import_config "#{config_env()}.exs"
