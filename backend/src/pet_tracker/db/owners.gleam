//// Owner accounts and their sessions.

import gleam/dynamic/decode.{type Decoder}
import gleam/option.{type Option}
import gleam/result
import gleam/string
import pet_tracker/db.{type DbError}
import pet_tracker/domain/owner.{
  type DemoAccount, type NewOwner, type Owner, DemoAccount, Owner,
}
import pet_tracker/domain/session_token
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// The columns decoded by `decoder`, in order. Never includes the password
/// hash.
const columns = "id::text, email, display_name, created_at, community_handle"

/// Why `register` did not create an account.
pub type RegisterError {
  /// Another owner already uses this email (`409`).
  EmailTaken
  /// The database rejected the normalised email (`400`). The API's own
  /// validation catches every ASCII case; this covers Unicode emails whose
  /// lowercase form differs between Gleam and PostgreSQL.
  EmailRejected
  RegisterFailed(DbError)
}

/// Create an owner and its first session in one transaction.
pub fn register(
  conn: pog.Connection,
  new: NewOwner,
  password_hash: String,
  token_hash: String,
) -> Result(Owner, RegisterError) {
  pog.transaction(conn, fn(tx) {
    use created <- result.try(insert(tx, new, password_hash))
    insert_session(tx, created.id, token_hash)
    |> result.replace(created)
    |> result.map_error(RegisterFailed)
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> RegisterFailed(db.QueryFailed(error))
    }
  })
}

fn insert(
  conn: pog.Connection,
  new: NewOwner,
  password_hash: String,
) -> Result(Owner, RegisterError) {
  let result =
    pog.query(
      "INSERT INTO owners (email, display_name, password_hash) "
      <> "VALUES ($1, $2, $3) ON CONFLICT (email) DO NOTHING RETURNING "
      <> columns,
    )
    |> pog.parameter(pog.text(new.email))
    |> pog.parameter(pog.text(new.display_name))
    |> pog.parameter(pog.text(password_hash))
    |> pog.returning(decoder())
    |> pog.execute(conn)
  case result {
    Error(pog.ConstraintViolated(constraint:, ..) as error) ->
      case string.ends_with(constraint, "owners_email_check") {
        True -> Error(EmailRejected)
        False -> Error(RegisterFailed(db.QueryFailed(error)))
      }
    _ ->
      case db.one(result, when_empty: db.Conflict) {
        Ok(created) -> Ok(created)
        Error(db.Conflict) -> Error(EmailTaken)
        Error(error) -> Error(RegisterFailed(error))
      }
  }
}

/// The owner with this (normalised) email and its password hash.
pub fn find_credentials(
  conn: pog.Connection,
  email: String,
) -> Result(#(Owner, String), DbError) {
  pog.query(
    "SELECT " <> columns <> ", password_hash FROM owners WHERE email = $1",
  )
  |> pog.parameter(pog.text(email))
  |> pog.returning({
    use found <- decode.then(decoder())
    use password_hash <- decode.field(5, decode.string)
    decode.success(#(found, password_hash))
  })
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Store a new session for an owner, first dropping that owner's expired
/// sessions so the table does not grow without bound.
pub fn start_session(
  conn: pog.Connection,
  owner_id: Uuid,
  token_hash: String,
) -> Result(Nil, DbError) {
  use _ <- result.try(
    pog.query(
      "DELETE FROM owner_sessions WHERE owner_id = $1 AND expires_at <= NOW()",
    )
    |> pog.parameter(db.uuid_param(owner_id))
    |> pog.execute(conn)
    |> result.map_error(db.QueryFailed),
  )
  insert_session(conn, owner_id, token_hash)
}

fn insert_session(
  conn: pog.Connection,
  owner_id: Uuid,
  token_hash: String,
) -> Result(Nil, DbError) {
  pog.query(
    "INSERT INTO owner_sessions (token_hash, owner_id, expires_at) "
    <> "VALUES ($1, $2, NOW() + make_interval(secs => $3))",
  )
  |> pog.parameter(pog.text(token_hash))
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.int(session_token.ttl_seconds))
  |> pog.execute(conn)
  |> result.replace(Nil)
  |> result.map_error(db.QueryFailed)
}

/// The owner of an unexpired session, or `NotFound`.
pub fn find_by_session(
  conn: pog.Connection,
  token_hash: String,
) -> Result(Owner, DbError) {
  pog.query(
    "SELECT o.id::text, o.email, o.display_name, o.created_at, o.community_handle
     FROM owner_sessions s
     JOIN owners o ON o.id = s.owner_id
     WHERE s.token_hash = $1 AND s.expires_at > NOW()",
  )
  |> pog.parameter(pog.text(token_hash))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Set (`Some`) or clear (`None`) an owner's public community handle.
/// `handle` must already be validated by `owner.validate_community_handle`.
pub fn update_community_handle(
  conn: pog.Connection,
  owner_id: Uuid,
  handle: Option(String),
) -> Result(Owner, DbError) {
  pog.query(
    "UPDATE owners SET community_handle = $2 WHERE id = $1 RETURNING "
    <> columns,
  )
  |> pog.parameter(db.uuid_param(owner_id))
  |> pog.parameter(pog.nullable(pog.text, handle))
  |> pog.returning(decoder())
  |> pog.execute(conn)
  |> db.one(when_empty: db.NotFound)
}

/// Delete a session. Deleting a session that no longer exists succeeds.
pub fn delete_session(
  conn: pog.Connection,
  token_hash: String,
) -> Result(Nil, DbError) {
  pog.query("DELETE FROM owner_sessions WHERE token_hash = $1")
  |> pog.parameter(pog.text(token_hash))
  |> pog.execute(conn)
  |> result.replace(Nil)
  |> result.map_error(db.QueryFailed)
}

/// The seeded demo accounts (emails ending in `owner.demo_email_suffix`)
/// with how many devices each owns, ordered by display name. Never reads
/// password hashes.
pub fn list_demo_accounts(
  conn: pog.Connection,
) -> Result(List(DemoAccount), DbError) {
  pog.query(
    "SELECT o.email, o.display_name, COUNT(d.id)::int
     FROM owners o
     LEFT JOIN devices d ON d.owner_id = o.id
     WHERE right(o.email, char_length($1)) = $1
     GROUP BY o.id, o.email, o.display_name
     ORDER BY o.display_name ASC, o.email ASC
     LIMIT 50",
  )
  |> pog.parameter(pog.text(owner.demo_email_suffix))
  |> pog.returning({
    use email <- decode.field(0, decode.string)
    use display_name <- decode.field(1, decode.string)
    use pet_count <- decode.field(2, decode.int)
    decode.success(DemoAccount(email:, display_name:, pet_count:))
  })
  |> pog.execute(conn)
  |> db.all
}

fn decoder() -> Decoder(Owner) {
  use id <- decode.field(0, uuid.decoder())
  use email <- decode.field(1, decode.string)
  use display_name <- decode.field(2, decode.string)
  use created_at <- decode.field(3, db.timestamptz_decoder())
  use community_handle <- decode.field(4, decode.optional(decode.string))
  decode.success(Owner(
    id:,
    email:,
    display_name:,
    created_at:,
    community_handle:,
  ))
}
