import gleam/dynamic/decode
import gleam/json
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/validation

pub fn number_decoder_accepts_ints_and_floats_test() {
  assert json.parse("150", validation.number_decoder()) == Ok(150.0)
  assert json.parse("-34.6037", validation.number_decoder()) == Ok(-34.6037)
  let assert Error(_) = json.parse("\"150\"", validation.number_decoder())
  let assert Error(_) = json.parse("null", validation.number_decoder())
}

pub fn non_empty_trims_test() {
  assert validation.non_empty("  Luna ", "name") == Ok("Luna")
  assert validation.non_empty("", "name") == Error("name must not be empty")
  assert validation.non_empty(" \t\n ", "name")
    == Error("name must not be empty")
}

pub fn latitude_bounds_test() {
  assert validation.latitude(-90.0, "latitude") == Ok(-90.0)
  assert validation.latitude(90.0, "latitude") == Ok(90.0)
  assert validation.latitude(0.0, "latitude") == Ok(0.0)
  let assert Error(_) = validation.latitude(90.000001, "latitude")
  let assert Error(_) = validation.latitude(-90.5, "latitude")
}

pub fn longitude_bounds_test() {
  assert validation.longitude(-180.0, "longitude") == Ok(-180.0)
  assert validation.longitude(180.0, "longitude") == Ok(180.0)
  let assert Error(_) = validation.longitude(180.1, "longitude")
  let assert Error(_) = validation.longitude(-181.0, "longitude")
}

pub fn optional_non_negative_test() {
  assert validation.optional_non_negative(None, "speed_mps") == Ok(None)
  assert validation.optional_non_negative(Some(0.0), "speed_mps")
    == Ok(Some(0.0))
  assert validation.optional_non_negative(Some(-0.1), "speed_mps")
    == Error("speed_mps must be greater than or equal to 0")
}

pub fn optional_int_in_range_test() {
  assert validation.optional_int_in_range(None, "battery_pct", 0, 100)
    == Ok(None)
  assert validation.optional_int_in_range(Some(100), "battery_pct", 0, 100)
    == Ok(Some(100))
  assert validation.optional_int_in_range(Some(101), "battery_pct", 0, 100)
    == Error("battery_pct must be between 0 and 100")
  let assert Error(_) =
    validation.optional_int_in_range(Some(-1), "battery_pct", 0, 100)
}

pub fn rfc3339_test() {
  assert validation.rfc3339("1970-01-01T00:00:01Z", "from")
    == Ok(timestamp.from_unix_seconds(1))
  // Offsets are honoured: 00:00:01-03:00 is 03:00:01 UTC.
  assert validation.rfc3339("1970-01-01T00:00:01-03:00", "from")
    == Ok(timestamp.from_unix_seconds(3 * 3600 + 1))
  // A timezone designator is required.
  let assert Error(_) = validation.rfc3339("2026-01-01T00:00:00", "from")
  let assert Error(_) = validation.rfc3339("2026-01-01", "from")
  let assert Error(_) = validation.rfc3339("yesterday", "from")
}

// Non-numeric input is reported against the Float decoder.
pub fn number_decoder_reports_float_expectation_test() {
  let assert Error(json.UnableToDecode([decode.DecodeError(expected:, ..), ..])) =
    json.parse("true", validation.number_decoder())
  assert expected == "Float"
}

pub fn object_keys_are_sorted_test() {
  assert json.parse(
      "{\"b\": 1, \"a\": null, \"c\": [1]}",
      validation.object_keys(),
    )
    == Ok(["a", "b", "c"])
  assert json.parse("{}", validation.object_keys()) == Ok([])
  let assert Error(_) = json.parse("[]", validation.object_keys())
}

pub fn check_patch_fields_test() {
  let check = fn(fields) {
    validation.check_patch_fields(fields, editable: ["a", "b"], read_only: [
      "id",
    ])
  }
  assert check(["a"]) == Ok(Nil)
  assert check(["a", "b", "id"]) == Ok(Nil)
  assert check(["a", "z"]) == Error("Unknown field: z (allowed: a, b)")
  assert check([]) == Error("Request body must include at least one of: a, b")
  assert check(["id"])
    == Error("Request body must include at least one of: a, b")
}
