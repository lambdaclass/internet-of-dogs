import gleam/json
import pet_tracker/db
import pet_tracker/db/devices
import pet_tracker/domain/device
import pet_tracker/domain/device_config
import pet_tracker/domain/device_token
import pet_tracker/domain/uuid
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `POST /api/v1/devices`
///
/// The response is the only place the new collar token ever appears: only
/// its SHA-256 digest is stored, and the `device_created` event carries the
/// device without it.
pub fn create(request: Request, context: Context) -> Response {
  use payload <- web.require_json(request, device.request_decoder())
  use new <- web.require_valid(device.validate(payload))
  let token = device_token.generate()
  case devices.create(context.db, new, device_token.hash(token)) {
    Ok(created) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceCreated(created))
      device.with_token_to_json(created, token)
      |> web.json_response(201)
      |> web.no_store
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

/// `POST /api/v1/devices/:id/rotate-token`
///
/// Replaces the collar token; the previous one stops working immediately.
/// Nothing is broadcast, so the new token only reaches the caller.
pub fn rotate_token(context: Context, raw_id: String) -> Response {
  use id <- web.require_uuid(raw_id, "Device id")
  let token = device_token.generate()
  case devices.set_token_hash(context.db, id, device_token.hash(token)) {
    Ok(Nil) ->
      json.object([
        #("device_id", uuid.to_json(id)),
        #("device_token", json.string(token)),
      ])
      |> web.json_response(200)
      |> web.no_store
    Error(db.NotFound) -> web.not_found("Device not found")
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id/config`
pub fn show_config(context: Context, raw_id: String) -> Response {
  use id <- web.require_uuid(raw_id, "Device id")
  use found <- web.require_device(context, id)
  web.json_response(device_config.to_json(found.config), 200)
}

/// `PATCH /api/v1/devices/:id/config`
pub fn update_config(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use id <- web.require_uuid(raw_id, "Device id")
  use payload <- web.require_json(request, device_config.patch_decoder())
  use patch <- web.require_valid(device_config.validate_patch(payload))
  case devices.update_config(context.db, id, patch) {
    Ok(config) -> {
      pubsub.publish(context.pubsub, pubsub.ConfigUpdated(config))
      web.json_response(device_config.to_json(config), 200)
    }
    Error(devices.InvalidConfig(message)) -> web.bad_request(message)
    Error(devices.ConfigDbError(db.NotFound)) ->
      web.not_found("Device not found")
    Error(devices.ConfigDbError(error)) -> web.database_error(error)
  }
}
