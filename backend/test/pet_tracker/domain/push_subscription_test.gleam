import gleam/json
import gleam/option.{None, Some}
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/push_subscription.{
  NewPushSubscription, PushSubscription, SubscriptionRequest,
}
import pet_tracker/domain/uuid

/// The user agent key and auth secret of RFC 8291, Appendix A.
const p256dh = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"

const auth = "BTBZMqHH6r4Tts7J_aSIgg"

const endpoint = "https://fcm.googleapis.com/fcm/send/abc:def"

fn request(
  endpoint: String,
  p256dh: String,
  auth: String,
) -> push_subscription.SubscriptionRequest {
  SubscriptionRequest(endpoint:, p256dh:, auth:, user_agent: None)
}

pub fn decodes_push_subscription_to_json_test() {
  let body =
    "{\"endpoint\":\""
    <> endpoint
    <> "\",\"expirationTime\":null,\"keys\":{\"p256dh\":\""
    <> p256dh
    <> "\",\"auth\":\""
    <> auth
    <> "\"},\"user_agent\":\"Firefox on Linux\"}"
  assert json.parse(body, push_subscription.request_decoder())
    == Ok(SubscriptionRequest(
      endpoint:,
      p256dh:,
      auth:,
      user_agent: Some("Firefox on Linux"),
    ))
  // keys are required.
  let assert Error(_) =
    json.parse(
      "{\"endpoint\":\"" <> endpoint <> "\"}",
      push_subscription.request_decoder(),
    )
}

pub fn validate_accepts_a_browser_subscription_test() {
  assert push_subscription.validate(
      request(endpoint, p256dh, auth),
      allow_insecure: False,
    )
    == Ok(NewPushSubscription(endpoint:, p256dh:, auth:, user_agent: None))
  // Padded keys are stored in canonical unpadded form; blank user agents are
  // dropped.
  assert push_subscription.validate(
      SubscriptionRequest(
        endpoint:,
        p256dh: p256dh <> "=",
        auth: auth <> "==",
        user_agent: Some("  "),
      ),
      allow_insecure: False,
    )
    == Ok(NewPushSubscription(endpoint:, p256dh:, auth:, user_agent: None))
}

pub fn validate_checks_the_endpoint_scheme_test() {
  let insecure = "http://host.docker.internal:8099/push/1"
  assert push_subscription.validate(
      request(insecure, p256dh, auth),
      allow_insecure: False,
    )
    == Error("endpoint must start with https://")
  let assert Ok(_) =
    push_subscription.validate(
      request(insecure, p256dh, auth),
      allow_insecure: True,
    )
}

pub fn validate_rejects_bad_keys_test() {
  let key_error =
    "keys.p256dh must be a base64url-encoded uncompressed P-256 public key (65 bytes)"
  let validate = fn(p256dh, auth) {
    push_subscription.validate(
      request(endpoint, p256dh, auth),
      allow_insecure: False,
    )
  }
  assert validate("", auth) == Error(key_error)
  assert validate(string.drop_end(p256dh, 4), auth) == Error(key_error)
  assert validate(string.replace(p256dh, "_", "/"), auth) == Error(key_error)
  // 65 bytes starting with 0x04, but not a point on the curve.
  assert validate("BA" <> string.repeat("A", 85), auth)
    == Error("keys.p256dh is not a point on the P-256 curve")
  let auth_error = "keys.auth must be a base64url-encoded 16-byte secret"
  assert validate(p256dh, "") == Error(auth_error)
  assert validate(p256dh, "AQID") == Error(auth_error)
  assert validate(p256dh, "not base64!") == Error(auth_error)
}

pub fn validate_limits_the_user_agent_test() {
  let assert Error(message) =
    push_subscription.validate(
      SubscriptionRequest(
        endpoint:,
        p256dh:,
        auth:,
        user_agent: Some(string.repeat("a", 513)),
      ),
      allow_insecure: False,
    )
  assert message == "user_agent must be at most 512 characters"
}

pub fn to_json_has_no_keys_test() {
  let assert Ok(id) = uuid.parse("7c9e6679-7425-40de-944b-e07fc1f90ae7")
  let assert Ok(owner_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let encoded =
    PushSubscription(
      id:,
      owner_id:,
      endpoint:,
      p256dh:,
      auth:,
      user_agent: Some("Firefox"),
      created_at: timestamp.from_unix_seconds(1_765_000_000),
    )
    |> push_subscription.to_json
    |> json.to_string
  assert string.contains(encoded, endpoint)
  assert !string.contains(encoded, p256dh)
  assert !string.contains(encoded, auth)
  assert !string.contains(encoded, uuid.to_string(owner_id))
}
