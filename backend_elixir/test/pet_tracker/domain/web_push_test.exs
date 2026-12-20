defmodule PetTracker.Domain.WebPushTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/web_push_test.gleam`,
  including the RFC 8291 Appendix A test vector.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{P256, Uuid, Vapid, WebPush}

  # RFC 8291, Appendix A ------------------------------------------------------------

  defp b64(value) do
    {:ok, bytes} = Vapid.base64url_decode(value)
    bytes
  end

  @plaintext "V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24"
  @as_private "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"
  @as_public "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
  @ua_private "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"
  @ua_public "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"
  @salt "DGv6ra1nlYgDCS1FRnbzlw"
  @auth_secret "BTBZMqHH6r4Tts7J_aSIgg"
  @ecdh_secret "kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"
  @ikm "S4lYMb_L0FxCeq0WhDx813KgSYqU26kOyzWUdsXYyrg"
  @prk "09_eUZGrsvxChDCGRCdkLiDXrReGOEVeSCdCcPBSJSc"
  @cek "oIhVW04MRdy2XN9CiKLxTg"
  @nonce "4h_95klXJ5E_qnoN"
  @header "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
  @ciphertext "8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ"

  test "RFC 8291 keys are consistent" do
    assert P256.public_from_private(b64(@as_private)) === {:ok, b64(@as_public)}
    assert P256.public_from_private(b64(@ua_private)) === {:ok, b64(@ua_public)}
    # Both sides derive the same ECDH secret.
    assert P256.ecdh(b64(@ua_public), b64(@as_private)) === {:ok, b64(@ecdh_secret)}
    assert P256.ecdh(b64(@as_public), b64(@ua_private)) === {:ok, b64(@ecdh_secret)}
  end

  test "RFC 8291 intermediate values" do
    keys =
      WebPush.derive_keys(
        b64(@ecdh_secret),
        b64(@auth_secret),
        b64(@ua_public),
        b64(@as_public),
        b64(@salt)
      )

    assert keys.ikm === b64(@ikm)
    assert keys.prk === b64(@prk)
    assert keys.cek === b64(@cek)
    assert keys.nonce === b64(@nonce)
  end

  test "RFC 8291 encrypted message" do
    assert {:ok, body} =
             WebPush.encrypt_with_ephemeral(
               b64(@plaintext),
               b64(@ua_public),
               b64(@auth_secret),
               b64(@as_public),
               b64(@as_private),
               b64(@salt)
             )

    assert body === b64(@header) <> b64(@ciphertext)
    assert byte_size(b64(@header)) == WebPush.header_size()
    assert b64(@plaintext) == "When I grow up, I want to be a watermelon"
  end

  test "RFC 8291 message decrypts" do
    assert WebPush.decrypt(
             b64(@header) <> b64(@ciphertext),
             b64(@ua_private),
             b64(@ua_public),
             b64(@auth_secret)
           ) === {:ok, b64(@plaintext)}
  end

  # Round trips ----------------------------------------------------------------------

  defp subscriber do
    {public, private} = P256.generate_keypair()
    %{public: public, private: private, auth: :crypto.strong_rand_bytes(16)}
  end

  test "encrypt round trip" do
    browser = subscriber()
    payload = ~s({"event":"alert","delivery_id":"x"})
    assert {:ok, body} = WebPush.encrypt(payload, browser.public, browser.auth)
    # salt (16) || rs = 4096 || idlen = 65 || 0x04 sender key || record + tag.
    assert <<_salt::binary-size(16), 4096::size(32), 65, 4, _::binary>> = body
    assert byte_size(body) == WebPush.header_size() + byte_size(payload) + 1 + 16

    assert WebPush.decrypt(body, browser.private, browser.public, browser.auth) ===
             {:ok, payload}
  end

  test "every message uses a fresh key and salt" do
    browser = subscriber()

    encrypt = fn ->
      {:ok, body} = WebPush.encrypt("same payload", browser.public, browser.auth)
      body
    end

    first = encrypt.()
    second = encrypt.()
    assert binary_part(first, 0, 16) != binary_part(second, 0, 16)
    assert binary_part(first, 21, 65) != binary_part(second, 21, 65)
  end

  test "wrong keys cannot decrypt" do
    browser = subscriber()
    other = subscriber()
    assert {:ok, body} = WebPush.encrypt("secret alert", browser.public, browser.auth)

    # Another browser's private key.
    assert WebPush.decrypt(body, other.private, browser.public, browser.auth) ===
             {:error, "authentication failed"}

    # The right key with another auth secret.
    assert WebPush.decrypt(body, browser.private, browser.public, other.auth) ===
             {:error, "authentication failed"}

    # A flipped ciphertext byte.
    size = byte_size(body)
    prefix = binary_part(body, 0, size - 20)
    <<byte>> = binary_part(body, size - 20, 1)
    suffix = binary_part(body, size - 19, 19)
    tampered = prefix <> <<rem(byte + 1, 256)>> <> suffix

    assert WebPush.decrypt(tampered, browser.private, browser.public, browser.auth) ===
             {:error, "authentication failed"}
  end

  test "payload size limit" do
    browser = subscriber()
    encrypt = fn size -> WebPush.encrypt(<<0::size(size * 8)>>, browser.public, browser.auth) end
    assert {:ok, body} = encrypt.(WebPush.max_payload_size())
    # The largest payload makes exactly a 4096-byte message.
    assert byte_size(body) == 4096

    assert encrypt.(WebPush.max_payload_size() + 1) ===
             {:error, "payload must be at most 3993 bytes"}
  end

  test "invalid subscriber keys are rejected" do
    browser = subscriber()
    encrypt = fn public, auth -> WebPush.encrypt("x", public, auth) end

    # Not on the curve.
    assert encrypt.(<<4, 0::size(512)>>, browser.auth) ===
             {:error, "subscriber key is not a valid P-256 public key"}

    # Compressed and truncated keys.
    assert {:error, _} = encrypt.(<<2, 0::size(256)>>, browser.auth)
    assert {:error, _} = encrypt.(<<4, 1, 2, 3>>, browser.auth)
    assert encrypt.(browser.public, <<1, 2, 3>>) === {:error, "auth secret must be 16 bytes"}
  end

  test "push topic" do
    {:ok, alert_id} = Uuid.parse("6F1C2B0E-8A8E-4D7A-9A51-0C2F3E9B1D42")
    topic = WebPush.push_topic(alert_id)
    assert topic == "6f1c2b0e8a8e4d7a9a510c2f3e9b1d42"
    # RFC 8030: at most 32 characters of the URL-safe base64 alphabet.
    assert String.length(topic) <= 32
    assert topic =~ ~r/\A[0-9a-f]+\z/
  end

  # Not in the Gleam suite: the other `decrypt` errors, with the Gleam messages.
  test "malformed messages are rejected" do
    browser = subscriber()
    assert {:ok, body} = WebPush.encrypt("x", browser.public, browser.auth)
    decrypt = &WebPush.decrypt(&1, browser.private, browser.public, browser.auth)

    assert WebPush.decrypt(body, browser.private, browser.public, <<1>>) ===
             {:error, "auth secret must be 16 bytes"}

    assert decrypt.("short") ===
             {:error, "body is not an aes128gcm message with a 65-byte key id"}

    <<salt::binary-size(16), rs::size(32), _idlen, rest::binary>> = body

    assert decrypt.(<<salt::binary, rs::size(32), 64, rest::binary>>) ===
             {:error, "body is not an aes128gcm message with a 65-byte key id"}

    assert decrypt.(<<salt::binary, rs::size(32), 65, 4, 0::size(80)>>) ===
             {:error, "truncated header"}

    # A record of only a tag, or longer than rs.
    <<key::binary-size(65), record::binary>> = rest

    assert decrypt.(<<salt::binary, rs::size(32), 65, key::binary, 0::size(128)>>) ===
             {:error, "the message must be one record of at most rs bytes"}

    assert decrypt.(<<salt::binary, 16::size(32), 65, key::binary, record::binary>>) ===
             {:error, "the message must be one record of at most rs bytes"}

    assert decrypt.(<<salt::binary, rs::size(32), 65, 4, 0::size(512), record::binary>>) ===
             {:error, "sender key is not a valid P-256 public key"}
  end

  test "records must end with the 0x02 delimiter, after optional zero padding" do
    browser = subscriber()
    {as_public, as_private} = P256.generate_keypair()
    salt = :crypto.strong_rand_bytes(16)
    {:ok, secret} = P256.ecdh(browser.public, as_private)
    keys = WebPush.derive_keys(secret, browser.auth, browser.public, as_public, salt)

    message = fn plaintext ->
      {ciphertext, tag} = P256.aes_128_gcm_encrypt(keys.cek, keys.nonce, plaintext, "")
      <<salt::binary, 4096::size(32), 65, as_public::binary, ciphertext::binary, tag::binary>>
    end

    decrypt = &WebPush.decrypt(message.(&1), browser.private, browser.public, browser.auth)
    assert decrypt.(<<"hi", 2, 0, 0>>) === {:ok, "hi"}

    assert decrypt.(<<"hi", 1>>) ===
             {:error, "record must end with the final record delimiter 0x02"}

    assert decrypt.(<<0, 0>>) === {:error, "record has no delimiter"}
  end
end
