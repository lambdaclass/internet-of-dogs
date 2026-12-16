import gleam/option.{None, Some}
import gleam/string
import pet_tracker/domain/session_token.{BearerHeader, Credential, SessionCookie}

fn token(digit: String) -> String {
  "pts_" <> string.repeat(digit, 64)
}

pub fn generate_test() {
  let first = session_token.generate()
  assert string.starts_with(first, "pts_")
  assert string.length(first) == 68
  assert session_token.is_well_formed(first)
  assert first != session_token.generate()
}

pub fn hash_is_lowercase_sha256_hex_test() {
  // printf 'pts_' | sha256sum
  assert session_token.hash("pts_")
    == "b934cafe4d6e383a9479c64cf9f684b43cf9ff763d1e077af6c8aca325823222"
  let hashed = session_token.hash(token("a"))
  assert string.length(hashed) == 64
  assert string.lowercase(hashed) == hashed
  assert hashed == session_token.hash(token("a"))
  assert hashed != session_token.hash(token("b"))
}

pub fn is_well_formed_test() {
  assert session_token.is_well_formed(token("0"))
  assert session_token.is_well_formed(
    "pts_" <> string.repeat("0123456789abcdef", 4),
  )
  // Collar tokens, other prefixes, wrong lengths and uppercase are rejected.
  assert !session_token.is_well_formed("ptk_" <> string.repeat("a", 64))
  assert !session_token.is_well_formed("PTS_" <> string.repeat("a", 64))
  assert !session_token.is_well_formed("pts_" <> string.repeat("a", 63))
  assert !session_token.is_well_formed("pts_" <> string.repeat("a", 65))
  assert !session_token.is_well_formed("pts_" <> string.repeat("A", 64))
  assert !session_token.is_well_formed("pts_" <> string.repeat("g", 64))
  assert !session_token.is_well_formed("")
}

pub fn bearer_header_test() {
  assert session_token.from_headers([
      #("authorization", "Bearer " <> token("a")),
    ])
    == Some(Credential(token("a"), BearerHeader))
  // The scheme is case-insensitive and the token is trimmed.
  assert session_token.from_headers([
      #("authorization", "  bEaReR   " <> token("b") <> "  "),
    ])
    == Some(Credential(token("b"), BearerHeader))
}

pub fn collar_tokens_never_authenticate_owners_test() {
  let collar = "ptk_" <> string.repeat("a", 64)
  assert session_token.from_headers([#("authorization", "Bearer " <> collar)])
    == None
  assert session_token.from_headers([#("cookie", "pt_session=" <> collar)])
    == None
  assert session_token.from_headers([#("x-device-token", token("a"))]) == None
}

pub fn cookie_fallback_test() {
  assert session_token.from_headers([
      #("cookie", "theme=dark; pt_session=" <> token("c") <> "; other=1"),
    ])
    == Some(Credential(token("c"), SessionCookie))
  // A malformed or foreign bearer token falls back to the cookie.
  assert session_token.from_headers([
      #("authorization", "Bearer ptk_nope"),
      #("cookie", "pt_session=" <> token("d")),
    ])
    == Some(Credential(token("d"), SessionCookie))
  // Other schemes are ignored.
  assert session_token.from_headers([#("authorization", "Basic " <> token("e"))])
    == None
  assert session_token.from_headers([#("cookie", "session=" <> token("e"))])
    == None
}

pub fn bearer_takes_precedence_over_the_cookie_test() {
  assert session_token.from_headers([
      #("cookie", "pt_session=" <> token("1")),
      #("authorization", "Bearer " <> token("2")),
    ])
    == Some(Credential(token("2"), BearerHeader))
}

pub fn cookies_test() {
  assert session_token.set_cookie(token("a"), secure: False)
    == "pt_session="
    <> token("a")
    <> "; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800"
  assert session_token.set_cookie(token("a"), secure: True)
    == "pt_session="
    <> token("a")
    <> "; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800; Secure"
  assert session_token.clear_cookie(secure: False)
    == "pt_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"
  assert session_token.clear_cookie(secure: True)
    == "pt_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Secure"
}
