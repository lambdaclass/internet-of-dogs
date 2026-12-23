defmodule InternetOfDogsWeb.RouteAuthTest do
  @moduledoc """
  Every route answers `401` to a request without credentials, unless it is
  listed here as public.

  Each controller action calls `Auth.require_owner/1` or `require_admin/1`
  itself, so an action added without that call would be public and no other
  test would fail. This one reads the route table instead of a hand-written
  list: a new route has to authenticate, or be added to `@public` with the
  reason.

  Unit tests start no database, so a request that got past authentication
  would crash with a 500 instead of the answers asserted here. (The public
  routes that read the database do; that they are public is what matters.)
  """

  use ExUnit.Case, async: true

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogsWeb.{AdminController, ErrorController, OAuthController}

  @endpoint InternetOfDogsWeb.Endpoint

  @uuid "0f8fad5b-d9cb-469f-a165-70867728950e"
  @session_cookie {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}

  # The routes that need no owner session, and why.
  @public %{
    {:get, "/"} => "redirects to /app",
    {:get, "/app"} => "the web app page (its data needs an owner session)",
    {:get, "/admin"} => "the admin console page (its API is admin only)",
    {:get, "/static/*path"} => "the files of the web app",
    {:get, "/health"} => "health check",
    {:get, "/api/v1/auth/providers"} => "sign-in: which providers are configured",
    {:get, "/api/v1/auth/oauth/:provider/start"} => "sign-in",
    {:get, "/api/v1/auth/oauth/google/callback"} => "sign-in",
    {:post, "/api/v1/auth/oauth/apple/callback"} => "sign-in",
    {:post, "/api/v1/auth/oauth/mobile-exchange"} => "sign-in",
    {:get, "/api/v1/auth/demo-accounts"} => "sign-in, in demo mode only",
    {:post, "/api/v1/auth/demo-login"} => "sign-in, in demo mode only",
    {:post, "/api/v1/auth/dev-session"} => "sign-in, with DEV_AUTH_ENABLED only",
    {:get, "/api/v1/community/reports"} => "Lost & Found: anyone can look",
    {:post, "/api/v1/community/reports"} => "Lost & Found: anyone can report a dog",
    {:get, "/api/v1/community/reports/:id"} => "Lost & Found: anyone can look",
    {:patch, "/api/v1/community/reports/:id"} => "by the report's owner or its token",
    {:get, "/api/v1/community/reports/:id/photos/:photo_id"} => "Lost & Found: anyone can look",
    {:post, "/api/v1/community/reports/:id/resolve"} => "by the report's owner or its token",
    {:post, "/api/v1/community/reports/:id/updates"} => "Lost & Found: anyone can comment",
    {:post, "/api/v1/community/reports/:id/flag"} => "Lost & Found: anyone can flag",
    {:get, "/api/v1/community/ws"} => "live Lost & Found, reports only",
    {:post, "/api/v1/telemetry"} => "collar upload, authenticated by the device token",
    {:post, "/api/v1/telemetry/batch"} => "collar upload, authenticated by the device token"
  }

  # Actions that only answer `404` or `405` and run nothing else.
  @fallbacks [
    {ErrorController, :not_found},
    {ErrorController, :method_not_allowed},
    {OAuthController, :method_not_allowed},
    {AdminController, :not_found},
    {AdminController, :method_not_allowed}
  ]

  # `{verb, route path}` of every route with a handler of its own. A route
  # that takes every method (the WebSocket endpoints) is checked as a GET,
  # the method of a handshake.
  defp handled_routes do
    for route <- Phoenix.Router.routes(InternetOfDogsWeb.Router),
        {route.plug, route.plug_opts} not in @fallbacks do
      {if(route.verb == :*, do: :get, else: route.verb), route.path}
    end
  end

  # Public writes take a session when there is one, so they need the
  # cross-origin check of the protected ones.
  @optional_session_writes for {{verb, "/api/v1/community/" <> _} = route, _} <- @public,
                               verb != :get,
                               do: route

  defp protected_routes, do: Enum.reject(handled_routes(), &Map.has_key?(@public, &1))

  # A request path for a route path: ids are well-formed UUIDs, so that
  # nothing but the missing session can be the reason for a refusal.
  defp request_path(route_path) do
    route_path
    |> String.split("/")
    |> Enum.map_join("/", fn
      ":" <> _name -> @uuid
      "*" <> _name -> "app.js"
      segment -> segment
    end)
  end

  defp request(verb, route_path, headers \\ []) do
    conn = Enum.reduce(headers, build_conn(), fn {k, v}, conn -> put_req_header(conn, k, v) end)

    if verb in [:post, :patch, :put] do
      conn
      |> put_req_header("content-type", "application/json")
      |> dispatch(@endpoint, verb, request_path(route_path), "{}")
    else
      dispatch(conn, @endpoint, verb, request_path(route_path))
    end
  end

  defp error_message(conn), do: Jason.decode!(conn.resp_body)["error"]

  test "the route table is read: it has the routes this test expects" do
    routes = handled_routes()
    assert {:get, "/api/v1/devices"} in routes
    assert {:get, "/api/v1/ws"} in routes
    assert {:get, "/api/v1/admin/owners"} in routes
    assert length(protected_routes()) >= 50
  end

  test "every route that is not listed as public answers 401 without a session" do
    for {verb, path} <- protected_routes() do
      label = "#{verb} #{path}"
      conn = request(verb, path)

      assert conn.status == 401,
             "#{label} answered #{conn.status} without a session: make the action " <>
               "authenticate, or list the route in @public with the reason"

      assert error_message(conn) == "Authentication required", label
      assert get_resp_header(conn, "www-authenticate") == ["Bearer"], label
    end
  end

  test "every state-changing route refuses a cookie session from another origin" do
    # Checked before the session is looked up, so no database is needed.
    assert length(@optional_session_writes) == 5

    for {verb, path} <- protected_routes() ++ @optional_session_writes, verb != :get do
      label = "#{verb} #{path}"
      conn = request(verb, path, [@session_cookie, {"origin", "https://evil.example"}])
      assert conn.status == 403, label
      assert error_message(conn) == "Cross-origin request rejected", label
    end
  end

  test "the public list has no stale entries" do
    routes = handled_routes()

    for {{verb, path} = route, reason} <- @public do
      assert route in routes, "#{verb} #{path} (#{reason}) is listed as public but is not a route"

      # A public route that started to ask for a session belongs off the list.
      case answer(verb, path) do
        :reached_the_database ->
          :ok

        {status, body} ->
          refute status == 401 and body =~ "Authentication required", inspect(route)
      end
    end
  end

  # Without a database a query raises (the endpoint re-raises after sending
  # its 500).
  defp answer(verb, path) do
    conn = request(verb, path)
    {conn.status, conn.resp_body}
  rescue
    error in RuntimeError ->
      assert Exception.message(error) =~ "could not lookup Ecto repo"
      :reached_the_database
  end

  test "fallback actions answer 404 or 405 and nothing else" do
    for route <- Phoenix.Router.routes(InternetOfDogsWeb.Router),
        {route.plug, route.plug_opts} in @fallbacks do
      # PUT is a method no route of this API takes.
      conn = request(:put, route.path)
      assert conn.status in [404, 405], "PUT #{route.path} answered #{conn.status}"
    end
  end
end
