import gleam/list
import gleam/string
import pet_tracker/domain/password

/// A cheap work factor; `hash_test` covers the production default once.
const fast = 1000

pub fn hash_uses_the_phc_format_test() {
  let hashed = password.hash_with_iterations("correct horse", fast)
  let assert ["", "pbkdf2-sha256", "i=1000", salt, derived] =
    string.split(hashed, "$")
  // 16 and 32 bytes in unpadded base64.
  assert string.length(salt) == 22
  assert string.length(derived) == 43
  assert !string.contains(salt <> derived, "=")
}

pub fn hash_test() {
  let hashed = password.hash("correct horse battery")
  assert string.starts_with(hashed, "$pbkdf2-sha256$i=600000$")
  assert password.verify("correct horse battery", hashed)
}

pub fn hashes_are_salted_test() {
  let first = password.hash_with_iterations("correct horse", fast)
  let second = password.hash_with_iterations("correct horse", fast)
  assert first != second
  assert password.verify("correct horse", first)
  assert password.verify("correct horse", second)
}

pub fn verify_rejects_wrong_passwords_test() {
  let hashed = password.hash_with_iterations("correct horse", fast)
  assert !password.verify("correct horsf", hashed)
  assert !password.verify("", hashed)
  assert !password.verify("correct horse ", hashed)
}

/// PBKDF2-HMAC-SHA256("password", "salt") test vectors (RFC 7914 section 11
/// lists the c = 1 vector; c = 4096 is the widely published companion).
pub fn verify_matches_known_vectors_test() {
  assert password.verify(
    "password",
    "$pbkdf2-sha256$i=1$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
  )
  assert password.verify(
    "password",
    "$pbkdf2-sha256$i=4096$c2FsdA$xeR41ZKIyEGqUw22hFxMjZYok6ABzk4RpJY4c6qYE0o",
  )
  assert !password.verify(
    "password",
    "$pbkdf2-sha256$i=2$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
  )
}

pub fn verify_rejects_malformed_hashes_test() {
  [
    "", "plaintext", "$pbkdf2-sha256$i=1$c2FsdA",
    "$pbkdf2-sha1$i=1$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    "$pbkdf2-sha256$1$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    "$pbkdf2-sha256$i=x$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    "$pbkdf2-sha256$i=0$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    // A tampered work factor must not make verification arbitrarily slow.
    "$pbkdf2-sha256$i=99999999999$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    "$pbkdf2-sha256$i=1$$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    "$pbkdf2-sha256$i=1$c2FsdA==$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
    "$pbkdf2-sha256$i=1$c2FsdA$not*base64",
  ]
  |> list.each(fn(stored) {
    assert !password.verify("password", stored) as stored
  })
}

pub fn dummy_verify_returns_nil_test() {
  assert password.dummy_verify("whatever password") == Nil
}

pub fn validate_length_in_bytes_test() {
  assert password.validate("1234567") |> is_error
  assert password.validate("12345678") == Ok("12345678")
  assert password.validate(string.repeat("a", 128)) |> is_ok
  assert password.validate(string.repeat("a", 129)) |> is_error
  // "ñ" is 2 bytes: 4 of them are 8 bytes, 65 of them are 130.
  assert password.validate(string.repeat("ñ", 4)) |> is_ok
  assert password.validate(string.repeat("ñ", 65)) |> is_error
  // Passwords are never trimmed.
  assert password.validate("  spaced  ") == Ok("  spaced  ")
  assert password.validate("short")
    == Error("password must be between 8 and 128 bytes long")
}

fn is_ok(result: Result(a, b)) -> Bool {
  case result {
    Ok(_) -> True
    Error(_) -> False
  }
}

fn is_error(result: Result(a, b)) -> Bool {
  !is_ok(result)
}
