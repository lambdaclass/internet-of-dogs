//// Application entrypoint: loads configuration and starts the supervision
//// tree with the PostgreSQL pool, the live-update PubSub actor and the HTTP
//// server.

import gleam/erlang/process
import gleam/io
import gleam/option.{None, Some}
import gleam/otp/static_supervisor as supervisor
import mist
import pet_tracker/config
import pet_tracker/db
import pet_tracker/pubsub
import pet_tracker/router
import pet_tracker/web
import pet_tracker/ws
import pog
import wisp
import wisp/wisp_mist

pub fn main() -> Nil {
  wisp.configure_logger()

  let config = case config.load() {
    Ok(config) -> config
    Error(message) -> {
      io.println_error("Invalid configuration: " <> message)
      halt(1)
    }
  }

  let secret_key_base = case config.secret_key_base {
    Some(key) -> key
    None -> {
      wisp.log_warning("SECRET_KEY_BASE is not set; using a random key")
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

  // OneForOne: a PubSub restart does not drop HTTP connections. Open
  // WebSockets monitor the PubSub actor and close when it exits, so clients
  // reconnect and subscribe to its replacement.
  let assert Ok(_) =
    supervisor.new(supervisor.OneForOne)
    |> supervisor.add(db.pool(config, pool_name))
    |> supervisor.add(pubsub.supervised(pubsub_name))
    |> supervisor.add(http_server)
    |> supervisor.start
    as "failed to start the application supervision tree"

  process.sleep_forever()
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

@external(erlang, "erlang", "halt")
fn halt(status: Int) -> a
