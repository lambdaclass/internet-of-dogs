//// The caller's alert deliveries (Web Push and webhooks), for checking
//// what reached where.

import gleam/json
import pet_tracker/db/deliveries
import pet_tracker/domain/delivery
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `GET /api/v1/deliveries?alert_id=&status=&limit=`, newest first.
pub fn list(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  use query <- web.require_valid(
    delivery.parse_list_query(wisp.get_query(request)),
  )
  case deliveries.list_for_owner(context.db, owner.id, query) {
    Ok(found) ->
      json.object([#("deliveries", json.array(found, delivery.to_json))])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}
