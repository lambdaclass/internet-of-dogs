//// Community map sharing settings of a device, edited with
//// `PATCH /api/v1/devices/:id/sharing`.

import gleam/dynamic/decode.{type Decoder}
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/result
import pet_tracker/domain/validation

/// Who else may see a device on the community map.
pub type MapVisibility {
  /// Every other owner, at all times (the default).
  Community
  /// Nobody else.
  Private
  /// Other owners, but only while the device is in `live` (lost) mode.
  LostOnly
}

/// The fields `PATCH /api/v1/devices/:id/sharing` may change.
pub const editable_fields = ["map_visibility", "approximate_location"]

pub fn visibility_to_string(visibility: MapVisibility) -> String {
  case visibility {
    Community -> "community"
    Private -> "private"
    LostOnly -> "lost_only"
  }
}

pub fn visibility_from_string(raw: String) -> Result(MapVisibility, String) {
  case raw {
    "community" -> Ok(Community)
    "private" -> Ok(Private)
    "lost_only" -> Ok(LostOnly)
    _ -> Error("map_visibility must be one of: community, private, lost_only")
  }
}

pub fn visibility_to_json(visibility: MapVisibility) -> Json {
  json.string(visibility_to_string(visibility))
}

/// Decode a visibility string, as stored in `devices.map_visibility`.
pub fn visibility_decoder() -> Decoder(MapVisibility) {
  use raw <- decode.then(decode.string)
  case visibility_from_string(raw) {
    Ok(visibility) -> decode.success(visibility)
    Error(_) -> decode.failure(Community, "MapVisibility")
  }
}

// Partial updates -------------------------------------------------------------

/// The raw body of a sharing PATCH. `fields` lists every key of the JSON
/// object, so unknown keys can be rejected.
pub type PatchRequest {
  PatchRequest(
    fields: List(String),
    map_visibility: Option(String),
    approximate_location: Option(Bool),
  )
}

/// A validated partial update: `None` keeps the current value.
pub type SharingPatch {
  SharingPatch(
    map_visibility: Option(MapVisibility),
    approximate_location: Option(Bool),
  )
}

/// Decode a patch body. A field that is present must have the right type;
/// `null` is rejected because neither setting is nullable.
pub fn patch_decoder() -> Decoder(PatchRequest) {
  use fields <- decode.then(validation.object_keys())
  use map_visibility <- validation.present_field(
    "map_visibility",
    decode.string,
  )
  use approximate_location <- validation.present_field(
    "approximate_location",
    decode.bool,
  )
  decode.success(PatchRequest(fields:, map_visibility:, approximate_location:))
}

/// Reject unknown keys and empty patches, and parse `map_visibility`.
pub fn validate_patch(request: PatchRequest) -> Result(SharingPatch, String) {
  use _ <- result.try(
    validation.check_patch_fields(
      request.fields,
      editable: editable_fields,
      read_only: [],
    ),
  )
  use map_visibility <- result.try(parse_optional(request.map_visibility))
  Ok(SharingPatch(
    map_visibility:,
    approximate_location: request.approximate_location,
  ))
}

/// Parse an optional `map_visibility` string, as sent in a device creation
/// or sharing request.
pub fn parse_optional(
  raw: Option(String),
) -> Result(Option(MapVisibility), String) {
  case raw {
    None -> Ok(None)
    Some(raw) -> visibility_from_string(raw) |> result.map(Some)
  }
}
