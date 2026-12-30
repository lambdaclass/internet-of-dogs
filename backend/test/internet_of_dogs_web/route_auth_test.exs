defmodule InternetOfDogsWeb.RouteAuthTest do
  @moduledoc """
  Every route answers `401` to a request without credentials, unless
  `InternetOfDogsWeb.RouteTable` lists it as public or as a collar upload.

  Each controller action calls `Auth.require_owner/1` or `require_admin/1`
  itself, so an action added without that call would be public and no other
  test would fail. This one reads the route table instead of a hand-written
  list: a new route has to authenticate, or be listed there with the reason.

  Unit tests start no database, so a request that got past authentication
  would crash with a 500 instead of the answers asserted here. (The public
  routes that read the database do; that they are public is what matters.)
  """

  use ExUnit.Case, async: true

  import Phoenix.ConnTest
  import Plug.Conn

  alias InternetOfDogsWeb.RouteTable

  @endpoint InternetOfDogsWeb.Endpoint

  @session_cookie {"cookie", "pt_session=pts_" <> String.duplicate("a", 64)}

  # Public writes take a session when there is one, so they need the
  # cross-origin check of the protected ones.
  defp optional_session_writes do
    for {{verb, "/api/v1/community/" <> _} = route, _reason} <- RouteTable.public_routes(),
        verb != :get,
        do: route
  end

  defp request(verb, route_path, headers \\ []) do
    conn = Enum.reduce(headers, build_conn(), fn {k, v}, conn -> put_req_header(conn, k, v) end)

    if verb in [:post, :patch, :put] do
      conn
      |> put_req_header("content-type", "application/json")
      |> dispatch(@endpoint, verb, RouteTable.request_path(route_path), "{}")
    else
      dispatch(conn, @endpoint, verb, RouteTable.request_path(route_path))
    end
  end

  defp error_message(conn), do: Jason.decode!(conn.resp_body)["error"]

  test "the route table is read: it has the routes this test expects" do
    routes = RouteTable.owner_routes()
    assert {:get, "/api/v1/devices"} in routes
    assert {:get, "/api/v1/ws"} in routes
    assert {:get, "/api/v1/admin/owners"} in routes
    assert length(routes) >= 50
  end

  test "every route that is not public or a collar's answers 401 without a session" do
    for {verb, path} <- RouteTable.owner_routes() do
      label = "#{verb} #{path}"
      conn = request(verb, path)

      assert conn.status == 401,
             "#{label} answered #{conn.status} without a session: make the action " <>
               "authenticate, or list the route in RouteTable with the reason"

      assert error_message(conn) == "Authentication required", label
      assert get_resp_header(conn, "www-authenticate") == ["Bearer"], label
    end
  end

  test "every state-changing route refuses a cookie session from another origin" do
    # Checked before the session is looked up, so no database is needed.
    assert length(optional_session_writes()) == 5

    for {verb, path} <- RouteTable.owner_routes() ++ optional_session_writes(), verb != :get do
      label = "#{verb} #{path}"
      conn = request(verb, path, [@session_cookie, {"origin", "https://evil.example"}])
      assert conn.status == 403, label
      assert error_message(conn) == "Cross-origin request rejected", label
    end
  end

  test "the public list has no stale entries" do
    routes = RouteTable.handled_routes()

    for {{verb, path} = route, reason} <- RouteTable.public_routes() do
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
    for path <- RouteTable.fallback_paths() do
      # PUT is a method no route of this API takes.
      conn = request(:put, path)
      assert conn.status in [404, 405], "PUT #{path} answered #{conn.status}"
    end
  end
end
