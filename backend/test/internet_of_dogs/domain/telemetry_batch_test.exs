defmodule InternetOfDogs.Domain.TelemetryBatchTest do
  @moduledoc """
  Tests for `InternetOfDogs.Domain.TelemetryBatch`. A body is decoded with
  `Jason.decode!(body) |> TelemetryBatch.decode_request()`, and a decode
  error is rendered with `Decode.describe/1`.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Decode, TelemetryBatch, Time, Uuid}

  @device_id "0f8fad5b-d9cb-469f-a165-70867728950e"

  @nanos_per_second 1_000_000_000

  defp now, do: Time.from_unix_seconds(1_767_225_600)

  defp seconds(count), do: count * @nanos_per_second

  defp point(seconds_ago) do
    %{
      device_id: @device_id,
      recorded_at: Time.to_rfc3339(now() + seconds(-seconds_ago)),
      latitude: -34.6037,
      longitude: -58.3816,
      altitude_m: nil,
      accuracy_m: 4.5,
      speed_mps: nil,
      battery_pct: 80,
      signal_rssi: nil,
      cell: nil
    }
  end

  defp batch(points), do: %{device_id: @device_id, points: points, cell: nil}

  defp parse(body), do: body |> Jason.decode!() |> TelemetryBatch.decode_request()

  # Decoding ----------------------------------------------------------------------

  test "request decoder" do
    body =
      "{\"device_id\": \"" <>
        @device_id <>
        "\", \"points\": [" <>
        "{\"recorded_at\": \"2026-01-01T00:00:00Z\", \"latitude\": -34.6, \"longitude\": -58.38, \"battery_pct\": 85}," <>
        "{\"latitude\": 1, \"longitude\": 2}" <>
        "]}"

    assert parse(body) ===
             {:ok,
              batch([
                %{
                  device_id: @device_id,
                  recorded_at: "2026-01-01T00:00:00Z",
                  latitude: -34.6,
                  longitude: -58.38,
                  altitude_m: nil,
                  accuracy_m: nil,
                  speed_mps: nil,
                  battery_pct: 85,
                  signal_rssi: nil,
                  cell: nil
                },
                %{
                  device_id: @device_id,
                  recorded_at: nil,
                  latitude: 1.0,
                  longitude: 2.0,
                  altitude_m: nil,
                  accuracy_m: nil,
                  speed_mps: nil,
                  battery_pct: nil,
                  signal_rssi: nil,
                  cell: nil
                }
              ])}
  end

  defp decode_error(body) do
    assert {:error, error} = parse(body)
    Decode.describe(error)
  end

  test "request decoder errors" do
    assert decode_error("{\"device_id\": \"" <> @device_id <> "\"}") ==
             "Missing required field: points"

    assert decode_error("{\"points\": []}") == "Missing required field: device_id"

    assert decode_error("{\"device_id\": \"" <> @device_id <> "\", \"points\": {}}") ==
             "Invalid field points: expected array, got object"

    # A malformed item is reported with its index.
    assert decode_error(
             "{\"device_id\": \"" <>
               @device_id <>
               "\", \"points\": [{\"latitude\": 1, \"longitude\": 2}, {\"latitude\": \"north\", \"longitude\": 2}]}"
           ) ==
             "Invalid field points.1.latitude: expected number, got string"
  end

  # Validation ----------------------------------------------------------------------

  test "validate accepts a batch in input order" do
    assert {:ok, validated} = TelemetryBatch.validate(batch([point(30), point(90)]), now())
    assert {:ok, id} = Uuid.parse(@device_id)
    assert validated.device_id == id

    assert Enum.map(validated.points, & &1.recorded_at) ==
             [now() + seconds(-30), now() + seconds(-90)]
  end

  test "validate rejects empty batch" do
    assert TelemetryBatch.validate(batch([]), now()) ==
             {:error, "points must contain between 1 and 100 items"}
  end

  test "validate size limits" do
    points = fn count -> Enum.map(inclusive_range(1, count), &point/1) end
    assert {:ok, _} = TelemetryBatch.validate(batch(points.(1)), now())

    assert {:ok, _} =
             TelemetryBatch.validate(batch(points.(TelemetryBatch.max_points())), now())

    assert TelemetryBatch.validate(batch(points.(TelemetryBatch.max_points() + 1)), now()) ==
             {:error, "points must contain between 1 and 100 items"}
  end

  test "validate rejects bad device id" do
    assert TelemetryBatch.validate(%{batch([point(0)]) | device_id: "collar-001"}, now()) ==
             {:error, "device_id must be a valid UUID"}
  end

  test "validate rejects the whole batch for one bad item" do
    bad = %{point(10) | latitude: 95.0}

    assert TelemetryBatch.validate(batch([point(30), point(20), bad, point(5)]), now()) ==
             {:error, "points[2]: latitude must be between -90.0 and 90.0"}

    future = %{point(0) | recorded_at: "2026-01-01T01:00:00Z"}

    assert TelemetryBatch.validate(batch([future]), now()) ==
             {:error, "points[0]: recorded_at must not be in the future"}

    negative_speed = %{point(0) | speed_mps: -1.0}

    assert TelemetryBatch.validate(batch([point(1), negative_speed]), now()) ==
             {:error, "points[1]: speed_mps must be greater than or equal to 0"}
  end

  # The device id is checked before the point count, and the first invalid
  # point (by index) is the one reported.
  test "validate check order" do
    assert TelemetryBatch.validate(%{batch([]) | device_id: "collar-001"}, now()) ==
             {:error, "device_id must be a valid UUID"}

    assert TelemetryBatch.validate(
             batch([point(1), %{point(2) | battery_pct: 101}, %{point(3) | latitude: 95.0}]),
             now()
           ) == {:error, "points[1]: battery_pct must be between 0 and 100"}
  end

  # The cell itself is covered by `InternetOfDogs.Domain.CellObservationTest`.
  test "the cell belongs to the envelope, not to the points" do
    cell = %{"rat" => "nb_iot", "mcc" => 722, "mnc" => 7, "tac" => 4660, "cell_id" => 12_345_678}
    item = %{"latitude" => 1, "longitude" => 2, "cell" => cell}
    body = %{"device_id" => @device_id, "points" => [item]}

    assert {:ok, %{cell: nil, points: [%{cell: nil}]}} = TelemetryBatch.decode_request(body)

    assert {:ok, %{cell: %{rat: "nb_iot"}, points: [%{cell: nil}]} = request} =
             TelemetryBatch.decode_request(Map.put(body, "cell", cell))

    assert {:ok, %{cell: %{tac: 4660}}} = TelemetryBatch.validate(request, now())

    assert TelemetryBatch.validate(put_in(request.cell.rat, "5g"), now()) ==
             {:error, "cell: rat must be one of: lte_cat_m, nb_iot, lte, gsm"}

    # Every point is checked first.
    bad_point = %{point(1) | latitude: 95.0}

    assert TelemetryBatch.validate(
             %{put_in(request.cell.rat, "5g") | points: [bad_point]},
             now()
           ) == {:error, "points[0]: latitude must be between -90.0 and 90.0"}
  end

  # Chronological order -------------------------------------------------------------

  defp new_point(recorded_at, latitude) do
    {:ok, id} = Uuid.parse(@device_id)

    %{
      device_id: id,
      recorded_at: if(recorded_at, do: now() + seconds(recorded_at)),
      latitude: latitude,
      longitude: 0.0,
      altitude_m: nil,
      accuracy_m: nil,
      speed_mps: nil,
      battery_pct: nil,
      signal_rssi: nil,
      cell: nil
    }
  end

  test "in chronological order sorts oldest first" do
    sorted =
      TelemetryBatch.in_chronological_order(
        [
          new_point(-10, 1.0),
          new_point(-90, 2.0),
          new_point(-30, 3.0)
        ],
        now()
      )

    assert Enum.map(sorted, & &1.latitude) == [2.0, 3.0, 1.0]
  end

  test "in chronological order is stable for equal timestamps" do
    sorted =
      TelemetryBatch.in_chronological_order(
        [
          new_point(-10, 1.0),
          new_point(-20, 2.0),
          new_point(-10, 3.0)
        ],
        now()
      )

    assert Enum.map(sorted, & &1.latitude) == [2.0, 1.0, 3.0]
  end

  test "in chronological order stamps missing timestamps" do
    # A server clock with sub-microsecond precision is truncated first.
    server_now = now() + 123_456_789

    sorted =
      TelemetryBatch.in_chronological_order(
        [
          new_point(nil, 1.0),
          new_point(-60, 2.0),
          new_point(nil, 3.0),
          new_point(-30, 4.0)
        ],
        server_now
      )

    assert Enum.map(sorted, & &1.latitude) == [2.0, 4.0, 1.0, 3.0]
    stamp = fn microseconds -> now() + microseconds * 1000 end

    assert Enum.map(sorted, & &1.recorded_at) ==
             [
               now() + seconds(-60),
               now() + seconds(-30),
               stamp.(123_456),
               stamp.(123_457)
             ]

    # Every point now has a distinct timestamp.
    assert length(Enum.uniq(Enum.map(sorted, & &1.recorded_at))) == 4
  end

  test "decode errors have paths" do
    assert {:error, {_expected, _found, path}} =
             parse("{\"device_id\": \"x\", \"points\": [{\"latitude\": 1}]}")

    assert path == ["points", "0", "longitude"]
  end

  # `[from, from + 1, ..., to]`.
  defp inclusive_range(from, to), do: Enum.to_list(from..to//1)
end
