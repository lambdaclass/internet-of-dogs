import gleam/dict
import gleam/dynamic/decode
import gleam/json
import gleam/list
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/owner.{DemoAccount, NewOwner, Owner, RegisterRequest}
import pet_tracker/domain/uuid

pub fn normalize_email_test() {
  assert owner.normalize_email("  Ana.Perez@Example.COM \n")
    == "ana.perez@example.com"
}

pub fn validate_email_accepts_basic_addresses_test() {
  assert owner.validate_email(" Ana@Example.com ") == Ok("ana@example.com")
  assert owner.validate_email("a.b+tag@mail.example.org")
    == Ok("a.b+tag@mail.example.org")
}

pub fn validate_email_rejects_malformed_addresses_test() {
  [
    "",
    "ana",
    "@example.com",
    "ana@",
    "ana@example",
    "ana@.com",
    "ana@example.",
    "ana@exa..mple.com",
    "ana@@example.com",
    "a@b@example.com",
    "ana perez@example.com",
    "ana@exa\tmple.com",
    string.repeat("a", 250) <> "@example.com",
  ]
  |> list.each(fn(email) {
    assert owner.validate_email(email)
      == Error("email must be a valid email address")
      as email
  })
}

pub fn validate_display_name_test() {
  assert owner.validate_display_name("  Ana  ") == Ok("Ana")
  assert owner.validate_display_name(string.repeat("a", 60))
    == Ok(string.repeat("a", 60))
  assert owner.validate_display_name("   ")
    == Error("display_name must be between 1 and 60 characters long")
  assert owner.validate_display_name(string.repeat("a", 61))
    == Error("display_name must be between 1 and 60 characters long")
  // Counted in code points, like PostgreSQL's char_length: "é" written as
  // "e" plus a combining accent is one grapheme but two code points.
  let accented = "e\u{0301}"
  assert owner.validate_display_name(string.repeat(accented, 30))
    == Ok(string.repeat(accented, 30))
  assert owner.validate_display_name(string.repeat(accented, 31))
    == Error("display_name must be between 1 and 60 characters long")
}

pub fn validate_registration_test() {
  assert owner.validate_registration(RegisterRequest(
      email: " Ana@Example.com",
      password: "correct horse",
      display_name: " Ana ",
    ))
    == Ok(NewOwner(
      email: "ana@example.com",
      display_name: "Ana",
      password: "correct horse",
    ))
  let assert Error("password must be between 8 and 128 bytes long") =
    owner.validate_registration(RegisterRequest(
      email: "ana@example.com",
      password: "short",
      display_name: "Ana",
    ))
  let assert Error("email must be a valid email address") =
    owner.validate_registration(RegisterRequest(
      email: "nope",
      password: "correct horse",
      display_name: "Ana",
    ))
}

pub fn decoders_test() {
  assert json.parse(
      "{\"email\":\"a@b.co\",\"password\":\"12345678\",\"display_name\":\"A\"}",
      owner.register_decoder(),
    )
    == Ok(RegisterRequest(
      email: "a@b.co",
      password: "12345678",
      display_name: "A",
    ))
  let assert Error(json.UnableToDecode(_)) =
    json.parse("{\"email\":\"a@b.co\"}", owner.login_decoder())
}

pub fn to_json_never_carries_the_password_hash_test() {
  let assert Ok(id) = uuid.parse("a0000000-0000-4000-8000-00000000000a")
  let encoded =
    owner.to_json(Owner(
      id:,
      email: "ana@example.com",
      display_name: "Ana",
      created_at: timestamp.from_unix_seconds(1_767_225_600),
    ))
    |> json.to_string
  let assert Ok(fields) =
    json.parse(encoded, decode.dict(decode.string, decode.dynamic))
  assert list.sort(dict.keys(fields), string.compare)
    == ["created_at", "display_name", "email", "id"]
  assert !string.contains(encoded, "password")
}

pub fn demo_account_to_json_lists_only_public_fields_test() {
  let encoded =
    owner.demo_account_to_json(DemoAccount(
      email: "sofia@demo.local",
      display_name: "Sofía",
      pet_count: 2,
    ))
    |> json.to_string
  let assert Ok(fields) =
    json.parse(encoded, decode.dict(decode.string, decode.dynamic))
  assert list.sort(dict.keys(fields), string.compare)
    == ["display_name", "email", "pet_count"]
  assert json.parse(encoded, decode.at(["pet_count"], decode.int)) == Ok(2)
  assert !string.contains(encoded, "password")
  assert owner.demo_email_suffix == "@demo.local"
}
