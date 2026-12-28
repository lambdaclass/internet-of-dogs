defmodule InternetOfDogs.OAuth.PkceTest do
  use ExUnit.Case, async: true

  alias InternetOfDogs.OAuth.Pkce

  @unreserved ~r/\A[A-Za-z0-9_-]{43}\z/

  test "S256 matches RFC 7636 Appendix B" do
    assert Pkce.challenge_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk") ==
             "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
  end

  test "state, nonce and verifier are 256-bit unpadded base64url tokens" do
    for generate <- [&Pkce.generate_state/0, &Pkce.generate_nonce/0, &Pkce.generate_verifier/0] do
      values = for _ <- 1..50, do: generate.()
      assert Enum.all?(values, &Regex.match?(@unreserved, &1))
      assert length(Enum.uniq(values)) == 50
      assert byte_size(Base.url_decode64!(hd(values), padding: false)) == 32
    end
  end

  test "a verifier satisfies RFC 7636 (43 to 128 unreserved characters)" do
    verifier = Pkce.generate_verifier()
    assert String.length(verifier) in 43..128
    assert Regex.match?(~r/\A[A-Za-z0-9._~-]+\z/, verifier)
    assert Regex.match?(@unreserved, Pkce.challenge_s256(verifier))
  end

  test "state digests are lowercase hex SHA-256, as oauth_transactions requires" do
    assert Pkce.hash_state("abc") ==
             "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

    state = Pkce.generate_state()
    assert Regex.match?(~r/\A[0-9a-f]{64}\z/, Pkce.hash_state(state))
    assert Pkce.hash_state(state) == Pkce.hash_state(state)
    refute Pkce.hash_state(state) == Pkce.hash_state(state <> "x")
  end

  # The example of RFC 7636, Appendix B.
  @verifier "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
  @challenge "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"

  test "the app's code_challenge is 43 base64url characters with method S256, or absent" do
    assert Pkce.validate_code_challenge(nil, nil) == {:ok, nil}
    assert Pkce.validate_code_challenge(@challenge, "S256") == {:ok, @challenge}

    for _ <- 1..20 do
      challenge = Pkce.challenge_s256(Pkce.generate_verifier())
      assert Pkce.validate_code_challenge(challenge, "S256") == {:ok, challenge}
    end

    for challenge <- [
          nil,
          "",
          String.slice(@challenge, 0, 42),
          @challenge <> "A",
          @challenge <> "=",
          @challenge <> "\n",
          " " <> @challenge,
          String.slice(@challenge, 0, 42) <> "+",
          String.slice(@challenge, 0, 42) <> "/",
          String.slice(@challenge, 0, 42) <> ".",
          String.slice(@challenge, 0, 42) <> "é",
          String.slice(@challenge, 0, 41) <> "é",
          String.duplicate("a", 128)
        ] do
      assert Pkce.validate_code_challenge(challenge, "S256") == :error, inspect(challenge)
    end

    # Without a method RFC 7636 means `plain`: never accepted, nor guessed.
    for method <- [nil, "", "plain", "s256", "S256 ", "S512"] do
      assert Pkce.validate_code_challenge(@challenge, method) == :error, inspect(method)
    end
  end

  test "a code_verifier must answer the challenge of its sign-in" do
    assert Pkce.verify_code_verifier(@verifier, @challenge)

    for verifier <- [
          nil,
          "",
          Pkce.generate_verifier(),
          @verifier <> "A",
          String.slice(@verifier, 0, 42),
          String.upcase(@verifier),
          # The challenge travels in a URL: knowing it is not enough.
          @challenge
        ] do
      refute Pkce.verify_code_verifier(verifier, @challenge), inspect(verifier)
    end
  end

  test "a sign-in without a challenge takes no verifier, and refuses one" do
    assert Pkce.verify_code_verifier(nil, nil)
    # RFC 9700, section 4.8.2 (PKCE downgrade).
    refute Pkce.verify_code_verifier(@verifier, nil)
    refute Pkce.verify_code_verifier("", nil)
  end

  test "return_to accepts only /app, /admin and mobile, defaulting to /app" do
    assert Pkce.validate_return_to(nil) == {:ok, "/app"}
    assert Pkce.validate_return_to("") == {:ok, "/app"}
    assert Pkce.validate_return_to("/app") == {:ok, "/app"}
    assert Pkce.validate_return_to("/admin") == {:ok, "/admin"}
    assert Pkce.validate_return_to("mobile") == {:ok, "mobile"}
    assert Pkce.return_to_values() == ["/app", "/admin", "mobile"]
  end

  test "return_to=/, from a page loaded before the move to /app, means /app" do
    # "/" itself is never a destination: it is the website, and the database
    # refuses it since migration 014.
    assert Pkce.validate_return_to("/") == {:ok, "/app"}
    refute "/" in Pkce.return_to_values()
  end

  test "return_to refuses everything that could redirect elsewhere" do
    for value <- [
          "//evil.com",
          "///evil.com",
          "/\\evil.com",
          "https://evil.com",
          "https://evil.example",
          "https://evil.example/app",
          "http://localhost:8080/",
          "http://localhost:8080/app",
          "javascript:alert(1)",
          "/other",
          "/app/",
          "/app/evil",
          "//app",
          "///app",
          "/\\app",
          "/app//evil.example",
          "/app/../admin",
          "/app?x=1",
          "/app?auth_error=x",
          "/app#x",
          "/app\n",
          "/app@evil.example",
          "/application",
          " /app",
          "/app ",
          "app",
          "%2Fapp",
          "/APP",
          "/admin/",
          "/admin?x=1",
          "/admin#x",
          "/?auth_error=x",
          "//",
          "/.",
          " /",
          "/ ",
          "admin",
          "%2F",
          "/ADMIN",
          # Only the exact marker selects the mobile handoff; never a URL.
          "MOBILE",
          "Mobile",
          "mobile/",
          " mobile",
          "mobile ",
          "/mobile",
          "mobile?x=1",
          "internetofdogs://auth/callback",
          "internetofdogs:",
          "evilapp://auth/callback"
        ] do
      assert Pkce.validate_return_to(value) == :error, inspect(value)
    end
  end
end
