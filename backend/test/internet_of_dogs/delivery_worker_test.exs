defmodule InternetOfDogs.DeliveryWorkerTest do
  @moduledoc """
  The delivery worker process itself, against an in-memory outbox (the
  `store` option) and sender: when batches run, how they are serialised, and
  that crashes never take the worker down. The original Gleam backend had no
  unit test for its delivery actor (its delivery tests drive `attempt`,
  ported in `InternetOfDogs.Domain.DeliveryTest`); these pin the behaviour
  documented in `InternetOfDogs.DeliveryWorker`.
  """

  # The store is a module, so its state lives in one named Agent.
  use ExUnit.Case, async: false

  import ExUnit.CaptureLog

  alias InternetOfDogs.DeliveryWorker
  alias InternetOfDogs.Domain.Time

  defmodule Store do
    @moduledoc false
    # Each `claim_due/2` plays the next queued step: a result, or a function
    # to call (which may block or raise). With nothing queued, nothing is due.

    def start(test_pid, steps) do
      {:ok, _} = Agent.start_link(fn -> %{test: test_pid, steps: steps} end, name: __MODULE__)
      :ok
    end

    def claim_due(limit, lease_ms) do
      {test, step} =
        Agent.get_and_update(__MODULE__, fn
          %{steps: [step | rest]} = state -> {{state.test, step}, %{state | steps: rest}}
          state -> {{state.test, {:ok, %{ready: [], dead_lettered: 0}}}, state}
        end)

      send(test, {:claim_due, limit, lease_ms})
      if is_function(step, 0), do: step.(), else: step
    end

    def record_result(delivery, attempts, decision, outcome) do
      send(
        Agent.get(__MODULE__, & &1.test),
        {:recorded, delivery.id, attempts, decision, outcome}
      )

      :ok
    end
  end

  @settings %{
    vapid: nil,
    vapid_subject: "mailto:alerts@internet-of-dogs.local",
    retry_base_ms: 150,
    # Long enough that only the startup tick runs unless a test shortens it.
    poll_ms: 60_000,
    allow_insecure_urls: true,
    batch_size: 16,
    lease_ms: 60_000,
    batch_timeout_ms: 5_000,
    push_ttl_s: 86_400,
    expo_push_url: "http://expo.test/--/api/v2/push/send",
    expo_access_token: nil
  }

  defp start_worker(steps, opts \\ []) do
    :ok = Store.start(self(), steps)
    name = :"delivery_worker_test_#{System.unique_integer([:positive])}"

    start_supervised!(
      {DeliveryWorker,
       name: name,
       settings: Map.merge(@settings, Map.new(Keyword.get(opts, :settings, []))),
       sender:
         Keyword.get(opts, :sender, fn _ -> {:ok, %{status: 200, headers: [], body: ""}} end),
       store: Store}
    )

    name
  end

  defp claimed(index, url \\ "http://receiver.test/hook") do
    alert_id = "6f1c2b0e-8a8e-4d7a-9a51-" <> String.pad_leading(Integer.to_string(index), 12, "0")
    id = "11111111-2222-4333-8444-" <> String.pad_leading(Integer.to_string(index), 12, "0")

    %{
      delivery: %{
        id: id,
        owner_id: "7c9e6679-7425-40de-944b-e07fc1f90ae7",
        alert_id: alert_id,
        channel: :webhook,
        target_id: id,
        idempotency_key: alert_id,
        status: :pending,
        attempts: 0,
        max_attempts: 5,
        next_attempt_at: Time.now(),
        last_status_code: nil,
        last_error: nil,
        created_at: Time.now(),
        delivered_at: nil,
        dead_lettered_at: nil
      },
      alert: %{
        id: alert_id,
        device_id: "0f8fad5b-d9cb-469f-a165-70867728950e",
        safe_zone_id: nil,
        alert_type: :low_battery,
        message: "Luna's battery is low (19%)",
        latitude: -34.6037,
        longitude: -58.3816,
        recorded_at: Time.now(),
        created_at: Time.now(),
        acknowledged_at: nil
      },
      target: {:webhook, url, "whsec_" <> String.duplicate("0", 64)}
    }
  end

  defp blocking_claim(result) do
    test = self()

    fn ->
      send(test, {:blocked, self()})

      receive do
        :release -> result
      end
    end
  end

  test "a batch runs right after start, then on every poll" do
    start_worker([], settings: [poll_ms: 50, batch_size: 7, lease_ms: 1234])
    # Leases `batch_size` deliveries for `lease_ms`.
    assert_receive {:claim_due, 7, 1234}, 1000
    assert_receive {:claim_due, 7, 1234}, 1000
    assert_receive {:claim_due, 7, 1234}, 1000
  end

  test "notify wakes the worker up" do
    name = start_worker([])
    assert_receive {:claim_due, _, _}, 1000
    refute_receive {:claim_due, _, _}, 100
    assert DeliveryWorker.notify(name) == :ok
    assert_receive {:claim_due, _, _}, 1000
  end

  test "notify never fails, even without a worker" do
    assert DeliveryWorker.notify(:no_such_delivery_worker) == :ok
    # The test environment runs no worker under the default name either.
    assert DeliveryWorker.notify() == :ok
  end

  test "batches run one at a time; notifications during a batch start one more" do
    name = start_worker([blocking_claim({:ok, %{ready: [], dead_lettered: 0}})])
    assert_receive {:claim_due, _, _}, 1000
    assert_receive {:blocked, batch}, 1000

    for _ <- 1..3, do: DeliveryWorker.notify(name)
    # The batch is still running, so no other one started.
    refute_receive {:claim_due, _, _}, 100

    send(batch, :release)
    # Exactly one more batch for the three notifications.
    assert_receive {:claim_due, _, _}, 1000
    refute_receive {:claim_due, _, _}, 200
  end

  test "claimed deliveries are attempted and their outcomes recorded" do
    deliveries = [claimed(1), claimed(2, "http://receiver.test/down")]

    sender = fn
      %{url: "http://receiver.test/down"} -> {:ok, %{status: 503, headers: [], body: ""}}
      _request -> {:ok, %{status: 204, headers: [], body: ""}}
    end

    start_worker([{:ok, %{ready: deliveries, dead_lettered: 0}}], sender: sender)
    [first, second] = Enum.map(deliveries, & &1.delivery.id)
    assert_receive {:recorded, ^first, 1, :mark_delivered, {:succeeded, 204}}, 1000

    assert_receive {:recorded, ^second, 1, {:schedule_retry, 150},
                    {:retry, 503, "HTTP 503", nil}},
                   1000
  end

  test "mobile push deliveries record Expo's verdict" do
    token = "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]"
    gone = "ExponentPushToken[gone]"

    mobile = fn index, token ->
      claimed = claimed(index)

      %{
        claimed
        | delivery: %{claimed.delivery | channel: :mobile_push},
          target: {:mobile_push, :expo, :android, token}
      }
    end

    deliveries = [mobile.(1, token), mobile.(2, gone)]
    test = self()

    sender = fn %{url: "http://expo.test/--/api/v2/push/send", body: body} ->
      send(test, {:expo_request, Jason.decode!(body)["to"]})

      if body =~ gone do
        {:ok,
         %{
           status: 200,
           headers: [],
           body: ~s({"data":{"status":"error","details":{"error":"DeviceNotRegistered"}}})
         }}
      else
        {:ok, %{status: 200, headers: [], body: ~s({"data":{"status":"ok","id":"t1"}})}}
      end
    end

    start_worker([{:ok, %{ready: deliveries, dead_lettered: 0}}], sender: sender)
    [first, second] = Enum.map(deliveries, & &1.delivery.id)
    assert_receive {:expo_request, ^token}, 1000
    assert_receive {:expo_request, ^gone}, 1000
    assert_receive {:recorded, ^first, 1, :mark_delivered, {:succeeded, 200}}, 1000

    # The store deletes the token (`remove_subscription`).
    assert_receive {:recorded, ^second, 1, {:mark_dead_letter, true},
                    {:permanent_dead_letter, 200, _, true}},
                   1000
  end

  test "a full batch runs another one right away" do
    full = {:ok, %{ready: [claimed(1)], dead_lettered: 1}}
    start_worker([full, full], settings: [batch_size: 2])
    # Startup batch (2 claimed: full), its follow-up (full again), then one
    # that finds nothing due.
    assert_receive {:claim_due, 2, _}, 1000
    assert_receive {:claim_due, 2, _}, 1000
    assert_receive {:claim_due, 2, _}, 1000
    refute_receive {:claim_due, _, _}, 200
  end

  test "a crashing batch is logged and the worker keeps going" do
    log =
      capture_log(fn ->
        name = start_worker([fn -> raise "database exploded" end])
        assert_receive {:claim_due, _, _}, 1000
        # Give the crash time to be reported, then check the worker is alive.
        Process.sleep(100)
        DeliveryWorker.notify(name)
        assert_receive {:claim_due, _, _}, 1000
        assert Process.alive?(Process.whereis(name))
      end)

    assert log =~ "Alert delivery batch crashed"
    assert log =~ "database exploded"
  end

  # (It is logged as a warning, below the test environment's log level.)
  test "a failing claim does not stop the worker" do
    name = start_worker([{:error, :connection_refused}])
    assert_receive {:claim_due, _, _}, 1000
    DeliveryWorker.notify(name)
    assert_receive {:claim_due, _, _}, 1000
    refute_receive {:recorded, _, _, _, _}, 100
  end

  test "a crashing attempt only loses that attempt" do
    deliveries = [claimed(1, "http://receiver.test/crash"), claimed(2)]

    sender = fn
      %{url: "http://receiver.test/crash"} -> raise "sender exploded"
      _request -> {:ok, %{status: 200, headers: [], body: ""}}
    end

    log =
      capture_log(fn ->
        name = start_worker([{:ok, %{ready: deliveries, dead_lettered: 0}}], sender: sender)
        second = Enum.at(deliveries, 1).delivery.id
        assert_receive {:recorded, ^second, 1, :mark_delivered, _}, 1000
        refute_receive {:recorded, _, _, _, _}, 100
        DeliveryWorker.notify(name)
        assert_receive {:claim_due, _, _}, 1000
      end)

    assert log =~ "Alert delivery 11111111-2222-4333-8444-000000000001 crashed"
  end

  test "a batch killed mid-way ends; the next notification starts another" do
    log =
      capture_log(fn ->
        name = start_worker([blocking_claim({:ok, %{ready: [], dead_lettered: 0}})])
        assert_receive {:blocked, batch}, 1000
        Process.exit(batch, :kill)
        Process.sleep(50)
        DeliveryWorker.notify(name)
        assert_receive {:claim_due, _, _}, 1000
        assert_receive {:claim_due, _, _}, 1000
      end)

    assert log =~ "Alert delivery batch exited: :killed"
  end
end
