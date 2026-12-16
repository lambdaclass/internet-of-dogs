//// Owner password hashing with PBKDF2-HMAC-SHA256.
////
//// Hashes are stored as PHC strings:
////
////     $pbkdf2-sha256$i=600000$<salt>$<hash>
////
//// where `<salt>` (16 random bytes) and `<hash>` (32 bytes) use the standard
//// base64 alphabet without padding. The work factor is part of the string, so
//// it can be raised later without invalidating existing hashes.
////
//// PBKDF2 comes from OTP's own `crypto` application
//// (`crypto:pbkdf2_hmac/5`), so no extra native dependency is needed.

import gleam/bit_array
import gleam/crypto
import gleam/int
import gleam/result
import gleam/string

/// OWASP's 2023 recommendation for PBKDF2-HMAC-SHA256.
pub const default_iterations = 600_000

/// Accepted password length in UTF-8 bytes. The upper bound keeps a single
/// login request cheap to reject.
pub const min_bytes = 8

pub const max_bytes = 128

const salt_bytes = 16

const hash_bytes = 32

const scheme = "pbkdf2-sha256"

/// Stored hashes with a work factor outside this range are treated as
/// corrupt, so a tampered row cannot make verification arbitrarily slow.
const max_iterations = 10_000_000

/// Check the password length rules. The password itself is returned
/// unchanged: passwords are never trimmed or normalised.
pub fn validate(password: String) -> Result(String, String) {
  let size = bit_array.byte_size(bit_array.from_string(password))
  case size >= min_bytes && size <= max_bytes {
    True -> Ok(password)
    False ->
      Error(
        "password must be between "
        <> int.to_string(min_bytes)
        <> " and "
        <> int.to_string(max_bytes)
        <> " bytes long",
      )
  }
}

/// Hash a password with the default work factor and a fresh random salt.
pub fn hash(password: String) -> String {
  hash_with_iterations(password, default_iterations)
}

/// Hash a password with an explicit work factor. Only tests should use a
/// value other than `default_iterations`.
pub fn hash_with_iterations(password: String, iterations: Int) -> String {
  let salt = crypto.strong_random_bytes(salt_bytes)
  let derived = derive_key(password, salt, iterations, hash_bytes)
  encode(iterations, salt, derived)
}

/// Check a password against a stored PHC string, in constant time with
/// respect to the derived key. Malformed hashes never match.
pub fn verify(password: String, stored: String) -> Bool {
  case decode(stored) {
    Ok(#(iterations, salt, expected)) -> {
      let derived =
        derive_key(password, salt, iterations, bit_array.byte_size(expected))
      crypto.secure_compare(derived, expected)
    }
    Error(Nil) -> False
  }
}

/// Spend the same time as `verify` on a real hash, without any hash. Login
/// calls it for unknown emails so response times do not reveal whether an
/// account exists.
pub fn dummy_verify(password: String) -> Nil {
  let _ =
    derive_key(password, <<"pet-tracker-salt">>, default_iterations, hash_bytes)
  Nil
}

fn encode(iterations: Int, salt: BitArray, derived: BitArray) -> String {
  "$"
  <> scheme
  <> "$i="
  <> int.to_string(iterations)
  <> "$"
  <> bit_array.base64_encode(salt, False)
  <> "$"
  <> bit_array.base64_encode(derived, False)
}

/// Parse a PHC string into its work factor, salt and derived key.
fn decode(stored: String) -> Result(#(Int, BitArray, BitArray), Nil) {
  case string.split(stored, "$") {
    ["", "pbkdf2-sha256", "i=" <> raw_iterations, raw_salt, raw_hash] -> {
      use iterations <- result.try(int.parse(raw_iterations))
      use salt <- result.try(base64_decode(raw_salt))
      use expected <- result.try(base64_decode(raw_hash))
      case
        iterations >= 1
        && iterations <= max_iterations
        && bit_array.byte_size(salt) > 0
        && bit_array.byte_size(expected) > 0
      {
        True -> Ok(#(iterations, salt, expected))
        False -> Error(Nil)
      }
    }
    _ -> Error(Nil)
  }
}

/// Decode unpadded standard base64, rejecting padded or other input so each
/// hash has exactly one valid spelling.
fn base64_decode(raw: String) -> Result(BitArray, Nil) {
  case raw != "" && !string.contains(raw, "=") {
    True -> bit_array.base64_decode(raw)
    False -> Error(Nil)
  }
}

fn derive_key(
  password: String,
  salt: BitArray,
  iterations: Int,
  length: Int,
) -> BitArray {
  pbkdf2_sha256(bit_array.from_string(password), salt, iterations, length)
}

@external(erlang, "pet_tracker_crypto_ffi", "pbkdf2_sha256")
fn pbkdf2_sha256(
  password: BitArray,
  salt: BitArray,
  iterations: Int,
  length: Int,
) -> BitArray
