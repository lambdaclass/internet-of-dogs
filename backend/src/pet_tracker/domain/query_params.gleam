//// Parsing and validation of URL query parameters for read endpoints.

import gleam/float
import gleam/int
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/order
import gleam/result
import gleam/string
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/community.{type Area}
import pet_tracker/domain/validation

pub const default_history_limit = 500

pub const max_history_limit = 5000

pub const default_alerts_limit = 50

pub const max_alerts_limit = 500

pub const default_community_limit = 200

pub const max_community_limit = 500

pub const max_community_radius_m = 100_000.0

/// Filters for `GET /api/v1/devices/:id/history`. Both bounds are inclusive.
pub type HistoryQuery {
  HistoryQuery(from: Option(Timestamp), to: Option(Timestamp), limit: Int)
}

pub fn parse_history(
  params: List(#(String, String)),
) -> Result(HistoryQuery, String) {
  use from <- result.try(optional_timestamp(params, "from"))
  use to <- result.try(optional_timestamp(params, "to"))
  use limit <- result.try(limit(
    params,
    default: default_history_limit,
    max: max_history_limit,
  ))
  case from, to {
    Some(from), Some(to) ->
      case timestamp.compare(from, to) {
        order.Gt -> Error("from must be earlier than or equal to to")
        order.Lt | order.Eq -> Ok(HistoryQuery(Some(from), Some(to), limit))
      }
    _, _ -> Ok(HistoryQuery(from:, to:, limit:))
  }
}

pub fn parse_alerts_limit(
  params: List(#(String, String)),
) -> Result(Int, String) {
  limit(params, default: default_alerts_limit, max: max_alerts_limit)
}

/// Filters for `GET /api/v1/community/pets`.
pub type CommunityQuery {
  CommunityQuery(
    /// Only pets in `live` (lost) mode.
    lost_only: Bool,
    limit: Int,
    area: Area,
  )
}

/// Parse `lost_only`, `limit`, and at most one spatial filter: a bounding
/// box (`min_lat`, `max_lat`, `min_lng`, `max_lng`, all required together)
/// or a circle (`lat`, `lng`, `radius_m`, all required together).
pub fn parse_community(
  params: List(#(String, String)),
) -> Result(CommunityQuery, String) {
  use lost_only <- result.try(case list.key_find(params, "lost_only") {
    Error(Nil) | Ok("false") -> Ok(False)
    Ok("true") -> Ok(True)
    Ok(_) -> Error("lost_only must be true or false")
  })
  use limit <- result.try(limit(
    params,
    default: default_community_limit,
    max: max_community_limit,
  ))
  use area <- result.try(community_area(params))
  Ok(CommunityQuery(lost_only:, limit:, area:))
}

const bounding_box_keys = ["min_lat", "max_lat", "min_lng", "max_lng"]

const circle_keys = ["lat", "lng", "radius_m"]

fn community_area(params: List(#(String, String))) -> Result(Area, String) {
  let has_any = fn(keys) {
    list.any(keys, fn(key) { result.is_ok(list.key_find(params, key)) })
  }
  case has_any(bounding_box_keys), has_any(circle_keys) {
    False, False -> Ok(community.Anywhere)
    True, True ->
      Error(
        "Use either min_lat, max_lat, min_lng and max_lng, or lat, lng and radius_m, not both",
      )
    True, False -> {
      let required = fn(key, check) {
        required_number(params, key, bounding_box_keys)
        |> result.try(check(_, key))
      }
      use min_lat <- result.try(required("min_lat", validation.latitude))
      use max_lat <- result.try(required("max_lat", validation.latitude))
      use min_lng <- result.try(required("min_lng", validation.longitude))
      use max_lng <- result.try(required("max_lng", validation.longitude))
      case min_lat <=. max_lat, min_lng <=. max_lng {
        False, _ -> Error("min_lat must be less than or equal to max_lat")
        _, False -> Error("min_lng must be less than or equal to max_lng")
        True, True ->
          Ok(community.BoundingBox(min_lat:, max_lat:, min_lng:, max_lng:))
      }
    }
    False, True -> {
      let required = fn(key) { required_number(params, key, circle_keys) }
      use latitude <- result.try(
        required("lat") |> result.try(validation.latitude(_, "lat")),
      )
      use longitude <- result.try(
        required("lng") |> result.try(validation.longitude(_, "lng")),
      )
      use radius_m <- result.try(required("radius_m"))
      case radius_m >. 0.0 && radius_m <=. max_community_radius_m {
        True -> Ok(community.Circle(latitude:, longitude:, radius_m:))
        False ->
          Error("radius_m must be greater than 0 and at most 100000 metres")
      }
    }
  }
}

/// A numeric parameter that is required because another member of `group`
/// is present. Integers and decimals are both accepted.
fn required_number(
  params: List(#(String, String)),
  key: String,
  group: List(String),
) -> Result(Float, String) {
  case list.key_find(params, key) {
    Error(Nil) ->
      Error(key <> " is required together with " <> describe_group(group))
    Ok(raw) ->
      case float.parse(raw), int.parse(raw) {
        Ok(value), _ -> Ok(value)
        _, Ok(value) -> Ok(int.to_float(value))
        Error(Nil), Error(Nil) -> Error(key <> " must be a number")
      }
  }
}

fn describe_group(group: List(String)) -> String {
  case list.reverse(group) {
    [last, ..rest] if rest != [] ->
      string.join(list.reverse(rest), ", ") <> " and " <> last
    _ -> string.join(group, ", ")
  }
}

fn limit(
  params: List(#(String, String)),
  default default: Int,
  max max: Int,
) -> Result(Int, String) {
  case list.key_find(params, "limit") {
    Error(Nil) -> Ok(default)
    Ok(raw) ->
      case int.parse(raw) {
        Ok(value) if value >= 1 && value <= max -> Ok(value)
        _ ->
          Error("limit must be an integer between 1 and " <> int.to_string(max))
      }
  }
}

fn optional_timestamp(
  params: List(#(String, String)),
  key: String,
) -> Result(Option(Timestamp), String) {
  case list.key_find(params, key) {
    Error(Nil) -> Ok(None)
    Ok(raw) -> validation.rfc3339(raw, key) |> result.map(Some)
  }
}
