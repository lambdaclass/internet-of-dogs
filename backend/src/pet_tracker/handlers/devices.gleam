import gleam/json
import pet_tracker/db
import pet_tracker/db/devices
import pet_tracker/domain/device
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `POST /api/v1/devices`
pub fn create(request: Request, context: Context) -> Response {
  use payload <- web.require_json(request, device.request_decoder())
  use new <- web.require_valid(device.validate(payload))
  case devices.create(context.db, new) {
    Ok(created) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceCreated(created))
      web.json_response(device.to_json(created), 201)
    }
    Error(db.Conflict) ->
      web.conflict("A device with this hardware_id already exists")
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices`
pub fn list(context: Context) -> Response {
  case devices.list(context.db) {
    Ok(all) ->
      json.object([#("devices", json.array(all, device.to_json))])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id`
pub fn show(context: Context, raw_id: String) -> Response {
  use id <- web.require_uuid(raw_id, "Device id")
  use found <- web.require_device(context, id)
  web.json_response(device.to_json(found), 200)
}

/// `DELETE /api/v1/devices/:id`
pub fn delete(context: Context, raw_id: String) -> Response {
  use id <- web.require_uuid(raw_id, "Device id")
  case devices.delete(context.db, id) {
    Ok(Nil) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceDeleted(id))
      wisp.no_content()
    }
    Error(db.NotFound) -> web.not_found("Device not found")
    Error(error) -> web.database_error(error)
  }
}
