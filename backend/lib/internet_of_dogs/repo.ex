defmodule InternetOfDogs.Repo do
  @moduledoc """
  The PostgreSQL connection pool (Ecto + Postgrex). There are no Ecto schemas
  or Ecto migrations: queries are explicit, parameterised SQL (the
  `InternetOfDogs.DB.*` modules), and the schema is managed by
  `InternetOfDogs.DB.Migrations`. Connection settings come from
  `InternetOfDogs.Config` at startup.
  """

  use Ecto.Repo, otp_app: :internet_of_dogs, adapter: Ecto.Adapters.Postgres

  @doc "The repo options for a loaded configuration."
  @spec options(InternetOfDogs.Config.t()) :: keyword()
  def options(%InternetOfDogs.Config{} = config) do
    [
      hostname: config.db_host,
      port: config.db_port,
      database: config.db_name,
      username: config.db_user,
      password: config.db_password,
      pool_size: config.db_pool_size
    ]
  end
end
