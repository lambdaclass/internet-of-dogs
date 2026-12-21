defmodule InternetOfDogsWeb.ErrorController do
  @moduledoc "Router fallbacks: `405` for a known path, `404` for an unknown one."

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogsWeb.Responses

  def method_not_allowed(conn, _params),
    do: Responses.method_not_allowed(conn, conn.assigns.allow)

  def not_found(conn, _params), do: Responses.not_found(conn, "Not found")
end
