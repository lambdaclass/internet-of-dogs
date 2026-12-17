//// Owner Web Push subscriptions. Every query is scoped to the owner, so
//// another owner's subscription behaves exactly like one that does not
//// exist (`NotFound`).

import gleam/dynamic/decode.{type Decoder}
import pet_tracker/db.{type DbError}
import pet_tracker/domain/push_subscription.{
  type NewPushSubscription, type PushSubscription, PushSubscription,
}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The columns decoded by `decoder`, in order.
const columns = "id::text, owner_id::text, endpoint, p256dh, auth, user_agent,
  created_at"

/// Store a subscription. Subscribing the same endpoint again (a browser
/// renewing its keys) updates the existing row and keeps its id.
pub fn upsert(
  conn: pog.Connection,
  owner_id: Uuid,
  new: NewPushSubscription,
) -> Result(PushSubscription, DbError) {
  pog.query(
    "INSERT INTO push_subscriptions (owner_id, endpoint, p256dh, auth, user_agent)
     VALUES ($1, $2, $3, $4, $5)
     ON CONFLICT (owner_id, endpoint) DO UPDATE
       SET p256dh = EXCLUDED.p256dh,
           auth = EXCLUDED.auth,
           user_agent = EXCLUDED.user_agent
     RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.text(new.endpoint))
  |> pog.parameter(pog.text(new.p256dh))
  |> pog.parameter(pog.text(new.auth))
  |> pog.parameter(pog.nullable(pog.text, new.user_agent))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// An owner's subscriptions, oldest first.
pub fn list_for_owner(
  conn: pog.Connection,
  owner_id: Uuid,
) -> Result(List(PushSubscription), DbError) {
  pog.query(
    "SELECT "
    <> columns
    <> " FROM push_subscriptions WHERE owner_id = $1 "
    <> "ORDER BY created_at, id",
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

pub fn delete(
  conn: pog.Connection,
  owner_id: Uuid,
  id: Uuid,
) -> Result(Nil, DbError) {
  pog.query("DELETE FROM push_subscriptions WHERE id = $1 AND owner_id = $2")
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.execute(conn)
  |> db.affected_some
}

fn decoder() -> Decoder(PushSubscription) {
  use id <- decode.field(0, uuid.decoder())
  use owner_id <- decode.field(1, uuid.decoder())
  use endpoint <- decode.field(2, decode.string)
  use p256dh <- decode.field(3, decode.string)
  use auth <- decode.field(4, decode.string)
  use user_agent <- decode.field(5, decode.optional(decode.string))
  use created_at <- decode.field(6, db.timestamptz_decoder())
  decode.success(PushSubscription(
    id:,
    owner_id:,
    endpoint:,
    p256dh:,
    auth:,
    user_agent:,
    created_at:,
  ))
}
