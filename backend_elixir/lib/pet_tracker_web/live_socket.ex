defmodule PetTrackerWeb.LiveSocket do
  @moduledoc """
  A live-update WebSocket connection (`WebSock`, served by Bandit through
  `WebSockAdapter`), the connection half of `backend/src/pet_tracker/ws.gleam`.
  `PetTrackerWeb.LiveSocketController` authenticates the handshake and picks
  the `PetTracker.Events` filter this connection starts with.

  Frames sent to the client are JSON text frames: `{"type": "connected"}`
  first, then one frame per matching event (`PetTracker.Events.to_json/1`).
  The text frame `ping` is answered with `{"type": "pong"}` (an
  application-level heartbeat for browsers, which cannot send protocol
  pings; Bandit answers those itself); every other client frame is ignored.

  The connection subscribes before it sends `connected`, so a client gets
  every event published after it saw `connected`. It also monitors the
  PubSub server: if that is ever restarted, its subscriptions are gone, so
  the socket closes and the client reconnects and subscribes again.
  """

  @behaviour WebSock

  alias PetTracker.Events

  @pubsub PetTracker.PubSub

  @impl true
  def init(filter) do
    pubsub = Process.monitor(Process.whereis(@pubsub) || raise("PubSub is not running"))
    :ok = Events.subscribe(filter)
    {:push, {:text, encode(Events.frame("connected"))}, %{pubsub: pubsub}}
  end

  @impl true
  def handle_in({"ping", opcode: :text}, state),
    do: {:push, {:text, encode(Events.frame("pong"))}, state}

  def handle_in(_frame, state), do: {:ok, state}

  @impl true
  def handle_info({:pet_tracker_event, event}, state),
    do: {:push, {:text, encode(Events.to_json(event))}, state}

  def handle_info({:DOWN, ref, :process, _pid, _reason}, %{pubsub: ref} = state),
    do: {:stop, :normal, state}

  def handle_info(_message, state), do: {:ok, state}

  @impl true
  def terminate(_reason, _state), do: Events.unsubscribe()

  defp encode(json), do: Jason.encode!(json)
end
