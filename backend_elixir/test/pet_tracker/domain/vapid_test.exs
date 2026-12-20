defmodule PetTracker.Domain.VapidTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/vapid_test.gleam`.

  Not ported, because the port has no signing or delivery code yet (it
  arrives with the delivery worker in a later PR): the ES256 tests
  (`es256_signatures_are_raw_r_and_s_test`, `es256_rejects_malformed_input_test`:
  `p256.sign` / `p256.verify`), the JWT tests (`jwt_round_trip_test`,
  `jwt_with_another_key_or_tampered_claims_is_rejected_test`:
  `vapid.sign_jwt` / `vapid.verify_jwt`), `authorization_header_test`
  (`vapid.authorization_header` / `vapid.parse_authorization`) and
  `audience_is_the_endpoint_origin_test` (`vapid.audience`).
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.Vapid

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

  test "key pair type is plain data" do
    keypair = Vapid.generate()
    %{public_key: public_key, private_key: private_key} = keypair
    assert Enum.sort(Map.keys(keypair)) == [:private_key, :public_key]
    # `p256.public_from_private` is private in the port; `from_env` derives
    # the public key with it and fails unless it equals `public_key`.
    assert Vapid.from_env(
             Vapid.base64url_encode(public_key),
             Vapid.base64url_encode(private_key)
           ) === {:ok, %{public_key: public_key, private_key: private_key}}

    {derived, _} = :crypto.generate_key(:ecdh, :prime256v1, private_key)
    assert derived === public_key
  end
end
