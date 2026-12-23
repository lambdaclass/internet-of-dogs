defmodule InternetOfDogsWeb.Plugs.RequestLog do
  @moduledoc """
  Logs every response as `<status> <METHOD> <path>`, with the method as
  received, before HEAD is rewritten to GET.

  Also drops the `cache-control: max-age=0, private, must-revalidate` header
  Plug adds to every response by default; handlers that need one set it
  explicitly.

  The method as received is kept in `conn.private[:internet_of_dogs_method]`:
  the WebSocket routes reject `HEAD` with `405`, and by the time they run
  `Plug.Head` has rewritten it to `GET`.

  A WebSocket upgrade never sends a response through Plug (Bandit writes
  the `101` itself), so `InternetOfDogsWeb.LiveSocketController` logs it.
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
    |> Plug.Conn.put_private(:internet_of_dogs_method, method)
    |> Plug.Conn.delete_resp_header("cache-control")
    |> Plug.Conn.register_before_send(fn conn ->
      Logger.info("#{conn.status} #{method} #{path}")
      conn
    end)
  end
end
