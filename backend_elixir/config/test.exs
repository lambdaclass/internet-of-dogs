import Config

# Unit tests run without PostgreSQL: no Repo, no migrations, no listener.
config :pet_tracker, start_database: false

config :pet_tracker, PetTrackerWeb.Endpoint, server: false

config :logger, level: :error
