//// Alert deliveries: the transactional outbox behind Web Push and webhooks.
////
//// When telemetry ingestion stores an alert, the same transaction inserts
//// one `pending` delivery per push subscription and per active webhook of
//// the device's owner. The delivery worker then sends each one at least
//// once, retrying with exponential backoff, until it is `delivered` or,
//// after a permanent failure or too many attempts, `dead_letter`.
////
//// The alert id is the idempotency key: every attempt of every channel
//// carries it, so receivers can process each alert exactly once.

import gleam/dynamic/decode
import gleam/int
import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/alert.{type Alert}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}

pub type Channel {
  WebPush
  Webhook
}

pub type Status {
  Pending
  Delivered
  DeadLetter
}

pub type Delivery {
  Delivery(
    id: Uuid,
    owner_id: Uuid,
    alert_id: Uuid,
    channel: Channel,
    /// The push subscription or webhook it goes to.
    target_id: Uuid,
    /// The alert id, as text.
    idempotency_key: String,
    status: Status,
    /// Attempts made so far.
    attempts: Int,
    max_attempts: Int,
    /// When a pending delivery is due (or, while claimed, when its lease
    /// ends).
    next_attempt_at: Timestamp,
    last_status_code: Option(Int),
    last_error: Option(String),
    created_at: Timestamp,
    delivered_at: Option(Timestamp),
    dead_lettered_at: Option(Timestamp),
  )
}

/// Where a claimed delivery goes, with what sending it needs.
pub type Target {
  WebhookTarget(url: String, secret: String)
  PushTarget(endpoint: String, p256dh: String, auth: String)
}

/// A delivery claimed by the worker, with its alert and target.
pub type Claimed {
  Claimed(delivery: Delivery, alert: Alert, target: Target)
}

/// What one attempt achieved.
pub type AttemptOutcome {
  /// The receiver accepted the message (2xx).
  Succeeded(status_code: Int)
  /// A transient failure: try again later, unless attempts are exhausted.
  Retry(status_code: Option(Int), error: String, retry_after_s: Option(Int))
  /// A failure that retrying cannot fix. `remove_subscription` is set when
  /// a push service reports the subscription gone (404, 410).
  PermanentDeadLetter(
    status_code: Option(Int),
    error: String,
    remove_subscription: Bool,
  )
}

/// What to store after an attempt.
pub type Decision {
  MarkDelivered
  ScheduleRetry(delay_ms: Int)
  MarkDeadLetter(remove_subscription: Bool)
}

/// Longest wait between two attempts: 5 minutes.
pub const max_backoff_ms = 300_000

pub fn channel_to_string(channel: Channel) -> String {
  case channel {
    WebPush -> "web_push"
    Webhook -> "webhook"
  }
}

pub fn channel_from_string(value: String) -> Result(Channel, Nil) {
  case value {
    "web_push" -> Ok(WebPush)
    "webhook" -> Ok(Webhook)
    _ -> Error(Nil)
  }
}

pub fn status_to_string(status: Status) -> String {
  case status {
    Pending -> "pending"
    Delivered -> "delivered"
    DeadLetter -> "dead_letter"
  }
}

pub fn status_from_string(value: String) -> Result(Status, Nil) {
  case value {
    "pending" -> Ok(Pending)
    "delivered" -> Ok(Delivered)
    "dead_letter" -> Ok(DeadLetter)
    _ -> Error(Nil)
  }
}

// Attempts ---------------------------------------------------------------------

/// Classify a receiver's HTTP status.
///
/// - 2xx: delivered.
/// - Web Push 404 / 410: the subscription expired or was revoked; dead
///   letter and delete the subscription.
/// - 408, 425, 429 and 5xx: transient; retry, honouring `Retry-After`.
/// - Any other status (other 4xx, and 3xx because redirects are never
///   followed): permanent; dead letter.
pub fn classify_response(
  channel: Channel,
  status_code: Int,
  retry_after_header: Option(String),
) -> AttemptOutcome {
  let error = "HTTP " <> int.to_string(status_code)
  case channel, status_code {
    _, code if code >= 200 && code <= 299 -> Succeeded(code)
    WebPush, 404 | WebPush, 410 ->
      PermanentDeadLetter(
        status_code: Some(status_code),
        error: error <> ": the push subscription has expired or was revoked",
        remove_subscription: True,
      )
    _, 408 | _, 425 | _, 429 ->
      Retry(
        status_code: Some(status_code),
        error:,
        retry_after_s: option.then(retry_after_header, parse_retry_after),
      )
    _, code if code >= 500 && code <= 599 ->
      Retry(
        status_code: Some(status_code),
        error:,
        retry_after_s: option.then(retry_after_header, parse_retry_after),
      )
    _, code if code >= 300 && code <= 399 ->
      PermanentDeadLetter(
        status_code: Some(code),
        error: error <> ": redirects are not followed",
        remove_subscription: False,
      )
    _, code if code >= 400 && code <= 499 ->
      PermanentDeadLetter(
        status_code: Some(code),
        error:,
        remove_subscription: False,
      )
    _, _ -> Retry(status_code: Some(status_code), error:, retry_after_s: None)
  }
}

/// A failure before any response arrived (DNS, connection, TLS, timeout).
pub fn transport_failure(error: String) -> AttemptOutcome {
  Retry(status_code: None, error:, retry_after_s: None)
}

/// The delta-seconds form of `Retry-After`. The HTTP-date form is not
/// supported and falls back to the normal backoff.
pub fn parse_retry_after(header: String) -> Option(Int) {
  case int.parse(string.trim(header)) {
    Ok(seconds) if seconds >= 0 -> Some(seconds)
    _ -> None
  }
}

/// How long to wait before the next attempt, after `attempts` attempts:
/// `base_ms * 2^(attempts - 1)`, but at least `Retry-After` when the
/// receiver sent one, and never more than `max_backoff_ms`.
pub fn next_backoff_ms(
  base_ms: Int,
  attempts: Int,
  retry_after_s: Option(Int),
) -> Int {
  let exponent = int.max(attempts, 1) - 1
  let exponential =
    // Past 2^30 the cap applies anyway; this keeps the integer small.
    base_ms * pow2(int.min(exponent, 30))
  let requested = case retry_after_s {
    Some(seconds) -> seconds * 1000
    None -> 0
  }
  int.min(int.max(exponential, requested), max_backoff_ms)
}

fn pow2(exponent: Int) -> Int {
  int.bitwise_shift_left(1, exponent)
}

/// What to do after an attempt. `attempts` counts every attempt made so
/// far, including the one that produced `outcome`.
pub fn decide_next_state(
  attempts: Int,
  max_attempts: Int,
  outcome: AttemptOutcome,
  base_ms: Int,
) -> Decision {
  case outcome {
    Succeeded(_) -> MarkDelivered
    PermanentDeadLetter(remove_subscription:, ..) ->
      MarkDeadLetter(remove_subscription:)
    Retry(retry_after_s:, ..) ->
      case attempts >= max_attempts {
        True -> MarkDeadLetter(remove_subscription: False)
        False ->
          ScheduleRetry(delay_ms: next_backoff_ms(
            base_ms,
            attempts,
            retry_after_s,
          ))
      }
  }
}

/// The status code and error of an outcome, as stored on the delivery.
pub fn outcome_details(
  outcome: AttemptOutcome,
) -> #(Option(Int), Option(String)) {
  case outcome {
    Succeeded(status_code) -> #(Some(status_code), None)
    Retry(status_code:, error:, ..) -> #(status_code, Some(error))
    PermanentDeadLetter(status_code:, error:, ..) -> #(status_code, Some(error))
  }
}

// Listing ------------------------------------------------------------------------

pub const default_list_limit = 50

pub const max_list_limit = 200

/// Filters for `GET /api/v1/deliveries`.
pub type ListQuery {
  ListQuery(alert_id: Option(Uuid), status: Option(Status), limit: Int)
}

/// Parse `alert_id`, `status` and `limit` (1 to 200, default 50).
pub fn parse_list_query(
  params: List(#(String, String)),
) -> Result(ListQuery, String) {
  use alert_id <- result.try(case list.key_find(params, "alert_id") {
    Error(Nil) -> Ok(None)
    Ok(raw) ->
      uuid.parse(raw)
      |> result.map(Some)
      |> result.replace_error("alert_id must be a valid UUID")
  })
  use status <- result.try(case list.key_find(params, "status") {
    Error(Nil) -> Ok(None)
    Ok(raw) ->
      status_from_string(raw)
      |> result.map(Some)
      |> result.replace_error(
        "status must be one of: pending, delivered, dead_letter",
      )
  })
  use limit <- result.try(case list.key_find(params, "limit") {
    Error(Nil) -> Ok(default_list_limit)
    Ok(raw) ->
      case int.parse(raw) {
        Ok(limit) if limit >= 1 && limit <= max_list_limit -> Ok(limit)
        _ ->
          Error(
            "limit must be an integer between 1 and "
            <> int.to_string(max_list_limit),
          )
      }
  })
  Ok(ListQuery(alert_id:, status:, limit:))
}

// JSON ---------------------------------------------------------------------------

/// A delivery as the API returns it. `next_attempt_at` is `null` once the
/// delivery is final.
pub fn to_json(delivery: Delivery) -> Json {
  let next_attempt_at = case delivery.status {
    Pending -> Some(delivery.next_attempt_at)
    Delivered | DeadLetter -> None
  }
  json.object([
    #("id", uuid.to_json(delivery.id)),
    #("alert_id", uuid.to_json(delivery.alert_id)),
    #("channel", json.string(channel_to_string(delivery.channel))),
    #("target_id", uuid.to_json(delivery.target_id)),
    #("idempotency_key", json.string(delivery.idempotency_key)),
    #("status", json.string(status_to_string(delivery.status))),
    #("attempts", json.int(delivery.attempts)),
    #("max_attempts", json.int(delivery.max_attempts)),
    #("next_attempt_at", json.nullable(next_attempt_at, time.to_json)),
    #("last_status_code", json.nullable(delivery.last_status_code, json.int)),
    #("last_error", json.nullable(delivery.last_error, json.string)),
    #("created_at", time.to_json(delivery.created_at)),
    #("delivered_at", json.nullable(delivery.delivered_at, time.to_json)),
    #(
      "dead_lettered_at",
      json.nullable(delivery.dead_lettered_at, time.to_json),
    ),
  ])
}

/// Decode `channel` and `status` columns.
pub fn channel_decoder() -> decode.Decoder(Channel) {
  use raw <- decode.then(decode.string)
  case channel_from_string(raw) {
    Ok(channel) -> decode.success(channel)
    Error(Nil) -> decode.failure(Webhook, "Channel")
  }
}

pub fn status_decoder() -> decode.Decoder(Status) {
  use raw <- decode.then(decode.string)
  case status_from_string(raw) {
    Ok(status) -> decode.success(status)
    Error(Nil) -> decode.failure(Pending, "Status")
  }
}
