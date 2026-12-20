defmodule PetTracker.Domain.PushSubscriptionTest do
  @moduledoc """
  A port of the Gleam backend's
  `test/pet_tracker/domain/push_subscription_test.gleam`.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{PushSubscription, Time}

  # The user agent key and auth secret of RFC 8291, Appendix A.
  @p256dh "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"
  @auth "BTBZMqHH6r4Tts7J_aSIgg"
  @endpoint "https://fcm.googleapis.com/fcm/send/abc:def"

  defp request(endpoint, p256dh, auth),
    do: %{endpoint: endpoint, p256dh: p256dh, auth: auth, user_agent: nil}

  defp decode(body), do: body |> Jason.decode!() |> PushSubscription.decode_request()

  test "decodes PushSubscription.toJSON()" do
    body =
      ~s({"endpoint":"#{@endpoint}","expirationTime":null,"keys":{"p256dh":"#{@p256dh}",) <>
        ~s("auth":"#{@auth}"},"user_agent":"Firefox on Linux"})

    assert decode(body) ===
             {:ok,
              %{endpoint: @endpoint, p256dh: @p256dh, auth: @auth, user_agent: "Firefox on Linux"}}

    # keys are required.
    assert {:error, _} = decode(~s({"endpoint":"#{@endpoint}"}))
  end

  # Not in the Gleam suite: the first decode error of each shape, as
  # `web.describe_decode_errors` reports `decode.subfield` failures.
  test "decode errors name the nested field" do
    assert decode(~s({"endpoint":"x"})) === {:error, {"Field", "Nothing", ["keys"]}}

    assert decode(~s({"endpoint":"x","keys":{"auth":"a"}})) ===
             {:error, {"Field", "Nothing", ["keys", "p256dh"]}}

    assert decode(~s({"endpoint":"x","keys":{"p256dh":"a"}})) ===
             {:error, {"Field", "Nothing", ["keys", "auth"]}}

    assert decode(~s({"endpoint":"x","keys":"a"})) === {:error, {"Dict", "String", ["keys"]}}
    assert decode(~s({"endpoint":"x","keys":null})) === {:error, {"Dict", "Nil", ["keys"]}}

    assert decode(~s({"endpoint":"x","keys":{"p256dh":1,"auth":"a"}})) ===
             {:error, {"String", "Int", ["keys", "p256dh"]}}

    assert decode(~s({"keys":{"p256dh":"a","auth":"a"}})) ===
             {:error, {"Field", "Nothing", ["endpoint"]}}

    assert decode(~s({"endpoint":"x","keys":{"p256dh":"a","auth":"a"},"user_agent":null})) ===
             {:ok, %{endpoint: "x", p256dh: "a", auth: "a", user_agent: nil}}

    assert decode(~s({"endpoint":"x","keys":{"p256dh":"a","auth":"a"},"user_agent":1})) ===
             {:error, {"String", "Int", ["user_agent"]}}

    assert decode("[]") === {:error, {"Dict", "List", []}}
  end

  test "validate accepts a browser subscription" do
    assert PushSubscription.validate(request(@endpoint, @p256dh, @auth), false) ===
             {:ok, %{endpoint: @endpoint, p256dh: @p256dh, auth: @auth, user_agent: nil}}

    # Padded keys are stored in canonical unpadded form; blank user agents
    # are dropped.
    assert PushSubscription.validate(
             %{
               endpoint: @endpoint,
               p256dh: @p256dh <> "=",
               auth: @auth <> "==",
               user_agent: "  "
             },
             false
           ) === {:ok, %{endpoint: @endpoint, p256dh: @p256dh, auth: @auth, user_agent: nil}}
  end

  test "validate checks the endpoint scheme" do
    insecure = "http://host.docker.internal:8099/push/1"

    assert PushSubscription.validate(request(insecure, @p256dh, @auth), false) ===
             {:error, "endpoint must start with https://"}

    assert {:ok, _} = PushSubscription.validate(request(insecure, @p256dh, @auth), true)
  end

  test "validate rejects bad keys" do
    key_error =
      "keys.p256dh must be a base64url-encoded uncompressed P-256 public key (65 bytes)"

    validate = fn p256dh, auth ->
      PushSubscription.validate(request(@endpoint, p256dh, auth), false)
    end

    assert validate.("", @auth) === {:error, key_error}

    assert validate.(String.slice(@p256dh, 0, String.length(@p256dh) - 4), @auth) ===
             {:error, key_error}

    assert validate.(String.replace(@p256dh, "_", "/"), @auth) === {:error, key_error}
    # 65 bytes starting with 0x04, but not a point on the curve.
    assert validate.("BA" <> String.duplicate("A", 85), @auth) ===
             {:error, "keys.p256dh is not a point on the P-256 curve"}

    auth_error = "keys.auth must be a base64url-encoded 16-byte secret"
    assert validate.(@p256dh, "") === {:error, auth_error}
    assert validate.(@p256dh, "AQID") === {:error, auth_error}
    assert validate.(@p256dh, "not base64!") === {:error, auth_error}
  end

  test "validate limits the user agent" do
    assert PushSubscription.validate(
             %{
               endpoint: @endpoint,
               p256dh: @p256dh,
               auth: @auth,
               user_agent: String.duplicate("a", 513)
             },
             false
           ) === {:error, "user_agent must be at most 512 characters"}

    # Not in the Gleam suite: the limit counts graphemes, and the value is
    # trimmed first.
    assert {:ok, %{user_agent: ua}} =
             PushSubscription.validate(
               %{
                 endpoint: @endpoint,
                 p256dh: @p256dh,
                 auth: @auth,
                 user_agent: " " <> String.duplicate("🐕", 512) <> " "
               },
               false
             )

    assert ua == String.duplicate("🐕", 512)
  end

  test "to_json has no keys" do
    encoded =
      %{
        id: "7c9e6679-7425-40de-944b-e07fc1f90ae7",
        owner_id: "0f8fad5b-d9cb-469f-a165-70867728950e",
        endpoint: @endpoint,
        p256dh: @p256dh,
        auth: @auth,
        user_agent: "Firefox",
        created_at: Time.from_unix_seconds(1_765_000_000)
      }
      |> PushSubscription.to_json()
      |> Jason.encode!()

    assert String.contains?(encoded, @endpoint)
    refute String.contains?(encoded, @p256dh)
    refute String.contains?(encoded, @auth)
    refute String.contains?(encoded, "0f8fad5b-d9cb-469f-a165-70867728950e")

    # Not in the Gleam suite: the exact shape.
    assert encoded ==
             ~s({"id":"7c9e6679-7425-40de-944b-e07fc1f90ae7","endpoint":"#{@endpoint}",) <>
               ~s("user_agent":"Firefox","created_at":"2025-12-06T05:46:40Z"})
  end
end
