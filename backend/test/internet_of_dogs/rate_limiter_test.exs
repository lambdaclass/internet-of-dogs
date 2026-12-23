defmodule InternetOfDogs.RateLimiterTest do
  @moduledoc """
  Tests for `InternetOfDogs.RateLimiter`. Each test starts its own limiter,
  so the application's one is never touched.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.RateLimiter

  @hour_ms 3_600_000

  setup context do
    table = :"#{inspect(__MODULE__)} #{context.test}"
    start_supervised!({RateLimiter, name: table})
    {:ok, table: table}
  end

  # A window that does not end during the test, whatever the clock says.
  defp hit(table, key, limit), do: RateLimiter.hit(key, limit, 1_000 * @hour_ms, table)

  test "allows up to the limit, then says how long to wait", %{table: table} do
    for _ <- 1..3, do: assert(hit(table, :a, 3) == :ok)
    assert {:limited, seconds} = hit(table, :a, 3)
    assert seconds in 1..(1_000 * 3_600)
  end

  test "keys and windows count separately", %{table: table} do
    assert hit(table, {:post, 1}, 1) == :ok
    assert {:limited, _} = hit(table, {:post, 1}, 1)
    assert hit(table, {:post, 2}, 1) == :ok
    assert hit(table, {:flag, 1}, 1) == :ok
    assert RateLimiter.hit({:post, 1}, 1, 2_000 * @hour_ms, table) == :ok
  end

  test "a new window starts from zero", %{table: table} do
    # Two hits in a row can fall on both sides of a window's end, so this
    # waits for the refusal, then for the window it names to pass.
    window_ms = 200
    results = for _ <- 1..3, do: RateLimiter.hit(:a, 1, window_ms, table)
    assert {:limited, 1} in results
    Process.sleep(window_ms)
    assert RateLimiter.hit(:a, 1, window_ms, table) == :ok
  end

  test "counts exactly under concurrency", %{table: table} do
    results =
      1..200
      |> Task.async_stream(fn _ -> hit(table, :a, 50) end, max_concurrency: 50)
      |> Enum.map(fn {:ok, result} -> result end)

    assert Enum.count(results, &(&1 == :ok)) == 50
  end

  test "reset/1 forgets every counter", %{table: table} do
    assert hit(table, :a, 1) == :ok
    assert {:limited, _} = hit(table, :a, 1)
    assert RateLimiter.reset(table) == :ok
    assert hit(table, :a, 1) == :ok
  end

  test "the sweep deletes the windows that ended and keeps the others", %{table: table} do
    RateLimiter.hit(:old, 1, 1, table)
    hit(table, :current, 1)
    Process.sleep(5)
    send(table, :sweep)
    # A call after the message: the sweep has run once it answers.
    :sys.get_state(table)
    assert [{{:current, _, _}, 1, _}] = :ets.tab2list(table)
  end

  test "the application runs one" do
    assert is_pid(Process.whereis(RateLimiter))
    assert RateLimiter.hit({__MODULE__, make_ref()}, 1, @hour_ms) == :ok
  end
end
