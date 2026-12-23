defmodule InternetOfDogs.DB do
  @moduledoc """
  Helpers shared by the query modules in `InternetOfDogs.DB.*`.

  All queries are parameterised SQL, identical to the original Gleam
  backend's. UUIDs are sent as 16-byte binaries (`uuid_param/1`) and read
  back with an explicit `::text` cast; timestamps cross the boundary as
  `InternetOfDogs.Domain.Time` nanosecond integers.
  """

  alias InternetOfDogs.Domain.Time
  alias InternetOfDogs.Repo

  @typedoc """
  `:not_found` (the targeted record does not exist), `:conflict` (a
  uniqueness rule), `{:invalid_geometry, message}` (PostGIS rejected a
  polygon, or a patch set fields of the other shape; safe to return to API
  clients as a `400`), or any other failure.
  """
  @type error ::
          :not_found
          | :conflict
          | {:invalid_geometry, String.t()}
          | {:query_failed, Exception.t()}

  @doc "Run a query, mapping failures to `{:query_failed, exception}`."
  @spec query(String.t(), list()) :: {:ok, Postgrex.Result.t()} | {:error, error()}
  def query(sql, params) do
    case Ecto.Adapters.SQL.query(Repo, sql, params) do
      {:ok, result} -> {:ok, result}
      {:error, exception} -> {:error, {:query_failed, exception}}
    end
  end

  @doc "The only row of a query, or `when_empty` if no row matched."
  @spec one({:ok, Postgrex.Result.t()} | {:error, error()}, when_empty) ::
          {:ok, list()} | {:error, error() | when_empty}
        when when_empty: var
  def one({:ok, %{rows: [row | _]}}, _when_empty), do: {:ok, row}
  def one({:ok, %{rows: []}}, when_empty), do: {:error, when_empty}
  def one({:error, _} = error, _when_empty), do: error

  @doc "Every row of a query, decoded with `decode`."
  @spec all({:ok, Postgrex.Result.t()} | {:error, error()}, (list() -> value)) ::
          {:ok, [value]} | {:error, error()}
        when value: var
  def all({:ok, %{rows: rows}}, decode), do: {:ok, Enum.map(rows, decode)}
  def all({:error, _} = error, _decode), do: error

  @doc "Succeed if the statement affected at least one row, else `:not_found`."
  @spec affected_some({:ok, Postgrex.Result.t()} | {:error, error()}) :: :ok | {:error, error()}
  def affected_some({:ok, %{num_rows: 0}}), do: {:error, :not_found}
  def affected_some({:ok, _}), do: :ok
  def affected_some({:error, _} = error), do: error

  @doc """
  Run `body` in a transaction. `body` returns `{:ok, value}` to commit or
  `{:error, reason}` to roll back; the result is passed through either way.
  A connection that cannot be checked out (or breaks mid-transaction) is
  `{:error, {:query_failed, exception}}`, like any other failed query.
  """
  @spec transaction((-> {:ok, value} | {:error, reason})) ::
          {:ok, value} | {:error, reason | error()}
        when value: var, reason: var
  def transaction(body) do
    Repo.transaction(fn ->
      case body.() do
        {:ok, value} -> value
        {:error, reason} -> Repo.rollback(reason)
      end
    end)
  rescue
    error in [DBConnection.ConnectionError, Postgrex.Error] ->
      {:error, {:query_failed, error}}
  end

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
