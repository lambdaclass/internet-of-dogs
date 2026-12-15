//// Owner session tokens.
////
//// `POST /api/v1/auth/register` and `POST /api/v1/auth/login` generate a
//// random token, return it in the body and in the `pt_session` cookie, and
//// store only its SHA-256 digest (`owner_sessions.token_hash`). Dashboard
//// requests present it as `Authorization: Bearer pts_...` or through the
//// cookie.
////
//// Session tokens start with `pts_`, collar tokens with `ptk_`. Only
//// well-formed `pts_` tokens are ever looked up, so a collar token can never
//// authenticate an owner.

import gleam/bit_array
import gleam/crypto
import gleam/http/cookie
import gleam/int
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/string

pub const prefix = "pts_"

/// Name of the session cookie.
pub const cookie_name = "pt_session"

/// Session lifetime: 7 days.
pub const ttl_seconds = 604_800

/// Random bytes per token: 256 bits of entropy.
const token_bytes = 32

/// Where a request carried its session token.
pub type Source {
  /// `Authorization: Bearer pts_...`
  BearerHeader
  /// `Cookie: pt_session=pts_...`, sent automatically by browsers.
  SessionCookie
}

pub type Credential {
  Credential(token: String, source: Source)
}

/// A new random token: `pts_` followed by 64 lowercase hex digits.
pub fn generate() -> String {
  prefix <> to_hex(crypto.strong_random_bytes(token_bytes))
}

/// The lowercase hex SHA-256 digest stored in `owner_sessions.token_hash`.
pub fn hash(token: String) -> String {
  to_hex(crypto.hash(crypto.Sha256, bit_array.from_string(token)))
}

/// Whether `token` is `pts_` followed by exactly 64 lowercase hex digits.
pub fn is_well_formed(token: String) -> Bool {
  case token {
    "pts_" <> digits ->
      bit_array.byte_size(bit_array.from_string(digits)) == 64
      && list.all(string.to_graphemes(digits), fn(char) {
        string.contains("0123456789abcdef", char)
      })
    _ -> False
  }
}

/// Extract a well-formed session token from request headers (lowercase
/// names, as in `gleam_http`).
///
/// An `Authorization: Bearer` token (scheme matched case-insensitively,
/// token trimmed) takes precedence over the `pt_session` cookie. Anything
/// that is not a well-formed `pts_` token, including collar `ptk_` tokens,
/// is ignored.
pub fn from_headers(headers: List(#(String, String))) -> Option(Credential) {
  let bearer =
    list.find_map(headers, fn(header) {
      case header {
        #("authorization", value) ->
          case bearer_token(value) {
            Some(token) -> Ok(token)
            None -> Error(Nil)
          }
        _ -> Error(Nil)
      }
    })
  case bearer {
    Ok(token) -> Some(Credential(token:, source: BearerHeader))
    Error(Nil) ->
      case cookie_token(headers) {
        Ok(token) -> Some(Credential(token:, source: SessionCookie))
        Error(Nil) -> None
      }
  }
}

fn bearer_token(value: String) -> Option(String) {
  let value = string.trim_start(value)
  case string.lowercase(string.slice(value, 0, 7)) {
    "bearer " -> {
      let token = string.trim(string.drop_start(value, 7))
      case is_well_formed(token) {
        True -> Some(token)
        False -> None
      }
    }
    _ -> None
  }
}

fn cookie_token(headers: List(#(String, String))) -> Result(String, Nil) {
  headers
  |> list.flat_map(fn(header) {
    case header {
      #("cookie", value) -> cookie.parse(value)
      _ -> []
    }
  })
  |> list.find_map(fn(pair) {
    case pair {
      #(name, token) if name == cookie_name ->
        case is_well_formed(token) {
          True -> Ok(token)
          False -> Error(Nil)
        }
      _ -> Error(Nil)
    }
  })
}

/// The `Set-Cookie` value that stores a session token in the browser.
/// `HttpOnly` keeps it away from page scripts, and `SameSite=Lax` keeps it
/// off cross-site subrequests and form posts.
pub fn set_cookie(token: String, secure secure: Bool) -> String {
  cookie_header(token, ttl_seconds, secure)
}

/// The `Set-Cookie` value that deletes the session cookie.
pub fn clear_cookie(secure secure: Bool) -> String {
  cookie_header("", 0, secure)
}

fn cookie_header(value: String, max_age: Int, secure: Bool) -> String {
  let base =
    cookie_name
    <> "="
    <> value
    <> "; HttpOnly; SameSite=Lax; Path=/; Max-Age="
    <> int.to_string(max_age)
  case secure {
    True -> base <> "; Secure"
    False -> base
  }
}

fn to_hex(bytes: BitArray) -> String {
  bytes |> bit_array.base16_encode |> string.lowercase
}
