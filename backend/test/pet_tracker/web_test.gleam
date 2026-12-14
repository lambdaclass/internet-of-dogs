import gleam/dynamic/decode.{DecodeError}
import pet_tracker/web

pub fn describe_missing_field_test() {
  assert web.describe_decode_errors([DecodeError("Field", "Nothing", ["name"])])
    == "Missing required field: name"
}

pub fn describe_wrong_type_test() {
  assert web.describe_decode_errors([
      DecodeError("Float", "String", ["latitude"]),
    ])
    == "Invalid field latitude: expected number, got string"
  assert web.describe_decode_errors([
      DecodeError("Int", "Float", ["battery_pct"]),
    ])
    == "Invalid field battery_pct: expected integer, got number"
  assert web.describe_decode_errors([DecodeError("String", "Nil", ["name"])])
    == "Invalid field name: expected string, got null"
}

pub fn describe_non_object_body_test() {
  assert web.describe_decode_errors([DecodeError("Dict", "List", [])])
    == "Request body must be a JSON object"
}

pub fn describe_empty_errors_test() {
  assert web.describe_decode_errors([]) == "Invalid request body"
}
