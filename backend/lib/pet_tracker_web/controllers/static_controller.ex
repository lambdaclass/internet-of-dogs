defmodule PetTrackerWeb.StaticController do
  @moduledoc "The live map: `GET /` (`index.html`) and `GET /static/*`."

  use Phoenix.Controller, formats: [:json]

  alias PetTracker.Context
  alias PetTrackerWeb.{Responses, StaticFiles}

  @doc "`GET /`: `priv/static/index.html`, with the same headers as any static file."
  def index(conn, _params), do: serve(conn, "/static/index.html")

  @doc "`GET /static/*path`"
  def show(conn, _params), do: serve(conn, conn.request_path)

  defp serve(conn, path) do
    case StaticFiles.serve(conn, path, Context.get().static_dir) do
      :not_found -> Responses.not_found(conn, "Not found")
      conn -> conn
    end
  end
end
