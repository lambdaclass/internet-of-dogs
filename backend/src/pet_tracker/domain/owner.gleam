//// Owner accounts: the people who sign in to the dashboard and own devices.

import gleam/bit_array
import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/list
import gleam/result
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/password
import pet_tracker/domain/time
import pet_tracker/domain/uuid.{type Uuid}

pub const max_display_name_length = 60

/// Accounts whose email ends with this suffix are the local demo accounts
/// that `scripts/simulate_community.py` seeds. `GET
/// /api/v1/auth/demo-accounts` lists them, and only when `DEMO_MODE` is on.
pub const demo_email_suffix = "@demo.local"

const max_email_bytes = 254

pub type Owner {
  Owner(id: Uuid, email: String, display_name: String, created_at: Timestamp)
}

/// A seeded demo account, as listed by `GET /api/v1/auth/demo-accounts`.
/// Carries no password: the dashboard signs in with a normal login.
pub type DemoAccount {
  DemoAccount(email: String, display_name: String, pet_count: Int)
}

/// An authenticated request: the owner and the digest of the session token
/// it presented (needed to log that session out).
pub type Session {
  Session(owner: Owner, token_hash: String)
}

/// The raw body of `POST /api/v1/auth/register`, before validation.
pub type RegisterRequest {
  RegisterRequest(email: String, password: String, display_name: String)
}

/// A validated registration: normalised email, trimmed display name and a
/// password that satisfies the length rules (not hashed yet).
pub type NewOwner {
  NewOwner(email: String, display_name: String, password: String)
}

/// The raw body of `POST /api/v1/auth/login`.
pub type LoginRequest {
  LoginRequest(email: String, password: String)
}

pub fn register_decoder() -> Decoder(RegisterRequest) {
  use email <- decode.field("email", decode.string)
  use password <- decode.field("password", decode.string)
  use display_name <- decode.field("display_name", decode.string)
  decode.success(RegisterRequest(email:, password:, display_name:))
}

pub fn login_decoder() -> Decoder(LoginRequest) {
  use email <- decode.field("email", decode.string)
  use password <- decode.field("password", decode.string)
  decode.success(LoginRequest(email:, password:))
}

pub fn validate_registration(
  request: RegisterRequest,
) -> Result(NewOwner, String) {
  use email <- result.try(validate_email(request.email))
  use display_name <- result.try(validate_display_name(request.display_name))
  use password <- result.try(password.validate(request.password))
  Ok(NewOwner(email:, display_name:, password:))
}

/// Emails are compared and stored trimmed and lowercased.
pub fn normalize_email(raw: String) -> String {
  raw |> string.trim |> string.lowercase
}

/// Normalise an email and check its basic shape: `local@domain.tld`, with a
/// non-empty local part, a dot inside the domain, and no whitespace.
pub fn validate_email(raw: String) -> Result(String, String) {
  let email = normalize_email(raw)
  let invalid = Error("email must be a valid email address")
  case
    bit_array.byte_size(bit_array.from_string(email)) <= max_email_bytes
    && !list.any(string.to_graphemes(email), is_whitespace)
  {
    False -> invalid
    True ->
      case string.split(email, "@") {
        [local, domain] ->
          case local != "" && is_domain(domain) {
            True -> Ok(email)
            False -> invalid
          }
        _ -> invalid
      }
  }
}

fn is_domain(domain: String) -> Bool {
  let labels = string.split(domain, ".")
  list.length(labels) >= 2 && list.all(labels, fn(label) { label != "" })
}

fn is_whitespace(grapheme: String) -> Bool {
  string.trim(grapheme) == ""
}

/// Trim a display name and require 1 to 60 characters. Length is counted in
/// Unicode code points, like PostgreSQL's `char_length`.
pub fn validate_display_name(raw: String) -> Result(String, String) {
  let name = string.trim(raw)
  let length = list.length(string.to_utf_codepoints(name))
  case length >= 1 && length <= max_display_name_length {
    True -> Ok(name)
    False -> Error("display_name must be between 1 and 60 characters long")
  }
}

/// The public fields of an owner. Never includes the password hash.
pub fn to_json(owner: Owner) -> Json {
  json.object([
    #("id", uuid.to_json(owner.id)),
    #("email", json.string(owner.email)),
    #("display_name", json.string(owner.display_name)),
    #("created_at", time.to_json(owner.created_at)),
  ])
}

pub fn demo_account_to_json(account: DemoAccount) -> Json {
  json.object([
    #("email", json.string(account.email)),
    #("display_name", json.string(account.display_name)),
    #("pet_count", json.int(account.pet_count)),
  ])
}
