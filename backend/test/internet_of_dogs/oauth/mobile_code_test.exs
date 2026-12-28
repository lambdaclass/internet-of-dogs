defmodule InternetOfDogs.OAuth.MobileCodeTest do
  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.SessionToken
  alias InternetOfDogs.OAuth.{MobileCode, Pkce}

  @code_format ~r/\Aptm_[0-9a-f]{64}\z/

  test "codes are ptm_ and 256 random bits as lowercase hex" do
    codes = for _ <- 1..50, do: MobileCode.generate()
    assert Enum.all?(codes, &Regex.match?(@code_format, &1))
    assert length(Enum.uniq(codes)) == 50
    assert Enum.all?(codes, &MobileCode.well_formed?/1)
  end

  test "the stored digest is lowercase hex SHA-256, as oauth_mobile_codes requires" do
    assert MobileCode.hash("abc") ==
             "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

    code = MobileCode.generate()
    assert Regex.match?(~r/\A[0-9a-f]{64}\z/, MobileCode.hash(code))
    assert MobileCode.hash(code) == MobileCode.hash(code)
    refute MobileCode.hash(code) == MobileCode.hash(code <> "0")
  end

  test "only ptm_ and exactly 64 lowercase hex digits is well formed" do
    hex = String.duplicate("a1", 32)
    assert MobileCode.well_formed?("ptm_" <> hex)

    for code <- [
          "",
          "ptm_",
          "ptm_" <> String.slice(hex, 0, 63),
          "ptm_" <> hex <> "0",
          "ptm_" <> String.upcase(hex),
          "PTM_" <> hex,
          "pts_" <> hex,
          "ptk_" <> hex,
          " ptm_" <> hex,
          "ptm_" <> hex <> " ",
          "ptm_" <> String.duplicate("g", 64),
          "ptm_" <> String.duplicate("é", 32),
          # A session token is never a mobile code.
          SessionToken.generate(),
          nil,
          123,
          ["ptm_" <> hex]
        ] do
      refute MobileCode.well_formed?(code), inspect(code)
    end
  end

  test "the app callback carries the code or the auth_error code" do
    code = MobileCode.generate()
    assert MobileCode.callback_url() == "internetofdogs://auth/callback"
    assert MobileCode.callback_url(code) == "internetofdogs://auth/callback?code=" <> code

    for error <- ["cancelled", "invalid_state", "unverified_email", "provider_error"] do
      assert MobileCode.error_url(error) == "internetofdogs://auth/callback?auth_error=" <> error
    end

    # Anything else is query-encoded.
    assert MobileCode.error_url("a b&c") == "internetofdogs://auth/callback?auth_error=a+b%26c"
  end

  test "mobile states carry a marker outside the base64url alphabet" do
    state = Pkce.generate_state()
    marked = MobileCode.mark_state(state)
    assert marked == "mobile." <> state
    assert MobileCode.marked_state?(marked)

    for other <- [state, "mobile", "mobile-" <> state, "MOBILE." <> state, " " <> marked, nil, 1] do
      refute MobileCode.marked_state?(other), inspect(other)
    end

    # A web state can never look marked: base64url has no ".".
    for _ <- 1..200, do: refute(MobileCode.marked_state?(Pkce.generate_state()))
  end

  test "codes expire after two minutes" do
    assert MobileCode.ttl_seconds() == 120
  end

  test "the mobile return_to is an allowed return_to" do
    assert MobileCode.return_to() == "mobile"
    assert Pkce.validate_return_to(MobileCode.return_to()) == {:ok, "mobile"}
  end

  test "the exchange body is an object with a string code and an optional code_verifier" do
    code = MobileCode.generate()
    verifier = Pkce.generate_verifier()
    without_verifier = {:ok, %{code: code, code_verifier: nil}}

    assert MobileCode.decode_exchange(%{"code" => code, "code_verifier" => verifier}) ==
             {:ok, %{code: code, code_verifier: verifier}}

    assert MobileCode.decode_exchange(%{"code" => code}) == without_verifier
    assert MobileCode.decode_exchange(%{"code" => code, "other" => 1}) == without_verifier

    assert MobileCode.decode_exchange(%{"code" => code, "code_verifier" => nil}) ==
             without_verifier

    # Whether the verifier is the right one is only checked with the code.
    assert MobileCode.decode_exchange(%{"code" => "", "code_verifier" => ""}) ==
             {:ok, %{code: "", code_verifier: ""}}

    assert MobileCode.decode_exchange(%{"code" => code, "code_verifier" => 1}) ==
             {:error, {"String", "Int", ["code_verifier"]}}

    assert MobileCode.decode_exchange(%{"code_verifier" => verifier}) ==
             {:error, {"Field", "Nothing", ["code"]}}

    assert MobileCode.decode_exchange(%{}) == {:error, {"Field", "Nothing", ["code"]}}
    assert MobileCode.decode_exchange(%{"code" => 1}) == {:error, {"String", "Int", ["code"]}}
    assert MobileCode.decode_exchange(%{"code" => nil}) == {:error, {"String", "Nil", ["code"]}}
    assert MobileCode.decode_exchange([]) == {:error, {"Dict", "List", []}}
  end
end
