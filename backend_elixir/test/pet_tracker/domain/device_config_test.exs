defmodule PetTracker.Domain.DeviceConfigTest do
  @moduledoc "A port of the Gleam backend's `test/pet_tracker/domain/device_config_test.gleam`."

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{DeviceConfig, Uuid}

  defp device_id do
    assert {:ok, id} = Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
    id
  end

  defp defaults, do: DeviceConfig.default(device_id())

  # `ConfigPatch(..)` with every field `None`.
  defp empty_patch do
    %{
      tracking_mode: nil,
      normal_interval_s: nil,
      live_interval_s: nil,
      eco_interval_s: nil,
      stationary_max_interval_s: nil,
      stationary_radius_m: nil,
      gnss_timeout_warm_s: nil,
      gnss_timeout_cold_s: nil,
      max_batches_per_wake: nil
    }
  end

  # `json.parse(text, decoder)`.
  defp parse(text, decoder), do: text |> Jason.decode!() |> decoder.()

  # Defaults --------------------------------------------------------------------

  test "default matches firmware and is valid" do
    # tracker-core DeviceConfig::DEFAULT, except that the backend starts at
    # version 1 so the first piggybacked config is newer than the firmware's 0.
    assert defaults() ==
             %DeviceConfig{
               device_id: device_id(),
               config_version: 1,
               tracking_mode: :normal,
               normal_interval_s: 300,
               live_interval_s: 30,
               eco_interval_s: 900,
               stationary_max_interval_s: 1800,
               stationary_radius_m: 25,
               gnss_timeout_warm_s: 45,
               gnss_timeout_cold_s: 90,
               max_batches_per_wake: 8
             }

    assert DeviceConfig.validate(defaults()) == {:ok, defaults()}
  end

  test "bounds match firmware" do
    assert DeviceConfig.bounds(:normal_interval_s) == {60, 3600}
    assert DeviceConfig.bounds(:live_interval_s) == {15, 300}
    assert DeviceConfig.bounds(:eco_interval_s) == {300, 7200}
    assert DeviceConfig.bounds(:stationary_max_interval_s) == {60, 7200}
    assert DeviceConfig.bounds(:stationary_radius_m) == {5, 500}
    assert DeviceConfig.bounds(:gnss_timeout_warm_s) == {10, 300}
    assert DeviceConfig.bounds(:gnss_timeout_cold_s) == {10, 300}
    assert DeviceConfig.bounds(:max_batches_per_wake) == {1, 32}
  end

  # Static bounds -----------------------------------------------------------------

  # Each field with a setter on a base config in which the field's whole
  # static range also satisfies the cross-field rules.
  defp bounded_fields do
    base = defaults()

    [
      {"normal_interval_s", DeviceConfig.bounds(:normal_interval_s),
       fn value ->
         %{
           base
           | live_interval_s: 15,
             eco_interval_s: 7200,
             stationary_max_interval_s: 7200,
             normal_interval_s: value
         }
       end},
      {"live_interval_s", DeviceConfig.bounds(:live_interval_s),
       fn value -> %{base | live_interval_s: value} end},
      {"eco_interval_s", DeviceConfig.bounds(:eco_interval_s),
       fn value -> %{base | eco_interval_s: value} end},
      {"stationary_max_interval_s", DeviceConfig.bounds(:stationary_max_interval_s),
       fn value ->
         %{base | live_interval_s: 15, normal_interval_s: 60, stationary_max_interval_s: value}
       end},
      {"stationary_radius_m", DeviceConfig.bounds(:stationary_radius_m),
       fn value -> %{base | stationary_radius_m: value} end},
      {"gnss_timeout_warm_s", DeviceConfig.bounds(:gnss_timeout_warm_s),
       fn value -> %{base | gnss_timeout_cold_s: 300, gnss_timeout_warm_s: value} end},
      {"gnss_timeout_cold_s", DeviceConfig.bounds(:gnss_timeout_cold_s),
       fn value -> %{base | gnss_timeout_warm_s: 10, gnss_timeout_cold_s: value} end},
      {"max_batches_per_wake", DeviceConfig.bounds(:max_batches_per_wake),
       fn value -> %{base | max_batches_per_wake: value} end}
    ]
  end

  test "static bounds are inclusive" do
    Enum.each(bounded_fields(), fn {_field, {min, max}, set} ->
      assert DeviceConfig.validate(set.(min)) == {:ok, set.(min)}
      assert DeviceConfig.validate(set.(max)) == {:ok, set.(max)}
    end)
  end

  test "static bounds reject out of range" do
    Enum.each(bounded_fields(), fn {field, {min, max}, set} ->
      message =
        field <>
          " must be between " <> Integer.to_string(min) <> " and " <> Integer.to_string(max)

      assert DeviceConfig.validate(set.(min - 1)) == {:error, message}
      assert DeviceConfig.validate(set.(max + 1)) == {:error, message}
    end)
  end

  # Cross-field rules -------------------------------------------------------------

  test "live must not exceed normal" do
    assert DeviceConfig.validate(%{defaults() | live_interval_s: 120, normal_interval_s: 90}) ==
             {:error,
              "live_interval_s must be less than or equal to normal_interval_s (120 > 90)"}
  end

  test "normal must not exceed eco" do
    assert DeviceConfig.validate(%{defaults() | normal_interval_s: 1200, eco_interval_s: 600}) ==
             {:error,
              "normal_interval_s must be less than or equal to eco_interval_s (1200 > 600)"}
  end

  test "normal must not exceed stationary max" do
    assert DeviceConfig.validate(%{defaults() | stationary_max_interval_s: 299}) ==
             {:error,
              "normal_interval_s must be less than or equal to stationary_max_interval_s (300 > 299)"}
  end

  test "warm timeout must not exceed cold" do
    assert DeviceConfig.validate(%{
             defaults()
             | gnss_timeout_warm_s: 120,
               gnss_timeout_cold_s: 60
           }) ==
             {:error,
              "gnss_timeout_warm_s must be less than or equal to gnss_timeout_cold_s (120 > 60)"}
  end

  test "equal values are allowed everywhere" do
    config = %{
      defaults()
      | live_interval_s: 300,
        normal_interval_s: 300,
        eco_interval_s: 300,
        stationary_max_interval_s: 300,
        gnss_timeout_warm_s: 90,
        gnss_timeout_cold_s: 90
    }

    assert DeviceConfig.validate(config) == {:ok, config}
  end

  # A hand-written port of `DeviceConfig::validate` from
  # `firmware/crates/tracker-core/src/config.rs`, which folds the cross-field
  # rules into each field's lower bound.
  #
  # This port and the grid below are an auxiliary check only: they cannot see
  # a change on the Rust side. The authoritative cross-language parity check
  # is `protocol/vectors/device_config.json`, which both
  # `test/pet_tracker/protocol_vectors_test.gleam` and the firmware's
  # `cargo test` read.
  defp firmware_accepts(config) do
    check = fn value, min, max -> value >= min and value <= max end

    check.(config.live_interval_s, 15, 300) and
      check.(config.normal_interval_s, max(60, config.live_interval_s), 3600) and
      check.(config.eco_interval_s, max(300, config.normal_interval_s), 7200) and
      check.(config.stationary_max_interval_s, max(60, config.normal_interval_s), 7200) and
      check.(config.stationary_radius_m, 5, 500) and
      check.(config.gnss_timeout_warm_s, 10, 300) and
      check.(config.gnss_timeout_cold_s, max(10, config.gnss_timeout_warm_s), 300) and
      check.(config.max_batches_per_wake, 1, 32)
  end

  test "accepts exactly what the firmware accepts" do
    # 45,360 configurations: every static bound +/- 1, plus values on both
    # sides of each other. Auxiliary to the shared protocol vectors (see
    # `firmware_accepts`).
    lives = [14, 15, 90, 120, 300, 301]
    normals = [59, 60, 90, 120, 300, 3600, 3601]
    ecos = [299, 300, 1200, 7200, 7201]
    stationaries = [59, 60, 299, 300, 1200, 7201]
    timeouts = [9, 10, 60, 120, 300, 301]
    base = defaults()

    configs =
      for live <- lives,
          normal <- normals,
          eco <- ecos,
          stationary <- stationaries,
          warm <- timeouts,
          cold <- timeouts do
        %{
          base
          | live_interval_s: live,
            normal_interval_s: normal,
            eco_interval_s: eco,
            stationary_max_interval_s: stationary,
            gnss_timeout_warm_s: warm,
            gnss_timeout_cold_s: cold
        }
      end

    mismatches =
      Enum.filter(configs, fn config ->
        match?({:ok, _}, DeviceConfig.validate(config)) != firmware_accepts(config)
      end)

    assert mismatches == []
    # The grid exercises both outcomes.
    assert Enum.any?(configs, &firmware_accepts/1)
    refute Enum.all?(configs, &firmware_accepts/1)
  end

  # Patches -----------------------------------------------------------------------

  test "patch decoder partial" do
    assert parse(
             ~s({"tracking_mode": "live", "live_interval_s": 20}),
             &DeviceConfig.decode_patch/1
           ) ==
             {:ok,
              %{
                fields: ["live_interval_s", "tracking_mode"],
                tracking_mode: "live",
                normal_interval_s: nil,
                live_interval_s: 20,
                eco_interval_s: nil,
                stationary_max_interval_s: nil,
                stationary_radius_m: nil,
                gnss_timeout_warm_s: nil,
                gnss_timeout_cold_s: nil,
                max_batches_per_wake: nil
              }}
  end

  test "patch decoder rejects wrong types" do
    assert parse(~s({"normal_interval_s": "300"}), &DeviceConfig.decode_patch/1) ==
             {:error, {"Int", "String", ["normal_interval_s"]}}

    assert parse(~s({"max_batches_per_wake": 4.5}), &DeviceConfig.decode_patch/1) ==
             {:error, {"Int", "Float", ["max_batches_per_wake"]}}

    assert parse(~s({"tracking_mode": 1}), &DeviceConfig.decode_patch/1) ==
             {:error, {"String", "Int", ["tracking_mode"]}}
  end

  test "patch decoder rejects null" do
    assert {:error, {_expected, "Nil", ["live_interval_s"]}} =
             parse(~s({"live_interval_s": null}), &DeviceConfig.decode_patch/1)
  end

  test "patch decoder requires an object" do
    assert {:error, {_expected, _found, []}} = parse("[1, 2]", &DeviceConfig.decode_patch/1)
  end

  defp parse_patch(body) do
    assert {:ok, request} = parse(body, &DeviceConfig.decode_patch/1)
    DeviceConfig.validate_patch(request)
  end

  test "validate patch parses tracking mode" do
    assert parse_patch(~s({"tracking_mode": "eco"})) ==
             {:ok, %{empty_patch() | tracking_mode: :eco}}

    assert parse_patch(~s({"tracking_mode": "LIVE"})) ==
             {:error, "tracking_mode must be one of: normal, live, eco"}

    assert parse_patch(~s({"tracking_mode": ""})) ==
             {:error, "tracking_mode must be one of: normal, live, eco"}
  end

  test "validate patch rejects unknown fields" do
    assert parse_patch(~s({"tracking_mode": "live", "interval": 5})) ==
             {:error,
              "Unknown field: interval (allowed: tracking_mode, normal_interval_s, live_interval_s, eco_interval_s, stationary_max_interval_s, stationary_radius_m, gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake)"}
  end

  test "validate patch requires an editable field" do
    expected =
      {:error,
       "Request body must include at least one of: tracking_mode, normal_interval_s, live_interval_s, eco_interval_s, stationary_max_interval_s, stationary_radius_m, gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake"}

    assert parse_patch("{}") == expected
    # Read-only fields alone change nothing.
    assert parse_patch(~s({"config_version": 7})) == expected
  end

  test "validate patch ignores read only fields" do
    # A client may send back the whole configuration it fetched.
    body =
      Jason.encode!(
        DeviceConfig.to_json(%{defaults() | tracking_mode: :live, config_version: 42})
      )

    assert {:ok, patch} = parse_patch(body)
    assert patch.tracking_mode == :live
    assert patch.normal_interval_s == 300
    assert {:ok, merged} = DeviceConfig.apply_patch(defaults(), patch)
    # The version in the body is ignored: the database bumps it.
    assert merged.config_version == 1
    assert merged.tracking_mode == :live
  end

  test "apply patch merges onto current" do
    current = %{defaults() | config_version: 5, normal_interval_s: 600}

    assert {:ok, merged} =
             DeviceConfig.apply_patch(current, %{empty_patch() | tracking_mode: :live})

    assert merged == %{current | tracking_mode: :live}

    assert {:ok, merged} =
             DeviceConfig.apply_patch(current, %{
               empty_patch()
               | live_interval_s: 60,
                 max_batches_per_wake: 32
             })

    assert merged == %{current | live_interval_s: 60, max_batches_per_wake: 32}
  end

  test "apply patch validates the merged result" do
    # Valid on its own, but not against the stored normal interval (300).
    assert DeviceConfig.apply_patch(defaults(), %{empty_patch() | stationary_max_interval_s: 200}) ==
             {:error,
              "normal_interval_s must be less than or equal to stationary_max_interval_s (300 > 200)"}

    assert DeviceConfig.apply_patch(defaults(), %{
             empty_patch()
             | live_interval_s: 300,
               normal_interval_s: 120
           }) ==
             {:error,
              "live_interval_s must be less than or equal to normal_interval_s (300 > 120)"}

    assert DeviceConfig.apply_patch(defaults(), %{empty_patch() | eco_interval_s: 200}) ==
             {:error, "eco_interval_s must be between 300 and 7200"}

    # Moving both ends of a rule together is fine.
    assert {:ok, _} =
             DeviceConfig.apply_patch(defaults(), %{
               empty_patch()
               | live_interval_s: 300,
                 normal_interval_s: 300
             })
  end

  # JSON --------------------------------------------------------------------------

  test "to_json shape" do
    assert Jason.encode!(DeviceConfig.to_json(defaults())) ==
             ~s({"device_id":"0f8fad5b-d9cb-469f-a165-70867728950e","config_version":1,"tracking_mode":"normal","normal_interval_s":300,"live_interval_s":30,"eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,"gnss_timeout_warm_s":45,"gnss_timeout_cold_s":90,"max_batches_per_wake":8})
  end

  test "json round trip" do
    Enum.each([:normal, :live, :eco], fn mode ->
      config = %{defaults() | tracking_mode: mode, config_version: 9, stationary_radius_m: 50}

      assert parse(Jason.encode!(DeviceConfig.to_json(config)), &DeviceConfig.decode/1) ==
               {:ok, config}
    end)
  end

  test "mode strings" do
    assert Enum.map([:normal, :live, :eco], &DeviceConfig.mode_to_string/1) ==
             ["normal", "live", "eco"]

    assert DeviceConfig.mode_from_string("live") == {:ok, :live}
    assert {:error, _} = DeviceConfig.mode_from_string("lost")
    assert {:error, _} = parse(~s("lost"), &DeviceConfig.decode_mode/1)
  end
end
