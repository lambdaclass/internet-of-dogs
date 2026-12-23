defmodule InternetOfDogsWeb.StaticController do
  @moduledoc """
  The web frontend: the user web app (`GET /app`, `index.html`), the platform
  admin console (`GET /admin`, `admin.html`) and `GET /static/*`.

  `GET /` redirects to `/app`. In production the reverse proxy serves the
  website at `/`, so the redirect only answers when nothing is in front of
  the API, as in local development.

  Both pages are public HTML: the admin console only renders what
  `/api/v1/admin/*` returns, and those routes check for an admin session
  themselves (`InternetOfDogsWeb.AdminController`).
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.Context
  alias InternetOfDogsWeb.{Responses, StaticFiles}

  @doc "`GET /`: `302` to the web app at `/app`, with an empty body."
  def root_redirect(conn, _params) do
    conn
    |> Plug.Conn.put_resp_header("location", "/app")
    |> Plug.Conn.send_resp(302, "")
  end

  @doc "`GET /app`: `priv/static/index.html`, with the same headers as any static file."
  def index(conn, _params), do: serve(conn, "/static/index.html")

  @doc "`GET /admin`: `priv/static/admin.html`, with the same headers as any static file."
  def admin(conn, _params), do: serve(conn, "/static/admin.html")

  @doc "`GET /static/*path`"
  def show(conn, _params), do: serve(conn, conn.request_path)

  defp serve(conn, path) do
    case StaticFiles.serve(conn, path, Context.get().static_dir) do
      :not_found -> Responses.not_found(conn, "Not found")
      conn -> conn
    end
  end
end
