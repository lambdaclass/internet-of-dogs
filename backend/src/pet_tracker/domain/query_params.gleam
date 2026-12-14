//// Parsing and validation of URL query parameters for read endpoints.

import gleam/int
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/order
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/domain/validation

pub const default_history_limit = 500

pub const max_history_limit = 5000

pub const default_alerts_limit = 50

pub const max_alerts_limit = 500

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
