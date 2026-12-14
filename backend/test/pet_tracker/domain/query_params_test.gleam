import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/query_params.{HistoryQuery}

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
