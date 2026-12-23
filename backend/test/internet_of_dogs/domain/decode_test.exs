defmodule InternetOfDogs.Domain.DecodeTest do
  @moduledoc """
  `Decode.describe/1` and the telemetry decoders against the `400` messages
  the original Gleam backend sent for a body that is valid JSON but has the
  wrong shape.

  There is no Gleam test file for this; the expected strings follow from the
  Gleam source:

  - `web.require_json` responds with `describe_decode_errors(errors)`, which
    looks only at the first `DecodeError`: an empty path is
    `Request body must be a JSON object`, `found == "Nothing"` is
    `Missing required field: <path>`, anything else is
    `Invalid field <path>: expected <type>, got <type>` with `describe_type`
    mapping Gleam type names to JSON ones (`Float` -> `number`, `Int` ->
    `integer`, `String` -> `string`, `Bool` -> `boolean`, `Nil` -> `null`,
    `List` -> `array`, `Dict` -> `object`, others verbatim).
  - gleam_stdlib 1.3.1 `decode`: a missing field is
    `DecodeError("Field", "Nothing", [name])`; a field read from a non-object
    is `DecodeError("Dict", <classify data>, [])`; a non-list for
    `decode.list` is `DecodeError("List", ...)`; failing list items are
    prefixed with their index and stop the list; errors accumulate in decoder
    order, so the first error is the first field (in decoder order, not JSON
    key order) that fails.
  - `validation.number_decoder` is `one_of(float, [int |> map(int.to_float)])`,
    which reports the first decoder's error, so non-numbers are `expected
    number`; `decode.int` rejects any JSON number written with a fraction or
    exponent (OTP `json:decode` makes it a float), so `50.0` is `expected
    integer, got number`.
  - telemetry optional fields use `optional_field(name, None,
    decode.optional(inner))`: absent and `null` are both `None`; required
    fields reject `null` (`got null`).
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Decode, Telemetry, TelemetryBatch}

  @device_id "0f8fad5b-d9cb-469f-a165-70867728950e"

  @non_object_bodies ["[]", "[1, 2]", "\"text\"", "42", "1.5", "true", "false", "null"]

  defp single(body), do: body |> Jason.decode!() |> Telemetry.decode_request()
  defp batch(body), do: body |> Jason.decode!() |> TelemetryBatch.decode_request()

  defp single_error(body) do
    assert {:error, error} = single(body)
    Decode.describe(error)
  end

  defp batch_error(body) do
    assert {:error, error} = batch(body)
    Decode.describe(error)
  end

  # A single-upload body with `extra` merged over a valid minimal point.
  defp single_with(extra) do
    %{"device_id" => @device_id, "latitude" => 1, "longitude" => 2}
    |> Map.merge(extra)
    |> Jason.encode!()
  end

  # A batch body whose `points` is the given JSON text.
  defp batch_with(points_json) do
    "{\"device_id\": \"" <> @device_id <> "\", \"points\": " <> points_json <> "}"
  end

  @ok_point "{\"latitude\": 1, \"longitude\": 2}"

  # describe/1 ---------------------------------------------------------------------

  test "describe maps Gleam type names like web.describe_type" do
    for {gleam, json} <- [
          {"Float", "number"},
          {"Int", "integer"},
          {"String", "string"},
          {"Bool", "boolean"},
          {"Nil", "null"},
          {"List", "array"},
          {"Dict", "object"}
        ] do
      assert Decode.describe({gleam, "Bool", ["a"]}) ==
               "Invalid field a: expected #{json}, got boolean"

      assert Decode.describe({"String", gleam, ["a"]}) ==
               "Invalid field a: expected string, got #{json}"
    end

    # Names outside the table are used verbatim.
    assert Decode.describe({"UUID", "String", ["id"]}) ==
             "Invalid field id: expected UUID, got string"

    assert Decode.describe({"Indexable", "Atom", ["a", "b"]}) ==
             "Invalid field a.b: expected Indexable, got Atom"
  end

  test "describe: empty path, missing field, nested path" do
    assert Decode.describe({"Dict", "List", []}) == "Request body must be a JSON object"
    # The empty-path case is checked before "Nothing", as in the Gleam backend.
    assert Decode.describe({"Field", "Nothing", []}) == "Request body must be a JSON object"

    assert Decode.describe({"Field", "Nothing", ["points", "0", "latitude"]}) ==
             "Missing required field: points.0.latitude"

    assert Decode.describe({"Float", "String", ["points", "12", "latitude"]}) ==
             "Invalid field points.12.latitude: expected number, got string"
  end

  test "classify uses gleam/dynamic.classify names for JSON values" do
    assert Enum.map(
             Jason.decode!(~s([null, true, false, "s", 1, 1.0, [], {}])),
             &Decode.classify/1
           ) ==
             ["Nil", "Bool", "Bool", "String", "Int", "Float", "List", "Dict"]
  end

  # Single upload ------------------------------------------------------------------

  test "single: a body that is not an object" do
    for body <- @non_object_bodies do
      assert single_error(body) == "Request body must be a JSON object", body
    end

    assert single("[]") == {:error, {"Dict", "List", []}}
    assert single("null") == {:error, {"Dict", "Nil", []}}
    assert single("42") == {:error, {"Dict", "Int", []}}
  end

  test "single: missing required fields, in decoder order" do
    assert single("{}") == {:error, {"Field", "Nothing", ["device_id"]}}
    assert single_error("{}") == "Missing required field: device_id"

    assert single_error("{\"latitude\": 1, \"longitude\": 2}") ==
             "Missing required field: device_id"

    assert single_error("{\"device_id\": \"x\"}") == "Missing required field: latitude"

    assert single_error("{\"device_id\": \"x\", \"longitude\": 2}") ==
             "Missing required field: latitude"

    assert single_error("{\"device_id\": \"x\", \"latitude\": 1}") ==
             "Missing required field: longitude"
  end

  test "single: wrong types on required fields" do
    for {value, found} <- [
          {5, "integer"},
          {1.5, "number"},
          {true, "boolean"},
          {nil, "null"},
          {[], "array"},
          {%{}, "object"}
        ] do
      assert single_error(single_with(%{"device_id" => value})) ==
               "Invalid field device_id: expected string, got #{found}"
    end

    for {value, found} <- [
          {"north", "string"},
          {nil, "null"},
          {true, "boolean"},
          {[1], "array"},
          {%{}, "object"}
        ],
        field <- ["latitude", "longitude"] do
      assert single_error(single_with(%{field => value})) ==
               "Invalid field #{field}: expected number, got #{found}"
    end

    assert single(single_with(%{"latitude" => "north"})) ==
             {:error, {"Float", "String", ["latitude"]}}
  end

  test "single: number fields accept integer, decimal and exponent notation" do
    body =
      "{\"device_id\": \"x\", \"latitude\": -34, \"longitude\": 1e1, \"altitude_m\": 7, " <>
        "\"accuracy_m\": 2.5E0, \"speed_mps\": -0}"

    assert {:ok, request} = single(body)

    assert {request.latitude, request.longitude, request.altitude_m, request.accuracy_m,
            request.speed_mps} === {-34.0, 10.0, 7.0, 2.5, 0.0}
  end

  test "number fields reject integers beyond the float range instead of raising" do
    # JSON integers have no size limit, and `:erlang.float/1` raises above
    # the largest float (about 1.8e308).
    max_float = trunc(1.7976931348623157e308)
    assert Decode.number(max_float) === {:ok, 1.7976931348623157e308}
    assert Decode.number(-max_float) === {:ok, -1.7976931348623157e308}
    assert Decode.number(max_float + 1) == {:error, {"Float", "OutOfRange", []}}
    assert Decode.number(-max_float - 1) == {:error, {"Float", "OutOfRange", []}}

    huge = String.duplicate("9", 400)

    assert single_error(~s({"device_id": "x", "latitude": #{huge}, "longitude": 2})) ==
             "Invalid field latitude: expected number, got a number out of range"

    assert single_error(~s({"device_id": "x", "latitude": 1, "longitude": -#{huge}})) ==
             "Invalid field longitude: expected number, got a number out of range"

    assert batch_error(
             ~s({"device_id": "x", "points": [{"latitude": 1, "longitude": 2, ) <>
               ~s("recorded_at": "2026-01-01T00:00:00Z", "altitude_m": #{huge}}]})
           ) == "Invalid field points.0.altitude_m: expected number, got a number out of range"
  end

  test "single: optional fields accept null and absence alike" do
    all_null =
      single_with(%{
        "recorded_at" => nil,
        "altitude_m" => nil,
        "accuracy_m" => nil,
        "speed_mps" => nil,
        "battery_pct" => nil,
        "signal_rssi" => nil
      })

    assert single(all_null) == single(single_with(%{}))

    assert {:ok,
            %{
              recorded_at: nil,
              altitude_m: nil,
              accuracy_m: nil,
              speed_mps: nil,
              battery_pct: nil,
              signal_rssi: nil
            }} = single(all_null)
  end

  test "single: wrong types on optional fields" do
    for {field, value, message} <- [
          {"recorded_at", 123, "Invalid field recorded_at: expected string, got integer"},
          {"recorded_at", false, "Invalid field recorded_at: expected string, got boolean"},
          {"recorded_at", %{}, "Invalid field recorded_at: expected string, got object"},
          {"altitude_m", "high", "Invalid field altitude_m: expected number, got string"},
          {"accuracy_m", [], "Invalid field accuracy_m: expected number, got array"},
          {"speed_mps", %{}, "Invalid field speed_mps: expected number, got object"},
          {"speed_mps", true, "Invalid field speed_mps: expected number, got boolean"},
          {"battery_pct", "87", "Invalid field battery_pct: expected integer, got string"},
          {"signal_rssi", true, "Invalid field signal_rssi: expected integer, got boolean"},
          {"signal_rssi", [-71], "Invalid field signal_rssi: expected integer, got array"}
        ] do
      assert single_error(single_with(%{field => value})) == message
    end
  end

  test "single: integer fields reject numbers with a fraction or exponent" do
    for text <- ["50.5", "50.0", "1e2", "-0.0"] do
      body =
        "{\"device_id\": \"x\", \"latitude\": 1, \"longitude\": 2, \"battery_pct\": " <>
          text <> "}"

      assert single_error(body) == "Invalid field battery_pct: expected integer, got number",
             text
    end

    assert single_error(single_with(%{"signal_rssi" => -71.0})) ==
             "Invalid field signal_rssi: expected integer, got number"

    assert single(single_with(%{"battery_pct" => 50.5})) ==
             {:error, {"Int", "Float", ["battery_pct"]}}
  end

  test "single: the first failing field in decoder order is reported" do
    assert single_error("{\"device_id\": 1, \"latitude\": \"x\"}") ==
             "Invalid field device_id: expected string, got integer"

    assert single_error("{\"latitude\": \"x\"}") == "Missing required field: device_id"

    assert single_error("{\"device_id\": \"x\", \"latitude\": \"a\", \"longitude\": \"b\"}") ==
             "Invalid field latitude: expected number, got string"

    # A missing required field comes before later fields of the wrong type.
    assert single_error("{\"device_id\": \"x\", \"longitude\": \"b\", \"recorded_at\": 5}") ==
             "Missing required field: latitude"

    # Decoder order, not JSON key order: recorded_at, altitude_m, accuracy_m,
    # speed_mps, battery_pct, signal_rssi.
    assert single_error(
             "{\"signal_rssi\": 1.5, \"battery_pct\": 1.5, \"speed_mps\": \"s\", " <>
               "\"accuracy_m\": \"a\", \"altitude_m\": \"h\", \"recorded_at\": 5, " <>
               "\"longitude\": 2, \"latitude\": 1, \"device_id\": \"x\"}"
           ) == "Invalid field recorded_at: expected string, got integer"

    assert single_error(
             single_with(%{"signal_rssi" => 1.5, "battery_pct" => 1.5, "speed_mps" => "s"})
           ) == "Invalid field speed_mps: expected number, got string"

    assert single_error(single_with(%{"signal_rssi" => 1.5, "battery_pct" => 1.5})) ==
             "Invalid field battery_pct: expected integer, got number"
  end

  test "single: unknown keys are ignored" do
    assert {:ok, %{device_id: @device_id, latitude: 1.0}} =
             single(single_with(%{"points" => "x", "received_at" => 1, "extra" => nil}))
  end

  # Batch upload ------------------------------------------------------------------

  test "batch: a body that is not an object" do
    for body <- ["[" <> @ok_point <> "]" | @non_object_bodies] do
      assert batch_error(body) == "Request body must be a JSON object", body
    end
  end

  test "batch: missing envelope fields" do
    assert batch_error("{}") == "Missing required field: device_id"

    assert batch_error("{\"points\": [" <> @ok_point <> "]}") ==
             "Missing required field: device_id"

    assert batch_error("{\"device_id\": \"" <> @device_id <> "\"}") ==
             "Missing required field: points"

    # device_id is decoded before points.
    assert batch_error("{\"device_id\": 7, \"points\": \"x\"}") ==
             "Invalid field device_id: expected string, got integer"

    assert batch_error("{\"device_id\": null}") ==
             "Invalid field device_id: expected string, got null"
  end

  test "batch: points that are not an array" do
    for {json, found} <- [
          {"{}", "object"},
          {"null", "null"},
          {"\"x\"", "string"},
          {"3", "integer"},
          {"3.5", "number"},
          {"true", "boolean"}
        ] do
      assert batch_error(batch_with(json)) == "Invalid field points: expected array, got #{found}"
    end

    assert batch(batch_with("{}")) == {:error, {"List", "Dict", ["points"]}}
  end

  test "batch: items that are not objects are reported with their index" do
    assert batch_error(batch_with("[1]")) ==
             "Invalid field points.0: expected object, got integer"

    assert batch_error(batch_with("[" <> @ok_point <> ", null]")) ==
             "Invalid field points.1: expected object, got null"

    assert batch_error(batch_with("[" <> @ok_point <> ", []]")) ==
             "Invalid field points.1: expected object, got array"

    assert batch_error(batch_with("[\"p\"]")) ==
             "Invalid field points.0: expected object, got string"

    assert batch(batch_with("[1]")) == {:error, {"Dict", "Int", ["points", "0"]}}
  end

  test "batch: bad item fields are reported with their path" do
    assert batch_error(batch_with("[{\"longitude\": 1}]")) ==
             "Missing required field: points.0.latitude"

    assert batch_error(batch_with("[{\"latitude\": 1}]")) ==
             "Missing required field: points.0.longitude"

    assert batch_error(batch_with("[{\"latitude\": \"north\", \"longitude\": 2}]")) ==
             "Invalid field points.0.latitude: expected number, got string"

    assert batch_error(batch_with("[{\"latitude\": null, \"longitude\": 2}]")) ==
             "Invalid field points.0.latitude: expected number, got null"

    assert batch_error(
             batch_with(
               "[" <>
                 @ok_point <>
                 ", " <>
                 @ok_point <> ", {\"latitude\": 1, \"longitude\": 2, \"battery_pct\": 99.5}]"
             )
           ) == "Invalid field points.2.battery_pct: expected integer, got number"

    assert batch_error(
             batch_with(
               "[" <>
                 @ok_point <>
                 ", {\"latitude\": 1, \"longitude\": 2, \"recorded_at\": null, \"battery_pct\": null}" <>
                 ", {\"latitude\": 1, \"longitude\": 2, \"recorded_at\": 0}]"
             )
           ) == "Invalid field points.2.recorded_at: expected string, got integer"

    # Indexes past the first few (and with several digits) are rendered too.
    points = List.duplicate(@ok_point, 10) ++ ["{\"latitude\": 1, \"longitude\": [2]}"]

    assert batch_error(batch_with("[" <> Enum.join(points, ", ") <> "]")) ==
             "Invalid field points.10.longitude: expected number, got array"
  end

  test "batch: the first failing item is reported" do
    assert batch_error(
             batch_with("[" <> @ok_point <> ", {\"longitude\": 2}, {\"latitude\": \"x\"}, 7]")
           ) == "Missing required field: points.1.latitude"
  end

  test "batch: items take the envelope device_id and ignore their own" do
    assert {:ok, %{device_id: @device_id, points: [point]}} =
             batch(batch_with("[{\"device_id\": 5, \"latitude\": 1, \"longitude\": 2}]"))

    assert point.device_id == @device_id

    # An empty list decodes; the 1..100 rule is a validation error.
    assert batch(batch_with("[]")) == {:ok, %{device_id: @device_id, points: []}}
  end
end
