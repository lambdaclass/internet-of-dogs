//// The supervised actor that sends alert deliveries (Web Push and webhooks)
//// from the `alert_deliveries` outbox.
////
//// It runs a batch whenever a telemetry handler reports new alerts
//// (`notify`) and every `DELIVERY_POLL_MS` (retries that came due, and rows
//// left pending by a restart). A batch leases up to `batch_size` due
//// deliveries (`deliveries.claim_due`), attempts them concurrently, one
//// process each, and records every outcome: delivered, a retry with
//// exponential backoff, or a dead letter. Batches run one at a time; a
//// notification during a batch starts another one right after it.
////
//// Requests go through an injected `Sender`, so tests drive `attempt`, the
//// same request building, signing, encryption and classification the
//// worker uses, against an in-memory receiver.

import exception
import gleam/bit_array
import gleam/erlang/process.{type Name, type Subject}
import gleam/int
import gleam/list
import gleam/option.{type Option, None}
import gleam/otp/actor
import gleam/otp/supervision.{type ChildSpecification}
import gleam/result
import gleam/string
import gleam/time/timestamp
import pet_tracker/config.{type Config}
import pet_tracker/db/deliveries
import pet_tracker/domain/alert.{type Alert, Alert}
import pet_tracker/domain/delivery.{
  type AttemptOutcome, type Claimed, PermanentDeadLetter, PushTarget, Retry,
  Succeeded, WebhookTarget,
}
import pet_tracker/domain/push_subscription
import pet_tracker/domain/uuid
import pet_tracker/domain/vapid.{type KeyPair}
import pet_tracker/domain/web_push
import pet_tracker/domain/webhook
import pet_tracker/http_client.{
  type OutgoingRequest, type Sender, OutgoingRequest,
}
import pog
import wisp

pub type Settings {
  Settings(
    /// `None` disables Web Push: push deliveries are dead lettered.
    vapid: Option(KeyPair),
    vapid_subject: String,
    retry_base_ms: Int,
    poll_ms: Int,
    /// Whether `http://` targets are still accepted when sending.
    allow_insecure_urls: Bool,
    /// Deliveries leased per batch.
    batch_size: Int,
    /// How long a claimed delivery stays leased. Longer than a request can
    /// take, so a delivery in flight is never claimed twice.
    lease_ms: Int,
    /// How long a batch waits for its attempts before letting the next
    /// batch start. Attempts still running finish on their own.
    batch_timeout_ms: Int,
    /// The Web Push `TTL`: how long a push service keeps a message for an
    /// offline browser.
    push_ttl_s: Int,
  )
}

/// Worker settings from the runtime configuration and the resolved VAPID
/// key pair.
pub fn settings(config: Config, vapid: Option(KeyPair)) -> Settings {
  Settings(
    vapid:,
    vapid_subject: config.vapid_subject,
    retry_base_ms: config.delivery_retry_base_ms,
    poll_ms: config.delivery_poll_ms,
    allow_insecure_urls: config.allow_insecure_delivery_urls,
    batch_size: 16,
    lease_ms: 60_000,
    batch_timeout_ms: http_client.default_timeout_ms + 10_000,
    push_ttl_s: 86_400,
  )
}

/// Messages handled by the worker. Use `notify`.
pub opaque type Message {
  /// New deliveries were enqueued.
  Notify
  /// The periodic poll.
  Tick
  /// A batch finished after processing `claimed` deliveries.
  BatchDone(claimed: Int)
}

type State {
  State(
    self: Subject(Message),
    db: pog.Connection,
    settings: Settings,
    sender: Sender,
    /// A batch is running.
    busy: Bool,
    /// Something was enqueued while the batch ran: run another one.
    again: Bool,
  )
}

// Lifecycle ------------------------------------------------------------------

/// Child specification for the worker, registered under `name`.
pub fn supervised(
  name: Name(Message),
  db: pog.Connection,
  settings: Settings,
  sender: Sender,
) -> ChildSpecification(Subject(Message)) {
  supervision.worker(fn() { start(name, db, settings, sender) })
}

/// Start the worker registered under `name`. The first batch runs right
/// away, so deliveries left pending by a restart go out without waiting for
/// a new alert.
pub fn start(
  name: Name(Message),
  db: pog.Connection,
  settings: Settings,
  sender: Sender,
) -> actor.StartResult(Subject(Message)) {
  actor.new_with_initialiser(1000, fn(subject) {
    process.send(subject, Tick)
    State(self: subject, db:, settings:, sender:, busy: False, again: False)
    |> actor.initialised
    |> actor.returning(subject)
    |> Ok
  })
  |> actor.named(name)
  |> actor.on_message(handle_message)
  |> actor.start
}

/// Wake the worker up because deliveries were enqueued. Never panics: if
/// the worker is restarting, its periodic poll picks them up.
pub fn notify(worker: Subject(Message)) -> Nil {
  case process.subject_owner(worker) {
    Ok(_pid) -> process.send(worker, Notify)
    Error(Nil) -> Nil
  }
}

fn handle_message(state: State, message: Message) -> actor.Next(State, Message) {
  case message {
    Tick -> {
      process.send_after(state.self, state.settings.poll_ms, Tick)
      actor.continue(run_or_queue(state))
    }
    Notify -> actor.continue(run_or_queue(state))
    BatchDone(claimed:) -> {
      let state = State(..state, busy: False)
      // A full batch may have left more due deliveries behind.
      case state.again || claimed >= state.settings.batch_size {
        True -> actor.continue(start_batch(state))
        False -> actor.continue(state)
      }
    }
  }
}

fn run_or_queue(state: State) -> State {
  case state.busy {
    True -> State(..state, again: True)
    False -> start_batch(state)
  }
}

/// Run one batch in its own process, which reports back with `BatchDone`.
/// Crashes are rescued, so a bad row cannot crash-loop the worker.
fn start_batch(state: State) -> State {
  let State(self:, db:, settings:, sender:, ..) = state
  process.spawn(fn() {
    let claimed = case
      exception.rescue(fn() { run_batch(db, settings, sender) })
    {
      Ok(claimed) -> claimed
      Error(crash) -> {
        wisp.log_error(
          "Alert delivery batch crashed: " <> string.inspect(crash),
        )
        0
      }
    }
    process.send(self, BatchDone(claimed))
  })
  State(..state, busy: True, again: False)
}

/// Claim due deliveries and attempt them concurrently. Returns how many
/// were claimed (including ones dead lettered because their target is gone).
pub fn run_batch(db: pog.Connection, settings: Settings, sender: Sender) -> Int {
  case
    deliveries.claim_due(
      db,
      limit: settings.batch_size,
      lease_ms: settings.lease_ms,
    )
  {
    Error(error) -> {
      wisp.log_warning(
        "Could not claim alert deliveries: " <> string.inspect(error),
      )
      0
    }
    Ok(deliveries.Claim(ready:, dead_lettered:)) -> {
      case dead_lettered {
        0 -> Nil
        count ->
          wisp.log_warning(
            "Dead lettered "
            <> int.to_string(count)
            <> " alert deliveries whose target is gone",
          )
      }
      let done = process.new_subject()
      list.each(ready, fn(claimed) {
        process.spawn(fn() {
          case
            exception.rescue(fn() { deliver(db, settings, sender, claimed) })
          {
            Ok(Nil) -> Nil
            Error(crash) ->
              wisp.log_error(
                "Alert delivery "
                <> uuid.to_string(claimed.delivery.id)
                <> " crashed: "
                <> string.inspect(crash),
              )
          }
          process.send(done, Nil)
        })
      })
      await_all(done, list.length(ready), settings.batch_timeout_ms)
      list.length(ready) + dead_lettered
    }
  }
}

fn await_all(done: Subject(Nil), remaining: Int, timeout_ms: Int) -> Nil {
  case remaining {
    0 -> Nil
    _ ->
      case process.receive(done, timeout_ms) {
        Ok(Nil) -> await_all(done, remaining - 1, timeout_ms)
        // Still running attempts record their own results; their leases
        // keep them from being claimed again meanwhile.
        Error(Nil) -> Nil
      }
  }
}

/// Attempt one claimed delivery and store the outcome.
fn deliver(
  db: pog.Connection,
  settings: Settings,
  sender: Sender,
  claimed: Claimed,
) -> Nil {
  let outcome = attempt(claimed, settings, sender, now_unix_s())
  let attempts = claimed.delivery.attempts + 1
  let decision =
    delivery.decide_next_state(
      attempts,
      claimed.delivery.max_attempts,
      outcome,
      settings.retry_base_ms,
    )
  case
    deliveries.record_result(
      db,
      claimed.delivery,
      attempts:,
      decision:,
      outcome:,
    )
  {
    Ok(Nil) -> log_attempt(claimed, attempts, outcome, decision)
    Error(error) ->
      wisp.log_error(
        "Could not record alert delivery "
        <> uuid.to_string(claimed.delivery.id)
        <> ": "
        <> string.inspect(error),
      )
  }
}

fn log_attempt(
  claimed: Claimed,
  attempts: Int,
  outcome: AttemptOutcome,
  decision: delivery.Decision,
) -> Nil {
  let subject =
    delivery.channel_to_string(claimed.delivery.channel)
    <> " delivery of alert "
    <> uuid.to_string(claimed.alert.id)
    <> " (attempt "
    <> int.to_string(attempts)
    <> "/"
    <> int.to_string(claimed.delivery.max_attempts)
    <> ")"
  let error = case outcome {
    Succeeded(_) -> ""
    Retry(error:, ..) | PermanentDeadLetter(error:, ..) -> ": " <> error
  }
  case decision {
    delivery.MarkDelivered -> wisp.log_info("Delivered " <> subject)
    delivery.ScheduleRetry(delay_ms:) ->
      wisp.log_warning(
        "Retrying "
        <> subject
        <> " in "
        <> int.to_string(delay_ms)
        <> " ms"
        <> error,
      )
    delivery.MarkDeadLetter(..) ->
      wisp.log_warning("Dead lettered " <> subject <> error)
  }
}

// Attempts -------------------------------------------------------------------

/// Make one attempt: build the request, send it, and classify the result.
/// `now_unix_s` stamps webhook signatures and VAPID JWTs.
pub fn attempt(
  claimed: Claimed,
  settings: Settings,
  sender: Sender,
  now_unix_s: Int,
) -> AttemptOutcome {
  case build_request(claimed, settings, now_unix_s) {
    Error(outcome) -> outcome
    Ok(request) ->
      case sender(request) {
        Ok(response) ->
          delivery.classify_response(
            claimed.delivery.channel,
            response.status,
            option.from_result(http_client.header(response, "retry-after")),
          )
        Error(error) -> delivery.transport_failure(error)
      }
  }
}

/// The HTTP request of an attempt, or the permanent failure that prevents
/// it (a target URL the current policy refuses, a corrupt subscription key,
/// Web Push without VAPID keys).
pub fn build_request(
  claimed: Claimed,
  settings: Settings,
  now_unix_s: Int,
) -> Result(OutgoingRequest, AttemptOutcome) {
  let alert = claimed.alert
  let delivery_id = uuid.to_string(alert.id)
  case claimed.target {
    WebhookTarget(url:, secret:) -> {
      use url <- result.try(
        webhook.validate_url(url, allow_insecure: settings.allow_insecure_urls)
        |> result.map_error(permanent),
      )
      let body = webhook.payload(alert)
      Ok(OutgoingRequest(
        url:,
        headers: webhook.request_headers(secret, alert.id, now_unix_s, body),
        content_type: "application/json",
        body: bit_array.from_string(body),
      ))
    }
    PushTarget(endpoint:, p256dh:, auth:) -> {
      use keypair <- result.try(option.to_result(
        settings.vapid,
        permanent("Web Push is not configured (no VAPID keys)"),
      ))
      use endpoint <- result.try(
        webhook.validate_url_field(
          endpoint,
          "endpoint",
          allow_insecure: settings.allow_insecure_urls,
        )
        |> result.map_error(permanent),
      )
      use subscriber_public <- result.try(
        push_subscription.validate_p256dh(p256dh)
        |> result.map_error(permanent),
      )
      use subscriber_auth <- result.try(
        push_subscription.validate_auth(auth) |> result.map_error(permanent),
      )
      use body <- result.try(
        web_push.encrypt(
          bit_array.from_string(push_payload(alert)),
          subscriber_public:,
          subscriber_auth:,
        )
        |> result.map_error(permanent),
      )
      use authorization <- result.try(
        vapid.authorization_header(
          keypair,
          subject: settings.vapid_subject,
          endpoint_url: endpoint,
          now_unix_s:,
        )
        |> result.map_error(permanent),
      )
      Ok(OutgoingRequest(
        url: endpoint,
        headers: [
          #("authorization", authorization),
          #("content-encoding", "aes128gcm"),
          #("ttl", int.to_string(settings.push_ttl_s)),
          #("urgency", "high"),
          #("topic", web_push.push_topic(alert.id)),
          #(webhook.delivery_id_header, delivery_id),
        ],
        content_type: "application/octet-stream",
        body:,
      ))
    }
  }
}

/// The plaintext of an alert's push message: the webhook payload, with the
/// alert message shortened if needed so it fits the 3993-byte limit of an
/// encrypted push message. The message is the only unbounded field (it
/// embeds device and zone names).
pub fn push_payload(alert: Alert) -> String {
  let payload = webhook.payload(alert)
  case
    bit_array.byte_size(bit_array.from_string(payload))
    <= web_push.max_payload_size
  {
    True -> payload
    False ->
      webhook.payload(
        Alert(..alert, message: string.slice(alert.message, 0, 400) <> "…"),
      )
  }
}

fn permanent(error: String) -> AttemptOutcome {
  PermanentDeadLetter(status_code: None, error:, remove_subscription: False)
}

fn now_unix_s() -> Int {
  timestamp.system_time()
  |> timestamp.to_unix_seconds_and_nanoseconds
  |> fn(pair) { pair.0 }
}
