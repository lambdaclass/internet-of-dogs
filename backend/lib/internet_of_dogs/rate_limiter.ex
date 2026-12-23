defmodule InternetOfDogs.RateLimiter do
  @moduledoc """
  Limits how often one client may do something: a fixed-window counter in
  an ETS table.

  `hit/4` counts in the calling process (`:ets.update_counter/4` is atomic),
  so requests never wait for this server; it only owns the table and, once a
  minute, deletes the windows that ended.

  Counters live in memory: a restart clears them, and every node counts on
  its own (the API runs on one).
  """

  use GenServer

  @table __MODULE__
  @sweep_ms 60_000

  @doc "Start a limiter whose table is `:name` (tests start their own)."
  @spec start_link(keyword()) :: GenServer.on_start()
  def start_link(opts \\ []) do
    name = Keyword.get(opts, :name, @table)
    GenServer.start_link(__MODULE__, name, name: name)
  end

  @doc """
  Count one use of `key`, which may be used `limit` times per `window_ms`:
  `:ok`, or `{:limited, seconds}` until the window ends.
  """
  @spec hit(term(), pos_integer(), pos_integer(), atom()) :: :ok | {:limited, pos_integer()}
  def hit(key, limit, window_ms, table \\ @table) do
    now = System.monotonic_time(:millisecond)
    window = Integer.floor_div(now, window_ms)
    ends_at = (window + 1) * window_ms
    entry = {key, window_ms, window}

    if :ets.update_counter(table, entry, {2, 1}, {entry, 0, ends_at}) <= limit,
      do: :ok,
      else: {:limited, max(1, ceil((ends_at - now) / 1000))}
  end

  @doc "Forget every counter (tests)."
  @spec reset(atom()) :: :ok
  def reset(table \\ @table) do
    true = :ets.delete_all_objects(table)
    :ok
  end

  @impl true
  def init(table) do
    :ets.new(table, [:named_table, :public, :set, write_concurrency: true])
    schedule_sweep()
    {:ok, table}
  end

  @impl true
  def handle_info(:sweep, table) do
    now = System.monotonic_time(:millisecond)
    :ets.select_delete(table, [{{:_, :_, :"$1"}, [{:"=<", :"$1", now}], [true]}])
    schedule_sweep()
    {:noreply, table}
  end

  defp schedule_sweep, do: Process.send_after(self(), :sweep, @sweep_ms)
end
