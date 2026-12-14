//// Per-device collar tokens.
////
//// `POST /api/v1/devices` and `POST /api/v1/devices/:id/rotate-token`
//// generate a random token and return it exactly once. Only its SHA-256
//// digest is stored (`devices.token_hash`), so a database leak does not leak
//// usable credentials. The collar presents the token on every telemetry
//// upload, either as `Authorization: Bearer <token>` or as
//// `X-Device-Token: <token>`.

import gleam/bit_array
import gleam/crypto
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/string

/// Every generated token starts with this prefix, which makes leaked tokens
/// easy to recognise (for example by secret scanners).
pub const prefix = "ptk_"

/// Random bytes per token: 256 bits of entropy.
const token_bytes = 32

pub type Verdict {
  /// The upload may proceed.
  Authorized
  /// The device has a token but the request carries none (`401`).
  MissingToken
  /// The request carries a token that does not match (`403`).
  InvalidToken
}

/// A new random token: `ptk_` followed by 64 lowercase hex digits.
pub fn generate() -> String {
  prefix <> to_hex(crypto.strong_random_bytes(token_bytes))
}

/// The lowercase hex SHA-256 digest stored in `devices.token_hash`.
pub fn hash(token: String) -> String {
  to_hex(digest(token))
}

/// Decide whether a request may upload telemetry for a device.
///
/// Devices without a stored digest (registered before collar tokens existed)
/// accept any request, with or without a token. Digests are compared with
/// `crypto.secure_compare`, in constant time.
pub fn authorize(
  expected_hash expected_hash: Option(String),
  provided provided: Option(String),
) -> Verdict {
  case expected_hash, provided {
    None, _ -> Authorized
    Some(_), None -> MissingToken
    Some(expected), Some(token) ->
      case bit_array.base16_decode(expected) {
        Ok(expected) ->
          case crypto.secure_compare(digest(token), expected) {
            True -> Authorized
            False -> InvalidToken
          }
        // A malformed stored digest can never match.
        Error(Nil) -> InvalidToken
      }
  }
}

/// Extract the collar token from request headers (lowercase names, as in
/// `gleam_http`).
///
/// `Authorization: Bearer <token>` (scheme matched case-insensitively) takes
/// precedence over `X-Device-Token: <token>`. Tokens are trimmed; blank
/// values count as absent.
pub fn from_headers(headers: List(#(String, String))) -> Option(String) {
  let bearer = case list.key_find(headers, "authorization") {
    Ok(value) -> bearer_token(value)
    Error(Nil) -> None
  }
  case bearer, list.key_find(headers, "x-device-token") {
    Some(token), _ -> Some(token)
    None, Ok(value) -> non_blank(value)
    None, Error(Nil) -> None
  }
}

fn bearer_token(value: String) -> Option(String) {
  let value = string.trim_start(value)
  case string.lowercase(string.slice(value, 0, 7)) {
    "bearer " -> non_blank(string.drop_start(value, 7))
    _ -> None
  }
}

fn non_blank(value: String) -> Option(String) {
  case string.trim(value) {
    "" -> None
    token -> Some(token)
  }
}

fn digest(token: String) -> BitArray {
  crypto.hash(crypto.Sha256, bit_array.from_string(token))
}

fn to_hex(bytes: BitArray) -> String {
  bytes |> bit_array.base16_encode |> string.lowercase
}
