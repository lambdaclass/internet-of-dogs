defmodule InternetOfDogs.Domain.MobilePushTokenTest do
  @moduledoc """
  Native mobile push tokens (Expo): request decoding, validation and the API
  JSON. New with mobile push, so there is no Gleam suite to port.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Decode, MobilePushToken, Time}

  @token "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]"

  defp decode(body), do: body |> Jason.decode!() |> MobilePushToken.decode_request()

  defp request(fields) do
    Map.merge(%{platform: "ios", provider: "expo", token: @token, device_label: nil}, fields)
  end

  defp validate(fields), do: fields |> request() |> MobilePushToken.validate()

  # Decoding -------------------------------------------------------------------------

  test "decodes a registration from the mobile app" do
    body =
      ~s({"platform":"android","token":"#{@token}","provider":"expo",) <>
        ~s("device_label":"Ana's Pixel","extra":true})

    assert decode(body) ===
             {:ok,
              %{platform: "android", provider: "expo", token: @token, device_label: "Ana's Pixel"}}
  end

  test "provider defaults to expo and device_label to nil" do
    expected = {:ok, %{platform: "ios", provider: "expo", token: @token, device_label: nil}}
    assert decode(~s({"platform":"ios","token":"#{@token}"})) === expected

    assert decode(~s({"platform":"ios","token":"#{@token}","provider":null,"device_label":null})) ===
             expected
  end

  test "decode errors name the field" do
    assert decode(~s({"token":"#{@token}"})) === {:error, {"Field", "Nothing", ["platform"]}}
    assert decode(~s({"platform":"ios"})) === {:error, {"Field", "Nothing", ["token"]}}

    assert decode(~s({"platform":1,"token":"#{@token}"})) ===
             {:error, {"String", "Int", ["platform"]}}

    assert decode(~s({"platform":"ios","token":null})) === {:error, {"String", "Nil", ["token"]}}

    assert decode(~s({"platform":"ios","token":"#{@token}","provider":false})) ===
             {:error, {"String", "Bool", ["provider"]}}

    assert decode(~s({"platform":"ios","token":"#{@token}","device_label":["x"]})) ===
             {:error, {"String", "List", ["device_label"]}}

    assert decode("[]") === {:error, {"Dict", "List", []}}
    assert decode(~s("#{@token}")) === {:error, {"Dict", "String", []}}

    # As the API reports them.
    assert Decode.describe(elem(decode(~s({"platform":"ios"})), 1)) ==
             "Missing required field: token"

    assert Decode.describe(elem(decode(~s({"platform":"ios","token":7})), 1)) ==
             "Invalid field token: expected string, got integer"
  end

  # Validation -----------------------------------------------------------------------

  test "validate accepts both Expo token forms on both platforms" do
    for platform <- ["ios", "android"],
        token <- [@token, "ExpoPushToken[abc-DEF_123]", "ExponentPushToken[x]"] do
      expected_platform = String.to_existing_atom(platform)

      assert validate(%{platform: platform, token: token}) ==
               {:ok,
                %{platform: expected_platform, provider: :expo, token: token, device_label: nil}}
    end
  end

  test "validate trims the token and the label" do
    assert validate(%{token: "  " <> @token <> "\n", device_label: "  Ana's iPhone \t"}) ==
             {:ok,
              %{platform: :ios, provider: :expo, token: @token, device_label: "Ana's iPhone"}}
  end

  test "validate checks the platform and provider" do
    for platform <- ["", "IOS", "Android", "web", " ios", "windows"] do
      assert validate(%{platform: platform}) ==
               {:error, "platform must be one of: ios, android"},
             platform
    end

    for provider <- ["", "fcm", "apns", "Expo", "onesignal"] do
      assert validate(%{provider: provider}) == {:error, "provider must be one of: expo"},
             provider
    end
  end

  test "validate rejects empty tokens" do
    for token <- ["", "   ", "\n\t"] do
      assert validate(%{token: token}) == {:error, "token must not be empty"}, inspect(token)
    end
  end

  test "validate limits the token to 512 characters" do
    prefix = "ExponentPushToken["
    longest = prefix <> String.duplicate("a", 512 - byte_size(prefix) - 1) <> "]"
    assert String.length(longest) == MobilePushToken.max_token_length()
    assert {:ok, %{token: ^longest}} = validate(%{token: longest})

    too_long = prefix <> String.duplicate("a", 512 - byte_size(prefix)) <> "]"
    assert validate(%{token: too_long}) == {:error, "token must be at most 512 characters"}
  end

  test "validate rejects whitespace and control characters inside the token" do
    for token <- [
          "ExponentPushToken[abc def]",
          "ExponentPushToken[abc\tdef]",
          "ExponentPushToken[abc\ndef]",
          "ExponentPushToken[abc\0def]",
          "ExponentPushToken[abc\u007Fdef]",
          "ExponentPushToken[abc\u0085def]",
          # No-break space, zero-width space, line separator, BOM.
          "ExponentPushToken[abc\u00A0def]",
          "ExponentPushToken[abc\u200Bdef]",
          "ExponentPushToken[abc\u2028def]",
          "ExponentPushToken[abc\uFEFFdef]"
        ] do
      assert validate(%{token: token}) ==
               {:error, "token must not contain whitespace or control characters"},
             inspect(token)
    end
  end

  test "validate requires the Expo token format" do
    for token <- [
          "ExponentPushToken[]",
          "ExpoPushToken[]",
          "ExponentPushToken[abc",
          "ExponentPushTokenabc]",
          "exponentpushtoken[abc]",
          "ExponentPushToken(abc)",
          "xExponentPushToken[abc]",
          "ExponentPushToken[abc]x",
          "OtherPushToken[abc]",
          # A raw FCM registration token or APNs device token.
          "dQw4w9WgXcQ:APA91bHun4MxP5egoKMwt2KZFBaFUH-1RYqx",
          String.duplicate("a1b2", 16)
        ] do
      assert validate(%{token: token}) ==
               {:error,
                "token must be an Expo push token: ExponentPushToken[...] or ExpoPushToken[...]"},
             token
    end
  end

  test "validate limits the device label, and a blank one is none" do
    for blank <- ["", "   ", "\n"] do
      assert {:ok, %{device_label: nil}} = validate(%{device_label: blank}), inspect(blank)
    end

    # Characters, not bytes.
    longest = String.duplicate("🐕", 120)
    assert {:ok, %{device_label: ^longest}} = validate(%{device_label: longest})

    assert validate(%{device_label: longest <> "x"}) ==
             {:error, "device_label must be at most 120 characters"}

    assert MobilePushToken.max_device_label_length() == 120
  end

  test "validate reports the first problem, in field order" do
    assert validate(%{platform: "web", provider: "fcm", token: ""}) ==
             {:error, "platform must be one of: ios, android"}

    assert validate(%{provider: "fcm", token: ""}) == {:error, "provider must be one of: expo"}

    assert validate(%{token: "", device_label: String.duplicate("x", 121)}) ==
             {:error, "token must not be empty"}
  end

  test "validate_token is what the delivery worker checks stored tokens with" do
    assert MobilePushToken.validate_token(@token, :expo) == {:ok, @token}

    assert MobilePushToken.validate_token("corrupt", :expo) ==
             {:error,
              "token must be an Expo push token: ExponentPushToken[...] or ExpoPushToken[...]"}
  end

  test "platform and provider strings round-trip" do
    for platform <- [:ios, :android] do
      assert MobilePushToken.platform_from_string(MobilePushToken.platform_to_string(platform)) ==
               {:ok, platform}
    end

    assert MobilePushToken.provider_from_string(MobilePushToken.provider_to_string(:expo)) ==
             {:ok, :expo}

    assert MobilePushToken.platform_from_string("web") == :error
    assert MobilePushToken.provider_from_string("fcm") == :error
  end

  # JSON -----------------------------------------------------------------------------

  test "to_json has no owner" do
    stored = %{
      id: "11111111-2222-4333-8444-555555555555",
      owner_id: "7c9e6679-7425-40de-944b-e07fc1f90ae7",
      platform: :android,
      provider: :expo,
      token: @token,
      device_label: nil,
      created_at: Time.from_unix_seconds(1_765_000_000),
      updated_at: Time.from_unix_seconds(1_765_000_060)
    }

    assert Jason.encode!(MobilePushToken.to_json(stored)) ==
             ~s({"id":"11111111-2222-4333-8444-555555555555","platform":"android",) <>
               ~s("provider":"expo","token":"#{@token}","device_label":null,) <>
               ~s("created_at":"2025-12-06T05:46:40Z","updated_at":"2025-12-06T05:47:40Z"})

    assert Jason.decode!(Jason.encode!(MobilePushToken.to_json(%{stored | platform: :ios})))[
             "platform"
           ] == "ios"

    assert %{"device_label" => "Ana's iPhone"} =
             Jason.decode!(
               Jason.encode!(MobilePushToken.to_json(%{stored | device_label: "Ana's iPhone"}))
             )
  end
end
