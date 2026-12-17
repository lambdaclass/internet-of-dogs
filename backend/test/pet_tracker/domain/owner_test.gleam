import gleam/dict
import gleam/dynamic/decode
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/owner.{
  type ProfilePatch, DemoAccount, NewOwner, Owner, ProfilePatch, RegisterRequest,
}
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
      community_handle: None,
    ))
    |> json.to_string
  let assert Ok(fields) =
    json.parse(encoded, decode.dict(decode.string, decode.dynamic))
  assert list.sort(dict.keys(fields), string.compare)
    == ["community_handle", "created_at", "display_name", "email", "id"]
  assert json.parse(
      encoded,
      decode.at(["community_handle"], decode.optional(decode.string)),
    )
    == Ok(None)
  assert !string.contains(encoded, "password")
}

fn parse_profile_patch(body: String) -> Result(ProfilePatch, String) {
  let assert Ok(request) = json.parse(body, owner.profile_patch_decoder())
  owner.validate_profile_patch(request)
}

pub fn profile_patch_sets_and_clears_the_handle_test() {
  assert parse_profile_patch("{\"community_handle\": \"  Ana \"}")
    == Ok(ProfilePatch(community_handle: Some("Ana")))
  assert parse_profile_patch("{\"community_handle\": null}")
    == Ok(ProfilePatch(community_handle: None))
  // Exactly 40 code points, multi-byte included.
  let forty = string.repeat("ñ", 40)
  assert parse_profile_patch("{\"community_handle\": \"" <> forty <> "\"}")
    == Ok(ProfilePatch(community_handle: Some(forty)))
}

pub fn profile_patch_rejects_invalid_bodies_test() {
  let length_error =
    Error(
      "community_handle must be between 1 and 40 characters long (use null to clear it)",
    )
  assert parse_profile_patch("{\"community_handle\": \"\"}") == length_error
  assert parse_profile_patch("{\"community_handle\": \"   \"}") == length_error
  assert parse_profile_patch(
      "{\"community_handle\": \"" <> string.repeat("a", 41) <> "\"}",
    )
    == length_error
  assert parse_profile_patch("{}")
    == Error("Request body must include at least one of: community_handle")
  assert parse_profile_patch(
      "{\"community_handle\": \"Ana\", \"display_name\": \"X\"}",
    )
    == Error("Unknown field: display_name (allowed: community_handle)")
  let assert Error(json.UnableToDecode(_)) =
    json.parse("{\"community_handle\": 7}", owner.profile_patch_decoder())
  let assert Error(json.UnableToDecode(_)) =
    json.parse("[]", owner.profile_patch_decoder())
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
