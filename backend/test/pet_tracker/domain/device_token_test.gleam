import gleam/int
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import pet_tracker/domain/device_token.{Authorized, InvalidToken, MissingToken}

fn is_lowercase_hex(value: String) -> Bool {
  value
  |> string.to_graphemes
  |> list.all(fn(char) { string.contains("0123456789abcdef", char) })
}

pub fn generate_format_test() {
  let token = device_token.generate()
  assert string.starts_with(token, "ptk_")
  assert string.length(token) == 4 + 64
  assert is_lowercase_hex(string.drop_start(token, 4))
}

pub fn generate_is_random_test() {
  let tokens =
    list.map(inclusive_range(1, 20), fn(_) { device_token.generate() })
  assert list.length(list.unique(tokens)) == 20
}

pub fn hash_is_lowercase_sha256_hex_test() {
  assert device_token.hash("abc")
    == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
  let hashed = device_token.hash(device_token.generate())
  assert string.length(hashed) == 64
  assert is_lowercase_hex(hashed)
}

pub fn legacy_devices_accept_any_request_test() {
  assert device_token.authorize(expected_hash: None, provided: None)
    == Authorized
  assert device_token.authorize(expected_hash: None, provided: Some("anything"))
    == Authorized
}

pub fn authorize_test() {
  let token = device_token.generate()
  let expected = Some(device_token.hash(token))
  assert device_token.authorize(expected_hash: expected, provided: Some(token))
    == Authorized
  assert device_token.authorize(expected_hash: expected, provided: None)
    == MissingToken
  assert device_token.authorize(
      expected_hash: expected,
      provided: Some(device_token.generate()),
    )
    == InvalidToken
  // Tokens are compared exactly: no case folding, no prefix matching.
  assert device_token.authorize(
      expected_hash: expected,
      provided: Some(string.uppercase(token)),
    )
    == InvalidToken
  assert device_token.authorize(
      expected_hash: expected,
      provided: Some(string.drop_end(token, 1)),
    )
    == InvalidToken
}

pub fn malformed_stored_hash_never_matches_test() {
  assert device_token.authorize(
      expected_hash: Some("not-hex"),
      provided: Some("ptk_x"),
    )
    == InvalidToken
  assert device_token.authorize(expected_hash: Some(""), provided: Some(""))
    == InvalidToken
}

pub fn from_headers_bearer_test() {
  assert device_token.from_headers([#("authorization", "Bearer ptk_abc")])
    == Some("ptk_abc")
  // The scheme is case-insensitive and the token is trimmed.
  assert device_token.from_headers([#("authorization", "bearer   ptk_abc  ")])
    == Some("ptk_abc")
  assert device_token.from_headers([#("authorization", "BEARER ptk_abc")])
    == Some("ptk_abc")
  assert device_token.from_headers([#("authorization", "  Bearer ptk_abc")])
    == Some("ptk_abc")
}

pub fn from_headers_x_device_token_test() {
  assert device_token.from_headers([#("x-device-token", " ptk_abc ")])
    == Some("ptk_abc")
  // Other authorization schemes fall back to X-Device-Token.
  assert device_token.from_headers([
      #("authorization", "Basic dXNlcjpwYXNz"),
      #("x-device-token", "ptk_abc"),
    ])
    == Some("ptk_abc")
  // An empty bearer token falls back too.
  assert device_token.from_headers([
      #("authorization", "Bearer   "),
      #("x-device-token", "ptk_abc"),
    ])
    == Some("ptk_abc")
}

pub fn from_headers_bearer_takes_precedence_test() {
  assert device_token.from_headers([
      #("x-device-token", "ptk_header"),
      #("authorization", "Bearer ptk_bearer"),
    ])
    == Some("ptk_bearer")
}

pub fn from_headers_missing_or_blank_test() {
  assert device_token.from_headers([]) == None
  assert device_token.from_headers([#("content-type", "application/json")])
    == None
  assert device_token.from_headers([#("x-device-token", "   ")]) == None
  assert device_token.from_headers([#("authorization", "Bearer")]) == None
  assert device_token.from_headers([#("authorization", "Token ptk_abc")])
    == None
}

/// `[from, from + 1, ..., to]`.
fn inclusive_range(from: Int, to: Int) -> List(Int) {
  int.range(from: to, to: from - 1, with: [], run: list.prepend)
}
