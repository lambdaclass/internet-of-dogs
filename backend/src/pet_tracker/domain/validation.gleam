//// Small, composable validators shared by request payloads.
////
//// Every validator returns `Error(message)` with a human readable message
//// that is safe to return to API clients.

import gleam/dict
import gleam/dynamic/decode.{type Decoder}
import gleam/float
import gleam/int
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import gleam/time/timestamp.{type Timestamp}

/// Decode a JSON number into a `Float`, accepting both integer (`150`) and
/// floating point (`150.0`) notation.
///
/// JSON has no representation for NaN or Infinity and BEAM floats cannot hold
/// them, so every decoded value is guaranteed to be finite.
pub fn number_decoder() -> Decoder(Float) {
  decode.one_of(decode.float, [decode.int |> decode.map(int.to_float)])
}

/// Trim surrounding whitespace and require the result to be non-empty.
pub fn non_empty(value: String, field: String) -> Result(String, String) {
  case string.trim(value) {
    "" -> Error(field <> " must not be empty")
    trimmed -> Ok(trimmed)
  }
}

pub fn latitude(value: Float, field: String) -> Result(Float, String) {
  float_in_range(value, field, -90.0, 90.0)
}

pub fn longitude(value: Float, field: String) -> Result(Float, String) {
  float_in_range(value, field, -180.0, 180.0)
}

pub fn float_in_range(
  value: Float,
  field: String,
  min: Float,
  max: Float,
) -> Result(Float, String) {
  case value >=. min && value <=. max {
    True -> Ok(value)
    False ->
      Error(
        field
        <> " must be between "
        <> float.to_string(min)
        <> " and "
        <> float.to_string(max),
      )
  }
}

pub fn int_in_range(
  value: Int,
  field: String,
  min: Int,
  max: Int,
) -> Result(Int, String) {
  case value >= min && value <= max {
    True -> Ok(value)
    False ->
      Error(
        field
        <> " must be between "
        <> int.to_string(min)
        <> " and "
        <> int.to_string(max),
      )
  }
}

/// Validate an optional float that, when present, must be zero or positive.
pub fn optional_non_negative(
  value: Option(Float),
  field: String,
) -> Result(Option(Float), String) {
  case value {
    Some(number) if number <. 0.0 ->
      Error(field <> " must be greater than or equal to 0")
    _ -> Ok(value)
  }
}

/// Validate an optional integer that, when present, must be within bounds.
pub fn optional_int_in_range(
  value: Option(Int),
  field: String,
  min: Int,
  max: Int,
) -> Result(Option(Int), String) {
  case value {
    Some(number) -> int_in_range(number, field, min, max) |> result.map(Some)
    None -> Ok(None)
  }
}

/// Parse an RFC 3339 timestamp that includes a timezone designator, such as
/// `2026-01-01T12:00:00Z` or `2026-01-01T09:00:00-03:00`.
pub fn rfc3339(value: String, field: String) -> Result(Timestamp, String) {
  case timestamp.parse_rfc3339(value) {
    Ok(parsed) -> Ok(parsed)
    Error(Nil) ->
      Error(
        field
        <> " must be an RFC 3339 timestamp with timezone, e.g. 2026-01-01T12:00:00Z",
      )
  }
}

// Partial updates -------------------------------------------------------------

/// The keys of a JSON object, sorted so error messages are deterministic.
pub fn object_keys() -> Decoder(List(String)) {
  decode.dict(decode.string, decode.dynamic)
  |> decode.map(fn(object) { list.sort(dict.keys(object), string.compare) })
}

/// A field that may be absent but, when present, must decode with `inner`.
pub fn present_field(
  name: String,
  inner: Decoder(a),
  next: fn(Option(a)) -> Decoder(b),
) -> Decoder(b) {
  decode.optional_field(name, None, decode.map(inner, Some), next)
}

/// Shared by every partial-update endpoint: every key must be editable or
/// read-only, and at least one editable key must be present.
pub fn check_patch_fields(
  fields: List(String),
  editable editable: List(String),
  read_only read_only: List(String),
) -> Result(Nil, String) {
  let unknown =
    list.find(fields, fn(field) {
      !list.contains(editable, field) && !list.contains(read_only, field)
    })
  case unknown, list.any(fields, list.contains(editable, _)) {
    Ok(field), _ ->
      Error(
        "Unknown field: "
        <> field
        <> " (allowed: "
        <> string.join(editable, ", ")
        <> ")",
      )
    Error(Nil), False ->
      Error(
        "Request body must include at least one of: "
        <> string.join(editable, ", "),
      )
    Error(Nil), True -> Ok(Nil)
  }
}
