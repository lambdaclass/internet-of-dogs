//// HTTP plumbing shared by all handlers: request context, middleware, JSON
//// request parsing and JSON responses.

import gleam/dynamic/decode.{type Decoder}
import gleam/erlang/process.{type Subject}
import gleam/http.{type Method}
import gleam/http/response
import gleam/json.{type Json}
import gleam/list
import gleam/string
import pet_tracker/db.{type DbError}
import pet_tracker/db/devices
import pet_tracker/domain/device.{type Device}
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/pubsub
import pog
import wisp.{type Request, type Response}

pub type Context {
  Context(
    db: pog.Connection,
    /// Live update broadcaster; handlers publish after successful writes.
    pubsub: Subject(pubsub.Message),
    /// Absolute path of `priv/static`, served under `/static`.
    static_dir: String,
  )
}

pub fn middleware(
  request: Request,
  handler: fn(Request) -> Response,
) -> Response {
  use <- wisp.log_request(request)
  use <- ensure_json_errors
  use <- wisp.rescue_crashes
  use request <- wisp.handle_head(request)
  handler(request)
}

/// Rewrite any non-JSON error response (for example the plain text 500 from
/// `wisp.rescue_crashes` or the 415 from `wisp.require_content_type`) into the
/// API's `{"error": "..."}` shape.
fn ensure_json_errors(handler: fn() -> Response) -> Response {
  let response = handler()
  let is_json = case response.get_header(response, "content-type") {
    Ok("application/json" <> _) -> True
    _ -> False
  }
  case response.status >= 400 && !is_json {
    False -> response
    True -> {
      let message = case response.body {
        wisp.Text(text) if text != "" -> text
        _ -> "Request failed"
      }
      wisp.json_body(response, json.to_string(error_body(message)))
    }
  }
}

// Responses ------------------------------------------------------------------

pub fn json_response(body: Json, status: Int) -> Response {
  wisp.json_response(json.to_string(body), status)
}

pub fn error_response(status: Int, message: String) -> Response {
  json_response(error_body(message), status)
}

fn error_body(message: String) -> Json {
  json.object([#("error", json.string(message))])
}

pub fn bad_request(message: String) -> Response {
  error_response(400, message)
}

pub fn not_found(message: String) -> Response {
  error_response(404, message)
}

pub fn conflict(message: String) -> Response {
  error_response(409, message)
}

/// Mark a response that carries a secret (a collar token) as not cacheable.
pub fn no_store(response: Response) -> Response {
  wisp.set_header(response, "cache-control", "no-store")
}

pub fn method_not_allowed(allowed: List(Method)) -> Response {
  wisp.method_not_allowed(allowed)
  |> wisp.json_body(json.to_string(error_body("Method not allowed")))
}

/// Fallback mapping for database errors a handler did not handle itself.
/// Unexpected failures are logged and reported as an opaque 500.
pub fn database_error(error: DbError) -> Response {
  case error {
    db.NotFound -> not_found("Not found")
    db.Conflict -> conflict("Conflict")
    db.QueryFailed(error) -> {
      wisp.log_error("Database query failed: " <> string.inspect(error))
      error_response(500, "Internal server error")
    }
  }
}

// Request helpers ------------------------------------------------------------

/// Parse a path segment as a UUID, responding with 400 when it is malformed.
pub fn require_uuid(
  raw: String,
  name: String,
  next: fn(Uuid) -> Response,
) -> Response {
  case uuid.parse(raw) {
    Ok(id) -> next(id)
    Error(Nil) -> bad_request(name <> " must be a valid UUID")
  }
}

/// Load a device, responding with 404 when it does not exist.
pub fn require_device(
  context: Context,
  id: Uuid,
  next: fn(Device) -> Response,
) -> Response {
  case devices.get(context.db, id) {
    Ok(device) -> next(device)
    Error(db.NotFound) -> not_found("Device not found")
    Error(error) -> database_error(error)
  }
}

/// Continue with a validated value, or respond with 400 and the message.
pub fn require_valid(
  result: Result(a, String),
  next: fn(a) -> Response,
) -> Response {
  case result {
    Ok(value) -> next(value)
    Error(message) -> bad_request(message)
  }
}

/// Read a JSON request body and decode it, responding with 415, 413 or 400
/// when the content type, size or shape is wrong.
pub fn require_json(
  request: Request,
  decoder: Decoder(a),
  next: fn(a) -> Response,
) -> Response {
  use <- wisp.require_content_type(request, "application/json")
  case wisp.read_body_bits(request) {
    Error(Nil) -> error_response(413, "Request body is too large")
    Ok(body) ->
      case json.parse_bits(body, decoder) {
        Ok(value) -> next(value)
        Error(json.UnableToDecode(errors)) ->
          bad_request(describe_decode_errors(errors))
        Error(_) -> bad_request("Request body must be valid JSON")
      }
  }
}

/// Turn decoder errors into a short message for API clients.
pub fn describe_decode_errors(errors: List(decode.DecodeError)) -> String {
  case list.first(errors) {
    Error(Nil) -> "Invalid request body"
    Ok(decode.DecodeError(expected:, found:, path:)) ->
      case path, found {
        [], _ -> "Request body must be a JSON object"
        _, "Nothing" -> "Missing required field: " <> string.join(path, ".")
        _, _ ->
          "Invalid field "
          <> string.join(path, ".")
          <> ": expected "
          <> describe_type(expected)
          <> ", got "
          <> describe_type(found)
      }
  }
}

fn describe_type(name: String) -> String {
  case name {
    "Float" -> "number"
    "Int" -> "integer"
    "String" -> "string"
    "Bool" -> "boolean"
    "Nil" -> "null"
    "List" -> "array"
    "Dict" -> "object"
    other -> other
  }
}
