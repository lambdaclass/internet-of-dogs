//// VAPID: Voluntary Application Server Identification for Web Push
//// (RFC 8292).
////
//// The application server signs a short-lived JWT with its P-256 private
//// key (ES256) and sends it with every push message as
//// `Authorization: vapid t=<jwt>, k=<public key>`. The browser received the
//// same public key (`applicationServerKey`) when it subscribed, so the push
//// service only accepts messages from this server for that subscription.
////
//// Keys travel as unpadded base64url: the public key is the 65-byte
//// uncompressed point, the private key the 32-byte scalar.

import gleam/bit_array
import gleam/bool
import gleam/dynamic/decode
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/result
import gleam/string
import gleam/uri
import pet_tracker/domain/p256

pub type KeyPair {
  KeyPair(public_key: BitArray, private_key: BitArray)
}

/// The claims of a VAPID JWT.
pub type Claims {
  Claims(
    /// `aud`: the origin of the push service (`scheme://host[:port]`).
    audience: String,
    /// `exp`: Unix time in seconds after which the token is invalid.
    expires_at: Int,
    /// `sub`: a `mailto:` or `https:` contact for the push service operator.
    subject: String,
  )
}

/// How long a signed JWT stays valid: 12 hours, half of the 24-hour maximum
/// RFC 8292 allows push services to enforce.
pub const jwt_ttl_seconds = 43_200

/// The default `VAPID_SUBJECT`.
pub const default_subject = "mailto:alerts@pet-tracker.local"

/// A fresh random key pair.
pub fn generate() -> KeyPair {
  let #(public_key, private_key) = p256.generate_keypair()
  KeyPair(public_key:, private_key:)
}

/// Build a key pair from the base64url values of `VAPID_PUBLIC_KEY` and
/// `VAPID_PRIVATE_KEY`, checking their sizes and that the public key really
/// belongs to the private key.
pub fn from_env(
  public_key public_key: String,
  private_key private_key: String,
) -> Result(KeyPair, String) {
  use public <- result.try(decode_key(
    public_key,
    "VAPID_PUBLIC_KEY",
    p256.public_key_size,
  ))
  use private <- result.try(decode_key(
    private_key,
    "VAPID_PRIVATE_KEY",
    p256.private_key_size,
  ))
  case p256.public_from_private(private) {
    Error(Nil) -> Error("VAPID_PRIVATE_KEY is not a valid P-256 private key")
    Ok(derived) if derived == public -> Ok(KeyPair(public, private))
    Ok(_) -> Error("VAPID_PUBLIC_KEY does not match VAPID_PRIVATE_KEY")
  }
}

fn decode_key(raw: String, name: String, size: Int) -> Result(BitArray, String) {
  case base64url_decode(string.trim(raw)) {
    Ok(bytes) ->
      case bit_array.byte_size(bytes) == size {
        True -> Ok(bytes)
        False ->
          Error(
            name
            <> " must decode to "
            <> int.to_string(size)
            <> " bytes, got "
            <> int.to_string(bit_array.byte_size(bytes)),
          )
      }
    Error(Nil) -> Error(name <> " must be base64url encoded")
  }
}

/// The public key as unpadded base64url: the `applicationServerKey` that
/// browsers subscribe with, and the `k` parameter of the header.
pub fn public_key_base64url(keypair: KeyPair) -> String {
  base64url_encode(keypair.public_key)
}

/// The private key as unpadded base64url, the format of `VAPID_PRIVATE_KEY`.
pub fn private_key_base64url(keypair: KeyPair) -> String {
  base64url_encode(keypair.private_key)
}

/// Check a `VAPID_SUBJECT`: a `mailto:` or `https://` URI.
pub fn validate_subject(raw: String) -> Result(String, String) {
  let subject = string.trim(raw)
  let valid = case subject {
    "mailto:" <> rest -> string.contains(rest, "@")
    "https://" <> rest -> rest != ""
    _ -> False
  }
  case valid && !string.contains(subject, " ") {
    True -> Ok(subject)
    False ->
      Error(
        "VAPID_SUBJECT must be a mailto: address or an https:// URL, got: "
        <> raw,
      )
  }
}

// JWT -----------------------------------------------------------------------

/// The `Authorization` header value for a push message to `endpoint_url`:
/// `vapid t=<ES256 JWT>, k=<public key>`, with `aud` set to the endpoint's
/// origin and `exp` to `now_unix_s + jwt_ttl_seconds`.
pub fn authorization_header(
  keypair: KeyPair,
  subject subject: String,
  endpoint_url endpoint_url: String,
  now_unix_s now_unix_s: Int,
) -> Result(String, String) {
  use audience <- result.try(audience(endpoint_url))
  use jwt <- result.try(sign_jwt(
    keypair,
    Claims(audience:, expires_at: now_unix_s + jwt_ttl_seconds, subject:),
  ))
  Ok("vapid t=" <> jwt <> ", k=" <> public_key_base64url(keypair))
}

/// The origin of a push endpoint, as RFC 6454 serialises it: lowercase
/// scheme and host, and the port only when it is not the scheme's default.
pub fn audience(endpoint_url: String) -> Result(String, String) {
  case uri.parse(endpoint_url) {
    Ok(uri.Uri(scheme: Some(scheme), host: Some(host), port:, ..))
      if host != ""
    -> {
      let scheme = string.lowercase(scheme)
      let host = case string.contains(host, ":") {
        // An IPv6 literal keeps its brackets in an origin.
        True -> "[" <> string.lowercase(host) <> "]"
        False -> string.lowercase(host)
      }
      let port = case scheme, port {
        "https", Some(443) | "http", Some(80) | _, None -> ""
        _, Some(port) -> ":" <> int.to_string(port)
      }
      case scheme {
        "https" | "http" -> Ok(scheme <> "://" <> host <> port)
        _ -> Error("push endpoint must be an http(s) URL")
      }
    }
    _ -> Error("push endpoint must be an absolute http(s) URL")
  }
}

/// Sign `claims` as a compact JWS with ES256.
pub fn sign_jwt(keypair: KeyPair, claims: Claims) -> Result(String, String) {
  let header =
    json.object([#("typ", json.string("JWT")), #("alg", json.string("ES256"))])
  let payload =
    json.object([
      #("aud", json.string(claims.audience)),
      #("exp", json.int(claims.expires_at)),
      #("sub", json.string(claims.subject)),
    ])
  let signing_input = segment(header) <> "." <> segment(payload)
  case p256.sign(bit_array.from_string(signing_input), keypair.private_key) {
    Ok(signature) -> Ok(signing_input <> "." <> base64url_encode(signature))
    Error(Nil) -> Error("could not sign the VAPID JWT")
  }
}

/// Check a JWT's ES256 signature with `public_key` and return its claims.
/// The expiry is not compared with the clock; callers decide.
pub fn verify_jwt(jwt: String, public_key: BitArray) -> Result(Claims, String) {
  case string.split(jwt, ".") {
    [header, payload, signature] -> {
      use header_json <- result.try(decode_segment(header, "header"))
      use alg <- result.try(
        json.parse(header_json, decode.at(["alg"], decode.string))
        |> result.replace_error("JWT header has no alg"),
      )
      use <- bool.guard(alg != "ES256", Error("JWT alg must be ES256"))
      use signature <- result.try(
        base64url_decode(signature)
        |> result.replace_error("JWT signature is not base64url"),
      )
      let signing_input = bit_array.from_string(header <> "." <> payload)
      use <- bool.guard(
        !p256.verify(signing_input, signature, public_key),
        Error("JWT signature does not verify"),
      )
      use payload_json <- result.try(decode_segment(payload, "payload"))
      json.parse(payload_json, claims_decoder())
      |> result.replace_error("JWT claims must include aud, exp and sub")
    }
    _ -> Error("JWT must have three segments")
  }
}

/// Split an `Authorization: vapid t=<jwt>, k=<key>` value into the JWT and
/// the decoded public key.
pub fn parse_authorization(
  header: String,
) -> Result(#(String, BitArray), String) {
  case string.trim(header) {
    "vapid " <> parameters -> {
      let pairs =
        parameters
        |> string.split(",")
        |> list.filter_map(fn(part) {
          string.split_once(string.trim(part), "=")
        })
      case list.key_find(pairs, "t"), list.key_find(pairs, "k") {
        Ok(jwt), Ok(key) ->
          case base64url_decode(key) {
            Ok(public_key) -> Ok(#(jwt, public_key))
            Error(Nil) -> Error("k is not base64url")
          }
        _, _ -> Error("vapid authorization needs t and k")
      }
    }
    _ -> Error("authorization scheme must be vapid")
  }
}

fn claims_decoder() -> decode.Decoder(Claims) {
  use audience <- decode.field("aud", decode.string)
  use expires_at <- decode.field("exp", decode.int)
  use subject <- decode.field("sub", decode.string)
  decode.success(Claims(audience:, expires_at:, subject:))
}

fn segment(value: json.Json) -> String {
  value |> json.to_string |> bit_array.from_string |> base64url_encode
}

fn decode_segment(raw: String, name: String) -> Result(String, String) {
  base64url_decode(raw)
  |> result.try(bit_array.to_string)
  |> result.replace_error("JWT " <> name <> " is not base64url JSON")
}

// base64url -------------------------------------------------------------------

/// Unpadded base64url (RFC 4648, section 5), as Web Push and JWS use it.
pub fn base64url_encode(bytes: BitArray) -> String {
  bit_array.base64_url_encode(bytes, False)
}

/// Decode base64url, with or without `=` padding. Unlike
/// `bit_array.base64_url_decode`, characters of the standard alphabet
/// (`+`, `/`) and whitespace are rejected.
pub fn base64url_decode(text: String) -> Result(BitArray, Nil) {
  let unpadded = strip_padding(text, 0)
  let length = string.length(unpadded)
  let alphabet_only =
    string.to_utf_codepoints(unpadded)
    |> list.all(fn(codepoint) {
      case string.utf_codepoint_to_int(codepoint) {
        c if c >= 0x41 && c <= 0x5A -> True
        c if c >= 0x61 && c <= 0x7A -> True
        c if c >= 0x30 && c <= 0x39 -> True
        0x2D | 0x5F -> True
        _ -> False
      }
    })
  case alphabet_only && length % 4 != 1 {
    True -> bit_array.base64_url_decode(unpadded)
    False -> Error(Nil)
  }
}

fn strip_padding(text: String, removed: Int) -> String {
  case removed < 2, string.ends_with(text, "=") {
    True, True -> strip_padding(string.drop_end(text, 1), removed + 1)
    _, _ -> text
  }
}
