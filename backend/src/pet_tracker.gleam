//// Application entrypoint: loads configuration, starts the PostgreSQL pool,
//// applies pending database migrations, and only then starts the live-update
//// PubSub actor and the HTTP server.

import gleam/erlang/process
import gleam/int
import gleam/io
import gleam/list
import gleam/option.{None, Some}
import gleam/otp/static_supervisor as supervisor
import gleam/result
import mist
import pet_tracker/config
import pet_tracker/db
import pet_tracker/db/migrations
import pet_tracker/pubsub
import pet_tracker/router
import pet_tracker/web
import pet_tracker/ws
import pog
import wisp
import wisp/wisp_mist

pub fn main() -> Nil {
  wisp.configure_logger()

  let config = case config.load() |> result.try(check_production) {
    Ok(config) -> config
    Error(message) -> {
      io.println_error("Invalid configuration: " <> message)
      halt(1)
    }
  }

  let secret_key_base = case config.secret_key_base {
    Some(key) -> key
    None -> {
      wisp.log_warning(
        "SECRET_KEY_BASE is not set; using a random key (community map "
        <> "positions will change on every restart)",
      )
      wisp.random_string(64)
    }
  }

  // The pool and the PubSub actor register under these names; handlers reach
  // them through the named handles stored in the request context, which stay
  // valid across restarts.
  let pool_name = process.new_name("pet_tracker_db")
  let pubsub_name = process.new_name("pet_tracker_pubsub")
  let context =
    web.Context(
      db: pog.named_connection(pool_name),
      pubsub: process.named_subject(pubsub_name),
      static_dir: static_dir(),
      secret_key_base:,
      demo_mode: config.demo_mode,
      cookie_secure: config.cookie_secure,
    )

  // WebSocket routes are upgraded by mist directly; everything else goes
  // through wisp.
  let http_handler =
    router.handle_request(_, context)
    |> wisp_mist.handler(secret_key_base)
  let http_server =
    ws.handle_request(_, context, http_handler)
    |> mist.new
    |> mist.bind("0.0.0.0")
    |> mist.port(config.port)
    |> mist.supervised

  // The pool starts first, in its own supervisor, because migrations need it
  // before anything else may run.
  let assert Ok(_) =
    supervisor.new(supervisor.OneForOne)
    |> supervisor.add(db.pool(config, pool_name))
    |> supervisor.start
    as "failed to start the database connection pool"

  // The HTTP server only starts once the schema is up to date, so /health
  // never reports healthy and no request is served before that.
  migrate(context.db, migrations_dir())

  // OneForOne: a PubSub restart does not drop HTTP connections. Open
  // WebSockets monitor the PubSub actor and close when it exits, so clients
  // reconnect and subscribe to its replacement.
  let assert Ok(_) =
    supervisor.new(supervisor.OneForOne)
    |> supervisor.add(pubsub.supervised(pubsub_name))
    |> supervisor.add(http_server)
    |> supervisor.start
    as "failed to start the application supervision tree"

  process.sleep_forever()
}

/// How many times to try reaching the database before giving up on
/// migrations, one second apart. The pool connects asynchronously, so the
/// first attempt can run before any connection is ready.
const migration_attempts = 30

/// Apply pending migrations, or exit with status 1.
fn migrate(db: pog.Connection, directory: String) -> Nil {
  case run_migrations(db, directory, 1) {
    Ok(migrations.Summary(applied:, already_applied:)) -> {
      list.each(applied, fn(version) {
        wisp.log_info("Applied migration " <> version)
      })
      wisp.log_info(
        "Database schema is up to date: "
        <> int.to_string(list.length(applied))
        <> " migration(s) applied now, "
        <> int.to_string(already_applied)
        <> " already applied",
      )
    }
    Error(error) -> {
      io.println_error(
        "Database migration failed: " <> migrations.describe_error(error),
      )
      halt(1)
    }
  }
}

fn run_migrations(
  db: pog.Connection,
  directory: String,
  attempt: Int,
) -> Result(migrations.Summary, migrations.MigrationError) {
  case migrations.run(db, directory) {
    Error(migrations.DatabaseError(pog.ConnectionUnavailable))
      if attempt < migration_attempts
    -> {
      wisp.log_warning(
        "Database unavailable, retrying migrations in 1 s (attempt "
        <> int.to_string(attempt)
        <> " of "
        <> int.to_string(migration_attempts)
        <> ")",
      )
      process.sleep(1000)
      run_migrations(db, directory, attempt + 1)
    }
    result -> result
  }
}

/// Absolute path of the bundled `priv/migrations` directory.
fn migrations_dir() -> String {
  case wisp.priv_directory("pet_tracker") {
    Ok(priv) -> priv <> "/migrations"
    // migrations.run reports a clear error if this path does not exist either.
    Error(Nil) -> "priv/migrations"
  }
}

/// Absolute path of the bundled `priv/static` directory (the live map).
fn static_dir() -> String {
  case wisp.priv_directory("pet_tracker") {
    Ok(priv) -> priv <> "/static"
    Error(Nil) -> {
      wisp.log_warning(
        "priv directory not found; the live map will not be served",
      )
      "priv/static"
    }
  }
}

fn check_production(config: config.Config) -> Result(config.Config, String) {
  config.check_production(config) |> result.replace(config)
}

@external(erlang, "erlang", "halt")
fn halt(status: Int) -> a
