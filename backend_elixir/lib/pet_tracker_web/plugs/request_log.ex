defmodule PetTrackerWeb.Plugs.RequestLog do
  @moduledoc """
  Logs every response as `<status> <METHOD> <path>` (wisp's `log_request`),
  with the method as received, before HEAD is rewritten to GET.

  Also drops the `cache-control: max-age=0, private, must-revalidate` header
  Plug adds to every response by default, which the Gleam backend never
  sends; handlers that need one set it explicitly.

  The method as received is kept in `conn.private[:pet_tracker_method]`:
  the WebSocket routes reject `HEAD` with `405` like the Gleam backend,
  whose WebSocket handling runs before HEAD is answered as GET.

  A WebSocket upgrade never sends a response through Plug (Bandit writes
  the `101` itself), so `PetTrackerWeb.LiveSocketController` logs it.
  """

  @behaviour Plug

  require Logger

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    method = conn.method
    path = conn.request_path

    conn
    |> Plug.Conn.put_private(:pet_tracker_method, method)
    |> Plug.Conn.delete_resp_header("cache-control")
    |> Plug.Conn.register_before_send(fn conn ->
      Logger.info("#{conn.status} #{method} #{path}")
      conn
    end)
  end
end
