defmodule InternetOfDogs.FakeDatabase do
  @moduledoc """
  Stands in for PostgreSQL in tests that go through a transaction.

  `start/0` starts a `DBConnection` pool whose connections only keep track of
  `BEGIN`, `COMMIT` and `ROLLBACK`, and registers it as
  `InternetOfDogs.Repo`, so `Repo.transaction/1` and `Repo.rollback/1` really
  run. Queries are answered by `allow/1`; any other query fails the request.

  The request runs in the test process: its dictionary holds the answers, and
  `{:query, sql, params}`, `:commit` and `:rollback` are sent to it.

  Not for async tests: the repo name is global, and the async tests rely on no
  database being there.
  """

  use DBConnection

  alias InternetOfDogs.Repo

  @doc "Start the pool, supervised by the test."
  def start do
    pool = ExUnit.Callbacks.start_supervised!(DBConnection.child_spec(__MODULE__, name: Repo))

    :ok =
      Ecto.Repo.Registry.associate(pool, Repo, %{
        pid: pool,
        adapter: Ecto.Adapters.Postgres,
        sql: __MODULE__,
        telemetry: {Repo, :debug, [:internet_of_dogs, :repo, :query]},
        opts: [],
        log_stacktrace_mfa: nil
      })

    allow([])
  end

  @doc "Answer each query that contains a text with these rows: `[{text, rows}]`."
  def allow(answers) do
    Process.put(__MODULE__, answers)
    :ok
  end

  @doc "The `query/4` of an `Ecto.Adapters.SQL.Connection`."
  def query(_conn, sql, params, _opts) do
    sql = IO.iodata_to_binary(sql)

    case Enum.find(Process.get(__MODULE__, []), fn {text, _rows} -> sql =~ text end) do
      {_text, rows} ->
        send(self(), {:query, sql, params})
        {:ok, %Postgrex.Result{rows: rows, num_rows: length(rows)}}

      nil ->
        raise "unexpected query: " <> sql
    end
  end

  # DBConnection callbacks, run by the process that uses the connection.

  @impl true
  def connect(_opts), do: {:ok, :idle}
  @impl true
  def disconnect(_error, _status), do: :ok
  @impl true
  def checkout(status), do: {:ok, status}
  @impl true
  def ping(status), do: {:ok, status}
  @impl true
  def handle_status(_opts, status), do: {status, status}
  @impl true
  def handle_begin(_opts, :idle), do: {:ok, :begin, :transaction}

  @impl true
  def handle_commit(_opts, :transaction) do
    send(self(), :commit)
    {:ok, :commit, :idle}
  end

  @impl true
  def handle_rollback(_opts, _status) do
    send(self(), :rollback)
    {:ok, :rollback, :idle}
  end

  # `query/4` answers every query, so none of these is ever reached.
  @impl true
  def handle_prepare(_query, _opts, status), do: {:error, unsupported(), status}
  @impl true
  def handle_execute(_query, _params, _opts, status), do: {:error, unsupported(), status}
  @impl true
  def handle_close(_query, _opts, status), do: {:error, unsupported(), status}
  @impl true
  def handle_declare(_query, _params, _opts, status), do: {:error, unsupported(), status}
  @impl true
  def handle_fetch(_query, _cursor, _opts, status), do: {:error, unsupported(), status}
  @impl true
  def handle_deallocate(_query, _cursor, _opts, status), do: {:error, unsupported(), status}

  defp unsupported, do: DBConnection.ConnectionError.exception("not supported by FakeDatabase")
end
