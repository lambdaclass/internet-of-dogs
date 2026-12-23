defmodule InternetOfDogsWeb.Router do
  @moduledoc """
  Path and method dispatch for the API, the web app and the two WebSocket
  routes.

  Every path answers its own methods; any other method gets `405` with an
  `allow` header (methods in alphabetical order) and
  `{"error": "Method not allowed"}`. Unknown paths get `404`
  `{"error": "Not found"}`. HEAD is answered as GET (`Plug.Head` in the
  endpoint).

  Public routes: `/` (redirects to `/app`), `/app` (the web app page; its
  data comes from the owner routes), `/admin` (the admin console page; its
  data comes from the admin routes), `/static/*`, `/health`, Sign in with
  Google and Apple (`/api/v1/auth/providers` and `/api/v1/auth/oauth/*`,
  every response `cache-control: no-store`,
  `InternetOfDogsWeb.OAuthController`),
  `/api/v1/auth/demo-accounts` and `/api/v1/auth/demo-login` (both `404`
  unless `DEMO_MODE` is on; the demo login only signs in to existing
  `@demo.local` accounts), `/api/v1/auth/dev-session` (`404` unless
  `DEV_AUTH_ENABLED` is on, and always in production; the development
  sign-in of local scripts), the community Lost & Found
  (`/api/v1/community/reports*` and `/api/v1/community/ws`; visitors can
  read, post, comment and flag, and an owner session is used when there is
  one, `InternetOfDogsWeb.CommunityReportsController`), and the collar
  telemetry endpoints (authenticated by the collar's own `ptk_` token). There is no password
  sign-in: `/api/v1/auth/register` and `/api/v1/auth/login` are unknown
  paths (`404` for every method). Every other `/api/v1` route requires an
  owner session; the handlers check it with `InternetOfDogsWeb.Auth`. The
  platform admin routes (`/api/v1/admin/*`) require an admin session and
  answer everything, `405` and `404` included, with `cache-control:
  no-store` (`InternetOfDogsWeb.AdminController`). The
  WebSocket routes take every method and run their own checks, method first
  (`InternetOfDogsWeb.LiveSocketController`).
  """

  use Phoenix.Router, helpers: false

  alias InternetOfDogsWeb.{
    AdminController,
    AlertsController,
    AuthController,
    CommunityController,
    CommunityReportsController,
    DeliveriesController,
    DevicesController,
    ErrorController,
    HealthController,
    LiveSocketController,
    OAuthController,
    PushController,
    SafeZonesController,
    StaticController,
    TelemetryController,
    WebhooksController
  }

  # After each path's own routes, `match :*` answers every other method with
  # `405` and the sorted `allow` list.

  # The website owns `/` in production (the reverse proxy serves it); without
  # a proxy in front, `/` leads to the web app. (`as:` because Phoenix
  # reserves the `static` helper name that `StaticController` would otherwise
  # generate.)
  get "/", StaticController, :root_redirect, as: :root_redirect
  match :*, "/", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  # User web app: My Pets, the live map and alerts.
  get "/app", StaticController, :index, as: :live_map
  match :*, "/app", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  # Platform admin console (the page is public; its API is admin only).
  get "/admin", StaticController, :admin, as: :admin_console
  match :*, "/admin", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  get "/static/*path", StaticController, :show, as: :live_map
  match :*, "/static/*path", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  get "/health", HealthController, :show
  match :*, "/health", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  # Owner sessions (accounts are created by Google or Apple sign-in, below).
  post "/api/v1/auth/logout", AuthController, :logout
  match :*, "/api/v1/auth/logout", ErrorController, :method_not_allowed, assigns: %{allow: "POST"}

  get "/api/v1/auth/me", AuthController, :me
  patch "/api/v1/auth/me", AuthController, :update_me

  match :*, "/api/v1/auth/me", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, PATCH"}

  get "/api/v1/auth/demo-accounts", AuthController, :demo_accounts

  match :*, "/api/v1/auth/demo-accounts", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  post "/api/v1/auth/demo-login", AuthController, :demo_login

  match :*, "/api/v1/auth/demo-login", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  # Development sign-in of local scripts (`DEV_AUTH_ENABLED` only).
  post "/api/v1/auth/dev-session", AuthController, :dev_session

  match :*, "/api/v1/auth/dev-session", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  # Sign in with Google and Apple (every response no-store).
  get "/api/v1/auth/providers", OAuthController, :providers

  match :*, "/api/v1/auth/providers", OAuthController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/auth/oauth/:provider/start", OAuthController, :start

  match :*, "/api/v1/auth/oauth/:provider/start", OAuthController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/auth/oauth/google/callback", OAuthController, :google_callback

  match :*, "/api/v1/auth/oauth/google/callback", OAuthController, :method_not_allowed,
    assigns: %{allow: "GET"}

  post "/api/v1/auth/oauth/apple/callback", OAuthController, :apple_callback

  match :*, "/api/v1/auth/oauth/apple/callback", OAuthController, :method_not_allowed,
    assigns: %{allow: "POST"}

  # The mobile app trades the code of a `return_to=mobile` sign-in for a session.
  post "/api/v1/auth/oauth/mobile-exchange", OAuthController, :mobile_exchange

  match :*, "/api/v1/auth/oauth/mobile-exchange", OAuthController, :method_not_allowed,
    assigns: %{allow: "POST"}

  # Community map.
  get "/api/v1/community/pets", CommunityController, :index

  match :*, "/api/v1/community/pets", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  # Community Lost & Found (public).
  get "/api/v1/community/reports", CommunityReportsController, :index
  post "/api/v1/community/reports", CommunityReportsController, :create

  match :*, "/api/v1/community/reports", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, POST"}

  get "/api/v1/community/reports/:id", CommunityReportsController, :show
  patch "/api/v1/community/reports/:id", CommunityReportsController, :update

  match :*, "/api/v1/community/reports/:id", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, PATCH"}

  get "/api/v1/community/reports/:id/photos/:photo_id", CommunityReportsController, :photo

  match :*,
        "/api/v1/community/reports/:id/photos/:photo_id",
        ErrorController,
        :method_not_allowed, assigns: %{allow: "GET"}

  post "/api/v1/community/reports/:id/resolve", CommunityReportsController, :resolve

  match :*, "/api/v1/community/reports/:id/resolve", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  post "/api/v1/community/reports/:id/updates", CommunityReportsController, :add_update

  match :*, "/api/v1/community/reports/:id/updates", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  post "/api/v1/community/reports/:id/flag", CommunityReportsController, :flag

  match :*, "/api/v1/community/reports/:id/flag", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  # Live updates (every method: the controller answers `405` itself).
  match :*, "/api/v1/community/ws", LiveSocketController, :community
  match :*, "/api/v1/ws", LiveSocketController, :account
  match :*, "/api/v1/devices/:id/ws", LiveSocketController, :device

  # Devices.
  get "/api/v1/devices", DevicesController, :index
  post "/api/v1/devices", DevicesController, :create

  match :*, "/api/v1/devices", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, POST"}

  get "/api/v1/devices/:id", DevicesController, :show
  delete "/api/v1/devices/:id", DevicesController, :delete

  match :*, "/api/v1/devices/:id", ErrorController, :method_not_allowed,
    assigns: %{allow: "DELETE, GET"}

  get "/api/v1/devices/:id/safe-zones", SafeZonesController, :index
  post "/api/v1/devices/:id/safe-zones", SafeZonesController, :create

  match :*, "/api/v1/devices/:id/safe-zones", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, POST"}

  patch "/api/v1/devices/:id/safe-zones/:zone_id", SafeZonesController, :update
  delete "/api/v1/devices/:id/safe-zones/:zone_id", SafeZonesController, :delete

  match :*, "/api/v1/devices/:id/safe-zones/:zone_id", ErrorController, :method_not_allowed,
    assigns: %{allow: "DELETE, PATCH"}

  get "/api/v1/devices/:id/config", DevicesController, :show_config
  patch "/api/v1/devices/:id/config", DevicesController, :update_config

  match :*, "/api/v1/devices/:id/config", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, PATCH"}

  patch "/api/v1/devices/:id/sharing", DevicesController, :update_sharing

  match :*, "/api/v1/devices/:id/sharing", ErrorController, :method_not_allowed,
    assigns: %{allow: "PATCH"}

  post "/api/v1/devices/:id/lost", DevicesController, :mark_lost
  delete "/api/v1/devices/:id/lost", DevicesController, :clear_lost

  match :*, "/api/v1/devices/:id/lost", ErrorController, :method_not_allowed,
    assigns: %{allow: "DELETE, POST"}

  patch "/api/v1/devices/:id/favorite", DevicesController, :update_favorite

  match :*, "/api/v1/devices/:id/favorite", ErrorController, :method_not_allowed,
    assigns: %{allow: "PATCH"}

  post "/api/v1/devices/:id/ring", DevicesController, :ring

  match :*, "/api/v1/devices/:id/ring", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  post "/api/v1/devices/:id/rotate-token", DevicesController, :rotate_token

  match :*, "/api/v1/devices/:id/rotate-token", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  get "/api/v1/devices/:id/latest", TelemetryController, :latest

  match :*, "/api/v1/devices/:id/latest", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/devices/:id/history", TelemetryController, :history

  match :*, "/api/v1/devices/:id/history", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/devices/:id/cells", TelemetryController, :cells

  match :*, "/api/v1/devices/:id/cells", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/devices/:id/alerts", AlertsController, :index

  match :*, "/api/v1/devices/:id/alerts", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  post "/api/v1/devices/:id/alerts/:alert_id/ack", AlertsController, :acknowledge

  match :*, "/api/v1/devices/:id/alerts/:alert_id/ack", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  # Alert delivery: Web Push, mobile push, webhooks and the delivery log.
  get "/api/v1/push/vapid-public-key", PushController, :vapid_public_key

  match :*, "/api/v1/push/vapid-public-key", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/push/subscriptions", PushController, :index
  post "/api/v1/push/subscriptions", PushController, :create

  match :*, "/api/v1/push/subscriptions", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, POST"}

  delete "/api/v1/push/subscriptions/:id", PushController, :delete

  match :*, "/api/v1/push/subscriptions/:id", ErrorController, :method_not_allowed,
    assigns: %{allow: "DELETE"}

  get "/api/v1/push/mobile-tokens", PushController, :index_mobile_tokens
  post "/api/v1/push/mobile-tokens", PushController, :create_mobile_token

  match :*, "/api/v1/push/mobile-tokens", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, POST"}

  delete "/api/v1/push/mobile-tokens/:id", PushController, :delete_mobile_token

  match :*, "/api/v1/push/mobile-tokens/:id", ErrorController, :method_not_allowed,
    assigns: %{allow: "DELETE"}

  get "/api/v1/webhooks", WebhooksController, :index
  post "/api/v1/webhooks", WebhooksController, :create

  match :*, "/api/v1/webhooks", ErrorController, :method_not_allowed,
    assigns: %{allow: "GET, POST"}

  patch "/api/v1/webhooks/:id", WebhooksController, :update
  delete "/api/v1/webhooks/:id", WebhooksController, :delete

  match :*, "/api/v1/webhooks/:id", ErrorController, :method_not_allowed,
    assigns: %{allow: "DELETE, PATCH"}

  post "/api/v1/webhooks/:id/rotate-secret", WebhooksController, :rotate_secret

  match :*, "/api/v1/webhooks/:id/rotate-secret", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  get "/api/v1/deliveries", DeliveriesController, :index

  match :*, "/api/v1/deliveries", ErrorController, :method_not_allowed, assigns: %{allow: "GET"}

  # Platform admin (cross-tenant, admins only; every response no-store).
  get "/api/v1/admin/overview", AdminController, :overview

  match :*, "/api/v1/admin/overview", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/admin/owners", AdminController, :owners

  match :*, "/api/v1/admin/owners", AdminController, :method_not_allowed, assigns: %{allow: "GET"}

  get "/api/v1/admin/owners/:id", AdminController, :owner

  match :*, "/api/v1/admin/owners/:id", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  patch "/api/v1/admin/owners/:id/role", AdminController, :update_owner_role

  match :*, "/api/v1/admin/owners/:id/role", AdminController, :method_not_allowed,
    assigns: %{allow: "PATCH"}

  post "/api/v1/admin/owners/:id/revoke-sessions", AdminController, :revoke_owner_sessions

  match :*, "/api/v1/admin/owners/:id/revoke-sessions", AdminController, :method_not_allowed,
    assigns: %{allow: "POST"}

  get "/api/v1/admin/devices", AdminController, :devices

  match :*, "/api/v1/admin/devices", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/admin/devices/:id", AdminController, :device

  match :*, "/api/v1/admin/devices/:id", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  get "/api/v1/admin/devices/:id/cells", AdminController, :device_cells

  match :*, "/api/v1/admin/devices/:id/cells", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  delete "/api/v1/admin/devices/:id/lost", AdminController, :clear_device_lost

  match :*, "/api/v1/admin/devices/:id/lost", AdminController, :method_not_allowed,
    assigns: %{allow: "DELETE"}

  get "/api/v1/admin/cells", AdminController, :cells

  match :*, "/api/v1/admin/cells", AdminController, :method_not_allowed, assigns: %{allow: "GET"}

  get "/api/v1/admin/cells/:rat/:mcc/:mnc/:tac/:cell_id", AdminController, :cell

  match :*,
        "/api/v1/admin/cells/:rat/:mcc/:mnc/:tac/:cell_id",
        AdminController,
        :method_not_allowed,
        assigns: %{allow: "GET"}

  get "/api/v1/admin/deliveries", AdminController, :deliveries

  match :*, "/api/v1/admin/deliveries", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  post "/api/v1/admin/deliveries/:id/retry", AdminController, :retry_delivery

  match :*, "/api/v1/admin/deliveries/:id/retry", AdminController, :method_not_allowed,
    assigns: %{allow: "POST"}

  get "/api/v1/admin/community-reports", AdminController, :community_reports

  match :*, "/api/v1/admin/community-reports", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  post "/api/v1/admin/community-reports/:id/remove", AdminController, :remove_community_report

  match :*, "/api/v1/admin/community-reports/:id/remove", AdminController, :method_not_allowed,
    assigns: %{allow: "POST"}

  get "/api/v1/admin/audit-logs", AdminController, :audit_logs

  match :*, "/api/v1/admin/audit-logs", AdminController, :method_not_allowed,
    assigns: %{allow: "GET"}

  match :*, "/api/v1/admin/*path", AdminController, :not_found

  # Collar uploads.
  post "/api/v1/telemetry", TelemetryController, :create
  match :*, "/api/v1/telemetry", ErrorController, :method_not_allowed, assigns: %{allow: "POST"}

  post "/api/v1/telemetry/batch", TelemetryController, :create_batch

  match :*, "/api/v1/telemetry/batch", ErrorController, :method_not_allowed,
    assigns: %{allow: "POST"}

  match :*, "/*path", ErrorController, :not_found
end
