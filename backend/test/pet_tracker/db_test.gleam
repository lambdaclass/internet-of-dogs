import gleam/dynamic
import gleam/dynamic/decode
import gleam/time/timestamp
import pet_tracker/db

/// Build the `{{Year, Month, Day}, {Hour, Minute, Second}}` tuple that
/// pg_types returns for `timestamptz` columns.
fn datetime(
  date: #(Int, Int, Int),
  time: #(Int, Int, dynamic.Dynamic),
) -> dynamic.Dynamic {
  dynamic.array([
    dynamic.array([
      dynamic.int(date.0),
      dynamic.int(date.1),
      dynamic.int(date.2),
    ]),
    dynamic.array([dynamic.int(time.0), dynamic.int(time.1), time.2]),
  ])
}

pub fn timestamptz_from_whole_seconds_test() {
  let value = datetime(#(2026, 1, 1), #(0, 0, dynamic.int(5)))
  assert decode.run(value, db.timestamptz_decoder())
    == Ok(timestamp.from_unix_seconds(1_767_225_605))
}

pub fn timestamptz_from_fractional_seconds_test() {
  let value = datetime(#(2026, 1, 1), #(12, 30, dynamic.float(5.123456)))
  assert decode.run(value, db.timestamptz_decoder())
    == Ok(timestamp.from_unix_seconds_and_nanoseconds(
      1_767_225_600 + 12 * 3600 + 30 * 60 + 5,
      123_456_000,
    ))
}

pub fn timestamptz_from_integer_microseconds_test() {
  let value = dynamic.int(1_767_225_600_000_001)
  assert decode.run(value, db.timestamptz_decoder())
    == Ok(timestamp.from_unix_seconds_and_nanoseconds(1_767_225_600, 1000))
}

pub fn timestamptz_rejects_invalid_month_test() {
  let value = datetime(#(2026, 13, 1), #(0, 0, dynamic.int(0)))
  let assert Error(_) = decode.run(value, db.timestamptz_decoder())
}
