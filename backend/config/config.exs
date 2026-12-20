import Config

# Runtime settings (port, database, secrets) come from environment variables
# read by `PetTracker.Config` at startup, exactly like the original Gleam
# backend, so there is no `runtime.exs`. These are only the framework wiring.

config :pet_tracker, PetTrackerWeb.Endpoint,
  adapter: Bandit.PhoenixAdapter,
  render_errors: [formats: [json: PetTrackerWeb.ErrorJSON], layout: false],
  pubsub_server: PetTracker.PubSub,
  server: true

config :pet_tracker, ecto_repos: [PetTracker.Repo]

config :phoenix, :json_library, Jason
# Requests are logged by `PetTrackerWeb.Plugs.RequestLog` in the Gleam
# backend's format.
config :phoenix, :logger, false

config :logger, :default_formatter, format: "$time [$level] $message\n"
config :logger, level: :info

import_config "#{config_env()}.exs"
