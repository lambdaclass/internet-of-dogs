defmodule PetTrackerWeb.Router do
  @moduledoc """
  Path and method dispatch, mirroring `backend/src/pet_tracker/router.gleam`.

  Every path answers its own methods; any other method gets `405` with an
  `allow` header (methods sorted, as wisp lists them) and
  `{"error": "Method not allowed"}`. Unknown paths get `404`
  `{"error": "Not found"}`. HEAD is answered as GET (`Plug.Head` in the
  endpoint).

  PR 1 routes: the live map (`/`, `/static/*`), `/health`, and the collar
  telemetry endpoints, which authenticate with the collar's own `ptk_` token.
  """

  use Phoenix.Router, helpers: false

  alias PetTrackerWeb.{ErrorController, HealthController, StaticController, TelemetryController}

  # Live map frontend. (`as:` because Phoenix reserves the `static` helper
  # name that `StaticController` would otherwise generate.)
  get "/", StaticController, :index, as: :live_map
  match :*, "/", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  get "/static/*path", StaticController, :show, as: :live_map
  match :*, "/static/*path", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  get "/health", HealthController, :show
  match :*, "/health", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  post "/api/v1/telemetry", TelemetryController, :create
  match :*, "/api/v1/telemetry", ErrorController, :method_not_allowed, assigns: %{allow: "POST"}

  post "/api/v1/telemetry/batch", TelemetryController, :create_batch

  match :*, "/api/v1/telemetry/batch", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  match :*, "/*path", ErrorController, :not_found
end
