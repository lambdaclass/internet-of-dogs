//// Database connection pool and helpers shared by the query modules in
//// `pet_tracker/db/*`.
////
//// All queries are parameterised. UUIDs are sent as text (PostgreSQL infers
//// the `uuid` parameter type) and read back with an explicit `::text` cast.

import gleam/dynamic/decode.{type Decoder}
import gleam/erlang/process.{type Name}
import gleam/float
import gleam/otp/supervision.{type ChildSpecification}
import gleam/result
import gleam/time/calendar
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/config.{type Config}
import pet_tracker/domain/uuid.{type Uuid}
import pog

pub type DbError {
  /// The targeted record does not exist.
  NotFound
  /// The write would violate a uniqueness rule.
  Conflict
  /// The submitted geometry was rejected: PostGIS found a polygon invalid
  /// (`ST_IsValid`, or an area outside the accepted range), or a patch set
  /// fields of the other shape. Safe to return to API clients as a `400`.
  InvalidGeometry(String)
  /// Any other database failure.
  QueryFailed(pog.QueryError)
}

/// Child specification for the connection pool, to be added to the
/// application supervision tree.
pub fn pool(
  config: Config,
  name: Name(pog.Message),
) -> ChildSpecification(pog.Connection) {
  pog.default_config(pool_name: name)
  |> pog.host(config.db_host)
  |> pog.port(config.db_port)
  |> pog.database(config.db_name)
  |> pog.user(config.db_user)
  |> pog.password(config.db_password)
  |> pog.pool_size(config.db_pool_size)
  |> pog.supervised
}

/// Check that the database answers a trivial query.
pub fn ping(db: pog.Connection) -> Result(Nil, DbError) {
  pog.query("SELECT 1")
  |> pog.timeout(2000)
  |> pog.execute(db)
  |> result.replace(Nil)
  |> result.map_error(QueryFailed)
}

pub fn uuid_param(id: Uuid) -> pog.Value {
  pog.text(uuid.to_string(id))
}

/// Decode a `timestamptz` column.
///
/// pog asks pg_types to return timestamps as integer microseconds since the
/// Unix epoch, but pg_types 0.6 only honours that for `timestamp` columns:
/// `timestamptz` values arrive as a UTC `{{Year, Month, Day}, {Hour, Minute,
/// Second}}` tuple, where `Second` is a float when it has a fractional part.
/// Both representations are accepted.
pub fn timestamptz_decoder() -> Decoder(Timestamp) {
  decode.one_of(pog.timestamp_decoder(), [utc_datetime_decoder()])
}

fn utc_datetime_decoder() -> Decoder(Timestamp) {
  use year <- decode.subfield([0, 0], decode.int)
  use month <- decode.subfield([0, 1], decode.int)
  use day <- decode.subfield([0, 2], decode.int)
  use hours <- decode.subfield([1, 0], decode.int)
  use minutes <- decode.subfield([1, 1], decode.int)
  use microseconds <- decode.subfield([1, 2], seconds_in_microseconds())
  case calendar.month_from_int(month) {
    Ok(month) ->
      decode.success(timestamp.from_calendar(
        date: calendar.Date(year:, month:, day:),
        time: calendar.TimeOfDay(
          hours:,
          minutes:,
          seconds: microseconds / 1_000_000,
          nanoseconds: { microseconds % 1_000_000 } * 1000,
        ),
        offset: calendar.utc_offset,
      ))
    Error(Nil) -> decode.failure(timestamp.unix_epoch, "Timestamp")
  }
}

fn seconds_in_microseconds() -> Decoder(Int) {
  decode.one_of(decode.int |> decode.map(fn(seconds) { seconds * 1_000_000 }), [
    decode.float
    |> decode.map(fn(seconds) { float.round(seconds *. 1_000_000.0) }),
  ])
}

/// Return the only row of a query, or `when_empty` if no row matched.
pub fn one(
  result: Result(pog.Returned(a), pog.QueryError),
  when_empty when_empty: DbError,
) -> Result(a, DbError) {
  case result {
    Ok(pog.Returned(rows: [row, ..], ..)) -> Ok(row)
    Ok(pog.Returned(rows: [], ..)) -> Error(when_empty)
    Error(error) -> Error(QueryFailed(error))
  }
}

/// Return all rows of a query.
pub fn all(
  result: Result(pog.Returned(a), pog.QueryError),
) -> Result(List(a), DbError) {
  result
  |> result.map(fn(returned) { returned.rows })
  |> result.map_error(QueryFailed)
}

/// Succeed if the statement affected at least one row, else `NotFound`.
pub fn affected_some(
  result: Result(pog.Returned(a), pog.QueryError),
) -> Result(Nil, DbError) {
  case result {
    Ok(pog.Returned(count: 0, ..)) -> Error(NotFound)
    Ok(_) -> Ok(Nil)
    Error(error) -> Error(QueryFailed(error))
  }
}
