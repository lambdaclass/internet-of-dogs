//// Device endpoints. Every route requires an owner session and only ever
//// touches the caller's own devices: another owner's device answers `404`,
//// exactly like one that does not exist.

import gleam/json
import gleam/time/timestamp
import pet_tracker/db
import pet_tracker/db/devices
import pet_tracker/domain/device
import pet_tracker/domain/device_config
import pet_tracker/domain/device_token
import pet_tracker/domain/owner.{type Owner}
import pet_tracker/domain/sharing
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
  use owner <- web.require_owner(request, context)
  use payload <- web.require_json(request, device.request_decoder())
  use new <- web.require_valid(device.validate(payload))
  let token = device_token.generate()
  case devices.create(context.db, owner.id, new, device_token.hash(token)) {
    Ok(created) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceCreated(owner.id, created))
      device.with_token_to_json(created, token)
      |> web.json_response(201)
      |> web.no_store
    }
    Error(db.Conflict) ->
      web.conflict("A device with this hardware_id already exists")
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices`: the caller's devices only.
pub fn list(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  case devices.list_for_owner(context.db, owner.id) {
    Ok(all) ->
      json.object([#("devices", json.array(all, device.to_json))])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id`
pub fn show(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  use found <- web.require_owned_device(context, owner, id)
  web.json_response(device.to_json(found), 200)
}

/// `DELETE /api/v1/devices/:id`
pub fn delete(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  case devices.delete(context.db, id, owner.id) {
    Ok(devices.Deleted(was_published:, ..)) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceDeleted(owner.id, id))
      case was_published {
        True ->
          pubsub.publish(
            context.pubsub,
            pubsub.CommunityPetRemoved(owner_id: owner.id, pet_id: id),
          )
        False -> Nil
      }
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
pub fn rotate_token(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  let token = device_token.generate()
  case
    devices.set_token_hash(context.db, id, owner.id, device_token.hash(token))
  {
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
pub fn show_config(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  use found <- web.require_owned_device(context, owner, id)
  web.json_response(device_config.to_json(found.config), 200)
}

/// `PATCH /api/v1/devices/:id/config`
///
/// The configuration, including `tracking_mode`, is private: `live` is only
/// the collar's wake cadence, so no change here ever affects or publishes
/// anything on the community map. Reporting a pet lost is
/// `POST /api/v1/devices/:id/lost`.
pub fn update_config(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  use payload <- web.require_json(request, device_config.patch_decoder())
  use patch <- web.require_valid(device_config.validate_patch(payload))
  case devices.update_config(context.db, id, owner.id, patch) {
    Ok(devices.Change(after:, ..)) -> {
      pubsub.publish(
        context.pubsub,
        pubsub.ConfigUpdated(owner.id, after.config),
      )
      web.json_response(device_config.to_json(after.config), 200)
    }
    Error(devices.InvalidConfig(message)) -> web.bad_request(message)
    Error(devices.ConfigDbError(db.NotFound)) ->
      web.not_found("Device not found")
    Error(devices.ConfigDbError(error)) -> web.database_error(error)
  }
}

/// `PATCH /api/v1/devices/:id/sharing`
pub fn update_sharing(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  use payload <- web.require_json(request, sharing.patch_decoder())
  use patch <- web.require_valid(sharing.validate_patch(payload))
  devices.update_sharing(
    context.db,
    id,
    owner.id,
    patch,
    now: timestamp.system_time(),
    secret_key_base: context.secret_key_base,
  )
  |> respond_updated(context, owner, always_publish: True)
}

/// `POST /api/v1/devices/:id/lost` with an optional body
/// `{"ttl_hours": 1..168}` (default 24).
///
/// Reports the pet lost: other owners see it at its exact position for
/// `ttl_hours` (unless it is `private`), and the collar switches to `live`
/// cadence. Reporting a pet that is already lost renews the report.
pub fn mark_lost(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  use payload <- web.optional_json(
    request,
    device.lost_request_decoder(),
    device.empty_lost_request,
  )
  use ttl_hours <- web.require_valid(device.validate_lost_request(payload))
  devices.mark_lost(
    context.db,
    id,
    owner.id,
    now: timestamp.system_time(),
    ttl_hours:,
    secret_key_base: context.secret_key_base,
  )
  |> respond_updated(context, owner, always_publish: False)
}

/// `DELETE /api/v1/devices/:id/lost`: the pet was found. Clears the lost
/// report, takes the exact position off the community map, and puts a pet
/// that was reported lost back into `normal` cadence. Succeeds (and changes
/// nothing) for a pet that is not lost.
pub fn clear_lost(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Device id")
  devices.clear_lost(
    context.db,
    id,
    owner.id,
    now: timestamp.system_time(),
    secret_key_base: context.secret_key_base,
  )
  |> respond_updated(context, owner, always_publish: False)
}

/// Publish a committed sharing or lost update and answer with the device:
/// `device_updated` (always for sharing, otherwise only if the device
/// changed), then `config_updated` if its configuration changed, both to the
/// owner only; then the community event, if what other owners see changed.
fn respond_updated(
  result: Result(devices.Updated, db.DbError),
  context: Context,
  owner: Owner,
  always_publish always_publish: Bool,
) -> Response {
  case result {
    Ok(devices.Updated(before:, after:, community:)) -> {
      case always_publish || before != after {
        True ->
          pubsub.publish(context.pubsub, pubsub.DeviceUpdated(owner.id, after))
        False -> Nil
      }
      case before.config == after.config {
        True -> Nil
        False ->
          pubsub.publish(
            context.pubsub,
            pubsub.ConfigUpdated(owner.id, after.config),
          )
      }
      pubsub.publish_community(context.pubsub, owner.id, after.id, community)
      web.json_response(device.to_json(after), 200)
    }
    Error(db.NotFound) -> web.not_found("Device not found")
    Error(error) -> web.database_error(error)
  }
}
