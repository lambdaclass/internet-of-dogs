defmodule InternetOfDogs.OAuth.AppleSecretTest do
  use ExUnit.Case, async: true

  import InternetOfDogs.OidcFixtures

  alias InternetOfDogs.Domain.P256
  alias InternetOfDogs.OAuth.AppleSecret

  setup_all do
    %{pem: p256_pem()}
  end

  describe "decode_private_key/1" do
    test "reads a PKCS#8 .p8 PEM with real newlines", %{pem: pem} do
      assert AppleSecret.decode_private_key(pem.pkcs8) == {:ok, pem.scalar}
      # Surrounding whitespace (a trailing newline from a file) is fine.
      assert AppleSecret.decode_private_key("\n  " <> pem.pkcs8 <> "\n\n") == {:ok, pem.scalar}
    end

    test "reads a SEC1 EC PRIVATE KEY PEM", %{pem: pem} do
      assert String.starts_with?(pem.sec1, "-----BEGIN EC PRIVATE KEY-----")
      assert AppleSecret.decode_private_key(pem.sec1) == {:ok, pem.scalar}
    end

    test "reads PEM text with literal \\n escapes", %{pem: pem} do
      escaped = pem.pkcs8 |> String.trim() |> String.replace("\n", "\\n")
      refute String.contains?(escaped, "\n")
      assert AppleSecret.decode_private_key(escaped) == {:ok, pem.scalar}

      crlf = pem.pkcs8 |> String.trim() |> String.replace("\n", "\\r\\n")
      assert AppleSecret.decode_private_key(crlf) == {:ok, pem.scalar}
    end

    test "reads base64-encoded PEM, padded or not, wrapped or not", %{pem: pem} do
      encoded = Base.encode64(pem.pkcs8)
      assert AppleSecret.decode_private_key(encoded) == {:ok, pem.scalar}

      assert AppleSecret.decode_private_key(String.trim_trailing(encoded, "=")) ==
               {:ok, pem.scalar}

      wrapped = encoded |> String.graphemes() |> Enum.chunk_every(76) |> Enum.join("\n")
      assert AppleSecret.decode_private_key(wrapped) == {:ok, pem.scalar}
      assert AppleSecret.decode_private_key(Base.encode64(pem.sec1)) == {:ok, pem.scalar}
    end

    test "refuses other curves, RSA keys and garbage without raising", %{pem: pem} do
      p384 = :public_key.generate_key({:namedCurve, :secp384r1})

      p384_pem =
        :public_key.pem_encode([:public_key.pem_entry_encode(:PrivateKeyInfo, p384)])

      rsa_pem =
        :public_key.pem_encode([
          :public_key.pem_entry_encode(:PrivateKeyInfo, rsa_private_key())
        ])

      public_only =
        pem.pkcs8
        |> String.replace("PRIVATE KEY", "PUBLIC KEY")

      for bad <- [
            p384_pem,
            rsa_pem,
            public_only,
            "",
            "   ",
            "not a key",
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
            "-----BEGIN PRIVATE KEY-----",
            Base.encode64("hello"),
            String.slice(pem.pkcs8, 0, 60),
            nil
          ] do
        assert AppleSecret.decode_private_key(bad) == :error, inspect(bad)
      end
    end

    test "refuses explicit-curve keys (only named P-256 keys are accepted)" do
      # `openssl genpkey` from LibreSSL writes explicit parameters unless told
      # `-pkeyopt ec_param_enc:named_curve`; OTP cannot even decode those.
      explicit = """
      -----BEGIN PRIVATE KEY-----
      MIIBeQIBADCCAQMGByqGSM49AgEwgfcCAQEwLAYHKoZIzj0BAQIhAP////8AAAAB
      AAAAAAAAAAAAAAAA////////////////MFsEIP////8AAAABAAAAAAAAAAAAAAAA
      ///////////////8BCBaxjXYqjqT57PrvVV2mIa8ZR0GsMxTsPY7zjw+J9JgSwMV
      AMSdNgiG5wSTamZ44ROdJreBn36QBEEEaxfR8uEsQkf4vOblY6RA8ncDfYEt6zOg
      9KE5RdiYwpZP40Li/hp/m47n60p8D54WK84zV2sxXs7LtkBoN79R9QIhAP////8A
      AAAA//////////+85vqtpxeehPO5ysL8YyVRAgEBBG0wawIBAQQgpwuhlEmiCiMw
      oZ5cdhYlwe0PcXBpjOLaqmqsPjeVWUmhRANCAAQzuuT8qvPx6OstYY//BZwy3Cfv
      e1udS+Dl2zvrSneVlfW5mnl3kM9R7j3RRsi1fu3HyPj35CzgMgDHw7SilYbw
      -----END PRIVATE KEY-----
      """

      assert AppleSecret.decode_private_key(explicit) == :error
    end
  end

  describe "client_secret/2" do
    setup %{pem: pem} do
      config = %{
        client_id: "com.example.internetofdogs.web",
        team_id: "ABCDE12345",
        key_id: "KEY1234567",
        private_key: pem.scalar,
        issuer: "https://appleid.apple.com"
      }

      %{config: config}
    end

    test "is an ES256 JWT Apple can verify", %{config: config, pem: pem} do
      now = 1_766_000_000
      assert {:ok, jwt} = AppleSecret.client_secret(config, now)
      [header_b64, claims_b64, signature_b64] = String.split(jwt, ".")

      assert Jason.decode!(Base.url_decode64!(header_b64, padding: false)) ==
               %{"alg" => "ES256", "kid" => "KEY1234567"}

      assert Jason.decode!(Base.url_decode64!(claims_b64, padding: false)) == %{
               "iss" => "ABCDE12345",
               "iat" => now,
               "exp" => now + 300,
               "aud" => "https://appleid.apple.com",
               "sub" => "com.example.internetofdogs.web"
             }

      signature = Base.url_decode64!(signature_b64, padding: false)
      assert byte_size(signature) == 64
      assert P256.ecdsa_verify_raw(header_b64 <> "." <> claims_b64, signature, pem.public)

      # Verifiable with the DER form OpenSSL-based verifiers use, too.
      <<r::binary-32, s::binary-32>> = signature

      der =
        :public_key.der_encode(
          :"ECDSA-Sig-Value",
          {:"ECDSA-Sig-Value", :binary.decode_unsigned(r), :binary.decode_unsigned(s)}
        )

      assert :public_key.verify(
               header_b64 <> "." <> claims_b64,
               :sha256,
               der,
               {{:ECPoint, pem.public}, {:namedCurve, {1, 2, 840, 10045, 3, 1, 7}}}
             )

      refute P256.ecdsa_verify_raw(header_b64 <> "." <> claims_b64 <> "x", signature, pem.public)
    end

    test "the audience follows an overridden issuer", %{config: config} do
      config = %{config | issuer: "http://host.docker.internal:19090/apple"}
      {:ok, jwt} = AppleSecret.client_secret(config, 0)
      [_, claims_b64, _] = String.split(jwt, ".")
      claims = Jason.decode!(Base.url_decode64!(claims_b64, padding: false))
      assert claims["aud"] == "http://host.docker.internal:19090/apple"
      assert claims["exp"] - claims["iat"] == AppleSecret.ttl_seconds()

      # Without an issuer, Apple's.
      {:ok, jwt} = AppleSecret.client_secret(Map.delete(config, :issuer), 0)
      [_, claims_b64, _] = String.split(jwt, ".")

      assert Jason.decode!(Base.url_decode64!(claims_b64, padding: false))["aud"] ==
               "https://appleid.apple.com"
    end

    test "every secret is freshly signed", %{config: config} do
      {:ok, a} = AppleSecret.client_secret(config, 1)
      {:ok, b} = AppleSecret.client_secret(config, 1)
      # ECDSA signatures are randomised; the signed part is identical.
      assert Enum.take(String.split(a, "."), 2) == Enum.take(String.split(b, "."), 2)
      refute a == b
    end

    test "an invalid private scalar fails cleanly", %{config: config} do
      assert AppleSecret.client_secret(%{config | private_key: <<0::256>>}, 1) == :error
    end
  end
end
