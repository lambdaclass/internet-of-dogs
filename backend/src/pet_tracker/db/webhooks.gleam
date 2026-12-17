//// Owner webhooks. Every query is scoped to the owner, so another owner's
//// webhook behaves exactly like one that does not exist (`NotFound`).

import gleam/dynamic/decode.{type Decoder}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/webhook.{
  type NewWebhook, type Webhook, type WebhookPatch, Webhook,
}
import pog

/// The columns decoded by `decoder`, in order.
const columns = "id::text, owner_id::text, name, url, secret, active, created_at"

pub fn create(
  conn: pog.Connection,
  owner_id: Uuid,
  new: NewWebhook,
  secret: String,
) -> Result(Webhook, DbError) {
  pog.query(
    "INSERT INTO webhooks (owner_id, name, url, secret, active) "
    <> "VALUES ($1, $2, $3, $4, $5) RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.text(new.name))
  |> pog.parameter(pog.text(new.url))
  |> pog.parameter(pog.text(secret))
  |> pog.parameter(pog.bool(new.active))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// An owner's webhooks, oldest first.
pub fn list_for_owner(
  conn: pog.Connection,
  owner_id: Uuid,
) -> Result(List(Webhook), DbError) {
  pog.query(
    "SELECT "
    <> columns
    <> " FROM webhooks WHERE owner_id = $1 "
    <> "ORDER BY created_at, id",
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

/// Apply a validated patch. Fields the patch leaves out keep their value.
pub fn update(
  conn: pog.Connection,
  owner_id: Uuid,
  id: Uuid,
  patch: WebhookPatch,
) -> Result(Webhook, DbError) {
  pog.query(
    "UPDATE webhooks SET name = COALESCE($3, name), url = COALESCE($4, url), "
    <> "active = COALESCE($5, active) WHERE id = $1 AND owner_id = $2 "
    <> "RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.nullable(pog.text, patch.name))
  |> pog.parameter(pog.nullable(pog.text, patch.url))
  |> pog.parameter(pog.nullable(pog.bool, patch.active))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Replace a webhook's secret. Deliveries already in flight were signed
/// with the old one; every later attempt uses the new one.
pub fn rotate_secret(
  conn: pog.Connection,
  owner_id: Uuid,
  id: Uuid,
  secret: String,
) -> Result(Webhook, DbError) {
  pog.query(
    "UPDATE webhooks SET secret = $3 WHERE id = $1 AND owner_id = $2 "
    <> "RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.text(secret))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Delete a webhook. Its pending deliveries are dead lettered when the
/// worker next claims them.
pub fn delete(
  conn: pog.Connection,
  owner_id: Uuid,
  id: Uuid,
) -> Result(Nil, DbError) {
  pog.query("DELETE FROM webhooks WHERE id = $1 AND owner_id = $2")
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.execute(conn)
  |> db.affected_some
}

fn decoder() -> Decoder(Webhook) {
  use id <- decode.field(0, uuid.decoder())
  use owner_id <- decode.field(1, uuid.decoder())
  use name <- decode.field(2, decode.string)
  use url <- decode.field(3, decode.string)
  use secret <- decode.field(4, decode.string)
  use active <- decode.field(5, decode.bool)
  use created_at <- decode.field(6, db.timestamptz_decoder())
  decode.success(Webhook(
    id:,
    owner_id:,
    name:,
    url:,
    secret:,
    active:,
    created_at:,
  ))
}
