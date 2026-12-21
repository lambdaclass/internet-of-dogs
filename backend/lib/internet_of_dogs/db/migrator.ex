defmodule InternetOfDogs.DB.Migrator do
  @moduledoc """
  Applies pending migrations while the supervision tree starts. It sits
  between `InternetOfDogs.Repo` and the HTTP endpoint, and `start_link/1` only
  returns (`:ignore`) once the schema is up to date, so `/health` never
  reports healthy and no request is served before that.

  The pool connects asynchronously, so a run that finds no connection is
  retried up to 30 times, one second apart. Any other failure, or running
  out of attempts, prints the error and halts the VM with status 1, like the
  Gleam backend.
  """

  require Logger

  alias InternetOfDogs.DB.Migrations

  @attempts 30
  @retry_ms 1000

  @spec child_spec(keyword()) :: Supervisor.child_spec()
  def child_spec(opts) do
    %{id: __MODULE__, start: {__MODULE__, :start_link, [opts]}, restart: :temporary}
  end

  @spec start_link(keyword()) :: :ignore
  def start_link(opts) do
    repo = Keyword.get(opts, :repo, InternetOfDogs.Repo)
    directory = Keyword.get(opts, :directory, Migrations.default_directory())

    case run(repo, directory, 1) do
      {:ok, %{applied: applied, already_applied: already_applied}} ->
        Enum.each(applied, &Logger.info("Applied migration " <> &1))

        Logger.info(
          "Database schema is up to date: #{length(applied)} migration(s) applied now, " <>
            "#{already_applied} already applied"
        )

        :ignore

      {:error, error} ->
        IO.puts(:stderr, "Database migration failed: " <> Migrations.describe_error(error))
        System.halt(1)
    end
  end

  defp run(repo, directory, attempt) do
    case attempt_run(repo, directory) do
      {:error, {:database_error, %DBConnection.ConnectionError{}}} when attempt < @attempts ->
        Logger.warning(
          "Database unavailable, retrying migrations in 1 s (attempt #{attempt} of #{@attempts})"
        )

        Process.sleep(@retry_ms)
        run(repo, directory, attempt + 1)

      result ->
        result
    end
  end

  # No connection at all makes the transaction raise; a connection lost while
  # taking the lock comes back as an error. Both are "unavailable".
  defp attempt_run(repo, directory) do
    Migrations.run(repo, directory)
  rescue
    error in DBConnection.ConnectionError -> {:error, {:database_error, error}}
  end
end
