defmodule InternetOfDogsWeb.HealthController do
  @moduledoc """
  `GET /health`: whether the database answers `SELECT 1` within 2 s.
  `200 {"status": "ok", "database": "connected"}`, else
  `503 {"status": "degraded", "database": "disconnected"}`.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogsWeb.Responses

  def show(conn, _params) do
    {status, body} =
      if database_up?(),
        do: {200, body("ok", "connected")},
        else: {503, body("degraded", "disconnected")}

    Responses.json(conn, status, body)
  end

  defp body(status, database),
    do: Jason.OrderedObject.new([{"status", status}, {"database", database}])

  defp database_up? do
    match?({:ok, _}, Ecto.Adapters.SQL.query(InternetOfDogs.Repo, "SELECT 1", [], timeout: 2000))
  rescue
    # The pool is not running (tests) or no connection could be checked out.
    _ -> false
  catch
    :exit, _ -> false
  end
end
