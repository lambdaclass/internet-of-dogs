defmodule PetTracker.FakeReceiver do
  @moduledoc """
  An in-memory HTTP receiver for delivery tests, with no sockets: a port of
  the Gleam backend's `test/pet_tracker/fake_receiver.gleam`.

  It is a process that answers every request from a script of responses per
  delivery id, after checking the request with a channel-specific `check` (a
  webhook signature, or VAPID plus RFC 8291 decryption) that also extracts
  the delivery id. Like a well-behaved receiver, it processes each delivery
  id at most once: retries of an alert it already processed are acknowledged
  without processing it again.

  A script step is `{:respond, status, headers}` (a 2xx means the receiver
  processed the alert) or `:process_then_drop` (process the alert, then lose
  the response, as when the connection resets, so the sender cannot know it
  arrived).
  """

  use GenServer

  @type step :: {:respond, integer(), [{String.t(), String.t()}]} | :process_then_drop

  @typedoc """
  `received`: the delivery id of every accepted request, in order of
  arrival; `processed`: delivery ids processed, in order, never duplicated;
  `rejected`: why requests that failed `check` were refused (with a 401),
  newest first.
  """
  @type report :: %{received: [String.t()], processed: [String.t()], rejected: [String.t()]}

  @doc """
  Start a receiver, linked to the caller. `scripts` maps delivery ids to the
  responses of their successive attempts; `default` is played once a
  delivery id's script is exhausted.
  """
  @spec start(
          (map() -> {:ok, String.t()} | {:error, String.t()}),
          [{String.t(), [step()]}],
          step()
        ) ::
          pid()
  def start(check, scripts, default) do
    {:ok, pid} = GenServer.start_link(__MODULE__, {check, Map.new(scripts), default})
    pid
  end

  @doc "A sender (`t:PetTracker.HttpClient.sender/0`) that delivers to this receiver."
  @spec sender(pid()) :: PetTracker.HttpClient.sender()
  def sender(receiver), do: fn request -> GenServer.call(receiver, {:receive, request}, 5000) end

  @spec report(pid()) :: report()
  def report(receiver), do: GenServer.call(receiver, :report, 5000)

  @impl true
  def init({check, scripts, default}) do
    {:ok,
     %{
       check: check,
       scripts: scripts,
       default: default,
       report: %{received: [], processed: [], rejected: []}
     }}
  end

  @impl true
  def handle_call(:report, _from, state), do: {:reply, state.report, state}

  def handle_call({:receive, request}, _from, state) do
    case state.check.(request) do
      {:error, reason} ->
        report = %{state.report | rejected: [reason | state.report.rejected]}
        {:reply, {:ok, %{status: 401, headers: [], body: ""}}, %{state | report: report}}

      {:ok, delivery_id} ->
        {step, rest} =
          case Map.get(state.scripts, delivery_id) do
            [step | rest] -> {step, rest}
            _ -> {state.default, []}
          end

        processes =
          case step do
            {:respond, status, _headers} -> status >= 200 and status <= 299
            :process_then_drop -> true
          end

        report = state.report

        processed =
          if processes and delivery_id not in report.processed,
            do: report.processed ++ [delivery_id],
            else: report.processed

        report = %{report | received: report.received ++ [delivery_id], processed: processed}

        reply =
          case step do
            {:respond, status, headers} -> {:ok, %{status: status, headers: headers, body: ""}}
            :process_then_drop -> {:error, "connection reset by peer"}
          end

        {:reply, reply,
         %{state | scripts: Map.put(state.scripts, delivery_id, rest), report: report}}
    end
  end
end
