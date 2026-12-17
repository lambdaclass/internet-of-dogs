//// Path and method dispatch.
////
//// Public routes: `/`, `/static/*`, `/health`, `/api/v1/auth/register`,
//// `/api/v1/auth/login`, `/api/v1/auth/demo-accounts` (`404` unless
//// `DEMO_MODE` is on), and the collar telemetry endpoints (authenticated by
//// the collar's own `ptk_` token). Every other `/api/v1` route requires an
//// owner session; the handlers check it with `web.require_owner`.

import gleam/http.{Delete, Get, Patch, Post}
import gleam/http/request
import pet_tracker/handlers/alerts
import pet_tracker/handlers/auth
import pet_tracker/handlers/community
import pet_tracker/handlers/deliveries
import pet_tracker/handlers/devices
import pet_tracker/handlers/health
import pet_tracker/handlers/push
import pet_tracker/handlers/safe_zones
import pet_tracker/handlers/telemetry
import pet_tracker/handlers/webhooks
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

pub fn handle_request(request: Request, context: Context) -> Response {
  use request <- web.middleware(request)

  case wisp.path_segments(request), request.method {
    // Live map frontend. HEAD is answered as GET by the middleware.
    [], Get -> serve_index(request, context)
    [], _ -> web.method_not_allowed([Get])

    ["static", ..], Get ->
      wisp.serve_static(
        request,
        under: "/static",
        from: context.static_dir,
        next: fn() { web.not_found("Not found") },
      )
    ["static", ..], _ -> web.method_not_allowed([Get])

    ["health"], Get -> health.show(context)
    ["health"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "auth", "register"], Post -> auth.register(request, context)
    ["api", "v1", "auth", "register"], _ -> web.method_not_allowed([Post])

    ["api", "v1", "auth", "login"], Post -> auth.login(request, context)
    ["api", "v1", "auth", "login"], _ -> web.method_not_allowed([Post])

    ["api", "v1", "auth", "logout"], Post -> auth.logout(request, context)
    ["api", "v1", "auth", "logout"], _ -> web.method_not_allowed([Post])

    ["api", "v1", "auth", "me"], Get -> auth.me(request, context)
    ["api", "v1", "auth", "me"], Patch -> auth.update_me(request, context)
    ["api", "v1", "auth", "me"], _ -> web.method_not_allowed([Get, Patch])

    ["api", "v1", "auth", "demo-accounts"], Get -> auth.demo_accounts(context)
    ["api", "v1", "auth", "demo-accounts"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "community", "pets"], Get -> community.list(request, context)
    ["api", "v1", "community", "pets"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices"], Get -> devices.list(request, context)
    ["api", "v1", "devices"], Post -> devices.create(request, context)
    ["api", "v1", "devices"], _ -> web.method_not_allowed([Get, Post])

    ["api", "v1", "devices", id], Get -> devices.show(request, context, id)
    ["api", "v1", "devices", id], Delete -> devices.delete(request, context, id)
    ["api", "v1", "devices", _], _ -> web.method_not_allowed([Get, Delete])

    ["api", "v1", "devices", id, "safe-zones"], Get ->
      safe_zones.list(request, context, id)
    ["api", "v1", "devices", id, "safe-zones"], Post ->
      safe_zones.create(request, context, id)
    ["api", "v1", "devices", _, "safe-zones"], _ ->
      web.method_not_allowed([Get, Post])

    ["api", "v1", "devices", id, "safe-zones", zone_id], Patch ->
      safe_zones.update(request, context, id, zone_id)
    ["api", "v1", "devices", id, "safe-zones", zone_id], Delete ->
      safe_zones.delete(request, context, id, zone_id)
    ["api", "v1", "devices", _, "safe-zones", _], _ ->
      web.method_not_allowed([Patch, Delete])

    ["api", "v1", "devices", id, "config"], Get ->
      devices.show_config(request, context, id)
    ["api", "v1", "devices", id, "config"], Patch ->
      devices.update_config(request, context, id)
    ["api", "v1", "devices", _, "config"], _ ->
      web.method_not_allowed([Get, Patch])

    ["api", "v1", "devices", id, "sharing"], Patch ->
      devices.update_sharing(request, context, id)
    ["api", "v1", "devices", _, "sharing"], _ -> web.method_not_allowed([Patch])

    ["api", "v1", "devices", id, "lost"], Post ->
      devices.mark_lost(request, context, id)
    ["api", "v1", "devices", id, "lost"], Delete ->
      devices.clear_lost(request, context, id)
    ["api", "v1", "devices", _, "lost"], _ ->
      web.method_not_allowed([Post, Delete])

    ["api", "v1", "devices", id, "rotate-token"], Post ->
      devices.rotate_token(request, context, id)
    ["api", "v1", "devices", _, "rotate-token"], _ ->
      web.method_not_allowed([Post])

    ["api", "v1", "devices", id, "latest"], Get ->
      telemetry.latest(request, context, id)
    ["api", "v1", "devices", _, "latest"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices", id, "history"], Get ->
      telemetry.history(request, context, id)
    ["api", "v1", "devices", _, "history"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices", id, "alerts"], Get ->
      alerts.list(request, context, id)
    ["api", "v1", "devices", _, "alerts"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices", id, "alerts", alert_id, "ack"], Post ->
      alerts.acknowledge(request, context, id, alert_id)
    ["api", "v1", "devices", _, "alerts", _, "ack"], _ ->
      web.method_not_allowed([Post])

    ["api", "v1", "push", "vapid-public-key"], Get ->
      push.vapid_public_key(request, context)
    ["api", "v1", "push", "vapid-public-key"], _ ->
      web.method_not_allowed([Get])

    ["api", "v1", "push", "subscriptions"], Get -> push.list(request, context)
    ["api", "v1", "push", "subscriptions"], Post ->
      push.create(request, context)
    ["api", "v1", "push", "subscriptions"], _ ->
      web.method_not_allowed([Get, Post])

    ["api", "v1", "push", "subscriptions", id], Delete ->
      push.delete(request, context, id)
    ["api", "v1", "push", "subscriptions", _], _ ->
      web.method_not_allowed([Delete])

    ["api", "v1", "webhooks"], Get -> webhooks.list(request, context)
    ["api", "v1", "webhooks"], Post -> webhooks.create(request, context)
    ["api", "v1", "webhooks"], _ -> web.method_not_allowed([Get, Post])

    ["api", "v1", "webhooks", id], Patch ->
      webhooks.update(request, context, id)
    ["api", "v1", "webhooks", id], Delete ->
      webhooks.delete(request, context, id)
    ["api", "v1", "webhooks", _], _ -> web.method_not_allowed([Patch, Delete])

    ["api", "v1", "webhooks", id, "rotate-secret"], Post ->
      webhooks.rotate_secret(request, context, id)
    ["api", "v1", "webhooks", _, "rotate-secret"], _ ->
      web.method_not_allowed([Post])

    ["api", "v1", "deliveries"], Get -> deliveries.list(request, context)
    ["api", "v1", "deliveries"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "telemetry"], Post -> telemetry.create(request, context)
    ["api", "v1", "telemetry"], _ -> web.method_not_allowed([Post])

    ["api", "v1", "telemetry", "batch"], Post ->
      telemetry.create_batch(request, context)
    ["api", "v1", "telemetry", "batch"], _ -> web.method_not_allowed([Post])

    _, _ -> web.not_found("Not found")
  }
}

/// Serve `priv/static/index.html` for `GET /`, reusing `serve_static` for the
/// content type and ETag handling.
fn serve_index(request: Request, context: Context) -> Response {
  let index = request.Request(..request, path: "/static/index.html")
  use <- wisp.serve_static(index, under: "/static", from: context.static_dir)
  web.not_found("Not found")
}
