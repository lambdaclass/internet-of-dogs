import gleam/json
import pet_tracker/db
import pet_tracker/web.{type Context}
import wisp.{type Response}

/// `GET /health`: reports whether the database is reachable.
pub fn show(context: Context) -> Response {
  let #(status, body) = case db.ping(context.db) {
    Ok(Nil) -> #(200, health_body("ok", "connected"))
    Error(_) -> #(503, health_body("degraded", "disconnected"))
  }
  web.json_response(body, status)
}

fn health_body(status: String, database: String) -> json.Json {
  json.object([
    #("status", json.string(status)),
    #("database", json.string(database)),
  ])
}
