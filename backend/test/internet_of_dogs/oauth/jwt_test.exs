defmodule InternetOfDogs.OAuth.JwtTest do
  use ExUnit.Case, async: true

  import InternetOfDogs.OidcFixtures

  alias InternetOfDogs.OAuth.Jwt

  @google "https://accounts.google.com"
  @client_id "client-123.apps.googleusercontent.com"
  @nonce "n-0S6_WzA2Mj"
  @now 1_766_000_000

  setup_all do
    key = rsa_private_key()
    other_key = rsa_private_key()

    %{
      key: key,
      other_key: other_key,
      keys: [jwk(other_key, "kid-other"), jwk(key, "kid-1")]
    }
  end

  defp expected(overrides \\ %{}) do
    Map.merge(
      %{
        issuers: [@google, "accounts.google.com"],
        audience: @client_id,
        nonce: @nonce,
        now_unix_s: @now,
        clock_skew_s: 60
      },
      overrides
    )
  end

  defp token(ctx, extra_claims \\ %{}, header \\ %{}) do
    @google
    |> claims(@client_id, @nonce, @now, extra_claims)
    |> sign_rs256(ctx.key, "kid-1", header)
  end

  defp verify(ctx, jwt, overrides \\ %{}),
    do: Jwt.verify_id_token(jwt, ctx.keys, expected(overrides))

  # JWKs ---------------------------------------------------------------------------

  test "an RSA JWK decodes to the OTP public key", ctx do
    assert {:ok, {:RSAPublicKey, modulus, 65_537}} = Jwt.jwk_to_rsa_public_key(jwk(ctx.key, "k"))
    assert modulus == elem(ctx.key, 2)
  end

  test "JWKs that are not usable RS256 signing keys are refused", ctx do
    good = jwk(ctx.key, "k")

    for bad <- [
          Map.put(good, "kty", "EC"),
          Map.delete(good, "n"),
          Map.delete(good, "e"),
          Map.put(good, "n", 123),
          Map.put(good, "use", "enc"),
          Map.put(good, "alg", "RS512"),
          Map.put(good, "n", good["n"] <> "="),
          Map.put(good, "n", "!!!"),
          # e = 1 and e = 2.
          Map.put(good, "e", "AQ"),
          Map.put(good, "e", "Ag"),
          # A 1024-bit modulus.
          Map.put(
            good,
            "n",
            b64(:binary.encode_unsigned(elem(ctx.key, 2)) |> binary_part(0, 128))
          ),
          Map.put(good, "n", "AA"),
          %{},
          "not a map"
        ] do
      assert Jwt.jwk_to_rsa_public_key(bad) == :error, inspect(bad)
    end

    # `use` and `alg` are optional.
    assert {:ok, _} =
             good |> Map.delete("use") |> Map.delete("alg") |> Jwt.jwk_to_rsa_public_key()
  end

  test "a 2048-bit modulus whose top byte is small still counts as 2048 bits" do
    # 2^2047 + 1: one significant bit in the first byte.
    modulus = Bitwise.bsl(1, 2047) + 1
    jwk = %{"kty" => "RSA", "n" => b64(:binary.encode_unsigned(modulus)), "e" => "AQAB"}
    assert {:ok, {:RSAPublicKey, ^modulus, 65_537}} = Jwt.jwk_to_rsa_public_key(jwk)

    short = %{jwk | "n" => b64(:binary.encode_unsigned(Bitwise.bsl(1, 2046) + 1))}
    assert Jwt.jwk_to_rsa_public_key(short) == :error
  end

  # Headers ------------------------------------------------------------------------

  test "parse_unverified_header/1 reads alg and kid of RS256 tokens only", ctx do
    assert Jwt.parse_unverified_header(token(ctx)) == {:ok, %{alg: "RS256", kid: "kid-1"}}

    for alg <- ["none", "HS256", "ES256", "RS512", "rs256"] do
      assert Jwt.parse_unverified_header(token(ctx, %{}, %{"alg" => alg})) ==
               {:error, :unsupported_alg},
             alg
    end

    assert Jwt.parse_unverified_header("a.b") == {:error, :malformed}
    assert Jwt.parse_unverified_header(nil) == {:error, :malformed}
  end

  # Verification ---------------------------------------------------------------------

  test "a valid Google id_token verifies and its identity is normalised", ctx do
    jwt = token(ctx, %{"name" => "  Ana Pérez "})

    assert verify(ctx, jwt) ==
             {:ok,
              %{
                sub: "110169484474386276334",
                email: "ana@example.com",
                email_verified: true,
                name: "Ana Pérez"
              }}
  end

  test "Google's issuer is accepted with and without https://", ctx do
    assert {:ok, _} = verify(ctx, token(ctx, %{"iss" => "accounts.google.com"}))
    assert {:ok, _} = verify(ctx, token(ctx, %{"iss" => "https://accounts.google.com"}))

    # Only when the expectations list it.
    assert verify(ctx, token(ctx, %{"iss" => "accounts.google.com"}), %{issuers: [@google]}) ==
             {:error, :wrong_issuer}
  end

  test "a tampered token or signature is refused", ctx do
    jwt = token(ctx)
    [header, claims, signature] = String.split(jwt, ".")

    forged_claims =
      claims
      |> Base.url_decode64!(padding: false)
      |> Jason.decode!()
      |> Map.put("email", "victim@example.com")
      |> Jason.encode!()
      |> b64()

    assert verify(ctx, Enum.join([header, forged_claims, signature], ".")) ==
             {:error, :bad_signature}

    <<first, rest::binary>> = Base.url_decode64!(signature, padding: false)
    flipped = b64(<<Bitwise.bxor(first, 1), rest::binary>>)
    assert verify(ctx, Enum.join([header, claims, flipped], ".")) == {:error, :bad_signature}

    # Signed by another key under this kid.
    other = sign_rs256(claims(@google, @client_id, @nonce, @now), ctx.other_key, "kid-1")
    assert verify(ctx, other) == {:error, :bad_signature}

    # A truncated signature.
    assert verify(ctx, Enum.join([header, claims, "AAAA"], ".")) == {:error, :bad_signature}
  end

  test "algorithm confusion is refused before any key is used", ctx do
    claims = claims(@google, @client_id, @nonce, @now)

    for alg <- ["none", "HS256", "ES256"] do
      jwt = sign_rs256(claims, ctx.key, "kid-1", %{"alg" => alg})
      assert verify(ctx, jwt) == {:error, :unsupported_alg}, alg
    end

    # alg=none with an empty signature is not even well formed.
    [header, payload, _] = String.split(sign_rs256(claims, ctx.key, "kid-1"), ".")
    none = b64(Jason.encode!(%{"alg" => "none", "kid" => "kid-1"}))
    assert verify(ctx, Enum.join([none, payload, ""], ".")) == {:error, :malformed}
    assert verify(ctx, Enum.join([header, payload, ""], ".")) == {:error, :malformed}
  end

  test "an unknown or missing kid is reported for a key refresh", ctx do
    assert verify(ctx, token(ctx, %{}, %{"kid" => "rotated"})) == {:error, :unknown_kid}
    assert Jwt.verify_id_token(token(ctx), [], expected()) == {:error, :unknown_kid}

    no_kid = sign_rs256(claims(@google, @client_id, @nonce, @now), ctx.key, nil)
    assert verify(ctx, no_kid) == {:error, :missing_kid}

    # A JWK under the right kid that is not a usable RSA key.
    keys = [%{"kid" => "kid-1", "kty" => "EC"}]
    assert Jwt.verify_id_token(token(ctx), keys, expected()) == {:error, :invalid_key}
  end

  test "malformed tokens never raise", ctx do
    jwt = token(ctx)

    for bad <- [
          "",
          "a",
          "a.b",
          "a.b.c.d",
          jwt <> ".x",
          "!!!.!!!.!!!",
          b64("[]") <> "." <> b64("{}") <> ".AAAA",
          b64("{}") <> "." <> b64("not json") <> ".AAAA",
          String.replace(jwt, ".", "=.", global: false)
        ] do
      assert {:error, _} = verify(ctx, bad), inspect(bad)
    end

    assert Jwt.verify_id_token(nil, ctx.keys, expected()) == {:error, :malformed}
  end

  test "wrong issuer", ctx do
    for iss <- ["https://evil.example", "https://appleid.apple.com", 42, nil] do
      assert verify(ctx, token(ctx, %{"iss" => iss})) == {:error, :wrong_issuer}, inspect(iss)
    end

    assert verify(ctx, token(ctx) |> resign(ctx, &Map.delete(&1, "iss"))) ==
             {:error, :wrong_issuer}
  end

  test "wrong audience", ctx do
    for aud <- ["other-client", ["other-client"], [], nil, 7] do
      assert verify(ctx, token(ctx, %{"aud" => aud})) == {:error, :wrong_audience}, inspect(aud)
    end

    # A list with our client id alone is fine.
    assert {:ok, _} = verify(ctx, token(ctx, %{"aud" => [@client_id]}))

    # With several audiences, azp must be our client id.
    several = %{"aud" => [@client_id, "other-client"]}
    assert verify(ctx, token(ctx, several)) == {:error, :wrong_audience}
    assert {:ok, _} = verify(ctx, token(ctx, Map.put(several, "azp", @client_id)))

    # A present azp always has to be our client id.
    assert verify(ctx, token(ctx, %{"azp" => "other-client"})) == {:error, :wrong_audience}
    assert {:ok, _} = verify(ctx, token(ctx, %{"azp" => @client_id}))
  end

  test "expiry with clock skew", ctx do
    assert {:ok, _} = verify(ctx, token(ctx, %{"exp" => @now - 59}))
    assert verify(ctx, token(ctx, %{"exp" => @now - 60})) == {:error, :expired}
    assert verify(ctx, token(ctx, %{"exp" => @now - 3600})) == {:error, :expired}
    assert verify(ctx, token(ctx, %{"exp" => "soon"})) == {:error, :expired}
    assert verify(ctx, resign(token(ctx), ctx, &Map.delete(&1, "exp"))) == {:error, :expired}
  end

  test "an iat in the future beyond the skew is refused", ctx do
    assert {:ok, _} = verify(ctx, token(ctx, %{"iat" => @now + 60}))
    assert verify(ctx, token(ctx, %{"iat" => @now + 61})) == {:error, :issued_in_future}
    assert verify(ctx, token(ctx, %{"iat" => "now"})) == {:error, :issued_in_future}

    assert verify(ctx, resign(token(ctx), ctx, &Map.delete(&1, "iat"))) ==
             {:error, :issued_in_future}
  end

  test "wrong or missing nonce", ctx do
    assert verify(ctx, token(ctx, %{"nonce" => "other"})) == {:error, :nonce_mismatch}
    assert verify(ctx, token(ctx, %{"nonce" => @nonce <> "x"})) == {:error, :nonce_mismatch}
    assert verify(ctx, token(ctx, %{"nonce" => 1})) == {:error, :nonce_mismatch}

    assert verify(ctx, resign(token(ctx), ctx, &Map.delete(&1, "nonce"))) ==
             {:error, :nonce_mismatch}
  end

  test "the subject must be a non-empty string of at most 255 bytes", ctx do
    assert {:ok, %{sub: "001234.abcdef.0123"}} =
             verify(ctx, token(ctx, %{"sub" => "001234.abcdef.0123"}))

    assert {:ok, _} = verify(ctx, token(ctx, %{"sub" => String.duplicate("a", 255)}))

    for sub <- ["", String.duplicate("a", 256), 123, nil] do
      assert verify(ctx, token(ctx, %{"sub" => sub})) == {:error, :invalid_subject}, inspect(sub)
    end
  end

  test "email_verified accepts true and \"true\" only", ctx do
    for {value, verified} <- [
          {true, true},
          {"true", true},
          {false, false},
          {"false", false},
          {"TRUE", false},
          {1, false},
          {nil, false}
        ] do
      assert {:ok, %{email_verified: ^verified}} =
               verify(ctx, token(ctx, %{"email_verified" => value})),
             inspect(value)
    end

    assert {:ok, %{email_verified: false}} =
             verify(ctx, resign(token(ctx), ctx, &Map.delete(&1, "email_verified")))
  end

  test "emails are normalised, and dropped when absent or invalid", ctx do
    assert {:ok, %{email: "x@privaterelay.appleid.com"}} =
             verify(ctx, token(ctx, %{"email" => " X@PrivateRelay.AppleID.com"}))

    for email <- ["not-an-email", "", "a@b", 42, nil] do
      assert {:ok, %{email: nil}} = verify(ctx, token(ctx, %{"email" => email})), inspect(email)
    end

    assert {:ok, %{email: nil, name: nil}} =
             verify(ctx, resign(token(ctx), ctx, &Map.drop(&1, ["email", "name"])))

    assert {:ok, %{name: nil}} = verify(ctx, token(ctx, %{"name" => "   "}))
    assert {:ok, %{name: nil}} = verify(ctx, token(ctx, %{"name" => 5}))
  end

  test "Apple-style tokens: string email_verified and an Apple issuer", ctx do
    apple = "https://appleid.apple.com"

    jwt =
      apple
      |> claims("com.example.web", @nonce, @now, %{
        "sub" => "001234.0123456789abcdef.1234",
        "email" => "abc123@privaterelay.appleid.com",
        "email_verified" => "true",
        "is_private_email" => "true",
        "nonce_supported" => true
      })
      |> sign_rs256(ctx.key, "kid-1")

    assert Jwt.verify_id_token(
             jwt,
             ctx.keys,
             expected(%{issuers: [apple], audience: "com.example.web"})
           ) ==
             {:ok,
              %{
                sub: "001234.0123456789abcdef.1234",
                email: "abc123@privaterelay.appleid.com",
                email_verified: true,
                name: nil
              }}
  end

  # Re-sign a token's claims after changing them (to drop claims).
  defp resign(jwt, ctx, change) do
    [_header, claims, _signature] = String.split(jwt, ".")

    claims
    |> Base.url_decode64!(padding: false)
    |> Jason.decode!()
    |> change.()
    |> sign_rs256(ctx.key, "kid-1")
  end
end
