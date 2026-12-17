//// Web Push endpoints: the VAPID public key and the caller's browser
//// subscriptions. Another owner's subscription answers `404`, exactly like
//// one that does not exist.

import gleam/json
import gleam/option.{None, Some}
import pet_tracker/db
import pet_tracker/db/push_subscriptions
import pet_tracker/domain/push_subscription
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `GET /api/v1/push/vapid-public-key`: the `applicationServerKey` for
/// `PushManager.subscribe`, or `503` when Web Push is disabled.
pub fn vapid_public_key(request: Request, context: Context) -> Response {
  use _owner <- web.require_owner(request, context)
  case context.vapid_public_key {
    Some(public_key) ->
      json.object([#("public_key", json.string(public_key))])
      |> web.json_response(200)
    None -> web_push_disabled()
  }
}

/// `GET /api/v1/push/subscriptions`
pub fn list(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  case push_subscriptions.list_for_owner(context.db, owner.id) {
    Ok(found) ->
      json.object([
        #("subscriptions", json.array(found, push_subscription.to_json)),
      ])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}

/// `POST /api/v1/push/subscriptions`: store a browser subscription, or
/// update the keys of the caller's subscription with the same endpoint.
pub fn create(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  use <- require_web_push(context)
  use payload <- web.require_json(request, push_subscription.request_decoder())
  use new <- web.require_valid(push_subscription.validate(
    payload,
    allow_insecure: context.allow_insecure_delivery_urls,
  ))
  case push_subscriptions.upsert(context.db, owner.id, new) {
    Ok(stored) -> web.json_response(push_subscription.to_json(stored), 201)
    Error(error) -> web.database_error(error)
  }
}

/// `DELETE /api/v1/push/subscriptions/:id`
pub fn delete(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Subscription id")
  case push_subscriptions.delete(context.db, owner.id, id) {
    Ok(Nil) -> wisp.no_content()
    Error(db.NotFound) -> web.not_found("Push subscription not found")
    Error(error) -> web.database_error(error)
  }
}

fn require_web_push(context: Context, next: fn() -> Response) -> Response {
  case context.vapid_public_key {
    Some(_) -> next()
    None -> web_push_disabled()
  }
}

fn web_push_disabled() -> Response {
  web.error_response(
    503,
    "Web Push is not configured: set VAPID_PUBLIC_KEY and VAPID_PRIVATE_KEY",
  )
}
