import gleam/dynamic/decode
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/alert.{Alert}
import pet_tracker/domain/uuid
import pet_tracker/domain/webhook.{Webhook}

const secret = "whsec_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

fn sample_alert() -> alert.Alert {
  let assert Ok(id) = uuid.parse("6f1c2b0e-8a8e-4d7a-9a51-0c2f3e9b1d42")
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  Alert(
    id:,
    device_id:,
    safe_zone_id: None,
    alert_type: alert.LowBattery,
    message: "Luna's battery is low (19%)",
    latitude: -34.6037,
    longitude: -58.3816,
    recorded_at: timestamp.from_unix_seconds(1_765_000_000),
    created_at: timestamp.from_unix_seconds(1_765_000_001),
    acknowledged_at: None,
  )
}

// Signatures -------------------------------------------------------------------

pub fn sign_matches_an_independent_hmac_sha256_test() {
  // Python: hmac.new(secret, b"1700000000." + body, hashlib.sha256).hexdigest()
  assert webhook.sign(secret, 1_700_000_000, "{\"event\":\"alert\"}")
    == "sha256=ab57c73c04edf0b0095d746026df4765f89462ca2cbe78cad9a23c1c68dcd463"
}

pub fn verify_accepts_its_own_signature_test() {
  let body = webhook.payload(sample_alert())
  let header = webhook.sign(secret, 1_765_000_005, body)
  assert webhook.verify(secret, 1_765_000_005, body, header)
  // Upper-case hex and surrounding whitespace are tolerated.
  assert webhook.verify(
    secret,
    1_765_000_005,
    body,
    " sha256=" <> string.uppercase(string.drop_start(header, 7)) <> " ",
  )
}

pub fn verify_rejects_tampering_test() {
  let body = webhook.payload(sample_alert())
  let header = webhook.sign(secret, 1_765_000_005, body)
  // Another body, timestamp or secret.
  assert !webhook.verify(secret, 1_765_000_005, body <> " ", header)
  assert !webhook.verify(secret, 1_765_000_006, body, header)
  assert !webhook.verify(webhook.generate_secret(), 1_765_000_005, body, header)
  // Malformed headers.
  assert !webhook.verify(secret, 1_765_000_005, body, "")
  assert !webhook.verify(
    secret,
    1_765_000_005,
    body,
    string.drop_start(header, 7),
  )
  assert !webhook.verify(
    secret,
    1_765_000_005,
    body,
    "sha1=" <> string.drop_start(header, 7),
  )
  assert !webhook.verify(
    secret,
    1_765_000_005,
    body,
    string.drop_end(header, 2),
  )
  assert !webhook.verify(secret, 1_765_000_005, body, "sha256=zz")
}

pub fn generate_secret_test() {
  let first = webhook.generate_secret()
  assert string.length(first) == 70
  assert string.starts_with(first, "whsec_")
  assert string.drop_start(first, 6)
    |> string.to_graphemes
    |> list.all(fn(char) { string.contains("0123456789abcdef", char) })
  assert first != webhook.generate_secret()
}

// Payload and headers --------------------------------------------------------------

pub fn payload_carries_the_alert_and_its_id_test() {
  let sample = sample_alert()
  let decoder = {
    use event <- decode.field("event", decode.string)
    use delivery_id <- decode.field("delivery_id", decode.string)
    use alert_id <- decode.subfield(["alert", "id"], decode.string)
    use alert_type <- decode.subfield(["alert", "alert_type"], decode.string)
    decode.success(#(event, delivery_id, alert_id, alert_type))
  }
  let id = uuid.to_string(sample.id)
  assert json.parse(webhook.payload(sample), decoder)
    == Ok(#("alert", id, id, "low_battery"))
}

pub fn request_headers_test() {
  let sample = sample_alert()
  let body = webhook.payload(sample)
  let headers = webhook.request_headers(secret, sample.id, 1_765_000_005, body)
  let id = uuid.to_string(sample.id)
  assert list.key_find(headers, "x-pettracker-delivery-id") == Ok(id)
  assert list.key_find(headers, "idempotency-key") == Ok(id)
  assert list.key_find(headers, "x-pettracker-event") == Ok("alert")
  assert list.key_find(headers, "x-pettracker-timestamp") == Ok("1765000005")
  let assert Ok(signature) = list.key_find(headers, "x-pettracker-signature")
  assert webhook.verify(secret, 1_765_000_005, body, signature)
  // No header ever carries the secret itself.
  assert !list.any(headers, fn(header) { string.contains(header.1, secret) })
}

// JSON ---------------------------------------------------------------------------

pub fn to_json_never_includes_the_secret_test() {
  let assert Ok(id) = uuid.parse("7c9e6679-7425-40de-944b-e07fc1f90ae7")
  let assert Ok(owner_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let hook =
    Webhook(
      id:,
      owner_id:,
      name: "Home automation",
      url: "https://hooks.example.com/pets",
      secret:,
      active: True,
      created_at: timestamp.from_unix_seconds(1_765_000_000),
    )
  let listed = json.to_string(webhook.to_json(hook))
  assert !string.contains(listed, secret)
  assert !string.contains(listed, "secret")
  // The owner id is not part of the API shape either.
  assert !string.contains(listed, uuid.to_string(owner_id))
  assert json.parse(listed, decode.at(["url"], decode.string))
    == Ok("https://hooks.example.com/pets")

  let created = json.to_string(webhook.created_to_json(hook))
  assert json.parse(created, decode.at(["secret"], decode.string)) == Ok(secret)
}

// URLs -------------------------------------------------------------------------

pub fn validate_url_accepts_https_test() {
  [
    "https://hooks.example.com/pets", "https://hooks.example.com:8443/a?b=c",
    "HTTPS://Hooks.Example.com/", "https://192.0.2.10/hook",
  ]
  |> list.each(fn(url) {
    assert webhook.validate_url(url, allow_insecure: False) == Ok(url) as url
    assert webhook.validate_url(url, allow_insecure: True) == Ok(url) as url
  })
}

pub fn validate_url_requires_https_unless_insecure_is_allowed_test() {
  let url = "http://host.docker.internal:8099/hook"
  assert webhook.validate_url(url, allow_insecure: False)
    == Error("url must start with https://")
  assert webhook.validate_url(url, allow_insecure: True) == Ok(url)
  assert webhook.validate_url("http://127.0.0.1/", allow_insecure: True)
    == Ok("http://127.0.0.1/")
}

pub fn validate_url_rejects_unsafe_urls_test() {
  let rejected = fn(url, message) {
    assert webhook.validate_url(url, allow_insecure: True) == Error(message)
      as url
  }
  rejected("", "url must not be empty")
  rejected("ftp://example.com/", "url must start with http:// or https://")
  rejected("javascript:alert(1)", "url must start with http:// or https://")
  rejected("file:///etc/passwd", "url must start with http:// or https://")
  rejected("//example.com/hook", "url must start with http:// or https://")
  rejected("https:///path", "url must include a host")
  rejected("https://user:pass@example.com/", "url must not include credentials")
  rejected("https://user@example.com/", "url must not include credentials")
  rejected("https://example.com/hook#frag", "url must not include a fragment")
  rejected(
    " https://example.com/",
    "url must not contain whitespace or control characters",
  )
  rejected(
    "https://example.com/a b",
    "url must not contain whitespace or control characters",
  )
  rejected(
    "https://example.com/\n",
    "url must not contain whitespace or control characters",
  )
  rejected(
    "https://example.com/\u{0000}",
    "url must not contain whitespace or control characters",
  )
  rejected(
    "https://example.com/" <> string.repeat("a", 2048),
    "url must be at most 2048 characters",
  )
  // The field name is part of the message.
  assert webhook.validate_url_field(
      "http://push.example.net/x",
      "endpoint",
      allow_insecure: False,
    )
    == Error("endpoint must start with https://")
}

// Requests ---------------------------------------------------------------------

pub fn validate_request_test() {
  let assert Ok(request) =
    json.parse(
      "{\"name\":\"  Home  \",\"url\":\"https://hooks.example.com/pets\"}",
      webhook.request_decoder(),
    )
  assert webhook.validate(request, allow_insecure: False)
    == Ok(webhook.NewWebhook(
      name: "Home",
      url: "https://hooks.example.com/pets",
      active: True,
    ))
  let assert Ok(request) =
    json.parse(
      "{\"name\":\"\",\"url\":\"https://hooks.example.com/pets\"}",
      webhook.request_decoder(),
    )
  assert webhook.validate(request, allow_insecure: False)
    == Error("name must not be empty")
  let assert Ok(request) =
    json.parse(
      "{\"name\":\"x\",\"url\":\"http://hooks.example.com\",\"active\":false}",
      webhook.request_decoder(),
    )
  assert webhook.validate(request, allow_insecure: False)
    == Error("url must start with https://")
  assert webhook.validate(request, allow_insecure: True)
    == Ok(webhook.NewWebhook(
      name: "x",
      url: "http://hooks.example.com",
      active: False,
    ))
}

pub fn validate_patch_test() {
  let patch = fn(body, allow_insecure) {
    let assert Ok(request) = json.parse(body, webhook.patch_decoder())
    webhook.validate_patch(request, allow_insecure:)
  }
  assert patch("{\"active\":false}", False)
    == Ok(webhook.WebhookPatch(name: None, url: None, active: Some(False)))
  assert patch(
      "{\"name\":\" Renamed \",\"url\":\"https://a.example/x\"}",
      False,
    )
    == Ok(webhook.WebhookPatch(
      name: Some("Renamed"),
      url: Some("https://a.example/x"),
      active: None,
    ))
  assert patch("{}", False)
    == Error("Request body must include at least one of: active, name, url")
  assert patch("{\"secret\":\"mine\"}", False)
    == Error("Unknown field: secret (allowed: active, name, url)")
  assert patch("{\"url\":\"http://a.example/x\"}", False)
    == Error("url must start with https://")
  assert patch("{\"name\":\"   \"}", True) == Error("name must not be empty")
}
