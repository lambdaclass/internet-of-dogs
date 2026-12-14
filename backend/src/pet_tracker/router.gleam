import gleam/http.{Delete, Get, Patch, Post}
import gleam/http/request
import pet_tracker/handlers/alerts
import pet_tracker/handlers/devices
import pet_tracker/handlers/health
import pet_tracker/handlers/safe_zones
import pet_tracker/handlers/telemetry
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

    ["api", "v1", "devices"], Get -> devices.list(context)
    ["api", "v1", "devices"], Post -> devices.create(request, context)
    ["api", "v1", "devices"], _ -> web.method_not_allowed([Get, Post])

    ["api", "v1", "devices", id], Get -> devices.show(context, id)
    ["api", "v1", "devices", id], Delete -> devices.delete(context, id)
    ["api", "v1", "devices", _], _ -> web.method_not_allowed([Get, Delete])

    ["api", "v1", "devices", id, "safe-zones"], Get ->
      safe_zones.list(context, id)
    ["api", "v1", "devices", id, "safe-zones"], Post ->
      safe_zones.create(request, context, id)
    ["api", "v1", "devices", _, "safe-zones"], _ ->
      web.method_not_allowed([Get, Post])

    ["api", "v1", "devices", id, "safe-zones", zone_id], Patch ->
      safe_zones.update(request, context, id, zone_id)
    ["api", "v1", "devices", id, "safe-zones", zone_id], Delete ->
      safe_zones.delete(context, id, zone_id)
    ["api", "v1", "devices", _, "safe-zones", _], _ ->
      web.method_not_allowed([Patch, Delete])

    ["api", "v1", "devices", id, "config"], Get ->
      devices.show_config(context, id)
    ["api", "v1", "devices", id, "config"], Patch ->
      devices.update_config(request, context, id)
    ["api", "v1", "devices", _, "config"], _ ->
      web.method_not_allowed([Get, Patch])

    ["api", "v1", "devices", id, "rotate-token"], Post ->
      devices.rotate_token(context, id)
    ["api", "v1", "devices", _, "rotate-token"], _ ->
      web.method_not_allowed([Post])

    ["api", "v1", "devices", id, "latest"], Get -> telemetry.latest(context, id)
    ["api", "v1", "devices", _, "latest"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices", id, "history"], Get ->
      telemetry.history(request, context, id)
    ["api", "v1", "devices", _, "history"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices", id, "alerts"], Get ->
      alerts.list(request, context, id)
    ["api", "v1", "devices", _, "alerts"], _ -> web.method_not_allowed([Get])

    ["api", "v1", "devices", id, "alerts", alert_id, "ack"], Post ->
      alerts.acknowledge(context, id, alert_id)
    ["api", "v1", "devices", _, "alerts", _, "ack"], _ ->
      web.method_not_allowed([Post])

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
