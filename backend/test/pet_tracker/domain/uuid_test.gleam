import gleam/dynamic/decode
import gleam/json
import pet_tracker/domain/uuid

pub fn parse_valid_lowercase_test() {
  let assert Ok(id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  assert uuid.to_string(id) == "0f8fad5b-d9cb-469f-a165-70867728950e"
}

pub fn parse_normalises_uppercase_test() {
  let assert Ok(id) = uuid.parse("0F8FAD5B-D9CB-469F-A165-70867728950E")
  assert uuid.to_string(id) == "0f8fad5b-d9cb-469f-a165-70867728950e"
}

pub fn parse_rejects_malformed_input_test() {
  assert uuid.parse("") == Error(Nil)
  assert uuid.parse("not-a-uuid") == Error(Nil)
  // Missing hyphens.
  assert uuid.parse("0f8fad5bd9cb469fa16570867728950e") == Error(Nil)
  // Non-hex character.
  assert uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950g") == Error(Nil)
  // Wrong group lengths.
  assert uuid.parse("0f8fad5-bd9cb-469f-a165-70867728950e") == Error(Nil)
  // Too long.
  assert uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e0") == Error(Nil)
  // Surrounding whitespace is not trimmed.
  assert uuid.parse(" 0f8fad5b-d9cb-469f-a165-70867728950e") == Error(Nil)
  // Braced / URN forms are not accepted.
  assert uuid.parse("{0f8fad5b-d9cb-469f-a165-70867728950e}") == Error(Nil)
}

pub fn json_round_trip_test() {
  let assert Ok(id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let encoded = json.to_string(uuid.to_json(id))
  assert encoded == "\"0f8fad5b-d9cb-469f-a165-70867728950e\""
  assert json.parse(encoded, uuid.decoder()) == Ok(id)
}

pub fn decoder_rejects_invalid_uuid_test() {
  let assert Error(json.UnableToDecode([decode.DecodeError(expected:, ..)])) =
    json.parse("\"nope\"", uuid.decoder())
  assert expected == "UUID"
}
