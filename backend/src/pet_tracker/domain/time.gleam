//// Timestamp formatting helpers. All timestamps are rendered in UTC.

import gleam/json.{type Json}
import gleam/time/calendar
import gleam/time/timestamp.{type Timestamp}

/// Format a timestamp as an RFC 3339 string in UTC, e.g. `2026-01-01T12:00:00Z`.
pub fn to_rfc3339(value: Timestamp) -> String {
  timestamp.to_rfc3339(value, calendar.utc_offset)
}

pub fn to_json(value: Timestamp) -> Json {
  json.string(to_rfc3339(value))
}
