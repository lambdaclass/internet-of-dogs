import gleam/list
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/community
import pet_tracker/domain/query_params.{
  type CommunityQuery, CommunityQuery, HistoryQuery,
}

pub fn history_defaults_test() {
  assert query_params.parse_history([])
    == Ok(HistoryQuery(
      from: None,
      to: None,
      limit: query_params.default_history_limit,
    ))
}

pub fn history_with_range_and_limit_test() {
  assert query_params.parse_history([
      #("from", "2026-01-01T00:00:00Z"),
      #("to", "2026-01-01T01:00:00Z"),
      #("limit", "10"),
    ])
    == Ok(HistoryQuery(
      from: Some(timestamp.from_unix_seconds(1_767_225_600)),
      to: Some(timestamp.from_unix_seconds(1_767_229_200)),
      limit: 10,
    ))
}

pub fn history_allows_equal_bounds_test() {
  let assert Ok(_) =
    query_params.parse_history([
      #("from", "2026-01-01T00:00:00Z"),
      #("to", "2026-01-01T00:00:00Z"),
    ])
}

pub fn history_rejects_inverted_range_test() {
  assert query_params.parse_history([
      #("from", "2026-01-02T00:00:00Z"),
      #("to", "2026-01-01T00:00:00Z"),
    ])
    == Error("from must be earlier than or equal to to")
}

pub fn history_rejects_invalid_timestamps_test() {
  let assert Error(_) = query_params.parse_history([#("from", "yesterday")])
  let assert Error(_) = query_params.parse_history([#("to", "")])
  // A '+' in an unencoded query string arrives as a space.
  let assert Error(_) =
    query_params.parse_history([#("from", "2026-01-01T00:00:00 00:00")])
}

pub fn history_limit_bounds_test() {
  let assert Ok(HistoryQuery(limit: 1, ..)) =
    query_params.parse_history([#("limit", "1")])
  let assert Ok(HistoryQuery(limit: 5000, ..)) =
    query_params.parse_history([#("limit", "5000")])
  assert query_params.parse_history([#("limit", "0")])
    == Error("limit must be an integer between 1 and 5000")
  let assert Error(_) = query_params.parse_history([#("limit", "5001")])
  let assert Error(_) = query_params.parse_history([#("limit", "-3")])
  let assert Error(_) = query_params.parse_history([#("limit", "abc")])
  let assert Error(_) = query_params.parse_history([#("limit", "10.5")])
}

pub fn alerts_limit_test() {
  assert query_params.parse_alerts_limit([])
    == Ok(query_params.default_alerts_limit)
  assert query_params.parse_alerts_limit([#("limit", "500")]) == Ok(500)
  assert query_params.parse_alerts_limit([#("limit", "501")])
    == Error("limit must be an integer between 1 and 500")
  let assert Error(_) = query_params.parse_alerts_limit([#("limit", "0")])
}

// Community map ----------------------------------------------------------------

pub fn community_defaults_test() {
  assert query_params.parse_community([])
    == Ok(CommunityQuery(
      lost_only: False,
      limit: query_params.default_community_limit,
      area: community.Anywhere,
    ))
}

pub fn community_lost_only_and_limit_test() {
  assert query_params.parse_community([#("lost_only", "true"), #("limit", "5")])
    == Ok(CommunityQuery(lost_only: True, limit: 5, area: community.Anywhere))
  assert query_params.parse_community([#("lost_only", "false")])
    |> result_map_lost_only
    == Ok(False)
  assert query_params.parse_community([#("lost_only", "yes")])
    == Error("lost_only must be true or false")
  assert query_params.parse_community([#("limit", "0")])
    == Error("limit must be an integer between 1 and 500")
  assert query_params.parse_community([#("limit", "501")])
    == Error("limit must be an integer between 1 and 500")
}

fn result_map_lost_only(
  result: Result(CommunityQuery, String),
) -> Result(Bool, String) {
  case result {
    Ok(query) -> Ok(query.lost_only)
    Error(message) -> Error(message)
  }
}

pub fn community_bounding_box_test() {
  assert query_params.parse_community([
      #("min_lat", "-34.7"),
      #("max_lat", "-34.5"),
      #("min_lng", "-58.5"),
      #("max_lng", "-58"),
    ])
    == Ok(CommunityQuery(
      lost_only: False,
      limit: 200,
      area: community.BoundingBox(
        min_lat: -34.7,
        max_lat: -34.5,
        min_lng: -58.5,
        max_lng: -58.0,
      ),
    ))
}

pub fn community_bounding_box_errors_test() {
  let box = [
    #("min_lat", "-34.7"),
    #("max_lat", "-34.5"),
    #("min_lng", "-58.5"),
    #("max_lng", "-58.0"),
  ]
  assert query_params.parse_community(list.drop(box, 1))
    == Error(
      "min_lat is required together with min_lat, max_lat, min_lng and max_lng",
    )
  assert query_params.parse_community([#("min_lat", "x"), ..list.drop(box, 1)])
    == Error("min_lat must be a number")
  assert query_params.parse_community([#("min_lat", "-91"), ..list.drop(box, 1)])
    == Error("min_lat must be between -90.0 and 90.0")
  assert query_params.parse_community([
      #("min_lat", "-34.5"),
      #("max_lat", "-34.7"),
      ..list.drop(box, 2)
    ])
    == Error("min_lat must be less than or equal to max_lat")
  assert query_params.parse_community([
      #("min_lng", "-58.0"),
      #("max_lng", "-58.5"),
      ..list.take(box, 2)
    ])
    == Error("min_lng must be less than or equal to max_lng")
  assert query_params.parse_community([#("max_lng", "181"), ..list.take(box, 3)])
    == Error("max_lng must be between -180.0 and 180.0")
}

pub fn community_circle_test() {
  assert query_params.parse_community([
      #("lat", "-34.6"),
      #("lng", "-58.4"),
      #("radius_m", "1500"),
    ])
    == Ok(CommunityQuery(
      lost_only: False,
      limit: 200,
      area: community.Circle(
        latitude: -34.6,
        longitude: -58.4,
        radius_m: 1500.0,
      ),
    ))
  assert query_params.parse_community([#("lat", "-34.6"), #("lng", "-58.4")])
    == Error("radius_m is required together with lat, lng and radius_m")
  assert query_params.parse_community([
      #("lat", "-34.6"),
      #("lng", "-58.4"),
      #("radius_m", "0"),
    ])
    == Error("radius_m must be greater than 0 and at most 100000 metres")
  assert query_params.parse_community([
      #("lat", "-34.6"),
      #("lng", "-58.4"),
      #("radius_m", "100000.5"),
    ])
    == Error("radius_m must be greater than 0 and at most 100000 metres")
}

pub fn community_spatial_filters_are_exclusive_test() {
  assert query_params.parse_community([#("lat", "1"), #("min_lat", "1")])
    == Error(
      "Use either min_lat, max_lat, min_lng and max_lng, or lat, lng and radius_m, not both",
    )
}
