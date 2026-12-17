//// Webhook endpoints, scoped to the caller: another owner's webhook answers
//// `404`, exactly like one that does not exist. The signing secret appears
//// only in the responses that create a webhook or rotate its secret.

import gleam/json
import pet_tracker/db
import pet_tracker/db/webhooks
import pet_tracker/domain/webhook
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `GET /api/v1/webhooks`
pub fn list(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  case webhooks.list_for_owner(context.db, owner.id) {
    Ok(found) ->
      json.object([#("webhooks", json.array(found, webhook.to_json))])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}

/// `POST /api/v1/webhooks`
pub fn create(request: Request, context: Context) -> Response {
  use owner <- web.require_owner(request, context)
  use payload <- web.require_json(request, webhook.request_decoder())
  use new <- web.require_valid(webhook.validate(
    payload,
    allow_insecure: context.allow_insecure_delivery_urls,
  ))
  case webhooks.create(context.db, owner.id, new, webhook.generate_secret()) {
    Ok(created) ->
      webhook.created_to_json(created)
      |> web.json_response(201)
      |> web.no_store
    Error(error) -> web.database_error(error)
  }
}

/// `PATCH /api/v1/webhooks/:id`: change `name`, `url` or `active`.
pub fn update(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Webhook id")
  use payload <- web.require_json(request, webhook.patch_decoder())
  use patch <- web.require_valid(webhook.validate_patch(
    payload,
    allow_insecure: context.allow_insecure_delivery_urls,
  ))
  case webhooks.update(context.db, owner.id, id, patch) {
    Ok(updated) -> web.json_response(webhook.to_json(updated), 200)
    Error(db.NotFound) -> web.not_found("Webhook not found")
    Error(error) -> web.database_error(error)
  }
}

/// `POST /api/v1/webhooks/:id/rotate-secret`: the old secret stops signing
/// immediately.
pub fn rotate_secret(
  request: Request,
  context: Context,
  raw_id: String,
) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Webhook id")
  case
    webhooks.rotate_secret(context.db, owner.id, id, webhook.generate_secret())
  {
    Ok(rotated) ->
      webhook.created_to_json(rotated)
      |> web.json_response(200)
      |> web.no_store
    Error(db.NotFound) -> web.not_found("Webhook not found")
    Error(error) -> web.database_error(error)
  }
}

/// `DELETE /api/v1/webhooks/:id`
pub fn delete(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use id <- web.require_uuid(raw_id, "Webhook id")
  case webhooks.delete(context.db, owner.id, id) {
    Ok(Nil) -> wisp.no_content()
    Error(db.NotFound) -> web.not_found("Webhook not found")
    Error(error) -> web.database_error(error)
  }
}
