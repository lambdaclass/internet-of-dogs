defmodule InternetOfDogs.Domain.DeviceTest do
  @moduledoc """
  Ported from the original Gleam backend's tests.

  Every Gleam test is ported. `to_json key order` is extra: the Gleam suite
  only checks the device JSON through decoders, which ignore key order, so it
  pins the order of `device.to_json_fields` and `device.with_token_to_json`.
  Favorites and ring requests are newer than the Gleam backend.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Battery, Decode, Device, DeviceConfig, Sharing, Time, Uuid}

  # `json.parse(text, decoder)`.
  defp parse(text, decoder), do: text |> Jason.decode!() |> decoder.()

  # `decode.at(path, decoder)`.
  defp at(data, [key], decoder), do: Decode.field(data, key, decoder)
  defp at(data, [key | rest], decoder), do: Decode.field(data, key, &at(&1, rest, decoder))

  # `json.parse(text, decode.at(path, decoder))`.
  defp parse_at(text, path, decoder), do: text |> Jason.decode!() |> at(path, decoder)

  test "request decoder" do
    body =
      Jason.encode!(Jason.OrderedObject.new([{"name", "Luna"}, {"hardware_id", "collar-001"}]))

    assert parse(body, &Device.decode_request/1) ===
             {:ok,
              %{
                name: "Luna",
                hardware_id: "collar-001",
                map_visibility: nil,
                approximate_location: nil
              }}
  end

  test "request decoder requires fields" do
    assert parse(~s({"hardware_id": "collar-001"}), &Device.decode_request/1) ===
             {:error, {"Field", "Nothing", ["name"]}}

    assert {:error, _} = parse(~s({"name": 1, "hardware_id": "x"}), &Device.decode_request/1)
  end

  defp request(name, hardware_id) do
    %{name: name, hardware_id: hardware_id, map_visibility: nil, approximate_location: nil}
  end

  # T6: a device registered without sharing settings appears on the
  # community map only while reported lost (opt-in sharing).
  test "validate trims fields and defaults to lost only" do
    assert Device.validate(request("  Luna ", " c-1 ")) ===
             {:ok,
              %{
                name: "Luna",
                hardware_id: "c-1",
                map_visibility: :lost_only,
                approximate_location: true
              }}
  end

  test "validate rejects blank fields" do
    assert Device.validate(request("   ", "c-1")) === {:error, "name must not be empty"}
    assert Device.validate(request("Luna", "")) === {:error, "hardware_id must not be empty"}
  end

  test "request decoder accepts sharing settings" do
    body =
      ~s({"name":"Luna","hardware_id":"c-1","map_visibility":"lost_only","approximate_location":false})

    assert {:ok, parsed} = parse(body, &Device.decode_request/1)
    assert parsed.map_visibility === "lost_only"
    assert parsed.approximate_location === false

    assert Device.validate(parsed) ===
             {:ok,
              %{
                name: "Luna",
                hardware_id: "c-1",
                map_visibility: :lost_only,
                approximate_location: false
              }}
  end

  test "request decoder rejects bad sharing settings" do
    # null and wrong types fail decoding; unknown visibilities fail validation.
    assert {:error, _} =
             parse(
               ~s({"name":"L","hardware_id":"c","map_visibility":null}),
               &Device.decode_request/1
             )

    assert {:error, _} =
             parse(
               ~s({"name":"L","hardware_id":"c","approximate_location":"yes"}),
               &Device.decode_request/1
             )

    assert Device.validate(%{request("Luna", "c-1") | map_visibility: "public"}) ===
             {:error, "map_visibility must be one of: community, private, lost_only"}
  end

  defp sample_device do
    assert {:ok, id} = Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
    # `timestamp.from_unix_seconds_and_nanoseconds(1_767_225_600, 123_456_000)`.
    created_at = Time.from_unix_seconds(1_767_225_600) + 123_456_000

    %{
      id: id,
      name: "Luna",
      hardware_id: "collar-001",
      created_at: created_at,
      has_token: true,
      battery_tier: :low,
      config: %{DeviceConfig.default(id) | tracking_mode: :live, config_version: 3},
      owner_id: id,
      map_visibility: :lost_only,
      approximate_location: false,
      is_lost: true,
      lost_since: Time.from_unix_seconds(1_767_225_700),
      lost_expires_at: Time.from_unix_seconds(1_767_312_100),
      is_favorite: true,
      ring_requested_at: Time.from_unix_seconds(1_767_225_800)
    }
  end

  # `uuid.decoder()`.
  defp decode_uuid(value) do
    with {:ok, raw} <- Decode.string(value) do
      case Uuid.parse(raw) do
        {:ok, uuid} -> {:ok, uuid}
        :error -> {:error, {"Uuid", "String", []}}
      end
    end
  end

  # `sharing.visibility_decoder()`.
  defp decode_visibility(value) do
    with {:ok, raw} <- Decode.string(value) do
      case Sharing.visibility_from_string(raw) do
        {:ok, visibility} -> {:ok, visibility}
        {:error, _} -> {:error, {"MapVisibility", "String", []}}
      end
    end
  end

  # `option.map`.
  defp option_map(nil, _fun), do: nil
  defp option_map(value, fun), do: fun.(value)

  # The decoder the Gleam test builds to read a device back from its JSON.
  defp decode_device(data, original) do
    with {:ok, id} <- Decode.field(data, "id", &decode_uuid/1),
         {:ok, name} <- Decode.field(data, "name", &Decode.string/1),
         {:ok, hardware_id} <- Decode.field(data, "hardware_id", &Decode.string/1),
         {:ok, created_at} <- Decode.field(data, "created_at", &Decode.string/1),
         {:ok, has_token} <- Decode.field(data, "has_token", &Decode.bool/1),
         {:ok, battery_tier} <- Decode.field(data, "battery_tier", &Decode.string/1),
         {:ok, config} <- Decode.field(data, "config", &DeviceConfig.decode/1),
         {:ok, map_visibility} <- Decode.field(data, "map_visibility", &decode_visibility/1),
         {:ok, approximate_location} <-
           Decode.field(data, "approximate_location", &Decode.bool/1),
         {:ok, is_lost} <- Decode.field(data, "is_lost", &Decode.bool/1),
         {:ok, lost_since} <-
           Decode.field(data, "lost_since", Decode.optional(&Decode.string/1)),
         {:ok, lost_expires_at} <-
           Decode.field(data, "lost_expires_at", Decode.optional(&Decode.string/1)),
         {:ok, is_favorite} <- Decode.field(data, "is_favorite", &Decode.bool/1),
         {:ok, ring_requested_at} <-
           Decode.field(data, "ring_requested_at", Decode.optional(&Decode.string/1)) do
      parse = fn raw ->
        assert {:ok, parsed} = Time.parse_rfc3339(raw)
        parsed
      end

      assert {:ok, created_at} = Time.parse_rfc3339(created_at)
      assert {:ok, battery_tier} = Battery.tier_from_string(battery_tier)

      {:ok,
       %{
         id: id,
         name: name,
         hardware_id: hardware_id,
         created_at: created_at,
         has_token: has_token,
         battery_tier: battery_tier,
         config: config,
         # The owner id is not part of the device JSON.
         owner_id: original.owner_id,
         map_visibility: map_visibility,
         approximate_location: approximate_location,
         is_lost: is_lost,
         lost_since: option_map(lost_since, parse),
         lost_expires_at: option_map(lost_expires_at, parse),
         is_favorite: is_favorite,
         ring_requested_at: option_map(ring_requested_at, parse)
       }}
    end
  end

  test "to_json round trip" do
    original = sample_device()

    encoded = Jason.encode!(Device.to_json(original))
    assert parse(encoded, &decode_device(&1, original)) === {:ok, original}

    assert parse_at(encoded, ["created_at"], &Decode.string/1) ===
             {:ok, "2026-01-01T00:00:00.123456Z"}

    assert parse_at(encoded, ["config", "device_id"], &Decode.string/1) ===
             {:ok, "0f8fad5b-d9cb-469f-a165-70867728950e"}

    assert parse_at(encoded, ["lost_expires_at"], &Decode.string/1) ===
             {:ok, "2026-01-02T00:01:40Z"}

    found = %{original | is_lost: false, lost_since: nil, lost_expires_at: nil}
    encoded = Jason.encode!(Device.to_json(found))
    assert parse_at(encoded, ["is_lost"], &Decode.bool/1) === {:ok, false}

    assert parse_at(encoded, ["lost_since"], Decode.optional(&Decode.string/1)) ===
             {:ok, nil}

    never_rung = %{original | is_favorite: false, ring_requested_at: nil}
    encoded = Jason.encode!(Device.to_json(never_rung))
    assert parse(encoded, &decode_device(&1, original)) === {:ok, never_rung}
    assert %{"is_favorite" => false, "ring_requested_at" => nil} = Jason.decode!(encoded)
  end

  test "lost request" do
    parse_lost = fn body ->
      assert {:ok, request} = parse(body, &Device.decode_lost_request/1)
      Device.validate_lost_request(request)
    end

    # Empty object: the default 24 h.
    assert parse_lost.("{}") === {:ok, 24}
    assert Device.validate_lost_request(Device.empty_lost_request()) === {:ok, 24}
    assert parse_lost.(~s({"ttl_hours": 1})) === {:ok, 1}
    assert parse_lost.(~s({"ttl_hours": 168})) === {:ok, 168}
    assert parse_lost.(~s({"ttl_hours": 0})) === {:error, "ttl_hours must be between 1 and 168"}

    assert parse_lost.(~s({"ttl_hours": 169})) ===
             {:error, "ttl_hours must be between 1 and 168"}

    assert parse_lost.(~s({"ttl_hours": 2, "exact": true})) ===
             {:error, "Unknown field: exact (allowed: ttl_hours)"}

    # Present fields must be integers.
    assert {:error, _} = parse(~s({"ttl_hours": "24"}), &Device.decode_lost_request/1)
    assert {:error, _} = parse(~s({"ttl_hours": null}), &Device.decode_lost_request/1)
    assert {:error, _} = parse("[]", &Device.decode_lost_request/1)
  end

  test "to_json never carries a token" do
    encoded = Jason.encode!(Device.to_json(sample_device()))
    refute String.contains?(encoded, "device_token")
    refute String.contains?(encoded, "token_hash")
    refute String.contains?(encoded, "ptk_")
  end

  test "with_token_to_json adds the token" do
    original = sample_device()
    encoded = Jason.encode!(Device.with_token_to_json(original, "ptk_secret"))
    assert parse_at(encoded, ["device_token"], &Decode.string/1) === {:ok, "ptk_secret"}
    # Every public device field is still there, with the same values.
    without_token =
      with {:ok, fields} <- Jason.decode(encoded), do: {:ok, Map.delete(fields, "device_token")}

    assert without_token === Jason.decode(Jason.encode!(Device.to_json(original)))
  end

  # Not in the Gleam suite: the key order of `device.to_json_fields`, with the
  # token first in `device.with_token_to_json`.
  test "to_json key order" do
    fields =
      ~s("id":"0f8fad5b-d9cb-469f-a165-70867728950e","name":"Luna","hardware_id":"collar-001",) <>
        ~s("created_at":"2026-01-01T00:00:00.123456Z","has_token":true,"battery_tier":"low",) <>
        ~s("config":{"device_id":"0f8fad5b-d9cb-469f-a165-70867728950e","config_version":3,) <>
        ~s("tracking_mode":"live","normal_interval_s":300,"live_interval_s":30,) <>
        ~s("eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,) <>
        ~s("gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8},) <>
        ~s("map_visibility":"lost_only","approximate_location":false,"is_lost":true,) <>
        ~s("lost_since":"2026-01-01T00:01:40Z","lost_expires_at":"2026-01-02T00:01:40Z",) <>
        ~s("is_favorite":true,"ring_requested_at":"2026-01-01T00:03:20Z")

    assert Jason.encode!(Device.to_json(sample_device())) === "{" <> fields <> "}"

    assert Jason.encode!(Device.with_token_to_json(sample_device(), "ptk_secret")) ===
             ~s({"device_token":"ptk_secret",) <> fields <> "}"

    assert Enum.map(Device.to_json_fields(sample_device()), &elem(&1, 0)) === [
             "id",
             "name",
             "hardware_id",
             "created_at",
             "has_token",
             "battery_tier",
             "config",
             "map_visibility",
             "approximate_location",
             "is_lost",
             "lost_since",
             "lost_expires_at",
             "is_favorite",
             "ring_requested_at"
           ]
  end

  # Favorites -------------------------------------------------------------------

  test "favorite patch" do
    parse_favorite = fn body ->
      assert {:ok, patch} = parse(body, &Device.decode_favorite_patch/1)
      Device.validate_favorite_patch(patch)
    end

    assert parse(~s({"is_favorite": true}), &Device.decode_favorite_patch/1) ===
             {:ok, %{fields: ["is_favorite"], is_favorite: true}}

    assert parse_favorite.(~s({"is_favorite": true})) === {:ok, true}
    assert parse_favorite.(~s({"is_favorite": false})) === {:ok, false}

    # Unknown keys are rejected, whatever their position in the object.
    for body <- [
          ~s({"is_favorite": true, "colour": "red"}),
          ~s({"colour": "red", "is_favorite": false})
        ] do
      assert parse_favorite.(body) === {:error, "Unknown field: colour (allowed: is_favorite)"}
    end
  end

  test "favorite patch requires a boolean" do
    for {body, message} <- [
          {"{}", "Missing required field: is_favorite"},
          {~s({"favorite": true}), "Missing required field: is_favorite"},
          {~s({"is_favorite": null}), "Invalid field is_favorite: expected boolean, got null"},
          {~s({"is_favorite": "true"}),
           "Invalid field is_favorite: expected boolean, got string"},
          {~s({"is_favorite": 1}), "Invalid field is_favorite: expected boolean, got integer"},
          {"[]", "Request body must be a JSON object"},
          {"true", "Request body must be a JSON object"}
        ] do
      assert {:error, error} = parse(body, &Device.decode_favorite_patch/1), body
      assert Decode.describe(error) === message, body
    end
  end

  # Ring requests ---------------------------------------------------------------

  @millisecond 1_000_000

  # `ring_retry_after_seconds/2`, `milliseconds` after the last ring request.
  defp ring_after(milliseconds) do
    rung_at = Time.from_unix_seconds(1_767_225_800)
    Device.ring_retry_after_seconds(rung_at, rung_at + milliseconds * @millisecond)
  end

  test "a device that never rang may ring" do
    assert Device.ring_cooldown_seconds() === 15
    assert Device.ring_retry_after_seconds(nil, Time.now()) === :ok
  end

  test "ring cooldown" do
    for {milliseconds, expected} <- [
          {0, {:cooldown, 15}},
          {1, {:cooldown, 15}},
          {999, {:cooldown, 15}},
          {1_000, {:cooldown, 14}},
          {1_001, {:cooldown, 14}},
          {14_000, {:cooldown, 1}},
          {14_100, {:cooldown, 1}},
          {14_999, {:cooldown, 1}},
          {15_000, :ok},
          {15_001, :ok},
          {3_600_000, :ok}
        ] do
      assert ring_after(milliseconds) === expected, "#{milliseconds} ms"
    end

    # To the nanosecond.
    rung_at = Time.from_unix_seconds(1_767_225_800)
    ready_at = rung_at + 15_000 * @millisecond
    assert Device.ring_retry_after_seconds(rung_at, ready_at - 1) === {:cooldown, 1}
    assert Device.ring_retry_after_seconds(rung_at, ready_at) === :ok
  end

  test "waiting retry_after seconds is always enough, and never a second too long" do
    for milliseconds <- 0..14_999//7 do
      assert {:cooldown, seconds} = ring_after(milliseconds)
      assert seconds in 1..15
      assert ring_after(milliseconds + seconds * 1_000) === :ok
      assert {:cooldown, _} = ring_after(milliseconds + (seconds - 1) * 1_000)
    end
  end

  test "ring cooldown with a request ahead of the clock" do
    # Up to one cooldown ahead (a concurrent request that won the row lock, or
    # another server's clock): the full cooldown, never more than 15 s.
    for milliseconds <- [-1, -500, -14_100, -15_000] do
      assert ring_after(milliseconds) === {:cooldown, 15}, "#{milliseconds} ms"
    end

    # Further ahead the clock was set back: never blocks the owner.
    for milliseconds <- [-15_001, -60_000, -86_400_000] do
      assert ring_after(milliseconds) === :ok, "#{milliseconds} ms"
    end
  end
end
