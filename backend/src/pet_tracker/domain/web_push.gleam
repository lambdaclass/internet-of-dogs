//// Web Push message encryption (RFC 8291) with the `aes128gcm` content
//// coding (RFC 8188).
////
//// Every message gets a fresh application server key pair and a random
//// 16-byte salt. The shared secret is the ECDH of that key with the
//// subscription's `p256dh` key, mixed with the subscription's `auth` secret:
////
////     PRK_key = HMAC-SHA-256(auth_secret, ecdh_secret)
////     IKM     = HMAC-SHA-256(PRK_key, "WebPush: info" || 0x00 || ua_public || as_public || 0x01)
////     PRK     = HMAC-SHA-256(salt, IKM)
////     CEK     = HMAC-SHA-256(PRK, "Content-Encoding: aes128gcm" || 0x00 || 0x01)[0..16]
////     NONCE   = HMAC-SHA-256(PRK, "Content-Encoding: nonce" || 0x00 || 0x01)[0..12]
////
//// The payload is sent as a single record: `payload || 0x02` encrypted with
//// AES-128-GCM, framed as
//// `salt (16) || rs (4, = 4096) || idlen (1, = 65) || as_public (65) || ciphertext || tag (16)`.

import gleam/bit_array
import gleam/crypto
import gleam/int
import gleam/result
import gleam/string
import pet_tracker/domain/p256
import pet_tracker/domain/uuid.{type Uuid}

/// The record size advertised in the header. The whole message is a single
/// record no larger than this.
pub const record_size = 4096

/// Bytes of the `aes128gcm` header: salt, rs, idlen and the 65-byte key.
pub const header_size = 86

/// Largest payload RFC 8291 lets a push service accept: 4096 bytes of body
/// minus the header, the padding delimiter and the authentication tag.
pub const max_payload_size = 3993

/// Bytes of the subscription's `auth` secret.
pub const auth_secret_size = 16

const salt_size = 16

const tag_size = 16

/// The secrets derived for one message (RFC 8291, section 3.4), exposed so
/// tests can compare them with the RFC's intermediate values.
pub type Keys {
  Keys(ikm: BitArray, prk: BitArray, cek: BitArray, nonce: BitArray)
}

/// Encrypt `payload` for a subscription, with a fresh ephemeral key pair and
/// salt. `subscriber_public` is the decoded `p256dh` key and
/// `subscriber_auth` the decoded `auth` secret.
pub fn encrypt(
  payload: BitArray,
  subscriber_public subscriber_public: BitArray,
  subscriber_auth subscriber_auth: BitArray,
) -> Result(BitArray, String) {
  let #(as_public, as_private) = p256.generate_keypair()
  encrypt_with_ephemeral(
    payload,
    subscriber_public:,
    subscriber_auth:,
    as_public:,
    as_private:,
    salt: crypto.strong_random_bytes(salt_size),
  )
}

/// `encrypt` with a given application server key pair and salt, which makes
/// the output deterministic (RFC 8291, Appendix A). Never reuse a key pair
/// or salt for real messages.
pub fn encrypt_with_ephemeral(
  payload: BitArray,
  subscriber_public subscriber_public: BitArray,
  subscriber_auth subscriber_auth: BitArray,
  as_public as_public: BitArray,
  as_private as_private: BitArray,
  salt salt: BitArray,
) -> Result(BitArray, String) {
  use _ <- result.try(check_size(payload, max_payload_size, "payload"))
  use _ <- result.try(check_auth(subscriber_auth))
  use _ <- result.try(case bit_array.byte_size(salt) == salt_size {
    True -> Ok(Nil)
    False -> Error("salt must be 16 bytes")
  })
  use ecdh_secret <- result.try(
    p256.shared_secret(subscriber_public, as_private)
    |> result.replace_error("subscriber key is not a valid P-256 public key"),
  )
  let keys =
    derive_keys(
      ecdh_secret:,
      auth_secret: subscriber_auth,
      ua_public: subscriber_public,
      as_public:,
      salt:,
    )
  // A single, final record: the 0x02 delimiter and no padding.
  let #(ciphertext, tag) =
    aes_128_gcm_encrypt(keys.cek, keys.nonce, <<payload:bits, 2>>, <<>>)
  Ok(<<
    salt:bits,
    record_size:size(32),
    p256.public_key_size:size(8),
    as_public:bits,
    ciphertext:bits,
    tag:bits,
  >>)
}

/// Decrypt a message encrypted for the subscription whose key pair is
/// `subscriber_private` / `subscriber_public` and whose auth secret is
/// `subscriber_auth`. This is what a browser does; the backend only uses it
/// in tests, to prove messages really decrypt.
pub fn decrypt(
  body: BitArray,
  subscriber_private subscriber_private: BitArray,
  subscriber_public subscriber_public: BitArray,
  subscriber_auth subscriber_auth: BitArray,
) -> Result(BitArray, String) {
  use _ <- result.try(check_auth(subscriber_auth))
  case body {
    <<salt:bytes-size(16), rs:size(32), idlen:size(8), key_and_record:bytes>>
      if idlen == 65
    -> {
      let record_length = bit_array.byte_size(key_and_record) - idlen
      use as_public <- result.try(
        bit_array.slice(key_and_record, 0, idlen)
        |> result.replace_error("truncated header"),
      )
      use record <- result.try(
        bit_array.slice(key_and_record, idlen, record_length)
        |> result.replace_error("truncated record"),
      )
      use _ <- result.try(case record_length > tag_size && record_length <= rs {
        True -> Ok(Nil)
        False -> Error("the message must be one record of at most rs bytes")
      })
      use ciphertext <- result.try(
        bit_array.slice(record, 0, record_length - tag_size)
        |> result.replace_error("truncated record"),
      )
      use tag <- result.try(
        bit_array.slice(record, record_length - tag_size, tag_size)
        |> result.replace_error("truncated record"),
      )
      use ecdh_secret <- result.try(
        p256.shared_secret(as_public, subscriber_private)
        |> result.replace_error("sender key is not a valid P-256 public key"),
      )
      let keys =
        derive_keys(
          ecdh_secret:,
          auth_secret: subscriber_auth,
          ua_public: subscriber_public,
          as_public:,
          salt:,
        )
      use plaintext <- result.try(
        aes_128_gcm_decrypt(keys.cek, keys.nonce, ciphertext, <<>>, tag)
        |> result.replace_error("authentication failed"),
      )
      strip_padding(plaintext, bit_array.byte_size(plaintext) - 1)
    }
    _ -> Error("body is not an aes128gcm message with a 65-byte key id")
  }
}

/// Derive the IKM, PRK, content encryption key and nonce.
pub fn derive_keys(
  ecdh_secret ecdh_secret: BitArray,
  auth_secret auth_secret: BitArray,
  ua_public ua_public: BitArray,
  as_public as_public: BitArray,
  salt salt: BitArray,
) -> Keys {
  let prk_key = hkdf_extract(salt: auth_secret, ikm: ecdh_secret)
  let key_info = <<"WebPush: info":utf8, 0, ua_public:bits, as_public:bits>>
  let ikm = hkdf_expand(prk_key, key_info, 32)
  let prk = hkdf_extract(salt:, ikm:)
  Keys(
    ikm:,
    prk:,
    cek: hkdf_expand(prk, <<"Content-Encoding: aes128gcm":utf8, 0>>, 16),
    nonce: hkdf_expand(prk, <<"Content-Encoding: nonce":utf8, 0>>, 12),
  )
}

/// The RFC 8030 `Topic` of an alert's push message: the alert id's 32
/// lowercase hex digits. A push service keeps at most one undelivered
/// message per topic, so retries of the same alert replace each other while
/// the browser is offline instead of piling up.
pub fn push_topic(alert_id: Uuid) -> String {
  string.replace(uuid.to_string(alert_id), "-", "")
}

// HKDF (RFC 5869) with SHA-256, for outputs of at most 32 bytes ---------------

fn hkdf_extract(salt salt: BitArray, ikm ikm: BitArray) -> BitArray {
  crypto.hmac(ikm, crypto.Sha256, salt)
}

fn hkdf_expand(prk: BitArray, info: BitArray, length: Int) -> BitArray {
  let block = crypto.hmac(<<info:bits, 1>>, crypto.Sha256, prk)
  case bit_array.slice(block, 0, length) {
    Ok(output) -> output
    Error(Nil) -> block
  }
}

// Internals ------------------------------------------------------------------

fn check_size(value: BitArray, max: Int, name: String) -> Result(Nil, String) {
  case bit_array.byte_size(value) <= max {
    True -> Ok(Nil)
    False ->
      Error(name <> " must be at most " <> int.to_string(max) <> " bytes")
  }
}

fn check_auth(auth: BitArray) -> Result(Nil, String) {
  case bit_array.byte_size(auth) == auth_secret_size {
    True -> Ok(Nil)
    False -> Error("auth secret must be 16 bytes")
  }
}

/// Drop the zero padding after the record delimiter. The last non-zero byte
/// must be 0x02, the delimiter of the final record.
fn strip_padding(record: BitArray, index: Int) -> Result(BitArray, String) {
  case index < 0 {
    True -> Error("record has no delimiter")
    False ->
      case bit_array.slice(record, index, 1) {
        Ok(<<0>>) -> strip_padding(record, index - 1)
        Ok(<<2>>) ->
          bit_array.slice(record, 0, index)
          |> result.replace_error("record has no delimiter")
        _ -> Error("record must end with the final record delimiter 0x02")
      }
  }
}

@external(erlang, "pet_tracker_crypto_ffi", "aes_128_gcm_encrypt")
fn aes_128_gcm_encrypt(
  key: BitArray,
  iv: BitArray,
  plaintext: BitArray,
  aad: BitArray,
) -> #(BitArray, BitArray)

@external(erlang, "pet_tracker_crypto_ffi", "aes_128_gcm_decrypt")
fn aes_128_gcm_decrypt(
  key: BitArray,
  iv: BitArray,
  ciphertext: BitArray,
  aad: BitArray,
  tag: BitArray,
) -> Result(BitArray, Nil)
