import gleam/json
import pet_tracker/db
import pet_tracker/db/alerts
import pet_tracker/db/devices
import pet_tracker/domain/alert
import pet_tracker/domain/owner.{type Owner}
import pet_tracker/domain/query_params
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `GET /api/v1/devices/:id/alerts?limit=`
pub fn list(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_id, "Device id")
  use limit <- web.require_valid(
    query_params.parse_alerts_limit(wisp.get_query(request)),
  )
  use _device <- web.require_owned_device(context, owner, device_id)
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

/// `POST /api/v1/devices/:id/alerts/:alert_id/ack`
///
/// Idempotent: acknowledging again keeps the first `acknowledged_at`.
///
/// An alert of a device the caller does not own is `404 Alert not found`,
/// like an alert that does not exist.
pub fn acknowledge(
  request: Request,
  context: Context,
  raw_device_id: String,
  raw_alert_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_device_id, "Device id")
  use alert_id <- web.require_uuid(raw_alert_id, "Alert id")
  use <- require_owned_alert_device(context, owner, device_id)
  case alerts.acknowledge(context.db, device_id, alert_id) {
    Ok(acknowledged) -> {
      pubsub.publish(
        context.pubsub,
        pubsub.AlertAcknowledged(owner.id, acknowledged),
      )
      web.json_response(alert.to_json(acknowledged), 200)
    }
    Error(db.NotFound) -> web.not_found("Alert not found")
    Error(error) -> web.database_error(error)
  }
}

/// Like `web.require_owned_device`, but answering `404 Alert not found` so
/// the ack endpoint keeps a single not-found message.
fn require_owned_alert_device(
  context: Context,
  owner: Owner,
  device_id: Uuid,
  next: fn() -> Response,
) -> Response {
  case devices.get_owned(context.db, device_id, owner.id) {
    Ok(_device) -> next()
    Error(db.NotFound) -> web.not_found("Alert not found")
    Error(error) -> web.database_error(error)
  }
}
