//// Safe zone endpoints, scoped to the caller's own devices (`404` for any
//// other device).

import gleam/json
import pet_tracker/db
import pet_tracker/db/safe_zones
import pet_tracker/domain/safe_zone
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `POST /api/v1/devices/:id/safe-zones`
pub fn create(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_id, "Device id")
  use payload <- web.require_json(request, safe_zone.request_decoder())
  use new <- web.require_valid(safe_zone.validate(payload))
  use _device <- web.require_owned_device(context, owner, device_id)
  case safe_zones.create(context.db, device_id, new) {
    Ok(zone) -> {
      pubsub.publish(context.pubsub, pubsub.SafeZoneCreated(owner.id, zone))
      web.json_response(safe_zone.to_json(zone), 201)
    }
    Error(db.NotFound) -> web.not_found("Device not found")
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id/safe-zones`
pub fn list(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_id, "Device id")
  use _device <- web.require_owned_device(context, owner, device_id)
  case safe_zones.list_for_device(context.db, device_id) {
    Ok(zones) ->
      json.object([#("safe_zones", json.array(zones, safe_zone.to_json))])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}

/// `PATCH /api/v1/devices/:id/safe-zones/:zone_id`
pub fn update(
  request: Request,
  context: Context,
  raw_device_id: String,
  raw_zone_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_device_id, "Device id")
  use zone_id <- web.require_uuid(raw_zone_id, "Safe zone id")
  use payload <- web.require_json(request, safe_zone.patch_decoder())
  use patch <- web.require_valid(safe_zone.validate_patch(payload))
  use _device <- web.require_owned_device(context, owner, device_id)
  case safe_zones.update(context.db, device_id, zone_id, patch) {
    Ok(zone) -> {
      pubsub.publish(context.pubsub, pubsub.SafeZoneUpdated(owner.id, zone))
      web.json_response(safe_zone.to_json(zone), 200)
    }
    Error(db.NotFound) -> web.not_found("Safe zone not found")
    Error(error) -> web.database_error(error)
  }
}

/// `DELETE /api/v1/devices/:id/safe-zones/:zone_id`
pub fn delete(
  request: Request,
  context: Context,
  raw_device_id: String,
  raw_zone_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_device_id, "Device id")
  use zone_id <- web.require_uuid(raw_zone_id, "Safe zone id")
  use _device <- web.require_owned_device(context, owner, device_id)
  case safe_zones.delete(context.db, device_id, zone_id) {
    Ok(Nil) -> {
      pubsub.publish(
        context.pubsub,
        pubsub.SafeZoneDeleted(
          owner_id: owner.id,
          device_id:,
          safe_zone_id: zone_id,
        ),
      )
      wisp.no_content()
    }
    Error(db.NotFound) -> web.not_found("Safe zone not found")
    Error(error) -> web.database_error(error)
  }
}
