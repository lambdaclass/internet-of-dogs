defmodule PetTracker.Domain.ValidationTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/validation_test.gleam`.

  The Gleam decoders `validation.number_decoder()` and
  `validation.object_keys()` live in `PetTracker.Domain.Decode` as
  `Decode.number/1` and `Decode.object_keys/1`; `json.parse(text, decoder)`
  becomes `Jason.decode!(text) |> decoder`.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Decode, Time, Validation}

  defp parse(text, decoder), do: text |> Jason.decode!() |> decoder.()

  test "number decoder accepts ints and floats" do
    assert parse("150", &Decode.number/1) === {:ok, 150.0}
    assert parse("-34.6037", &Decode.number/1) === {:ok, -34.6037}
    assert {:error, _} = parse("\"150\"", &Decode.number/1)
    assert {:error, _} = parse("null", &Decode.number/1)
  end

  test "non empty trims" do
    assert Validation.non_empty("  Luna ", "name") == {:ok, "Luna"}
    assert Validation.non_empty("", "name") == {:error, "name must not be empty"}
    assert Validation.non_empty(" \t\n ", "name") == {:error, "name must not be empty"}
  end

  test "latitude bounds" do
    assert Validation.latitude(-90.0, "latitude") === {:ok, -90.0}
    assert Validation.latitude(90.0, "latitude") === {:ok, 90.0}
    assert Validation.latitude(0.0, "latitude") === {:ok, 0.0}
    assert {:error, _} = Validation.latitude(90.000001, "latitude")
    assert {:error, _} = Validation.latitude(-90.5, "latitude")
  end

  test "longitude bounds" do
    assert Validation.longitude(-180.0, "longitude") === {:ok, -180.0}
    assert Validation.longitude(180.0, "longitude") === {:ok, 180.0}
    assert {:error, _} = Validation.longitude(180.1, "longitude")
    assert {:error, _} = Validation.longitude(-181.0, "longitude")
  end

  test "optional non negative" do
    assert Validation.optional_non_negative(nil, "speed_mps") == {:ok, nil}
    assert Validation.optional_non_negative(0.0, "speed_mps") === {:ok, 0.0}

    assert Validation.optional_non_negative(-0.1, "speed_mps") ==
             {:error, "speed_mps must be greater than or equal to 0"}
  end

  test "optional int in range" do
    assert Validation.optional_int_in_range(nil, "battery_pct", 0, 100) == {:ok, nil}
    assert Validation.optional_int_in_range(100, "battery_pct", 0, 100) === {:ok, 100}

    assert Validation.optional_int_in_range(101, "battery_pct", 0, 100) ==
             {:error, "battery_pct must be between 0 and 100"}

    assert {:error, _} = Validation.optional_int_in_range(-1, "battery_pct", 0, 100)
  end

  test "rfc3339" do
    assert Validation.rfc3339("1970-01-01T00:00:01Z", "from") ==
             {:ok, Time.from_unix_seconds(1)}

    # Offsets are honoured: 00:00:01-03:00 is 03:00:01 UTC.
    assert Validation.rfc3339("1970-01-01T00:00:01-03:00", "from") ==
             {:ok, Time.from_unix_seconds(3 * 3600 + 1)}

    # A timezone designator is required.
    assert {:error, _} = Validation.rfc3339("2026-01-01T00:00:00", "from")
    assert {:error, _} = Validation.rfc3339("2026-01-01", "from")
    assert {:error, _} = Validation.rfc3339("yesterday", "from")
  end

  # Non-numeric input is reported against the Float decoder.
  test "number decoder reports float expectation" do
    assert {:error, {expected, _found, _path}} = parse("true", &Decode.number/1)
    assert expected == "Float"
  end

  test "object keys are sorted" do
    assert parse("{\"b\": 1, \"a\": null, \"c\": [1]}", &Decode.object_keys/1) ==
             {:ok, ["a", "b", "c"]}

    assert parse("{}", &Decode.object_keys/1) == {:ok, []}
    assert {:error, _} = parse("[]", &Decode.object_keys/1)
  end

  test "check patch fields" do
    check = fn fields -> Validation.check_patch_fields(fields, ["a", "b"], ["id"]) end
    assert check.(["a"]) == :ok
    assert check.(["a", "b", "id"]) == :ok
    assert check.(["a", "z"]) == {:error, "Unknown field: z (allowed: a, b)"}
    assert check.([]) == {:error, "Request body must include at least one of: a, b"}
    assert check.(["id"]) == {:error, "Request body must include at least one of: a, b"}
  end

  # Parity additions (not in the Gleam suite) ----------------------------------------

  # `float.to_string` and `int.to_string` render the bounds in the messages.
  test "parity: range messages" do
    assert Validation.latitude(90.000001, "latitude") ==
             {:error, "latitude must be between -90.0 and 90.0"}

    assert Validation.longitude(-181.0, "longitude") ==
             {:error, "longitude must be between -180.0 and 180.0"}

    assert Validation.float_in_range(2.5, "ratio", 0.25, 1.5) ==
             {:error, "ratio must be between 0.25 and 1.5"}

    assert Validation.int_in_range(-1, "battery_pct", 0, 100) ==
             {:error, "battery_pct must be between 0 and 100"}

    assert Validation.int_in_range(5, "x", -10, 10) === {:ok, 5}

    assert Validation.rfc3339("yesterday", "from") ==
             {:error,
              "from must be an RFC 3339 timestamp with timezone, e.g. 2026-01-01T12:00:00Z"}
  end

  # `-0.0 <. 0.0` is false in Gleam, so negative zero is accepted unchanged.
  test "parity: optional non negative accepts negative zero" do
    assert Validation.optional_non_negative(-0.0, "speed_mps") === {:ok, -0.0}
  end

  # `number_decoder` reports `Float` for every non-number, with the JSON type
  # as `found`; an integer is widened with `int.to_float`.
  test "parity: number decoder found types" do
    assert parse("-0", &Decode.number/1) === {:ok, 0.0}
    assert parse("1e2", &Decode.number/1) === {:ok, 100.0}
    assert parse("\"150\"", &Decode.number/1) == {:error, {"Float", "String", []}}
    assert parse("null", &Decode.number/1) == {:error, {"Float", "Nil", []}}
    assert parse("true", &Decode.number/1) == {:error, {"Float", "Bool", []}}
    assert parse("[1]", &Decode.number/1) == {:error, {"Float", "List", []}}
    assert parse("{}", &Decode.number/1) == {:error, {"Float", "Dict", []}}
  end

  # `object_keys` sorts with `string.compare` (byte order) and rejects
  # non-objects as `Dict`.
  test "parity: object keys byte order and errors" do
    assert parse("{\"b\": 1, \"B\": 2, \"a\": 3, \"é\": 4}", &Decode.object_keys/1) ==
             {:ok, ["B", "a", "b", "é"]}

    assert parse("[]", &Decode.object_keys/1) == {:error, {"Dict", "List", []}}
    assert parse("null", &Decode.object_keys/1) == {:error, {"Dict", "Nil", []}}
  end

  # The first unknown key (in the given order) is reported, and an unknown key
  # wins over "no editable key".
  test "parity: check patch fields reports the first unknown key" do
    check = fn fields -> Validation.check_patch_fields(fields, ["a", "b"], ["id"]) end
    assert check.(["y", "z"]) == {:error, "Unknown field: y (allowed: a, b)"}
    assert check.(["id", "z"]) == {:error, "Unknown field: z (allowed: a, b)"}
  end
end
