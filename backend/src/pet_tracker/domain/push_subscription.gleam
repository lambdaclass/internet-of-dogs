//// Browser Web Push subscriptions (`PushSubscription` in the Push API).
////
//// A browser subscribes with the server's VAPID public key and hands the
//// result to `POST /api/v1/push/subscriptions` in the shape
//// `PushSubscription.toJSON()` produces:
////
////     {"endpoint": "https://push.example.net/...",
////      "expirationTime": null,
////      "keys": {"p256dh": "<base64url>", "auth": "<base64url>"},
////      "user_agent": "optional label"}
////
//// `p256dh` is the browser's P-256 public key (65 bytes, uncompressed) and
//// `auth` a 16-byte secret; both feed the RFC 8291 encryption of every
//// message. They are stored as canonical unpadded base64url.

import gleam/bit_array
import gleam/dynamic/decode.{type Decoder}
import gleam/int
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/p256
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/vapid
import pet_tracker/domain/web_push
import pet_tracker/domain/webhook

pub type PushSubscription {
  PushSubscription(
    id: Uuid,
    owner_id: Uuid,
    endpoint: String,
    /// Unpadded base64url of the 65-byte public key.
    p256dh: String,
    /// Unpadded base64url of the 16-byte auth secret.
    auth: String,
    user_agent: Option(String),
    created_at: Timestamp,
  )
}

/// A validated subscription, ready to store.
pub type NewPushSubscription {
  NewPushSubscription(
    endpoint: String,
    p256dh: String,
    auth: String,
    user_agent: Option(String),
  )
}

pub type SubscriptionRequest {
  SubscriptionRequest(
    endpoint: String,
    p256dh: String,
    auth: String,
    user_agent: Option(String),
  )
}

pub const max_user_agent_length = 512

/// Decode `PushSubscription.toJSON()` plus an optional `user_agent`.
/// `expirationTime` and any other field are ignored.
pub fn request_decoder() -> Decoder(SubscriptionRequest) {
  use endpoint <- decode.field("endpoint", decode.string)
  use p256dh <- decode.subfield(["keys", "p256dh"], decode.string)
  use auth <- decode.subfield(["keys", "auth"], decode.string)
  use user_agent <- decode.optional_field(
    "user_agent",
    None,
    decode.optional(decode.string),
  )
  decode.success(SubscriptionRequest(endpoint:, p256dh:, auth:, user_agent:))
}

pub fn validate(
  request: SubscriptionRequest,
  allow_insecure allow_insecure: Bool,
) -> Result(NewPushSubscription, String) {
  use endpoint <- result.try(webhook.validate_url_field(
    request.endpoint,
    "endpoint",
    allow_insecure:,
  ))
  use p256dh <- result.try(validate_p256dh(request.p256dh))
  use auth <- result.try(validate_auth(request.auth))
  use user_agent <- result.try(validate_user_agent(request.user_agent))
  Ok(NewPushSubscription(
    endpoint:,
    p256dh: vapid.base64url_encode(p256dh),
    auth: vapid.base64url_encode(auth),
    user_agent:,
  ))
}

/// The decoded `p256dh` key: a 65-byte uncompressed point on P-256.
pub fn validate_p256dh(raw: String) -> Result(BitArray, String) {
  case vapid.base64url_decode(string.trim(raw)) {
    Ok(<<4, _:bytes-size(64)>> as key) ->
      case p256.is_valid_public_key(key) {
        True -> Ok(key)
        False -> Error("keys.p256dh is not a point on the P-256 curve")
      }
    _ ->
      Error(
        "keys.p256dh must be a base64url-encoded uncompressed P-256 public key (65 bytes)",
      )
  }
}

/// The decoded `auth` secret: 16 bytes.
pub fn validate_auth(raw: String) -> Result(BitArray, String) {
  case vapid.base64url_decode(string.trim(raw)) {
    Ok(secret) ->
      case bit_array.byte_size(secret) == web_push.auth_secret_size {
        True -> Ok(secret)
        False -> Error(auth_error)
      }
    Error(Nil) -> Error(auth_error)
  }
}

const auth_error = "keys.auth must be a base64url-encoded 16-byte secret"

fn validate_user_agent(raw: Option(String)) -> Result(Option(String), String) {
  case option.map(raw, string.trim) {
    None | Some("") -> Ok(None)
    Some(user_agent) ->
      case string.length(user_agent) <= max_user_agent_length {
        True -> Ok(Some(user_agent))
        False ->
          Error(
            "user_agent must be at most "
            <> int.to_string(max_user_agent_length)
            <> " characters",
          )
      }
  }
}

/// A subscription as the API returns it: no keys, which only the delivery
/// worker needs.
pub fn to_json(subscription: PushSubscription) -> Json {
  json.object([
    #("id", uuid.to_json(subscription.id)),
    #("endpoint", json.string(subscription.endpoint)),
    #("user_agent", json.nullable(subscription.user_agent, json.string)),
    #("created_at", time.to_json(subscription.created_at)),
  ])
}
