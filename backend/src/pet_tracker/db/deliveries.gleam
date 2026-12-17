//// The `alert_deliveries` outbox (see `pet_tracker/domain/delivery`).
////
//// `enqueue_for_alert` runs inside the telemetry transaction that stores
//// the alert. The delivery worker then repeatedly `claim_due`s a batch and
//// `record_result`s each attempt.
////
//// Claiming leases rows instead of holding locks during the HTTP requests:
//// a single statement picks due rows with `FOR UPDATE SKIP LOCKED` and
//// moves their `next_attempt_at` past the lease, so no other worker (in
//// this or another API instance) claims them while they are in flight. If
//// the worker dies mid-request, the lease runs out and the delivery is
//// retried: delivery is at least once.

import gleam/dynamic/decode.{type Decoder}
import gleam/list
import gleam/option.{type Option, Some}
import gleam/result
import pet_tracker/db.{type DbError}
import pet_tracker/db/alerts
import pet_tracker/domain/alert.{type Alert}
import pet_tracker/domain/delivery.{
  type AttemptOutcome, type Claimed, type Decision, type Delivery,
  type ListQuery, type Target, Claimed, DeadLetter, Delivered, Delivery,
  MarkDeadLetter, MarkDelivered, Pending, PushTarget, ScheduleRetry,
  WebhookTarget,
}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The delivery columns `decoder` reads, qualified with the alias `d`.
const columns = "d.id::text, d.owner_id::text, d.alert_id::text, d.channel,
  d.target_id::text, d.idempotency_key, d.status, d.attempts, d.max_attempts,
  d.next_attempt_at, d.last_status_code, d.last_error, d.created_at,
  d.delivered_at, d.dead_lettered_at"

/// How many columns `columns` has.
const column_count = 15

/// Insert one pending delivery per push subscription and per active webhook
/// of `owner_id` for a new alert, keyed by the alert id. Run it in the
/// transaction that stores the alert. Returns how many were enqueued.
pub fn enqueue_for_alert(
  tx: pog.Connection,
  owner_id: Uuid,
  alert_id: Uuid,
  max_attempts: Int,
) -> Result(Int, DbError) {
  pog.query(
    "INSERT INTO alert_deliveries
       (owner_id, alert_id, channel, target_id, idempotency_key, max_attempts)
     SELECT $1::uuid, $2::uuid, 'web_push', ps.id, $3::text, $4::int
     FROM push_subscriptions ps
     WHERE ps.owner_id = $1::uuid
     UNION ALL
     SELECT $1::uuid, $2::uuid, 'webhook', w.id, $3::text, $4::int
     FROM webhooks w
     WHERE w.owner_id = $1::uuid AND w.active
     ON CONFLICT (alert_id, channel, target_id) DO NOTHING",
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(db.uuid_param(alert_id))
  |> pog.parameter(pog.text(uuid.to_string(alert_id)))
  |> pog.parameter(pog.int(max_attempts))
  |> pog.execute(tx)
  |> result.map(fn(returned) { returned.count })
  |> result.map_error(db.QueryFailed)
}

/// The outcome of `claim_due`.
pub type Claim {
  Claim(
    /// Leased deliveries to attempt now, oldest first.
    ready: List(Claimed),
    /// Claimed deliveries whose webhook or push subscription was deleted,
    /// or whose webhook was deactivated, since they were enqueued. They
    /// have been dead lettered.
    dead_lettered: Int,
  )
}

/// Lease up to `limit` due pending deliveries for `lease_ms` milliseconds,
/// with their alert and target.
pub fn claim_due(
  conn: pog.Connection,
  limit limit: Int,
  lease_ms lease_ms: Int,
) -> Result(Claim, DbError) {
  use rows <- result.try(
    pog.query("WITH due AS (
         SELECT id FROM alert_deliveries
         WHERE status = 'pending' AND next_attempt_at <= NOW()
         ORDER BY next_attempt_at, created_at
         LIMIT $1
         FOR UPDATE SKIP LOCKED
       ),
       claimed AS (
         UPDATE alert_deliveries AS leased
         SET next_attempt_at = NOW() + ($2::int * INTERVAL '1 millisecond')
         FROM due
         WHERE leased.id = due.id
         RETURNING leased.*
       )
       SELECT " <> columns <> ", " <> alerts.qualified_columns("a") <> ",
              w.url, w.secret, w.active, ps.endpoint, ps.p256dh, ps.auth
       FROM claimed d
       JOIN alerts a ON a.id = d.alert_id
       LEFT JOIN webhooks w
         ON d.channel = 'webhook' AND w.id = d.target_id AND w.owner_id = d.owner_id
       LEFT JOIN push_subscriptions ps
         ON d.channel = 'web_push' AND ps.id = d.target_id AND ps.owner_id = d.owner_id
       ORDER BY d.created_at, d.id")
    |> pog.parameter(pog.int(limit))
    |> pog.parameter(pog.int(lease_ms))
    |> pog.returning(claimed_row_decoder())
    |> pog.execute(conn)
    |> db.all,
  )
  // `result.partition` returns both lists reversed.
  let #(ready, gone) =
    list.map(rows, fn(row) {
      let #(claimed_delivery, alert, target) = row
      case target {
        Ok(target) -> Ok(Claimed(delivery: claimed_delivery, alert:, target:))
        Error(reason) -> Error(#(claimed_delivery.id, reason))
      }
    })
    |> result.partition
  use _ <- result.try(
    list.try_each(gone, fn(entry) {
      let #(id, reason) = entry
      dead_letter_unattempted(conn, id, reason)
    }),
  )
  Ok(Claim(ready: list.reverse(ready), dead_lettered: list.length(gone)))
}

fn dead_letter_unattempted(
  conn: pog.Connection,
  id: Uuid,
  reason: String,
) -> Result(Nil, DbError) {
  pog.query(
    "UPDATE alert_deliveries
     SET status = 'dead_letter', dead_lettered_at = NOW(), last_error = $2
     WHERE id = $1 AND status = 'pending'",
  )
  |> pog.parameter(db.uuid_param(id))
  |> pog.parameter(pog.text(reason))
  |> pog.execute(conn)
  |> result.replace(Nil)
  |> result.map_error(db.QueryFailed)
}

/// Store the outcome of an attempt: `attempts` counts it. A retry becomes
/// due `delay_ms` from now; a dead letter caused by a push service
/// reporting the subscription gone also deletes that subscription. Only
/// pending deliveries change, so a late result never reopens a final one.
pub fn record_result(
  conn: pog.Connection,
  attempted: Delivery,
  attempts attempts: Int,
  decision decision: Decision,
  outcome outcome: AttemptOutcome,
) -> Result(Nil, DbError) {
  let #(status, delay_ms, remove_subscription) = case decision {
    MarkDelivered -> #(Delivered, 0, False)
    ScheduleRetry(delay_ms:) -> #(Pending, delay_ms, False)
    MarkDeadLetter(remove_subscription:) -> #(
      DeadLetter,
      0,
      remove_subscription,
    )
  }
  let #(status_code, error) = delivery.outcome_details(outcome)
  pog.transaction(conn, fn(tx) {
    use _ <- result.try(
      pog.query(
        "UPDATE alert_deliveries SET
           status = $2::text,
           attempts = $3,
           next_attempt_at = CASE WHEN $2::text = 'pending'
                                  THEN NOW() + ($4::int * INTERVAL '1 millisecond')
                                  ELSE next_attempt_at END,
           last_status_code = $5,
           last_error = $6,
           delivered_at = CASE WHEN $2::text = 'delivered' THEN NOW()
                               ELSE delivered_at END,
           dead_lettered_at = CASE WHEN $2::text = 'dead_letter' THEN NOW()
                                   ELSE dead_lettered_at END
         WHERE id = $1 AND status = 'pending'",
      )
      |> pog.parameter(db.uuid_param(attempted.id))
      |> pog.parameter(pog.text(delivery.status_to_string(status)))
      |> pog.parameter(pog.int(attempts))
      |> pog.parameter(pog.int(delay_ms))
      |> pog.parameter(pog.nullable(pog.int, status_code))
      |> pog.parameter(pog.nullable(pog.text, error))
      |> pog.execute(tx)
      |> result.map_error(db.QueryFailed),
    )
    case remove_subscription, attempted.channel {
      True, delivery.WebPush ->
        pog.query(
          "DELETE FROM push_subscriptions WHERE id = $1 AND owner_id = $2",
        )
        |> pog.parameter(db.uuid_param(attempted.target_id))
        |> pog.parameter(db.uuid_param(attempted.owner_id))
        |> pog.execute(tx)
        |> result.replace(Nil)
        |> result.map_error(db.QueryFailed)
      _, _ -> Ok(Nil)
    }
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> db.QueryFailed(error)
    }
  })
}

/// An owner's deliveries, newest first, optionally only for one alert or in
/// one status.
pub fn list_for_owner(
  conn: pog.Connection,
  owner_id: Uuid,
  query: ListQuery,
) -> Result(List(Delivery), DbError) {
  pog.query("SELECT " <> columns <> "
     FROM alert_deliveries d
     WHERE d.owner_id = $1
       AND ($2::uuid IS NULL OR d.alert_id = $2::uuid)
       AND ($3::text IS NULL OR d.status = $3::text)
     ORDER BY d.created_at DESC, d.channel, d.id
     LIMIT $4")
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.nullable(db.uuid_param, query.alert_id))
  |> pog.parameter(pog.nullable(
    pog.text,
    option.map(query.status, delivery.status_to_string),
  ))
  |> pog.parameter(pog.int(query.limit))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.all
}

// Decoders ---------------------------------------------------------------------

fn decoder() -> Decoder(Delivery) {
  use id <- decode.field(0, uuid.decoder())
  use owner_id <- decode.field(1, uuid.decoder())
  use alert_id <- decode.field(2, uuid.decoder())
  use channel <- decode.field(3, delivery.channel_decoder())
  use target_id <- decode.field(4, uuid.decoder())
  use idempotency_key <- decode.field(5, decode.string)
  use status <- decode.field(6, delivery.status_decoder())
  use attempts <- decode.field(7, decode.int)
  use max_attempts <- decode.field(8, decode.int)
  use next_attempt_at <- decode.field(9, db.timestamptz_decoder())
  use last_status_code <- decode.field(10, decode.optional(decode.int))
  use last_error <- decode.field(11, decode.optional(decode.string))
  use created_at <- decode.field(12, db.timestamptz_decoder())
  use delivered_at <- decode.field(
    13,
    decode.optional(db.timestamptz_decoder()),
  )
  use dead_lettered_at <- decode.field(
    14,
    decode.optional(db.timestamptz_decoder()),
  )
  decode.success(Delivery(
    id:,
    owner_id:,
    alert_id:,
    channel:,
    target_id:,
    idempotency_key:,
    status:,
    attempts:,
    max_attempts:,
    next_attempt_at:,
    last_status_code:,
    last_error:,
    created_at:,
    delivered_at:,
    dead_lettered_at:,
  ))
}

/// A claimed delivery, its alert, and its target or why it has none.
fn claimed_row_decoder() -> Decoder(#(Delivery, Alert, Result(Target, String))) {
  let target_offset = column_count + 10
  use found <- decode.then(decoder())
  use alert <- decode.then(alerts.decoder_from(column_count))
  use url <- decode.field(target_offset, decode.optional(decode.string))
  use secret <- decode.field(target_offset + 1, decode.optional(decode.string))
  use active <- decode.field(target_offset + 2, decode.optional(decode.bool))
  use endpoint <- decode.field(
    target_offset + 3,
    decode.optional(decode.string),
  )
  use p256dh <- decode.field(target_offset + 4, decode.optional(decode.string))
  use auth <- decode.field(target_offset + 5, decode.optional(decode.string))
  let target = case found.channel {
    delivery.Webhook -> webhook_target(url, secret, active)
    delivery.WebPush -> push_target(endpoint, p256dh, auth)
  }
  decode.success(#(found, alert, target))
}

fn webhook_target(
  url: Option(String),
  secret: Option(String),
  active: Option(Bool),
) -> Result(Target, String) {
  case url, secret, active {
    Some(url), Some(secret), Some(True) -> Ok(WebhookTarget(url:, secret:))
    Some(_), Some(_), _ -> Error("the webhook was deactivated")
    _, _, _ -> Error("the webhook was deleted")
  }
}

fn push_target(
  endpoint: Option(String),
  p256dh: Option(String),
  auth: Option(String),
) -> Result(Target, String) {
  case endpoint, p256dh, auth {
    Some(endpoint), Some(p256dh), Some(auth) ->
      Ok(PushTarget(endpoint:, p256dh:, auth:))
    _, _, _ -> Error("the push subscription was deleted")
  }
}
