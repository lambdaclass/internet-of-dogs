defmodule InternetOfDogs.Domain.VapidTest do
  @moduledoc """
  Ported from the original Gleam backend's tests (the ES256 tests exercise
  `InternetOfDogs.Domain.P256`, the port of the Gleam `p256` module).
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{P256, Vapid}

  # Keys ------------------------------------------------------------------------

  test "generate and load from env" do
    keypair = Vapid.generate()
    assert byte_size(keypair.public_key) == 65
    assert byte_size(keypair.private_key) == 32
    assert <<4, _::binary>> = keypair.public_key
    # The environment form is unpadded base64url and loads back unchanged.
    public = Vapid.public_key_base64url(keypair)
    private = Vapid.private_key_base64url(keypair)
    assert String.length(public) == 87
    assert String.length(private) == 43
    assert String.contains?(public, "=") == false
    assert Vapid.from_env(public, private) === {:ok, keypair}
  end

  test "from_env rejects mismatched keys" do
    first = Vapid.generate()
    second = Vapid.generate()

    assert Vapid.from_env(
             Vapid.public_key_base64url(second),
             Vapid.private_key_base64url(first)
           ) === {:error, "VAPID_PUBLIC_KEY does not match VAPID_PRIVATE_KEY"}
  end

  test "base64url decode is strict" do
    assert Vapid.base64url_decode("AQID") === {:ok, <<1, 2, 3>>}
    assert Vapid.base64url_decode("AQ") === {:ok, <<1>>}
    assert Vapid.base64url_decode("AQ==") === {:ok, <<1>>}
    assert Vapid.base64url_decode("-_8") === {:ok, <<251, 255>>}
    assert Vapid.base64url_decode("") === {:ok, <<>>}
    # The standard alphabet, whitespace and impossible lengths are not
    # base64url.
    assert Vapid.base64url_decode("+/8") === :error
    assert Vapid.base64url_decode("AQ ID") === :error
    assert Vapid.base64url_decode("A") === :error
    assert Vapid.base64url_decode("AQ===") === :error
  end

  # Not in the Gleam suite: the results of the Gleam `vapid.base64url_decode`
  # (gleam v1.15.2, OTP 28) for one `=` of padding and for non-zero trailing
  # bits, which `bit_array.base64_url_decode` tolerates.
  test "base64url decode matches the Gleam implementation on lenient inputs" do
    assert Vapid.base64url_decode("AQ=") === {:ok, <<1>>}
    assert Vapid.base64url_decode("AR") === {:ok, <<1>>}
    assert Vapid.base64url_decode("AB") === {:ok, <<0>>}
    assert Vapid.base64url_decode("AQI") === {:ok, <<1, 2>>}
    assert Vapid.base64url_decode("AQJ") === {:ok, <<1, 2>>}
    assert Vapid.base64url_decode("_w") === {:ok, <<255>>}
    assert Vapid.base64url_decode("__") === {:ok, <<255>>}
  end

  test "validate subject" do
    assert Vapid.validate_subject("mailto:ops@example.com") === {:ok, "mailto:ops@example.com"}

    assert Vapid.validate_subject("https://example.com/contact") ===
             {:ok, "https://example.com/contact"}

    # The Gleam suite only matches `Error(_)`; the messages are those of the
    # Gleam `vapid.validate_subject`.
    assert Vapid.validate_subject("mailto:nobody") ===
             {:error,
              "VAPID_SUBJECT must be a mailto: address or an https:// URL, got: mailto:nobody"}

    assert Vapid.validate_subject("http://example.com") ===
             {:error,
              "VAPID_SUBJECT must be a mailto: address or an https:// URL, got: http://example.com"}
  end

  # ES256 --------------------------------------------------------------------------

  test "ES256 signatures are raw R and S" do
    keypair = Vapid.generate()
    # Many signatures exercise DER integers with a leading zero byte (high bit
    # set) and short ones (leading zero bytes stripped).
    for index <- 0..63 do
      message = "message #{index}"
      assert {:ok, signature} = P256.ecdsa_sign_raw(message, keypair.private_key)
      assert byte_size(signature) == 64
      assert P256.ecdsa_verify_raw(message, signature, keypair.public_key)
      refute P256.ecdsa_verify_raw(message <> <<0>>, signature, keypair.public_key)
    end
  end

  test "ES256 rejects malformed input" do
    keypair = Vapid.generate()
    assert {:ok, signature} = P256.ecdsa_sign_raw("m", keypair.private_key)
    refute P256.ecdsa_verify_raw("m", <<0::size(512)>>, keypair.public_key)
    refute P256.ecdsa_verify_raw("m", signature <> <<0>>, keypair.public_key)
    refute P256.ecdsa_verify_raw("m", signature, <<4, 0::size(512)>>)
    assert P256.ecdsa_sign_raw("m", <<0::size(256)>>) === :error
    assert P256.ecdsa_sign_raw("m", <<1, 2, 3>>) === :error
  end

  # JWT ----------------------------------------------------------------------------

  @claims %{
    audience: "https://push.example.net",
    expires_at: 1_765_043_200,
    subject: "mailto:alerts@internet-of-dogs.local"
  }

  test "JWT round trip" do
    keypair = Vapid.generate()
    assert {:ok, jwt} = Vapid.sign_jwt(keypair, @claims)
    assert [header, _payload, signature] = String.split(jwt, ".")
    assert Vapid.base64url_decode(header) === {:ok, ~s({"typ":"JWT","alg":"ES256"})}
    assert {:ok, raw_signature} = Vapid.base64url_decode(signature)
    assert byte_size(raw_signature) == 64
    assert Vapid.verify_jwt(jwt, keypair.public_key) === {:ok, @claims}
  end

  # Not in the Gleam suite: the exact claims segment, as gleam_json writes it.
  test "JWT claims are aud, exp and sub, in that order" do
    assert {:ok, jwt} = Vapid.sign_jwt(Vapid.generate(), @claims)
    [_header, payload, _signature] = String.split(jwt, ".")

    assert Vapid.base64url_decode(payload) ===
             {:ok,
              ~s({"aud":"https://push.example.net","exp":1765043200,"sub":"mailto:alerts@internet-of-dogs.local"})}
  end

  test "JWT with another key or tampered claims is rejected" do
    keypair = Vapid.generate()
    other = Vapid.generate()
    assert {:ok, jwt} = Vapid.sign_jwt(keypair, @claims)

    assert Vapid.verify_jwt(jwt, other.public_key) === {:error, "JWT signature does not verify"}

    # Swap in claims for another audience, keeping the signature.
    assert {:ok, forged} =
             Vapid.sign_jwt(keypair, %{@claims | audience: "https://attacker.example"})

    [header, payload, signature] = String.split(jwt, ".")
    [_, forged_payload, forged_signature] = String.split(forged, ".")
    # The original signature does not cover the forged claims, and the forged
    # signature does not cover the original ones.
    assert Vapid.verify_jwt(
             header <> "." <> forged_payload <> "." <> signature,
             keypair.public_key
           ) ===
             {:error, "JWT signature does not verify"}

    assert Vapid.verify_jwt(
             header <> "." <> payload <> "." <> forged_signature,
             keypair.public_key
           ) ===
             {:error, "JWT signature does not verify"}

    assert Vapid.verify_jwt("a.b", keypair.public_key) ===
             {:error, "JWT must have three segments"}
  end

  # Not in the Gleam suite: the other `verify_jwt` errors.
  test "malformed JWTs are rejected with the Gleam messages" do
    keypair = Vapid.generate()
    assert {:ok, jwt} = Vapid.sign_jwt(keypair, @claims)
    [_header, payload, signature] = String.split(jwt, ".")
    segment = &Vapid.base64url_encode/1

    assert Vapid.verify_jwt("!." <> payload <> "." <> signature, keypair.public_key) ===
             {:error, "JWT header is not base64url JSON"}

    assert Vapid.verify_jwt(
             segment.(<<0xFF>>) <> "." <> payload <> "." <> signature,
             keypair.public_key
           ) ===
             {:error, "JWT header is not base64url JSON"}

    assert Vapid.verify_jwt(
             segment.("{}") <> "." <> payload <> "." <> signature,
             keypair.public_key
           ) ===
             {:error, "JWT header has no alg"}

    assert Vapid.verify_jwt(
             segment.(~s({"alg":"HS256"})) <> "." <> payload <> "." <> signature,
             keypair.public_key
           ) === {:error, "JWT alg must be ES256"}

    [header | _] = String.split(jwt, ".")

    assert Vapid.verify_jwt(header <> "." <> payload <> ".+/", keypair.public_key) ===
             {:error, "JWT signature is not base64url"}

    # A correctly signed token whose claims are incomplete.
    incomplete = header <> "." <> segment.(~s({"aud":"x","exp":1}))
    {:ok, raw} = P256.ecdsa_sign_raw(incomplete, keypair.private_key)

    assert Vapid.verify_jwt(incomplete <> "." <> segment.(raw), keypair.public_key) ===
             {:error, "JWT claims must include aud, exp and sub"}
  end

  test "authorization header" do
    keypair = Vapid.generate()

    assert {:ok, header} =
             Vapid.authorization_header(
               keypair,
               "mailto:ops@example.com",
               "https://fcm.googleapis.com/fcm/send/abc:def?x=1",
               1_765_000_000
             )

    assert String.starts_with?(header, "vapid t=")
    assert String.ends_with?(header, ", k=" <> Vapid.public_key_base64url(keypair))
    assert {:ok, {jwt, public_key}} = Vapid.parse_authorization(header)
    assert public_key == keypair.public_key

    assert Vapid.verify_jwt(jwt, public_key) ===
             {:ok,
              %{
                audience: "https://fcm.googleapis.com",
                expires_at: 1_765_000_000 + 43_200,
                subject: "mailto:ops@example.com"
              }}
  end

  # Not in the Gleam suite: `parse_authorization` errors.
  test "parse authorization rejects other schemes and missing parameters" do
    assert Vapid.parse_authorization("Bearer abc") ===
             {:error, "authorization scheme must be vapid"}

    assert Vapid.parse_authorization("vapid t=abc") ===
             {:error, "vapid authorization needs t and k"}

    assert Vapid.parse_authorization("vapid t=abc, k=+/") === {:error, "k is not base64url"}
    assert Vapid.parse_authorization(" vapid k=AQ ,t=a.b.c ") === {:ok, {"a.b.c", <<1>>}}
  end

  test "audience is the endpoint origin" do
    assert Vapid.audience("https://Push.Example.NET/wpush/v2/abc") ===
             {:ok, "https://push.example.net"}

    assert Vapid.audience("https://push.example.net:443/x") === {:ok, "https://push.example.net"}

    assert Vapid.audience("https://push.example.net:8443/x") ===
             {:ok, "https://push.example.net:8443"}

    assert Vapid.audience("http://host.docker.internal:8099/push/abc") ===
             {:ok, "http://host.docker.internal:8099"}

    assert Vapid.audience("http://127.0.0.1:80/push") === {:ok, "http://127.0.0.1"}
    assert {:error, _} = Vapid.audience("not a url")
    assert {:error, _} = Vapid.audience("ftp://push.example.net/x")
  end

  # Not in the Gleam suite: the exact messages and IPv6 hosts of
  # `vapid.audience` (gleam_stdlib 1.3.1 `uri.parse` is `uri_string:parse`).
  test "audience messages and IPv6 literals match the Gleam implementation" do
    assert Vapid.audience("not a url") ===
             {:error, "push endpoint must be an absolute http(s) URL"}

    assert Vapid.audience("ftp://push.example.net/x") ===
             {:error, "push endpoint must be an http(s) URL"}

    assert Vapid.audience("https://[2001:DB8::1]:443/x") === {:ok, "https://[2001:db8::1]"}
    assert Vapid.audience("http://[::1]:8080/x") === {:ok, "http://[::1]:8080"}
    assert Vapid.audience("https://host:/x") === {:ok, "https://host"}
  end

  test "key pair type is plain data" do
    keypair = Vapid.generate()
    %{public_key: public_key, private_key: private_key} = keypair
    assert Enum.sort(Map.keys(keypair)) == [:private_key, :public_key]
    assert P256.public_from_private(private_key) === {:ok, public_key}
  end

  # Not in the Gleam suite: scalars outside 1..n-1 have no public point.
  test "public_from_private rejects invalid scalars" do
    n = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
    assert P256.public_from_private(<<0::256>>) === :error
    assert P256.public_from_private(<<n::256>>) === :error
    assert P256.public_from_private(<<1, 2, 3>>) === :error
    assert {:ok, <<4, _::binary-size(64)>>} = P256.public_from_private(<<n - 1::256>>)
  end
end
