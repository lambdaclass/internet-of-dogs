//// Versioned SQL migrations, applied automatically at startup.
////
//// Migrations are plain SQL files in `priv/migrations/` named
//// `NNN_description.sql`: a unique three-digit number, an underscore and a
//// description made of lowercase ASCII letters, digits and underscores. They
//// run in file name order, and each one runs at most once per database.
////
//// `run` applies every pending migration inside a single transaction that
//// first takes a transaction-scoped advisory lock (`pg_advisory_xact_lock`):
////
//// - concurrent API instances serialise instead of racing;
//// - PostgreSQL releases the lock on commit or rollback, so it can never leak
////   into a pooled connection the way a session-level lock would;
//// - if any statement fails, nothing is applied or recorded.
////
//// Applied migrations are recorded in `schema_migrations` with the SHA-256
//// checksum of their file. If an applied file changes later, `run` fails with
//// `ChecksumMismatch` instead of silently ignoring the edit.

import exception
import gleam/bit_array
import gleam/bool
import gleam/crypto
import gleam/dict.{type Dict}
import gleam/dynamic/decode
import gleam/int
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import pog
import simplifile

/// Key of the advisory lock that serialises migration runs. Its bytes spell
/// `pet_migr` in ASCII, which keeps it recognisable in `pg_locks`.
const lock_key = 0x7065745F6D696772

pub type Migration {
  Migration(
    /// File name without `.sql`, e.g. `001_initial_schema`. This is the key
    /// recorded in `schema_migrations`.
    version: String,
    /// The three-digit prefix of the file name, e.g. `001`.
    number: String,
    /// Lowercase hexadecimal SHA-256 digest of the file contents.
    checksum: String,
    /// The statements of the file, in order.
    statements: List(String),
  )
}

/// Outcome of a successful `run`.
pub type Summary {
  Summary(
    /// Versions applied by this run, in order.
    applied: List(String),
    /// Number of migrations that had already been applied before this run.
    already_applied: Int,
  )
}

pub type MigrationError {
  /// The migrations directory could not be listed.
  DirectoryUnreadable(path: String, reason: String)
  /// The migrations directory contains no `.sql` files.
  NoMigrations(path: String)
  /// A `.sql` file name does not match `NNN_description.sql`.
  InvalidFileName(file_name: String)
  /// A migration file could not be read, for example because it is not
  /// valid UTF-8.
  FileUnreadable(path: String, reason: String)
  /// Two migration files share the same number.
  DuplicateNumber(number: String, first: String, second: String)
  /// A migration file contains no SQL statements.
  EmptyMigration(version: String)
  /// A migration begins or ends a transaction itself. That would commit part
  /// of the run early and release the advisory lock, so it is rejected.
  TransactionControl(version: String, statement: String)
  /// An applied migration file was modified after it was applied.
  ChecksumMismatch(version: String, expected: String, actual: String)
  /// A pending migration reuses the number of a different migration that is
  /// already applied, typically because an applied file was renamed.
  NumberAlreadyApplied(version: String, applied_version: String)
  /// A statement failed. The whole run was rolled back.
  StatementFailed(
    version: String,
    statement_index: Int,
    statement: String,
    error: pog.QueryError,
  )
  /// A database error outside migration statements: checking out a
  /// connection, taking the lock, or reading or writing `schema_migrations`.
  DatabaseError(pog.QueryError)
  /// The database driver raised instead of returning an error, most likely
  /// because a statement returned a value of a type it cannot decode (such
  /// as `void`). The transaction was never committed.
  Crashed(reason: String)
}

// Running ---------------------------------------------------------------------

/// Load the migrations in `directory` and apply the pending ones.
pub fn run(
  db: pog.Connection,
  directory: String,
) -> Result(Summary, MigrationError) {
  use migrations <- result.try(load(directory))
  // pgo raises, instead of returning an error, when a statement returns a
  // value it cannot decode. pog attempts a rollback before the crash reaches
  // us, and the transaction was never committed either way, so report the
  // crash like any other failure.
  case exception.rescue(fn() { apply(db, migrations) }) {
    Ok(outcome) -> outcome
    Error(crash) -> Error(Crashed(reason: string.inspect(crash)))
  }
}

fn apply(
  db: pog.Connection,
  migrations: List(Migration),
) -> Result(Summary, MigrationError) {
  pog.transaction(db, fn(tx) {
    use _ <- result.try(lock(tx))
    use _ <- result.try(create_tracking_table(tx))
    use applied <- result.try(applied_checksums(tx))
    use to_apply <- result.try(pending(migrations, applied))
    use _ <- result.try(list.try_each(to_apply, apply_migration(tx, _)))
    Ok(Summary(
      applied: list.map(to_apply, fn(migration) { migration.version }),
      already_applied: list.length(migrations) - list.length(to_apply),
    ))
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> DatabaseError(error)
    }
  })
}

/// Wait for the migration lock. It is released when the transaction ends.
fn lock(tx: pog.Connection) -> Result(Nil, MigrationError) {
  // pg_advisory_xact_lock returns `void`, a type pgo cannot decode, so it is
  // called in FROM and a plain integer is selected instead.
  pog.query("SELECT 1 FROM pg_advisory_xact_lock($1)")
  |> pog.parameter(pog.int(lock_key))
  |> pog.execute(tx)
  |> result.replace(Nil)
  |> result.map_error(DatabaseError)
}

fn create_tracking_table(tx: pog.Connection) -> Result(Nil, MigrationError) {
  pog.query(
    "CREATE TABLE IF NOT EXISTS schema_migrations (
       version    TEXT PRIMARY KEY,
       checksum   TEXT NOT NULL,
       applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
     )",
  )
  |> pog.execute(tx)
  |> result.replace(Nil)
  |> result.map_error(DatabaseError)
}

/// The `version -> checksum` pairs recorded in `schema_migrations`.
fn applied_checksums(
  tx: pog.Connection,
) -> Result(Dict(String, String), MigrationError) {
  let row = {
    use version <- decode.field(0, decode.string)
    use checksum <- decode.field(1, decode.string)
    decode.success(#(version, checksum))
  }
  pog.query("SELECT version, checksum FROM schema_migrations")
  |> pog.returning(row)
  |> pog.execute(tx)
  |> result.map(fn(returned) { dict.from_list(returned.rows) })
  |> result.map_error(DatabaseError)
}

fn apply_migration(
  tx: pog.Connection,
  migration: Migration,
) -> Result(Nil, MigrationError) {
  use _ <- result.try(
    migration.statements
    |> list.index_map(fn(statement, index) { #(index + 1, statement) })
    |> list.try_each(fn(entry) {
      let #(statement_index, statement) = entry
      pog.query(statement)
      |> pog.execute(tx)
      |> result.map_error(fn(error) {
        StatementFailed(
          version: migration.version,
          statement_index:,
          statement:,
          error:,
        )
      })
    }),
  )
  pog.query("INSERT INTO schema_migrations (version, checksum) VALUES ($1, $2)")
  |> pog.parameter(pog.text(migration.version))
  |> pog.parameter(pog.text(migration.checksum))
  |> pog.execute(tx)
  |> result.replace(Nil)
  |> result.map_error(DatabaseError)
}

// Planning --------------------------------------------------------------------

/// The migrations that still have to run, in order, given the
/// `version -> checksum` pairs already recorded in `schema_migrations`.
///
/// Fails with `ChecksumMismatch` if an applied migration's file changed, and
/// with `NumberAlreadyApplied` if a pending migration reuses the number of a
/// different applied one (a renamed file would otherwise run a second time).
/// Recorded versions with no matching file are ignored, so an older build
/// can still start against a database migrated by a newer one.
pub fn pending(
  migrations: List(Migration),
  applied: Dict(String, String),
) -> Result(List(Migration), MigrationError) {
  let applied_numbers =
    applied
    |> dict.keys
    |> list.map(fn(version) { #(string.slice(version, 0, 3), version) })
    |> dict.from_list
  migrations
  |> list.try_fold([], fn(to_apply, migration) {
    case dict.get(applied, migration.version) {
      Ok(checksum) if checksum == migration.checksum -> Ok(to_apply)
      Ok(checksum) ->
        Error(ChecksumMismatch(
          version: migration.version,
          expected: checksum,
          actual: migration.checksum,
        ))
      Error(Nil) ->
        case dict.get(applied_numbers, migration.number) {
          Ok(applied_version) ->
            Error(NumberAlreadyApplied(
              version: migration.version,
              applied_version:,
            ))
          Error(Nil) -> Ok([migration, ..to_apply])
        }
    }
  })
  |> result.map(list.reverse)
}

// Loading ---------------------------------------------------------------------

/// Read and validate the `.sql` files in `directory`, ordered by file name.
/// Other files are ignored.
pub fn load(directory: String) -> Result(List(Migration), MigrationError) {
  use entries <- result.try(
    simplifile.read_directory(directory)
    |> result.map_error(fn(error) {
      DirectoryUnreadable(
        path: directory,
        reason: simplifile.describe_error(error),
      )
    }),
  )
  use files <- result.try(
    entries
    |> list.filter(string.ends_with(_, ".sql"))
    |> list.try_map(fn(file_name) {
      let path = directory <> "/" <> file_name
      simplifile.read(path)
      |> result.map(fn(contents) { #(file_name, contents) })
      |> result.map_error(fn(error) {
        FileUnreadable(path:, reason: simplifile.describe_error(error))
      })
    }),
  )
  case files {
    [] -> Error(NoMigrations(path: directory))
    _ -> from_files(files)
  }
}

/// Validate migrations given as `#(file_name, contents)` pairs and order them
/// by file name (byte order, which equals numeric order for three-digit
/// prefixes).
pub fn from_files(
  files: List(#(String, String)),
) -> Result(List(Migration), MigrationError) {
  use migrations <- result.try(
    files
    |> list.sort(fn(a, b) { string.compare(a.0, b.0) })
    |> list.try_map(fn(file) { parse(file.0, file.1) }),
  )
  use _ <- result.try(check_unique_numbers(migrations))
  Ok(migrations)
}

fn parse(
  file_name: String,
  contents: String,
) -> Result(Migration, MigrationError) {
  use #(number, version) <- result.try(parse_file_name(file_name))
  let statements = split_statements(contents)
  use <- bool.guard(statements == [], Error(EmptyMigration(version:)))
  use _ <- result.try(case list.find(statements, is_transaction_control) {
    Ok(statement) -> Error(TransactionControl(version:, statement:))
    Error(Nil) -> Ok(Nil)
  })
  Ok(Migration(version:, number:, checksum: checksum(contents), statements:))
}

/// Split `NNN_description.sql` into its number and its version (the file
/// name without `.sql`): `001_initial_schema.sql` gives
/// `#("001", "001_initial_schema")`.
pub fn parse_file_name(
  file_name: String,
) -> Result(#(String, String), MigrationError) {
  let version = string.drop_end(file_name, 4)
  let valid = case
    string.ends_with(file_name, ".sql"),
    bit_array.from_string(version)
  {
    True, <<number:bytes-size(3), "_":utf8, description:bytes>> ->
      all_bytes(number, is_digit)
      && description != <<>>
      && all_bytes(description, is_description_byte)
    _, _ -> False
  }
  case valid {
    True -> Ok(#(string.slice(version, 0, 3), version))
    False -> Error(InvalidFileName(file_name:))
  }
}

/// Migrations are sorted by file name, so files sharing a number are
/// adjacent.
fn check_unique_numbers(
  migrations: List(Migration),
) -> Result(Nil, MigrationError) {
  case migrations {
    [first, second, ..] if first.number == second.number ->
      Error(DuplicateNumber(
        number: first.number,
        first: first.version,
        second: second.version,
      ))
    [_, ..rest] -> check_unique_numbers(rest)
    [] -> Ok(Nil)
  }
}

/// Lowercase hexadecimal SHA-256 digest of a migration file's contents.
pub fn checksum(contents: String) -> String {
  crypto.hash(crypto.Sha256, bit_array.from_string(contents))
  |> bit_array.base16_encode
  |> string.lowercase
}

/// Whether a statement starts or ends a transaction (`BEGIN`, `COMMIT`, ...).
fn is_transaction_control(statement: String) -> Bool {
  let bytes = bit_array.from_string(statement)
  let keyword =
    bit_array.slice(bytes, 0, count_leading_letters(bytes, 0))
    |> result.try(bit_array.to_string)
    |> result.unwrap("")
    |> string.uppercase
  list.contains(
    ["ABORT", "BEGIN", "COMMIT", "END", "ROLLBACK", "START"],
    keyword,
  )
}

fn count_leading_letters(bytes: BitArray, count: Int) -> Int {
  case bytes {
    <<byte, rest:bytes>> ->
      case is_letter(byte) {
        True -> count_leading_letters(rest, count + 1)
        False -> count
      }
    _ -> count
  }
}

// Statement splitting ---------------------------------------------------------

/// Split a SQL script into its statements.
///
/// pog sends queries with PostgreSQL's extended query protocol, which accepts
/// one statement per query, so migration files are split on top-level
/// semicolons. Semicolons inside these constructs do not split:
///
/// - string constants: `'...'` (with `''` escapes) and `E'...'` (which also
///   allow backslash escapes);
/// - quoted identifiers: `"..."` (with `""` escapes);
/// - dollar-quoted strings: `$$...$$` and `$tag$...$tag$`;
/// - comments: `-- ...` up to the end of the line, and `/* ... */`, which
///   nest as in PostgreSQL.
///
/// Each statement spans from its first token to its last one, so surrounding
/// whitespace and comments are dropped (comments inside a statement are
/// kept), and empty or comment-only chunks disappear. An unterminated quote
/// or comment runs to the end of the script and is kept, so PostgreSQL
/// reports the syntax error instead of the SQL being silently discarded.
///
/// SQL-standard function bodies (`BEGIN ATOMIC ... END`) are not supported;
/// use a dollar-quoted body instead.
pub fn split_statements(sql: String) -> List(String) {
  let bytes = bit_array.from_string(sql)
  scan(bytes, 0, Splitter(sql: bytes, span: None, statements: []))
}

// The splitter works on bytes. Every delimiter is ASCII, and bytes of
// multi-byte UTF-8 characters are never ASCII, so statement boundaries always
// fall between characters.

type Splitter {
  Splitter(
    /// The whole script, which statements are sliced from.
    sql: BitArray,
    /// Byte range `#(start, end)` from the first to the last token of the
    /// current statement, if it has any token yet.
    span: Option(#(Int, Int)),
    /// Completed statements, most recent first.
    statements: List(String),
  )
}

fn scan(rest: BitArray, position: Int, splitter: Splitter) -> List(String) {
  case rest {
    <<";":utf8, after:bytes>> ->
      scan(after, position + 1, end_statement(splitter))
    <<"--":utf8, after:bytes>> -> {
      let #(after, end) = skip_line(after, position + 2)
      scan(after, end, splitter)
    }
    <<"/*":utf8, after:bytes>> ->
      case skip_block_comment(after, position + 2, 1) {
        Ok(#(after, end)) -> scan(after, end, splitter)
        Error(end) -> scan(<<>>, end, add_token(splitter, position, end))
      }
    <<"E'":utf8, after:bytes>> | <<"e'":utf8, after:bytes>> ->
      token(splitter, position, skip_quoted(after, position + 2, 0x27, True))
    <<"'":utf8, after:bytes>> ->
      token(splitter, position, skip_quoted(after, position + 1, 0x27, False))
    <<"\"":utf8, after:bytes>> ->
      token(splitter, position, skip_quoted(after, position + 1, 0x22, False))
    <<"$":utf8, after:bytes>> ->
      case dollar_tag_length(after, 0) {
        Ok(tag_length) -> {
          let delimiter_length = tag_length + 2
          let delimiter =
            bit_array.slice(rest, 0, delimiter_length) |> result.unwrap(<<>>)
          let body = drop_bytes(rest, delimiter_length)
          token(
            splitter,
            position,
            skip_dollar_quoted(body, position + delimiter_length, delimiter),
          )
        }
        // A `$` that does not open a dollar quote, e.g. a parameter (`$1`).
        Error(Nil) -> token(splitter, position, #(after, position + 1))
      }
    <<byte, after:bytes>> ->
      case is_space(byte), is_word_byte(byte) {
        True, _ -> scan(after, position + 1, splitter)
        // Keywords, identifiers and numbers are consumed whole, so a `$`
        // inside an identifier such as `price$usd` never opens a dollar
        // quote, and `E'` is only recognised at the start of a token.
        False, True -> token(splitter, position, skip_word(after, position + 1))
        False, False -> token(splitter, position, #(after, position + 1))
      }
    _ -> list.reverse(end_statement(splitter).statements)
  }
}

/// Record a token spanning `[start, end)` and continue after it.
fn token(splitter: Splitter, start: Int, next: #(BitArray, Int)) -> List(String) {
  let #(rest, end) = next
  scan(rest, end, add_token(splitter, start, end))
}

fn add_token(splitter: Splitter, start: Int, end: Int) -> Splitter {
  let span = case splitter.span {
    None -> #(start, end)
    Some(#(first, _)) -> #(first, end)
  }
  Splitter(..splitter, span: Some(span))
}

fn end_statement(splitter: Splitter) -> Splitter {
  case splitter.span {
    None -> splitter
    Some(#(start, end)) -> {
      let assert Ok(statement) =
        bit_array.slice(splitter.sql, start, end - start)
        |> result.try(bit_array.to_string)
        as "statement boundaries always fall between UTF-8 characters"
      Splitter(..splitter, span: None, statements: [
        statement,
        ..splitter.statements
      ])
    }
  }
}

/// Skip a `--` comment, including its trailing newline.
fn skip_line(rest: BitArray, position: Int) -> #(BitArray, Int) {
  case rest {
    <<"\n":utf8, after:bytes>> -> #(after, position + 1)
    <<_, after:bytes>> -> skip_line(after, position + 1)
    _ -> #(rest, position)
  }
}

/// Skip the rest of a `/* ... */` comment, which may contain nested ones.
/// Returns the end of the script if the comment is not terminated.
fn skip_block_comment(
  rest: BitArray,
  position: Int,
  depth: Int,
) -> Result(#(BitArray, Int), Int) {
  case rest {
    <<"*/":utf8, after:bytes>> if depth == 1 -> Ok(#(after, position + 2))
    <<"*/":utf8, after:bytes>> ->
      skip_block_comment(after, position + 2, depth - 1)
    <<"/*":utf8, after:bytes>> ->
      skip_block_comment(after, position + 2, depth + 1)
    <<_, after:bytes>> -> skip_block_comment(after, position + 1, depth)
    _ -> Error(position)
  }
}

/// Skip the rest of a quoted string or identifier closed by `quote`. A
/// doubled quote is an escaped quote and, when `backslashes` is set, a
/// backslash escapes the next byte.
fn skip_quoted(
  rest: BitArray,
  position: Int,
  quote: Int,
  backslashes: Bool,
) -> #(BitArray, Int) {
  case rest {
    <<byte, next, after:bytes>> if byte == quote && next == quote ->
      skip_quoted(after, position + 2, quote, backslashes)
    <<byte, after:bytes>> if byte == quote -> #(after, position + 1)
    <<0x5C, _, after:bytes>> if backslashes ->
      skip_quoted(after, position + 2, quote, backslashes)
    <<_, after:bytes>> -> skip_quoted(after, position + 1, quote, backslashes)
    _ -> #(rest, position)
  }
}

/// Length of the tag of a dollar quote whose opening `$` was just consumed:
/// `$$` has an empty tag and `$body$` has tag `body`. Tags follow identifier
/// rules but cannot contain `$` or start with a digit.
fn dollar_tag_length(rest: BitArray, length: Int) -> Result(Int, Nil) {
  case rest {
    <<"$":utf8, _:bytes>> -> Ok(length)
    <<byte, after:bytes>> ->
      case is_tag_start_byte(byte) || length > 0 && is_digit(byte) {
        True -> dollar_tag_length(after, length + 1)
        False -> Error(Nil)
      }
    _ -> Error(Nil)
  }
}

/// Skip the body of a dollar-quoted string up to and including its closing
/// `delimiter`.
fn skip_dollar_quoted(
  rest: BitArray,
  position: Int,
  delimiter: BitArray,
) -> #(BitArray, Int) {
  case bit_array.starts_with(rest, delimiter), rest {
    True, _ -> {
      let length = bit_array.byte_size(delimiter)
      #(drop_bytes(rest, length), position + length)
    }
    False, <<_, after:bytes>> ->
      skip_dollar_quoted(after, position + 1, delimiter)
    False, _ -> #(rest, position)
  }
}

fn skip_word(rest: BitArray, position: Int) -> #(BitArray, Int) {
  case rest {
    <<byte, after:bytes>> ->
      case is_word_byte(byte) {
        True -> skip_word(after, position + 1)
        False -> #(rest, position)
      }
    _ -> #(rest, position)
  }
}

fn drop_bytes(bytes: BitArray, count: Int) -> BitArray {
  bit_array.slice(bytes, count, bit_array.byte_size(bytes) - count)
  |> result.unwrap(<<>>)
}

fn all_bytes(bytes: BitArray, predicate: fn(Int) -> Bool) -> Bool {
  case bytes {
    <<byte, rest:bytes>> -> predicate(byte) && all_bytes(rest, predicate)
    _ -> True
  }
}

fn is_space(byte: Int) -> Bool {
  // Space, \t, \n, \v, \f and \r.
  byte == 0x20 || { byte >= 0x09 && byte <= 0x0D }
}

fn is_digit(byte: Int) -> Bool {
  byte >= 0x30 && byte <= 0x39
}

fn is_letter(byte: Int) -> Bool {
  { byte >= 0x41 && byte <= 0x5A } || { byte >= 0x61 && byte <= 0x7A }
}

/// Bytes that may start a dollar-quote tag: letters, `_`, and any non-ASCII
/// byte (PostgreSQL allows non-ASCII letters in identifiers).
fn is_tag_start_byte(byte: Int) -> Bool {
  is_letter(byte) || byte == 0x5F || byte >= 0x80
}

/// Bytes of keywords, identifiers and numbers.
fn is_word_byte(byte: Int) -> Bool {
  is_tag_start_byte(byte) || is_digit(byte) || byte == 0x24
}

fn is_description_byte(byte: Int) -> Bool {
  { byte >= 0x61 && byte <= 0x7A } || is_digit(byte) || byte == 0x5F
}

// Errors ----------------------------------------------------------------------

/// A one-line, human-readable description of a migration error.
pub fn describe_error(error: MigrationError) -> String {
  case error {
    DirectoryUnreadable(path:, reason:) ->
      "cannot read the migrations directory " <> path <> ": " <> reason
    NoMigrations(path:) -> "no .sql migration files found in " <> path
    InvalidFileName(file_name:) ->
      "invalid migration file name "
      <> file_name
      <> ": expected NNN_description.sql (three digits, an underscore, then "
      <> "lowercase letters, digits or underscores)"
    FileUnreadable(path:, reason:) ->
      "cannot read migration file " <> path <> ": " <> reason
    DuplicateNumber(number:, first:, second:) ->
      "migrations " <> first <> " and " <> second <> " share number " <> number
    EmptyMigration(version:) ->
      "migration " <> version <> " contains no SQL statements"
    TransactionControl(version:, statement:) ->
      "migration "
      <> version
      <> " must not control the transaction ("
      <> preview(statement)
      <> "); every run is already wrapped in one transaction"
    ChecksumMismatch(version:, expected:, actual:) ->
      "migration "
      <> version
      <> " was modified after it was applied (recorded checksum "
      <> expected
      <> ", file checksum "
      <> actual
      <> "); restore the file and add a new migration instead"
    NumberAlreadyApplied(version:, applied_version:) ->
      "migration "
      <> version
      <> " reuses the number of applied migration "
      <> applied_version
      <> "; applied migrations must not be renamed"
    StatementFailed(version:, statement_index:, statement:, error:) ->
      "migration "
      <> version
      <> " failed at statement "
      <> int.to_string(statement_index)
      <> " ("
      <> preview(statement)
      <> "): "
      <> describe_query_error(error)
      <> "; the run was rolled back and no migration was applied"
    DatabaseError(error) -> describe_query_error(error)
    Crashed(reason:) ->
      "the migration run crashed and nothing was committed ("
      <> reason
      <> "). The usual cause is a statement returning a type the driver "
      <> "cannot decode, such as void: call such functions as "
      <> "`SELECT 1 FROM f(...)` or with PERFORM inside a DO block"
  }
}

fn describe_query_error(error: pog.QueryError) -> String {
  case error {
    pog.PostgresqlError(code:, name:, message:) ->
      "PostgreSQL error " <> code <> " (" <> name <> "): " <> message
    pog.ConstraintViolated(message:, constraint:, detail:) ->
      "constraint " <> constraint <> " violated: " <> message <> " " <> detail
    pog.ConnectionUnavailable -> "no database connection available"
    pog.QueryTimeout -> "query timed out"
    other -> string.inspect(other)
  }
}

/// A statement on one line, truncated to 80 characters.
fn preview(statement: String) -> String {
  let line =
    statement
    |> string.split("\n")
    |> list.map(string.trim)
    |> string.join(" ")
  case string.length(line) > 80 {
    True -> string.slice(line, 0, 77) <> "..."
    False -> line
  }
}
