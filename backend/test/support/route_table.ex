defmodule InternetOfDogsWeb.RouteTable do
  @moduledoc """
  Who may call each route, for the tests that check it against the router's
  own route table.

  Every route with a handler is in exactly one class:

  - `public_routes/0`: no credential, listed here with the reason;
  - `collar_routes/0`: a collar upload, authenticated by the device's own
    token, listed here;
  - `owner_routes/0`: everything else. These must answer `401` without an
    owner session, so a route added to the router without authentication fails
    the tests until it asks for a session or is listed here.
  """

  alias InternetOfDogsWeb.{AdminController, ErrorController, OAuthController, Router}

  @type route :: {verb :: atom(), path :: String.t()}

  @uuid "0f8fad5b-d9cb-469f-a165-70867728950e"

  # The routes that need no credential, and why.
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
    {:get, "/api/v1/community/ws"} => "live Lost & Found, reports only"
  }

  # `InternetOfDogsWeb.TelemetryControllerTest` checks that each of these
  # refuses an upload without the device's token.
  @collar [{:post, "/api/v1/telemetry"}, {:post, "/api/v1/telemetry/batch"}]

  # Actions that only answer `404` or `405` and run nothing else.
  @fallbacks [
    {ErrorController, :not_found},
    {ErrorController, :method_not_allowed},
    {OAuthController, :method_not_allowed},
    {AdminController, :not_found},
    {AdminController, :method_not_allowed}
  ]

  @doc "The public routes, each with the reason."
  @spec public_routes() :: %{route() => String.t()}
  def public_routes, do: @public

  @spec collar_routes() :: [route()]
  def collar_routes, do: @collar

  @doc "The routes of the router that are neither public nor a collar's."
  @spec owner_routes() :: [route()]
  def owner_routes, do: handled_routes() -- (Map.keys(@public) ++ @collar)

  @doc """
  Every route of the router with a handler of its own. A route that takes
  every method (the WebSocket endpoints) counts as a GET, the method of a
  handshake.
  """
  @spec handled_routes() :: [route()]
  def handled_routes do
    for route <- all(), not fallback?(route) do
      {if(route.verb == :*, do: :get, else: route.verb), route.path}
    end
  end

  @doc "The paths whose action only answers `404` or `405`."
  @spec fallback_paths() :: [String.t()]
  def fallback_paths, do: for(route <- all(), fallback?(route), do: route.path)

  @doc """
  A request path for a route path. Ids are well-formed UUIDs, so nothing but a
  missing credential can be the reason for a refusal.
  """
  @spec request_path(String.t()) :: String.t()
  def request_path(route_path) do
    route_path
    |> String.split("/")
    |> Enum.map_join("/", fn
      ":" <> _name -> @uuid
      "*" <> _name -> "app.js"
      segment -> segment
    end)
  end

  # `Router.__routes__/0`, through Phoenix's public function for it.
  defp all, do: Phoenix.Router.routes(Router)

  defp fallback?(route), do: {route.plug, route.plug_opts} in @fallbacks
end
