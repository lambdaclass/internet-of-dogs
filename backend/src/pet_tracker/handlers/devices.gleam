//// Device endpoints. Every route requires an owner session and only ever
//// touches the caller's own devices: another owner's device answers `404`,
//// exactly like one that does not exist.

import gleam/json
import gleam/option.{None, Some}
import pet_tracker/db
import pet_tracker/db/community as community_db
import pet_tracker/db/devices
import pet_tracker/domain/community
import pet_tracker/domain/device.{type Device}
import pet_tracker/domain/device_config
import pet_tracker/domain/device_token
import pet_tracker/domain/sharing
import pet_tracker/domain/uuid.{type Uuid}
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
    Ok(devices.Deleted(device: deleted, had_location:)) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceDeleted(owner.id, id))
      let was_visible =
        had_location
        && community.is_visible_on_community_map(
          deleted.map_visibility,
          deleted.config.tracking_mode,
        )
      case was_visible {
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
/// Switching into or out of `live` (lost) mode also changes how, and for
/// `lost_only` devices whether, other owners see the pet, so it publishes
/// the matching community event.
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
    Ok(devices.Change(before:, after:)) -> {
      pubsub.publish(
        context.pubsub,
        pubsub.ConfigUpdated(owner.id, after.config),
      )
      case before.config.tracking_mode == after.config.tracking_mode {
        True -> Nil
        False -> publish_community_change(context, before, id)
      }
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
  case devices.update_sharing(context.db, id, owner.id, patch) {
    Ok(devices.Change(before:, after:)) -> {
      pubsub.publish(context.pubsub, pubsub.DeviceUpdated(owner.id, after))
      publish_community_change(context, before, id)
      web.json_response(device.to_json(after), 200)
    }
    Error(db.NotFound) -> web.not_found("Device not found")
    Error(error) -> web.database_error(error)
  }
}

/// Tell other owners how a device now looks on the community map, given how
/// it was set up before a change: `community_pet_updated` if it is visible
/// now, `community_pet_removed` if it was visible and no longer is.
fn publish_community_change(context: Context, before: Device, id: Uuid) -> Nil {
  case community_db.snapshot(context.db, id) {
    Ok(snapshot) -> {
      let was_visible =
        option.is_some(snapshot.last_location)
        && community.is_visible_on_community_map(
          before.map_visibility,
          before.config.tracking_mode,
        )
      case
        community.from_device_snapshot(snapshot, context.secret_key_base),
        was_visible
      {
        Some(pet), _ ->
          pubsub.publish(
            context.pubsub,
            pubsub.CommunityPetUpdated(owner_id: snapshot.owner_id, pet:),
          )
        None, True ->
          pubsub.publish(
            context.pubsub,
            pubsub.CommunityPetRemoved(owner_id: snapshot.owner_id, pet_id: id),
          )
        None, False -> Nil
      }
    }
    // The device was deleted in the meantime (its deletion publishes the
    // removal) or the lookup failed; the write itself has succeeded.
    Error(_) -> Nil
  }
}
