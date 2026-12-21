import Config

# Unit tests run without PostgreSQL: no Repo, no migrations, no listener.
config :internet_of_dogs, start_database: false

config :internet_of_dogs, InternetOfDogsWeb.Endpoint, server: false

config :logger, level: :error
