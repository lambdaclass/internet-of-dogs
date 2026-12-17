import gleam/bit_array
import gleam/crypto
import gleam/list
import gleam/string
import pet_tracker/domain/p256
import pet_tracker/domain/uuid
import pet_tracker/domain/vapid
import pet_tracker/domain/web_push

// RFC 8291, Appendix A ------------------------------------------------------------

fn b64(value: String) -> BitArray {
  let assert Ok(bytes) = vapid.base64url_decode(value)
  bytes
}

const plaintext = "V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24"

const as_private = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"

const as_public = "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"

const ua_private = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"

const ua_public = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"

const salt = "DGv6ra1nlYgDCS1FRnbzlw"

const auth_secret = "BTBZMqHH6r4Tts7J_aSIgg"

const ecdh_secret = "kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"

const ikm = "S4lYMb_L0FxCeq0WhDx813KgSYqU26kOyzWUdsXYyrg"

const prk = "09_eUZGrsvxChDCGRCdkLiDXrReGOEVeSCdCcPBSJSc"

const cek = "oIhVW04MRdy2XN9CiKLxTg"

const nonce = "4h_95klXJ5E_qnoN"

const header = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"

const ciphertext = "8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ"

pub fn rfc8291_keys_are_consistent_test() {
  assert p256.public_from_private(b64(as_private)) == Ok(b64(as_public))
  assert p256.public_from_private(b64(ua_private)) == Ok(b64(ua_public))
  // Both sides derive the same ECDH secret.
  assert p256.shared_secret(b64(ua_public), b64(as_private))
    == Ok(b64(ecdh_secret))
  assert p256.shared_secret(b64(as_public), b64(ua_private))
    == Ok(b64(ecdh_secret))
}

pub fn rfc8291_intermediate_values_test() {
  let keys =
    web_push.derive_keys(
      ecdh_secret: b64(ecdh_secret),
      auth_secret: b64(auth_secret),
      ua_public: b64(ua_public),
      as_public: b64(as_public),
      salt: b64(salt),
    )
  assert keys.ikm == b64(ikm)
  assert keys.prk == b64(prk)
  assert keys.cek == b64(cek)
  assert keys.nonce == b64(nonce)
}

pub fn rfc8291_encrypted_message_test() {
  let assert Ok(body) =
    web_push.encrypt_with_ephemeral(
      b64(plaintext),
      subscriber_public: b64(ua_public),
      subscriber_auth: b64(auth_secret),
      as_public: b64(as_public),
      as_private: b64(as_private),
      salt: b64(salt),
    )
  assert body == <<b64(header):bits, b64(ciphertext):bits>>
  assert bit_array.byte_size(b64(header)) == web_push.header_size
  assert bit_array.to_string(b64(plaintext))
    == Ok("When I grow up, I want to be a watermelon")
}

pub fn rfc8291_message_decrypts_test() {
  assert web_push.decrypt(
      <<b64(header):bits, b64(ciphertext):bits>>,
      subscriber_private: b64(ua_private),
      subscriber_public: b64(ua_public),
      subscriber_auth: b64(auth_secret),
    )
    == Ok(b64(plaintext))
}

// Round trips ----------------------------------------------------------------------

type Subscriber {
  Subscriber(public: BitArray, private: BitArray, auth: BitArray)
}

fn subscriber() -> Subscriber {
  let #(public, private) = p256.generate_keypair()
  Subscriber(public:, private:, auth: crypto.strong_random_bytes(16))
}

pub fn encrypt_round_trip_test() {
  let browser = subscriber()
  let payload = <<"{\"event\":\"alert\",\"delivery_id\":\"x\"}":utf8>>
  let assert Ok(body) =
    web_push.encrypt(
      payload,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    )
  // salt (16) || rs = 4096 || idlen = 65 || 0x04 sender key || record + tag.
  let assert <<_salt:bytes-size(16), 4096:size(32), 65, 4, _:bytes>> = body
  assert bit_array.byte_size(body)
    == web_push.header_size + bit_array.byte_size(payload) + 1 + 16
  assert web_push.decrypt(
      body,
      subscriber_private: browser.private,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    )
    == Ok(payload)
}

pub fn every_message_uses_a_fresh_key_and_salt_test() {
  let browser = subscriber()
  let encrypt = fn() {
    let assert Ok(body) =
      web_push.encrypt(
        <<"same payload":utf8>>,
        subscriber_public: browser.public,
        subscriber_auth: browser.auth,
      )
    body
  }
  let first = encrypt()
  let second = encrypt()
  assert bit_array.slice(first, 0, 16) != bit_array.slice(second, 0, 16)
  assert bit_array.slice(first, 21, 65) != bit_array.slice(second, 21, 65)
}

pub fn wrong_keys_cannot_decrypt_test() {
  let browser = subscriber()
  let other = subscriber()
  let assert Ok(body) =
    web_push.encrypt(
      <<"secret alert":utf8>>,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    )
  // Another browser's private key.
  assert web_push.decrypt(
      body,
      subscriber_private: other.private,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    )
    == Error("authentication failed")
  // The right key with another auth secret.
  assert web_push.decrypt(
      body,
      subscriber_private: browser.private,
      subscriber_public: browser.public,
      subscriber_auth: other.auth,
    )
    == Error("authentication failed")
  // A flipped ciphertext byte.
  let size = bit_array.byte_size(body)
  let assert Ok(prefix) = bit_array.slice(body, 0, size - 20)
  let assert Ok(<<byte>>) = bit_array.slice(body, size - 20, 1)
  let assert Ok(suffix) = bit_array.slice(body, size - 19, 19)
  let flipped = { byte + 1 } % 256
  let tampered = <<prefix:bits, flipped, suffix:bits>>
  assert web_push.decrypt(
      tampered,
      subscriber_private: browser.private,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    )
    == Error("authentication failed")
}

pub fn payload_size_limit_test() {
  let browser = subscriber()
  let encrypt = fn(size) {
    let bits = size * 8
    web_push.encrypt(
      <<0:size(bits)>>,
      subscriber_public: browser.public,
      subscriber_auth: browser.auth,
    )
  }
  let assert Ok(body) = encrypt(web_push.max_payload_size)
  // The largest payload makes exactly a 4096-byte message.
  assert bit_array.byte_size(body) == 4096
  assert encrypt(web_push.max_payload_size + 1)
    == Error("payload must be at most 3993 bytes")
}

pub fn invalid_subscriber_keys_are_rejected_test() {
  let browser = subscriber()
  let encrypt = fn(public, auth) {
    web_push.encrypt(
      <<"x":utf8>>,
      subscriber_public: public,
      subscriber_auth: auth,
    )
  }
  // Not on the curve.
  assert encrypt(<<4, 0:size(512)>>, browser.auth)
    == Error("subscriber key is not a valid P-256 public key")
  // Compressed and truncated keys.
  let assert Error(_) = encrypt(<<2, 0:size(256)>>, browser.auth)
  let assert Error(_) = encrypt(<<4, 1, 2, 3>>, browser.auth)
  assert encrypt(browser.public, <<1, 2, 3>>)
    == Error("auth secret must be 16 bytes")
}

pub fn push_topic_test() {
  let assert Ok(alert_id) = uuid.parse("6F1C2B0E-8A8E-4D7A-9A51-0C2F3E9B1D42")
  let topic = web_push.push_topic(alert_id)
  assert topic == "6f1c2b0e8a8e4d7a9a510c2f3e9b1d42"
  // RFC 8030: at most 32 characters of the URL-safe base64 alphabet.
  assert string.length(topic) <= 32
  assert string.to_graphemes(topic)
    |> list.all(fn(char) { string.contains("0123456789abcdef", char) })
}
