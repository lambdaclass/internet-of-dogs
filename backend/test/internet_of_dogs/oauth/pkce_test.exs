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
