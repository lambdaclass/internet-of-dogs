defmodule PetTracker.DB do
  @moduledoc """
  Helpers shared by the query modules in `PetTracker.DB.*`.

  All queries are parameterised SQL, identical to the Gleam backend's. UUIDs
  are sent as 16-byte binaries (`uuid_param/1`) and read back with an
  explicit `::text` cast; timestamps cross the boundary as
  `PetTracker.Domain.Time` nanosecond integers.
  """

  alias PetTracker.Domain.Time
  alias PetTracker.Repo

  @type error :: :not_found | :conflict | {:query_failed, Exception.t()}

  @doc "Run a query, mapping failures to `{:query_failed, exception}`."
  @spec query(String.t(), list()) :: {:ok, Postgrex.Result.t()} | {:error, error()}
  def query(sql, params) do
    case Ecto.Adapters.SQL.query(Repo, sql, params) do
      {:ok, result} -> {:ok, result}
      {:error, exception} -> {:error, {:query_failed, exception}}
    end
  end

  @doc "The only row of a query, or `when_empty` if no row matched."
  @spec one({:ok, Postgrex.Result.t()} | {:error, error()}, error()) ::
          {:ok, list()} | {:error, error()}
  def one({:ok, %{rows: [row | _]}}, _when_empty), do: {:ok, row}
  def one({:ok, %{rows: []}}, when_empty), do: {:error, when_empty}
  def one({:error, _} = error, _when_empty), do: error

  @doc "Succeed if the statement affected at least one row, else `:not_found`."
  @spec affected_some({:ok, Postgrex.Result.t()} | {:error, error()}) :: :ok | {:error, error()}
  def affected_some({:ok, %{num_rows: 0}}), do: {:error, :not_found}
  def affected_some({:ok, _}), do: :ok
  def affected_some({:error, _} = error), do: error

  @doc "A canonical UUID string as the 16-byte binary Postgrex sends for `uuid`."
  @spec uuid_param(String.t() | nil) :: binary() | nil
  def uuid_param(nil), do: nil
  def uuid_param(uuid), do: Ecto.UUID.dump!(uuid)

  @spec timestamp_param(Time.t() | nil) :: DateTime.t() | nil
  def timestamp_param(nil), do: nil
  def timestamp_param(timestamp), do: Time.to_datetime(timestamp)

  @spec timestamp(DateTime.t() | nil) :: Time.t() | nil
  def timestamp(nil), do: nil
  def timestamp(%DateTime{} = datetime), do: Time.from_datetime(datetime)
end
