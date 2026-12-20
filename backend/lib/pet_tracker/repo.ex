defmodule PetTracker.Repo do
  @moduledoc """
  The PostgreSQL connection pool (Ecto + Postgrex). There are no Ecto schemas
  or Ecto migrations: queries are explicit, parameterised SQL shared with the
  Gleam backend, and the schema is managed by `PetTracker.DB.Migrations`.
  Connection settings come from `PetTracker.Config` at startup.
  """

  use Ecto.Repo, otp_app: :pet_tracker, adapter: Ecto.Adapters.Postgres

  @doc "The repo options for a loaded configuration."
  @spec options(PetTracker.Config.t()) :: keyword()
  def options(%PetTracker.Config{} = config) do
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
