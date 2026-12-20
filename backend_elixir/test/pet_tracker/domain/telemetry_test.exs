defmodule PetTracker.Domain.TelemetryTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/telemetry_test.gleam`.

  `json.parse(body, telemetry.request_decoder())` becomes
  `Jason.decode!(body) |> Telemetry.decode_request()`. Decoded and validated
  values are compared with `===` so a float field that decoded as an integer
  (which Gleam's `Float` type rules out) fails the test.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Telemetry, Time, Uuid}

  @device_id "0f8fad5b-d9cb-469f-a165-70867728950e"

  @nanos_per_second 1_000_000_000

  defp now, do: Time.from_unix_seconds(1_767_225_600)

  defp seconds(count), do: count * @nanos_per_second

  defp minimal_request do
    %{
      device_id: @device_id,
      recorded_at: nil,
      latitude: -34.6037,
      longitude: -58.3816,
      altitude_m: nil,
      accuracy_m: nil,
      speed_mps: nil,
      battery_pct: nil,
      signal_rssi: nil
    }
  end

  defp parse(body), do: body |> Jason.decode!() |> Telemetry.decode_request()

  test "request decoder minimal" do
    body =
      "{\"device_id\": \"" <>
        @device_id <> "\", \"latitude\": -34.6037, \"longitude\": -58.3816}"

    assert parse(body) === {:ok, minimal_request()}
  end

  test "request decoder full" do
    body =
      Jason.OrderedObject.new([
        {"device_id", @device_id},
        {"recorded_at", "2026-01-01T00:00:00Z"},
        {"latitude", -34.6037},
        {"longitude", -58},
        {"altitude_m", 25.5},
        {"accuracy_m", 5},
        {"speed_mps", 1.2},
        {"battery_pct", 87},
        {"signal_rssi", -71}
      ])
      |> Jason.encode!()

    assert parse(body) ===
             {:ok,
              %{
                device_id: @device_id,
                recorded_at: "2026-01-01T00:00:00Z",
                latitude: -34.6037,
                longitude: -58.0,
                altitude_m: 25.5,
                accuracy_m: 5.0,
                speed_mps: 1.2,
                battery_pct: 87,
                signal_rssi: -71
              }}
  end

  test "request decoder treats null as absent" do
    body =
      "{\"device_id\": \"" <>
        @device_id <>
        "\", \"latitude\": -34.6037, \"longitude\": -58.3816, \"battery_pct\": null, \"recorded_at\": null}"

    assert parse(body) === {:ok, minimal_request()}
  end

  test "request decoder rejects fractional battery" do
    body =
      "{\"device_id\": \"" <>
        @device_id <> "\", \"latitude\": 0, \"longitude\": 0, \"battery_pct\": 50.5}"

    assert {:error, {_expected, _found, ["battery_pct"]}} = parse(body)
  end

  test "validate minimal" do
    assert {:ok, id} = Uuid.parse(@device_id)

    assert Telemetry.validate(minimal_request(), now()) ===
             {:ok,
              %{
                device_id: id,
                recorded_at: nil,
                latitude: -34.6037,
                longitude: -58.3816,
                altitude_m: nil,
                accuracy_m: nil,
                speed_mps: nil,
                battery_pct: nil,
                signal_rssi: nil
              }}
  end

  test "validate rejects invalid device id" do
    assert Telemetry.validate(%{minimal_request() | device_id: "collar-001"}, now()) ==
             {:error, "device_id must be a valid UUID"}
  end

  test "validate rejects out of range coordinates" do
    assert {:error, "latitude must be between -90.0 and 90.0"} =
             Telemetry.validate(%{minimal_request() | latitude: 95.0}, now())

    assert {:error, "longitude must be between -180.0 and 180.0"} =
             Telemetry.validate(%{minimal_request() | longitude: -200.0}, now())
  end

  test "validate rejects negative accuracy and speed" do
    assert {:error, "accuracy_m must be greater than or equal to 0"} =
             Telemetry.validate(%{minimal_request() | accuracy_m: -1.0}, now())

    assert {:error, "speed_mps must be greater than or equal to 0"} =
             Telemetry.validate(%{minimal_request() | speed_mps: -0.5}, now())
  end

  test "validate battery bounds" do
    assert {:ok, _} = Telemetry.validate(%{minimal_request() | battery_pct: 0}, now())
    assert {:ok, _} = Telemetry.validate(%{minimal_request() | battery_pct: 100}, now())

    assert {:error, "battery_pct must be between 0 and 100"} =
             Telemetry.validate(%{minimal_request() | battery_pct: 101}, now())

    assert {:error, "battery_pct must be between 0 and 100"} =
             Telemetry.validate(%{minimal_request() | battery_pct: -1}, now())
  end

  test "validate signal rssi fits smallint" do
    assert {:ok, _} = Telemetry.validate(%{minimal_request() | signal_rssi: -120}, now())
    assert {:error, _} = Telemetry.validate(%{minimal_request() | signal_rssi: 40_000}, now())
  end

  # Not in the Gleam suite: the `SMALLINT` bounds are inclusive and the message
  # renders them with `int.to_string`.
  test "parity: signal rssi smallint bounds and message" do
    assert {:ok, %{signal_rssi: -32_768}} =
             Telemetry.validate(%{minimal_request() | signal_rssi: -32_768}, now())

    assert {:ok, %{signal_rssi: 32_767}} =
             Telemetry.validate(%{minimal_request() | signal_rssi: 32_767}, now())

    for value <- [-32_769, 32_768, 40_000] do
      assert Telemetry.validate(%{minimal_request() | signal_rssi: value}, now()) ==
               {:error, "signal_rssi must be between -32768 and 32767"}
    end
  end

  # Not in the Gleam suite: with several problems, the first check in the
  # Gleam `validate` order (device_id, latitude, longitude, recorded_at,
  # accuracy_m, speed_mps, battery_pct, signal_rssi) is reported.
  test "parity: validate reports the first failing check" do
    everything_wrong = %{
      minimal_request()
      | device_id: "collar-001",
        latitude: 95.0,
        longitude: -200.0,
        recorded_at: "yesterday",
        accuracy_m: -1.0,
        speed_mps: -1.0,
        battery_pct: 101,
        signal_rssi: 40_000
    }

    expected = [
      {:device_id, "device_id must be a valid UUID"},
      {:latitude, "latitude must be between -90.0 and 90.0"},
      {:longitude, "longitude must be between -180.0 and 180.0"},
      {:recorded_at,
       "recorded_at must be an RFC 3339 timestamp with timezone, e.g. 2026-01-01T12:00:00Z"},
      {:accuracy_m, "accuracy_m must be greater than or equal to 0"},
      {:speed_mps, "speed_mps must be greater than or equal to 0"},
      {:battery_pct, "battery_pct must be between 0 and 100"},
      {:signal_rssi, "signal_rssi must be between -32768 and 32767"}
    ]

    fixed =
      Enum.reduce(expected, everything_wrong, fn {key, message}, request ->
        assert Telemetry.validate(request, now()) == {:error, message}
        Map.put(request, key, Map.fetch!(minimal_request(), key))
      end)

    assert {:ok, _} = Telemetry.validate(fixed, now())

    # `altitude_m` is passed through unvalidated.
    assert {:ok, %{altitude_m: -500.0}} =
             Telemetry.validate(%{minimal_request() | altitude_m: -500.0}, now())
  end

  test "validate recorded at" do
    assert {:ok, %{recorded_at: recorded_at}} =
             Telemetry.validate(
               %{minimal_request() | recorded_at: "2025-12-31T21:00:00-03:00"},
               now()
             )

    assert recorded_at == now()

    assert {:error, _} =
             Telemetry.validate(%{minimal_request() | recorded_at: "2026-01-01"}, now())
  end

  test "validate rejects future recorded at" do
    within_skew = Time.add_minutes(now(), Telemetry.max_clock_skew_minutes())
    beyond_skew = within_skew + seconds(1)
    at = fn value -> %{minimal_request() | recorded_at: Time.to_rfc3339(value)} end
    assert {:ok, _} = Telemetry.validate(at.(within_skew), now())

    assert Telemetry.validate(at.(beyond_skew), now()) ==
             {:error, "recorded_at must not be in the future"}
  end

  test "to json" do
    assert {:ok, id} = Uuid.parse(@device_id)

    point = %{
      device_id: id,
      recorded_at: now(),
      received_at: now() + seconds(2),
      latitude: -34.6037,
      longitude: -58.3816,
      altitude_m: nil,
      accuracy_m: 4.5,
      speed_mps: nil,
      battery_pct: 80,
      signal_rssi: nil
    }

    # The Gleam test decodes these fields with `decode.field`, so each must be
    # present (`null` for `None`), with `decode.float`/`decode.int` exactness.
    decoded = point |> Telemetry.to_json() |> Jason.encode!() |> Jason.decode!()

    field = &Map.fetch!(decoded, &1)

    assert {field.("device_id"), field.("recorded_at"), field.("received_at"), field.("latitude"),
            field.("longitude"), field.("altitude_m"), field.("accuracy_m"),
            field.("battery_pct"), field.("signal_rssi")} ===
             {@device_id, "2026-01-01T00:00:00Z", "2026-01-01T00:00:02Z", -34.6037, -58.3816, nil,
              4.5, 80, nil}

    # Not in the Gleam suite: the exact bytes Gleam's `json.to_string` emits
    # for the same point, pinning the field order.
    assert point |> Telemetry.to_json() |> Jason.encode!() ==
             ~s({"device_id":"0f8fad5b-d9cb-469f-a165-70867728950e",) <>
               ~s("recorded_at":"2026-01-01T00:00:00Z","received_at":"2026-01-01T00:00:02Z",) <>
               ~s("latitude":-34.6037,"longitude":-58.3816,"altitude_m":null,"accuracy_m":4.5,) <>
               ~s("speed_mps":null,"battery_pct":80,"signal_rssi":null})
  end
end
