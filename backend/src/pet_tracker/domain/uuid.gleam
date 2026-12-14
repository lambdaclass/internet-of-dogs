//// Validated, canonical (lowercase, hyphenated) UUID strings.

import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/list
import gleam/string

/// A UUID in canonical `8-4-4-4-12` lowercase hexadecimal form.
pub opaque type Uuid {
  Uuid(String)
}

const nil_uuid = Uuid("00000000-0000-0000-0000-000000000000")

/// Parse a UUID in `8-4-4-4-12` hexadecimal form. Upper-case input is
/// accepted and normalised to lowercase.
pub fn parse(input: String) -> Result(Uuid, Nil) {
  let lowered = string.lowercase(input)
  let groups = string.split(lowered, "-")
  let lengths = list.map(groups, string.length)
  case lengths == [8, 4, 4, 4, 12] && list.all(groups, is_hex) {
    True -> Ok(Uuid(lowered))
    False -> Error(Nil)
  }
}

pub fn to_string(uuid: Uuid) -> String {
  let Uuid(value) = uuid
  value
}

/// Decode a string field into a `Uuid`, failing when it is not a valid UUID.
pub fn decoder() -> Decoder(Uuid) {
  use raw <- decode.then(decode.string)
  case parse(raw) {
    Ok(uuid) -> decode.success(uuid)
    Error(Nil) -> decode.failure(nil_uuid, "UUID")
  }
}

fn is_hex(group: String) -> Bool {
  group
  |> string.to_graphemes
  |> list.all(fn(char) { string.contains("0123456789abcdef", char) })
}

pub fn to_json(uuid: Uuid) -> Json {
  json.string(to_string(uuid))
}
