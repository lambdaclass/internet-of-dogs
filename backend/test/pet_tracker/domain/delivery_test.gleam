import gleam/bit_array
import gleam/crypto
import gleam/dynamic/decode
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import gleam/time/timestamp
import pet_tracker/delivery_worker.{type Settings, Settings}
import pet_tracker/domain/alert.{type Alert, Alert}
import pet_tracker/domain/delivery.{
  type Claimed, type Decision, Claimed, DeadLetter, Delivered, Delivery,
  MarkDeadLetter, MarkDelivered, Pending, PermanentDeadLetter, PushTarget, Retry,
  ScheduleRetry, Succeeded, WebPush, Webhook, WebhookTarget,
}
import pet_tracker/domain/p256
import pet_tracker/domain/uuid
import pet_tracker/domain/vapid
import pet_tracker/domain/web_push
import pet_tracker/domain/webhook
import pet_tracker/fake_receiver.{ProcessThenDrop, Respond}
import pet_tracker/http_client.{type OutgoingRequest}

// Classification ------------------------------------------------------------------

pub fn classify_success_test() {
  assert delivery.classify_response(Webhook, 200, None) == Succeeded(200)
  assert delivery.classify_response(WebPush, 201, None) == Succeeded(201)
  assert delivery.classify_response(Webhook, 299, None) == Succeeded(299)
}

pub fn classify_transient_failures_test() {
  [408, 425, 429, 500, 502, 503, 504, 599]
  |> list.each(fn(code) {
    let expected =
      Retry(
        status_code: Some(code),
        error: "HTTP " <> int.to_string(code),
        retry_after_s: None,
      )
    assert delivery.classify_response(Webhook, code, None) == expected
    assert delivery.classify_response(WebPush, code, None) == expected
  })
  assert delivery.classify_response(Webhook, 429, Some("0"))
    == Retry(status_code: Some(429), error: "HTTP 429", retry_after_s: Some(0))
  assert delivery.classify_response(WebPush, 503, Some(" 120 "))
    == Retry(
      status_code: Some(503),
      error: "HTTP 503",
      retry_after_s: Some(120),
    )
  // The HTTP-date form is not supported: plain backoff.
  assert delivery.classify_response(
      Webhook,
      503,
      Some("Wed, 21 Oct 2026 07:28:00 GMT"),
    )
    == Retry(status_code: Some(503), error: "HTTP 503", retry_after_s: None)
}

pub fn classify_gone_push_subscriptions_test() {
  [404, 410]
  |> list.each(fn(code) {
    let assert PermanentDeadLetter(
      status_code: Some(status),
      remove_subscription: True,
      ..,
    ) = delivery.classify_response(WebPush, code, None)
    assert status == code
    // A webhook answering 404 or 410 is dead lettered too, but it is not a
    // push subscription.
    let assert PermanentDeadLetter(remove_subscription: False, ..) =
      delivery.classify_response(Webhook, code, None)
  })
}

pub fn classify_permanent_failures_test() {
  [400, 401, 403, 405, 413, 422]
  |> list.each(fn(code) {
    assert delivery.classify_response(Webhook, code, Some("5"))
      == PermanentDeadLetter(
        status_code: Some(code),
        error: "HTTP " <> int.to_string(code),
        remove_subscription: False,
      )
  })
  // Redirects are never followed, so they cannot succeed.
  let assert PermanentDeadLetter(status_code: Some(301), error:, ..) =
    delivery.classify_response(Webhook, 301, None)
  assert string.contains(error, "redirects are not followed")
}

pub fn transport_failures_are_retried_test() {
  assert delivery.transport_failure("timeout")
    == Retry(status_code: None, error: "timeout", retry_after_s: None)
}

// Backoff and decisions -----------------------------------------------------------

pub fn backoff_doubles_from_the_base_test() {
  assert list.map([1, 2, 3, 4, 5, 6], delivery.next_backoff_ms(2000, _, None))
    == [2000, 4000, 8000, 16_000, 32_000, 64_000]
  assert list.map([1, 2, 3, 4], delivery.next_backoff_ms(150, _, None))
    == [150, 300, 600, 1200]
}

pub fn backoff_is_capped_at_five_minutes_test() {
  assert delivery.next_backoff_ms(2000, 8, None) == 256_000
  assert delivery.next_backoff_ms(2000, 9, None) == 300_000
  assert delivery.next_backoff_ms(60_000, 20, None) == 300_000
  assert delivery.next_backoff_ms(60_000, 1000, None) == 300_000
}

pub fn backoff_respects_retry_after_test() {
  // Retry-After never shortens the backoff...
  assert delivery.next_backoff_ms(150, 2, Some(0)) == 300
  // ...but lengthens it, up to the cap.
  assert delivery.next_backoff_ms(150, 1, Some(2)) == 2000
  assert delivery.next_backoff_ms(150, 1, Some(3600)) == 300_000
}

pub fn decide_next_state_test() {
  let retry =
    Retry(status_code: Some(500), error: "HTTP 500", retry_after_s: None)
  assert delivery.decide_next_state(1, 5, Succeeded(200), 2000) == MarkDelivered
  assert delivery.decide_next_state(1, 5, retry, 2000) == ScheduleRetry(2000)
  assert delivery.decide_next_state(4, 5, retry, 2000) == ScheduleRetry(16_000)
  // The last allowed attempt failed: dead letter.
  assert delivery.decide_next_state(5, 5, retry, 2000)
    == MarkDeadLetter(remove_subscription: False)
  assert delivery.decide_next_state(1, 1, retry, 2000)
    == MarkDeadLetter(remove_subscription: False)
  // Permanent failures never retry, whatever the budget left.
  assert delivery.decide_next_state(
      1,
      5,
      PermanentDeadLetter(
        status_code: Some(410),
        error: "gone",
        remove_subscription: True,
      ),
      2000,
    )
    == MarkDeadLetter(remove_subscription: True)
}

// Listing ---------------------------------------------------------------------------

pub fn parse_list_query_test() {
  assert delivery.parse_list_query([])
    == Ok(delivery.ListQuery(alert_id: None, status: None, limit: 50))
  let assert Ok(id) = uuid.parse("6f1c2b0e-8a8e-4d7a-9a51-0c2f3e9b1d42")
  assert delivery.parse_list_query([
      #("alert_id", "6F1C2B0E-8A8E-4D7A-9A51-0C2F3E9B1D42"),
      #("status", "dead_letter"),
      #("limit", "200"),
    ])
    == Ok(delivery.ListQuery(
      alert_id: Some(id),
      status: Some(DeadLetter),
      limit: 200,
    ))
  assert delivery.parse_list_query([#("alert_id", "nope")])
    == Error("alert_id must be a valid UUID")
  assert delivery.parse_list_query([#("status", "failed")])
    == Error("status must be one of: pending, delivered, dead_letter")
  assert delivery.parse_list_query([#("limit", "0")])
    == Error("limit must be an integer between 1 and 200")
  assert delivery.parse_list_query([#("limit", "201")])
    == Error("limit must be an integer between 1 and 200")
}

pub fn to_json_test() {
  let pending = claimed_webhook(sample_alert(1), "http://receiver/hook", 3)
  let decoder = {
    use status <- decode.field("status", decode.string)
    use channel <- decode.field("channel", decode.string)
    use key <- decode.field("idempotency_key", decode.string)
    use next <- decode.field("next_attempt_at", decode.optional(decode.string))
    decode.success(#(status, channel, key, next))
  }
  let encode = fn(found) { json.to_string(delivery.to_json(found)) }
  let assert Ok(#("pending", "webhook", key, Some(_))) =
    json.parse(encode(pending.delivery), decoder)
  assert key == uuid.to_string(pending.alert.id)
  // Final deliveries have no next attempt.
  let assert Ok(#("delivered", _, _, None)) =
    json.parse(encode(Delivery(..pending.delivery, status: Delivered)), decoder)
}

// The delivery pipeline against a fake receiver ---------------------------------

const now = 1_765_000_000

fn sample_alert(index: Int) -> Alert {
  let assert Ok(id) =
    uuid.parse(
      "6f1c2b0e-8a8e-4d7a-9a51-"
      <> string.pad_start(int.to_string(index), 12, "0"),
    )
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  Alert(
    id:,
    device_id:,
    safe_zone_id: None,
    alert_type: alert.ExitedSafeZone,
    message: "Luna left safe zone 'Home' (180.0 m from center)",
    latitude: -34.6037,
    longitude: -58.3816,
    recorded_at: timestamp.from_unix_seconds(now - 60),
    created_at: timestamp.from_unix_seconds(now - 59),
    acknowledged_at: None,
  )
}

fn new_delivery(
  alert: Alert,
  channel: delivery.Channel,
  max_attempts: Int,
) -> delivery.Delivery {
  let assert Ok(id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let assert Ok(owner_id) = uuid.parse("7c9e6679-7425-40de-944b-e07fc1f90ae7")
  Delivery(
    id:,
    owner_id:,
    alert_id: alert.id,
    channel:,
    target_id: id,
    idempotency_key: uuid.to_string(alert.id),
    status: Pending,
    attempts: 0,
    max_attempts:,
    next_attempt_at: timestamp.from_unix_seconds(now),
    last_status_code: None,
    last_error: None,
    created_at: timestamp.from_unix_seconds(now),
    delivered_at: None,
    dead_lettered_at: None,
  )
}

const secret = "whsec_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"

fn claimed_webhook(alert: Alert, url: String, max_attempts: Int) -> Claimed {
  Claimed(
    delivery: new_delivery(alert, Webhook, max_attempts),
    alert:,
    target: WebhookTarget(url:, secret:),
  )
}

fn settings(vapid: Option(vapid.KeyPair)) -> Settings {
  Settings(
    vapid:,
    vapid_subject: "mailto:alerts@pet-tracker.local",
    retry_base_ms: 150,
    poll_ms: 100,
    allow_insecure_urls: True,
    batch_size: 16,
    lease_ms: 60_000,
    batch_timeout_ms: 20_000,
    push_ttl_s: 86_400,
  )
}

/// Run the worker's attempt, decision and bookkeeping until the delivery is
/// final, like successive batches would. Returns the attempts made and
/// every decision.
fn run_to_completion(
  claimed: Claimed,
  settings: Settings,
  sender: http_client.Sender,
) -> #(Int, List(Decision)) {
  run_loop(claimed, settings, sender, [])
}

fn run_loop(
  claimed: Claimed,
  settings: Settings,
  sender: http_client.Sender,
  decisions: List(Decision),
) -> #(Int, List(Decision)) {
  let attempts = claimed.delivery.attempts + 1
  let outcome =
    delivery_worker.attempt(claimed, settings, sender, now + attempts)
  let decision =
    delivery.decide_next_state(
      attempts,
      claimed.delivery.max_attempts,
      outcome,
      settings.retry_base_ms,
    )
  let decisions = [decision, ..decisions]
  case decision {
    ScheduleRetry(_) ->
      run_loop(
        Claimed(..claimed, delivery: Delivery(..claimed.delivery, attempts:)),
        settings,
        sender,
        decisions,
      )
    MarkDelivered | MarkDeadLetter(_) -> #(attempts, list.reverse(decisions))
  }
}

/// A webhook receiver's check: the signature must verify, and the delivery
/// id header must match the payload.
fn check_webhook(request: OutgoingRequest) -> Result(String, String) {
  let header = fn(name) {
    list.key_find(request.headers, name)
    |> result.replace_error("missing " <> name)
  }
  use signature <- result.try(header("x-pettracker-signature"))
  use raw_timestamp <- result.try(header("x-pettracker-timestamp"))
  use delivery_id <- result.try(header("x-pettracker-delivery-id"))
  use timestamp_s <- result.try(
    int.parse(raw_timestamp) |> result.replace_error("bad timestamp"),
  )
  use body <- result.try(
    bit_array.to_string(request.body) |> result.replace_error("not UTF-8"),
  )
  use <- guard(
    !webhook.verify(secret, timestamp_s, body, signature),
    "bad signature",
  )
  use <- guard(request.content_type != "application/json", "not JSON")
  use payload_id <- result.try(
    json.parse(body, decode.at(["delivery_id"], decode.string))
    |> result.replace_error("no delivery_id"),
  )
  use <- guard(payload_id != delivery_id, "delivery id mismatch")
  Ok(delivery_id)
}

fn guard(
  failed: Bool,
  reason: String,
  next: fn() -> Result(String, String),
) -> Result(String, String) {
  case failed {
    True -> Error(reason)
    False -> next()
  }
}

pub fn webhook_retries_until_delivered_and_is_processed_exactly_once_test() {
  let alerts = [sample_alert(1), sample_alert(2), sample_alert(3)]
  let script = [
    Respond(500, []),
    Respond(429, [#("retry-after", "0")]),
    Respond(200, []),
  ]
  let receiver =
    fake_receiver.start(
      check: check_webhook,
      scripts: list.map(alerts, fn(alert) {
        #(uuid.to_string(alert.id), script)
      }),
      default: Respond(200, []),
    )
  list.each(alerts, fn(alert) {
    let result =
      run_to_completion(
        claimed_webhook(alert, "http://receiver.test/hook", 5),
        settings(None),
        fake_receiver.sender(receiver),
      )
    // 500 -> retry after 150 ms; 429 with Retry-After: 0 -> retry after the
    // 300 ms backoff; 200 -> delivered.
    assert result
      == #(3, [ScheduleRetry(150), ScheduleRetry(300), MarkDelivered])
  })
  let ids = list.map(alerts, fn(alert) { uuid.to_string(alert.id) })
  let report = fake_receiver.report(receiver)
  assert report.rejected == []
  // At least once: every attempt reached the receiver with the same id...
  assert report.received == list.flat_map(ids, fn(id) { [id, id, id] })
  // ...and exactly once: each alert was processed a single time.
  assert report.processed == ids
}

pub fn a_lost_response_is_retried_and_deduplicated_test() {
  let alert = sample_alert(4)
  let id = uuid.to_string(alert.id)
  let receiver =
    fake_receiver.start(
      check: check_webhook,
      scripts: [#(id, [ProcessThenDrop, Respond(200, [])])],
      default: Respond(200, []),
    )
  let result =
    run_to_completion(
      claimed_webhook(alert, "http://receiver.test/hook", 5),
      settings(None),
      fake_receiver.sender(receiver),
    )
  // The worker never saw the first response, so it retried.
  assert result == #(2, [ScheduleRetry(150), MarkDelivered])
  let report = fake_receiver.report(receiver)
  assert report.received == [id, id]
  // The receiver used the delivery id to process the alert only once.
  assert report.processed == [id]
}

pub fn webhook_is_dead_lettered_after_max_attempts_test() {
  let alert = sample_alert(5)
  let receiver =
    fake_receiver.start(
      check: check_webhook,
      scripts: [],
      default: Respond(500, []),
    )
  let result =
    run_to_completion(
      claimed_webhook(alert, "http://receiver.test/hook", 3),
      settings(None),
      fake_receiver.sender(receiver),
    )
  assert result
    == #(3, [
      ScheduleRetry(150),
      ScheduleRetry(300),
      MarkDeadLetter(remove_subscription: False),
    ])
  let report = fake_receiver.report(receiver)
  assert list.length(report.received) == 3
  assert report.processed == []
}

pub fn permanent_failures_stop_at_the_first_attempt_test() {
  let alert = sample_alert(6)
  let receiver =
    fake_receiver.start(
      check: check_webhook,
      scripts: [],
      default: Respond(400, []),
    )
  assert run_to_completion(
      claimed_webhook(alert, "http://receiver.test/hook", 5),
      settings(None),
      fake_receiver.sender(receiver),
    )
    == #(1, [MarkDeadLetter(remove_subscription: False)])
}

pub fn unreachable_receivers_are_retried_then_dead_lettered_test() {
  let unreachable = fn(_request) { Error("econnrefused") }
  let claimed = claimed_webhook(sample_alert(7), "http://receiver.test/h", 2)
  assert delivery_worker.attempt(claimed, settings(None), unreachable, now)
    == Retry(status_code: None, error: "econnrefused", retry_after_s: None)
  assert run_to_completion(claimed, settings(None), unreachable)
    == #(2, [ScheduleRetry(150), MarkDeadLetter(remove_subscription: False)])
}

pub fn webhook_urls_are_rechecked_before_sending_test() {
  // The webhook was registered while http:// was allowed; it no longer is.
  let claimed = claimed_webhook(sample_alert(8), "http://receiver.test/h", 5)
  let strict = Settings(..settings(None), allow_insecure_urls: False)
  let never = fn(_request) { panic as "nothing may be sent" }
  assert delivery_worker.attempt(claimed, strict, never, now)
    == PermanentDeadLetter(
      status_code: None,
      error: "url must start with https://",
      remove_subscription: False,
    )
}

// Web Push ---------------------------------------------------------------------------

type Browser {
  Browser(public: BitArray, private: BitArray, auth: BitArray)
}

fn browser() -> Browser {
  let #(public, private) = p256.generate_keypair()
  Browser(public:, private:, auth: crypto.strong_random_bytes(16))
}

fn claimed_push(alert: Alert, browser: Browser, endpoint: String) -> Claimed {
  Claimed(
    delivery: new_delivery(alert, WebPush, 3),
    alert:,
    target: PushTarget(
      endpoint:,
      p256dh: vapid.base64url_encode(browser.public),
      auth: vapid.base64url_encode(browser.auth),
    ),
  )
}

/// A push service's check (VAPID) plus the browser's (decryption).
fn check_push(
  server: vapid.KeyPair,
  browser: Browser,
) -> fn(OutgoingRequest) -> Result(String, String) {
  fn(request: OutgoingRequest) {
    let header = fn(name) {
      list.key_find(request.headers, name)
      |> result.replace_error("missing " <> name)
    }
    use authorization <- result.try(header("authorization"))
    use #(jwt, key) <- result.try(vapid.parse_authorization(authorization))
    use <- guard(key != server.public_key, "unknown VAPID key")
    use claims <- result.try(vapid.verify_jwt(jwt, key))
    use <- guard(claims.audience != "http://push.test", "wrong aud")
    use <- guard(claims.expires_at <= now, "expired")
    use <- guard(claims.subject != "mailto:alerts@pet-tracker.local", "sub")
    use encoding <- result.try(header("content-encoding"))
    use <- guard(encoding != "aes128gcm", "not aes128gcm")
    use ttl <- result.try(header("ttl"))
    use <- guard(ttl != "86400", "ttl")
    use topic <- result.try(header("topic"))
    use delivery_id <- result.try(header("x-pettracker-delivery-id"))
    use <- guard(string.length(topic) > 32, "topic too long")
    use <- guard(
      topic != string.replace(delivery_id, "-", ""),
      "topic is not the alert id",
    )
    use plaintext <- result.try(web_push.decrypt(
      request.body,
      subscriber_private: browser.private,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    ))
    use body <- result.try(
      bit_array.to_string(plaintext) |> result.replace_error("not UTF-8"),
    )
    use payload_id <- result.try(
      json.parse(body, decode.at(["delivery_id"], decode.string))
      |> result.replace_error("no delivery_id"),
    )
    use <- guard(payload_id != delivery_id, "delivery id mismatch")
    Ok(delivery_id)
  }
}

pub fn web_push_retries_until_delivered_and_decrypts_test() {
  let server = vapid.generate()
  let device = browser()
  let alert = sample_alert(9)
  let id = uuid.to_string(alert.id)
  let receiver =
    fake_receiver.start(
      check: check_push(server, device),
      scripts: [#(id, [Respond(503, []), Respond(201, [])])],
      default: Respond(201, []),
    )
  assert run_to_completion(
      claimed_push(alert, device, "http://push.test/wpush/abc"),
      settings(Some(server)),
      fake_receiver.sender(receiver),
    )
    == #(2, [ScheduleRetry(150), MarkDelivered])
  let report = fake_receiver.report(receiver)
  assert report.rejected == []
  assert report.received == [id, id]
  assert report.processed == [id]
}

pub fn web_push_gone_subscription_is_dead_lettered_and_removed_test() {
  let server = vapid.generate()
  let device = browser()
  let receiver =
    fake_receiver.start(
      check: check_push(server, device),
      scripts: [],
      default: Respond(410, []),
    )
  assert run_to_completion(
      claimed_push(sample_alert(10), device, "http://push.test/wpush/gone"),
      settings(Some(server)),
      fake_receiver.sender(receiver),
    )
    == #(1, [MarkDeadLetter(remove_subscription: True)])
}

pub fn web_push_from_another_server_key_is_refused_test() {
  // The push service only accepts the key the browser subscribed with.
  let device = browser()
  let receiver =
    fake_receiver.start(
      check: check_push(vapid.generate(), device),
      scripts: [],
      default: Respond(201, []),
    )
  let outcome =
    delivery_worker.attempt(
      claimed_push(sample_alert(11), device, "http://push.test/wpush/abc"),
      settings(Some(vapid.generate())),
      fake_receiver.sender(receiver),
      now,
    )
  let assert PermanentDeadLetter(status_code: Some(401), ..) = outcome
  assert fake_receiver.report(receiver).rejected == ["unknown VAPID key"]
}

pub fn web_push_without_vapid_keys_is_dead_lettered_test() {
  let never = fn(_request) { panic as "nothing may be sent" }
  assert delivery_worker.attempt(
      claimed_push(sample_alert(12), browser(), "https://push.test/x"),
      settings(None),
      never,
      now,
    )
    == PermanentDeadLetter(
      status_code: None,
      error: "Web Push is not configured (no VAPID keys)",
      remove_subscription: False,
    )
}

pub fn long_alert_messages_are_shortened_for_web_push_test() {
  let long = Alert(..sample_alert(13), message: string.repeat("🐕", 2000))
  let payload = delivery_worker.push_payload(long)
  assert bit_array.byte_size(bit_array.from_string(payload))
    <= web_push.max_payload_size
  let assert Ok(message) =
    json.parse(payload, decode.at(["alert", "message"], decode.string))
  assert string.length(message) == 401
  // Short messages are sent unchanged, exactly like the webhook payload.
  let short = sample_alert(14)
  assert delivery_worker.push_payload(short) == webhook.payload(short)
}
