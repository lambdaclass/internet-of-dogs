import gleam/bit_array
import gleam/int
import gleam/list
import gleam/string
import pet_tracker/domain/p256
import pet_tracker/domain/vapid.{Claims, KeyPair}

// Keys ------------------------------------------------------------------------

pub fn generate_and_load_from_env_test() {
  let keypair = vapid.generate()
  assert bit_array.byte_size(keypair.public_key) == 65
  assert bit_array.byte_size(keypair.private_key) == 32
  let assert <<4, _:bytes>> = keypair.public_key
  // The environment form is unpadded base64url and loads back unchanged.
  let public = vapid.public_key_base64url(keypair)
  let private = vapid.private_key_base64url(keypair)
  assert string.length(public) == 87
  assert string.length(private) == 43
  assert !string.contains(public, "=")
  assert vapid.from_env(public_key: public, private_key: private) == Ok(keypair)
}

pub fn from_env_rejects_mismatched_keys_test() {
  let first = vapid.generate()
  let second = vapid.generate()
  assert vapid.from_env(
      public_key: vapid.public_key_base64url(second),
      private_key: vapid.private_key_base64url(first),
    )
    == Error("VAPID_PUBLIC_KEY does not match VAPID_PRIVATE_KEY")
}

pub fn base64url_decode_is_strict_test() {
  assert vapid.base64url_decode("AQID") == Ok(<<1, 2, 3>>)
  assert vapid.base64url_decode("AQ") == Ok(<<1>>)
  assert vapid.base64url_decode("AQ==") == Ok(<<1>>)
  assert vapid.base64url_decode("-_8") == Ok(<<251, 255>>)
  assert vapid.base64url_decode("") == Ok(<<>>)
  // The standard alphabet, whitespace and impossible lengths are not
  // base64url.
  assert vapid.base64url_decode("+/8") == Error(Nil)
  assert vapid.base64url_decode("AQ ID") == Error(Nil)
  assert vapid.base64url_decode("A") == Error(Nil)
  assert vapid.base64url_decode("AQ===") == Error(Nil)
}

// ES256 --------------------------------------------------------------------------

pub fn es256_signatures_are_raw_r_and_s_test() {
  let keypair = vapid.generate()
  // Many signatures exercise DER integers with a leading zero byte (high bit
  // set) and short ones (leading zero bytes stripped).
  list.repeat(Nil, 64)
  |> list.index_map(fn(_, index) { index })
  |> list.each(fn(index) {
    let message = bit_array.from_string("message " <> int.to_string(index))
    let assert Ok(signature) = p256.sign(message, keypair.private_key)
    assert bit_array.byte_size(signature) == 64
    assert p256.verify(message, signature, keypair.public_key)
    assert !p256.verify(<<message:bits, 0>>, signature, keypair.public_key)
  })
}

pub fn es256_rejects_malformed_input_test() {
  let keypair = vapid.generate()
  let assert Ok(signature) = p256.sign(<<"m":utf8>>, keypair.private_key)
  assert !p256.verify(<<"m":utf8>>, <<0:size(512)>>, keypair.public_key)
  assert !p256.verify(<<"m":utf8>>, <<signature:bits, 0>>, keypair.public_key)
  assert !p256.verify(<<"m":utf8>>, signature, <<4, 0:size(512)>>)
  assert p256.sign(<<"m":utf8>>, <<0:size(256)>>) == Error(Nil)
  assert p256.sign(<<"m":utf8>>, <<1, 2, 3>>) == Error(Nil)
}

// JWT ----------------------------------------------------------------------------

pub fn jwt_round_trip_test() {
  let keypair = vapid.generate()
  let claims =
    Claims(
      audience: "https://push.example.net",
      expires_at: 1_765_043_200,
      subject: "mailto:alerts@pet-tracker.local",
    )
  let assert Ok(jwt) = vapid.sign_jwt(keypair, claims)
  let assert [header, _payload, signature] = string.split(jwt, ".")
  // {"typ":"JWT","alg":"ES256"}
  assert vapid.base64url_decode(header)
    |> result_to_string
    == "{\"typ\":\"JWT\",\"alg\":\"ES256\"}"
  let assert Ok(raw_signature) = vapid.base64url_decode(signature)
  assert bit_array.byte_size(raw_signature) == 64
  assert vapid.verify_jwt(jwt, keypair.public_key) == Ok(claims)
}

pub fn jwt_with_another_key_or_tampered_claims_is_rejected_test() {
  let keypair = vapid.generate()
  let other = vapid.generate()
  let claims =
    Claims(
      audience: "https://push.example.net",
      expires_at: 1_765_043_200,
      subject: "mailto:alerts@pet-tracker.local",
    )
  let assert Ok(jwt) = vapid.sign_jwt(keypair, claims)
  assert vapid.verify_jwt(jwt, other.public_key)
    == Error("JWT signature does not verify")
  // Swap in claims for another audience, keeping the signature.
  let assert Ok(forged) =
    vapid.sign_jwt(
      keypair,
      Claims(..claims, audience: "https://attacker.example"),
    )
  let assert [header, payload, signature] = string.split(jwt, ".")
  let assert [_, forged_payload, forged_signature] = string.split(forged, ".")
  // The original signature does not cover the forged claims, and the forged
  // signature does not cover the original ones.
  assert vapid.verify_jwt(
      header <> "." <> forged_payload <> "." <> signature,
      keypair.public_key,
    )
    == Error("JWT signature does not verify")
  assert vapid.verify_jwt(
      header <> "." <> payload <> "." <> forged_signature,
      keypair.public_key,
    )
    == Error("JWT signature does not verify")
  assert vapid.verify_jwt("a.b", keypair.public_key)
    == Error("JWT must have three segments")
}

pub fn authorization_header_test() {
  let keypair = vapid.generate()
  let assert Ok(header) =
    vapid.authorization_header(
      keypair,
      subject: "mailto:ops@example.com",
      endpoint_url: "https://fcm.googleapis.com/fcm/send/abc:def?x=1",
      now_unix_s: 1_765_000_000,
    )
  assert string.starts_with(header, "vapid t=")
  assert string.ends_with(header, ", k=" <> vapid.public_key_base64url(keypair))
  let assert Ok(#(jwt, public_key)) = vapid.parse_authorization(header)
  assert public_key == keypair.public_key
  assert vapid.verify_jwt(jwt, public_key)
    == Ok(Claims(
      audience: "https://fcm.googleapis.com",
      expires_at: 1_765_000_000 + 43_200,
      subject: "mailto:ops@example.com",
    ))
}

pub fn audience_is_the_endpoint_origin_test() {
  assert vapid.audience("https://Push.Example.NET/wpush/v2/abc")
    == Ok("https://push.example.net")
  assert vapid.audience("https://push.example.net:443/x")
    == Ok("https://push.example.net")
  assert vapid.audience("https://push.example.net:8443/x")
    == Ok("https://push.example.net:8443")
  assert vapid.audience("http://host.docker.internal:8099/push/abc")
    == Ok("http://host.docker.internal:8099")
  assert vapid.audience("http://127.0.0.1:80/push") == Ok("http://127.0.0.1")
  let assert Error(_) = vapid.audience("not a url")
  let assert Error(_) = vapid.audience("ftp://push.example.net/x")
}

pub fn validate_subject_test() {
  assert vapid.validate_subject("mailto:ops@example.com")
    == Ok("mailto:ops@example.com")
  assert vapid.validate_subject("https://example.com/contact")
    == Ok("https://example.com/contact")
  let assert Error(_) = vapid.validate_subject("mailto:nobody")
  let assert Error(_) = vapid.validate_subject("http://example.com")
}

pub fn key_pair_type_is_plain_data_test() {
  let keypair = vapid.generate()
  let KeyPair(public_key:, private_key:) = keypair
  assert p256.public_from_private(private_key) == Ok(public_key)
}

fn result_to_string(result: Result(BitArray, Nil)) -> String {
  let assert Ok(bytes) = result
  let assert Ok(text) = bit_array.to_string(bytes)
  text
}
