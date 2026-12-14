import gleam/json
import pet_tracker/db/alerts
import pet_tracker/domain/alert
import pet_tracker/domain/query_params
import pet_tracker/domain/uuid
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `GET /api/v1/devices/:id/alerts?limit=`
pub fn list(request: Request, context: Context, raw_id: String) -> Response {
  use device_id <- web.require_uuid(raw_id, "Device id")
  use limit <- web.require_valid(
    query_params.parse_alerts_limit(wisp.get_query(request)),
  )
  use _device <- web.require_device(context, device_id)
  case alerts.list_for_device(context.db, device_id, limit) {
    Ok(found) ->
      json.object([
        #("device_id", uuid.to_json(device_id)),
        #("alerts", json.array(found, alert.to_json)),
      ])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}
