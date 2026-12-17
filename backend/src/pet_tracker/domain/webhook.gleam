//// Owner webhooks: HTTPS endpoints that receive every alert as a signed
//// JSON POST.
////
//// Each webhook has its own secret (`whsec_` + 64 hex digits), returned
//// only when the webhook is created and when it is rotated. Every delivery
//// carries
////
////     X-PetTracker-Timestamp: <unix seconds>
////     X-PetTracker-Signature: sha256=<hex HMAC-SHA256(secret, timestamp + "." + body)>
////     X-PetTracker-Delivery-Id: <alert id>     (also sent as Idempotency-Key)
////
//// The HMAC key is the whole secret string, prefix included. Receivers
//// recompute the signature over the raw body, compare in constant time,
//// reject stale timestamps, and use the delivery id to process each alert
//// once: deliveries are retried, so the same alert may arrive more than once.

import gleam/bit_array
import gleam/crypto
import gleam/dynamic/decode.{type Decoder}
import gleam/int
import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import gleam/uri
import pet_tracker/domain/alert.{type Alert}
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

pub type Webhook {
  Webhook(
    id: Uuid,
    owner_id: Uuid,
    name: String,
    url: String,
    /// The signing secret. Never part of `to_json`.
    secret: String,
    /// Inactive webhooks receive no new deliveries.
    active: Bool,
    created_at: Timestamp,
  )
}

/// A validated `POST /api/v1/webhooks` body.
pub type NewWebhook {
  NewWebhook(name: String, url: String, active: Bool)
}

/// A validated `PATCH /api/v1/webhooks/:id` body; `None` keeps a field.
pub type WebhookPatch {
  WebhookPatch(name: Option(String), url: Option(String), active: Option(Bool))
}

/// Header names, lowercase as `gleam_http` and `httpc` use them.
pub const signature_header = "x-pettracker-signature"

pub const timestamp_header = "x-pettracker-timestamp"

pub const delivery_id_header = "x-pettracker-delivery-id"

pub const event_header = "x-pettracker-event"

pub const secret_prefix = "whsec_"

pub const max_name_length = 100

pub const max_url_length = 2048

/// Random bytes per secret: 256 bits.
const secret_bytes = 32

// Requests ---------------------------------------------------------------------

pub type WebhookRequest {
  WebhookRequest(name: String, url: String, active: Option(Bool))
}

pub fn request_decoder() -> Decoder(WebhookRequest) {
  use name <- decode.field("name", decode.string)
  use url <- decode.field("url", decode.string)
  use active <- validation.present_field("active", decode.bool)
  decode.success(WebhookRequest(name:, url:, active:))
}

pub fn validate(
  request: WebhookRequest,
  allow_insecure allow_insecure: Bool,
) -> Result(NewWebhook, String) {
  use name <- result.try(validate_name(request.name))
  use url <- result.try(validate_url(request.url, allow_insecure:))
  Ok(NewWebhook(name:, url:, active: option.unwrap(request.active, True)))
}

pub type PatchRequest {
  PatchRequest(
    fields: List(String),
    name: Option(String),
    url: Option(String),
    active: Option(Bool),
  )
}

const editable_fields = ["active", "name", "url"]

pub fn patch_decoder() -> Decoder(PatchRequest) {
  use fields <- decode.then(validation.object_keys())
  use name <- validation.present_field("name", decode.string)
  use url <- validation.present_field("url", decode.string)
  use active <- validation.present_field("active", decode.bool)
  decode.success(PatchRequest(fields:, name:, url:, active:))
}

/// Only `name`, `url` and `active` can change; the secret changes through
/// `POST /api/v1/webhooks/:id/rotate-secret`.
pub fn validate_patch(
  request: PatchRequest,
  allow_insecure allow_insecure: Bool,
) -> Result(WebhookPatch, String) {
  use _ <- result.try(
    validation.check_patch_fields(
      request.fields,
      editable: editable_fields,
      read_only: [],
    ),
  )
  use name <- result.try(optional(request.name, validate_name))
  use url <- result.try(optional(request.url, validate_url(_, allow_insecure:)))
  Ok(WebhookPatch(name:, url:, active: request.active))
}

fn optional(
  value: Option(a),
  check: fn(a) -> Result(b, String),
) -> Result(Option(b), String) {
  case value {
    Some(value) -> check(value) |> result.map(Some)
    None -> Ok(None)
  }
}

fn validate_name(raw: String) -> Result(String, String) {
  use name <- result.try(validation.non_empty(raw, "name"))
  case string.length(name) <= max_name_length {
    True -> Ok(name)
    False ->
      Error(
        "name must be at most "
        <> int.to_string(max_name_length)
        <> " characters",
      )
  }
}

// URLs -------------------------------------------------------------------------

/// Validate a webhook `url`. See `validate_url_field`.
pub fn validate_url(
  raw: String,
  allow_insecure allow_insecure: Bool,
) -> Result(String, String) {
  validate_url_field(raw, "url", allow_insecure:)
}

/// Validate an outgoing delivery URL (a webhook `url` or a push `endpoint`)
/// named `field` in error messages.
///
/// The URL must be absolute, at most 2048 characters, with an `https`
/// scheme (or `http` when `allow_insecure` is set, for local development and
/// test receivers), a host, and no credentials, fragment, whitespace or
/// control characters. Delivery requests never follow redirects, so the
/// validated URL is the only place a request can go.
pub fn validate_url_field(
  raw: String,
  field: String,
  allow_insecure allow_insecure: Bool,
) -> Result(String, String) {
  let schemes = case allow_insecure {
    True -> "http:// or https://"
    False -> "https://"
  }
  let scheme_allowed = case string.lowercase(string.slice(raw, 0, 8)) {
    "https://" -> True
    "http://" <> _ -> allow_insecure
    _ -> False
  }
  let has_forbidden_char =
    string.to_utf_codepoints(raw)
    |> list.any(fn(codepoint) {
      let code = string.utf_codepoint_to_int(codepoint)
      code <= 0x20 || code == 0x7F || { code >= 0x80 && code <= 0x9F }
    })
  case raw {
    "" -> Error(field <> " must not be empty")
    _ if has_forbidden_char ->
      Error(field <> " must not contain whitespace or control characters")
    _ if !scheme_allowed -> Error(field <> " must start with " <> schemes)
    _ ->
      case string.length(raw) > max_url_length, uri.parse(raw) {
        True, _ ->
          Error(
            field
            <> " must be at most "
            <> int.to_string(max_url_length)
            <> " characters",
          )
        False, Error(Nil) -> Error(field <> " must be a valid URL")
        False, Ok(parsed) -> check_parsed_url(raw, parsed, field)
      }
  }
}

fn check_parsed_url(
  raw: String,
  parsed: uri.Uri,
  field: String,
) -> Result(String, String) {
  case parsed {
    uri.Uri(host: None, ..) | uri.Uri(host: Some(""), ..) ->
      Error(field <> " must include a host")
    uri.Uri(userinfo: Some(_), ..) ->
      Error(field <> " must not include credentials")
    uri.Uri(fragment: Some(_), ..) ->
      Error(field <> " must not include a fragment")
    uri.Uri(port: Some(port), ..) if port < 1 || port > 65_535 ->
      Error(field <> " has an invalid port")
    _ ->
      // `uri.parse` reads `https://user@host` as credentials, but also
      // tolerates `@` it cannot place; refuse any `@` before the path.
      case string.contains(authority_of(raw), "@") {
        True -> Error(field <> " must not include credentials")
        False -> Ok(raw)
      }
  }
}

/// The part of a URL between `//` and the next `/`, `?` or `#`.
fn authority_of(url: String) -> String {
  case string.split_once(url, "//") {
    Ok(#(_, rest)) ->
      string.to_graphemes(rest)
      |> list.take_while(fn(char) { char != "/" && char != "?" && char != "#" })
      |> string.concat
    Error(Nil) -> ""
  }
}

// Secrets and signatures --------------------------------------------------------

/// A new random secret: `whsec_` followed by 64 lowercase hex digits.
pub fn generate_secret() -> String {
  secret_prefix <> to_hex(crypto.strong_random_bytes(secret_bytes))
}

/// The `X-PetTracker-Signature` value for a body sent at `timestamp_s`:
/// `sha256=` and the lowercase hex HMAC-SHA256, keyed with the secret, of
/// `"<timestamp_s>.<body>"`.
pub fn sign(secret: String, timestamp_s: Int, body: String) -> String {
  "sha256=" <> to_hex(signature_bytes(secret, timestamp_s, body))
}

/// Check a signature header in constant time.
pub fn verify(
  secret: String,
  timestamp_s: Int,
  body: String,
  header: String,
) -> Bool {
  case string.trim(header) {
    "sha256=" <> hex ->
      case bit_array.base16_decode(hex) {
        Ok(provided) ->
          crypto.secure_compare(
            signature_bytes(secret, timestamp_s, body),
            provided,
          )
        Error(Nil) -> False
      }
    _ -> False
  }
}

fn signature_bytes(secret: String, timestamp_s: Int, body: String) -> BitArray {
  crypto.hmac(
    bit_array.from_string(int.to_string(timestamp_s) <> "." <> body),
    crypto.Sha256,
    bit_array.from_string(secret),
  )
}

// Deliveries -----------------------------------------------------------------------

/// The JSON body delivered for an alert, to webhooks and (encrypted) to Web
/// Push subscriptions. `delivery_id` is the alert id, the idempotency key
/// that stays the same across retries and channels.
pub fn payload(alert: Alert) -> String {
  json.object([
    #("event", json.string("alert")),
    #("delivery_id", uuid.to_json(alert.id)),
    #("alert", alert.to_json(alert)),
  ])
  |> json.to_string
}

/// The headers of a signed delivery of `body` (see the module docs).
pub fn request_headers(
  secret: String,
  alert_id: Uuid,
  timestamp_s: Int,
  body: String,
) -> List(#(String, String)) {
  let delivery_id = uuid.to_string(alert_id)
  [
    #("user-agent", "pet-tracker-webhooks/1.0"),
    #(event_header, "alert"),
    #(delivery_id_header, delivery_id),
    #("idempotency-key", delivery_id),
    #(timestamp_header, int.to_string(timestamp_s)),
    #(signature_header, sign(secret, timestamp_s, body)),
  ]
}

// JSON -------------------------------------------------------------------------

/// A webhook as the API returns it. Never includes the secret.
pub fn to_json(webhook: Webhook) -> Json {
  json.object(fields(webhook))
}

/// A webhook with its secret: only in the responses that create the webhook
/// or rotate its secret.
pub fn created_to_json(webhook: Webhook) -> Json {
  json.object(
    list.append(fields(webhook), [#("secret", json.string(webhook.secret))]),
  )
}

fn fields(webhook: Webhook) -> List(#(String, Json)) {
  [
    #("id", uuid.to_json(webhook.id)),
    #("name", json.string(webhook.name)),
    #("url", json.string(webhook.url)),
    #("active", json.bool(webhook.active)),
    #("created_at", time.to_json(webhook.created_at)),
  ]
}

fn to_hex(bytes: BitArray) -> String {
  bytes |> bit_array.base16_encode |> string.lowercase
}
