import gleam/json
import gleam/option.{None, Some}
import pet_tracker/domain/sharing.{Community, LostOnly, Private, SharingPatch}

fn parse(body: String) -> Result(sharing.SharingPatch, String) {
  case json.parse(body, sharing.patch_decoder()) {
    Ok(request) -> sharing.validate_patch(request)
    Error(_) -> Error("decode error")
  }
}

pub fn visibility_strings_test() {
  assert sharing.visibility_to_string(Community) == "community"
  assert sharing.visibility_to_string(Private) == "private"
  assert sharing.visibility_to_string(LostOnly) == "lost_only"
  assert sharing.visibility_from_string("lost_only") == Ok(LostOnly)
  assert sharing.visibility_from_string("public")
    == Error("map_visibility must be one of: community, private, lost_only")
}

pub fn patch_accepts_any_non_empty_subset_test() {
  assert parse("{\"map_visibility\":\"private\"}")
    == Ok(SharingPatch(
      map_visibility: Some(Private),
      approximate_location: None,
    ))
  assert parse("{\"approximate_location\":false}")
    == Ok(SharingPatch(map_visibility: None, approximate_location: Some(False)))
  assert parse(
      "{\"map_visibility\":\"lost_only\",\"approximate_location\":true}",
    )
    == Ok(SharingPatch(
      map_visibility: Some(LostOnly),
      approximate_location: Some(True),
    ))
}

pub fn patch_rejects_invalid_bodies_test() {
  assert parse("{}")
    == Error(
      "Request body must include at least one of: map_visibility, approximate_location",
    )
  assert parse("{\"map_visibility\":\"private\",\"colour\":\"red\"}")
    == Error(
      "Unknown field: colour (allowed: map_visibility, approximate_location)",
    )
  assert parse("{\"map_visibility\":\"public\"}")
    == Error("map_visibility must be one of: community, private, lost_only")
  // null and wrong types fail decoding.
  assert parse("{\"map_visibility\":null}") == Error("decode error")
  assert parse("{\"approximate_location\":\"yes\"}") == Error("decode error")
  assert parse("{\"approximate_location\":1}") == Error("decode error")
  assert parse("[]") == Error("decode error")
}
