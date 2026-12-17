//// HTTP plumbing shared by all handlers: request context, middleware, JSON
//// request parsing and JSON responses.

import gleam/dynamic/decode.{type Decoder}
import gleam/erlang/process.{type Subject}
import gleam/http.{type Method}
import gleam/http/response
import gleam/int
import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/string
import gleam/uri
import pet_tracker/db.{type DbError}
import pet_tracker/db/devices
import pet_tracker/db/owners
import pet_tracker/delivery_worker
import pet_tracker/domain/device.{type Device}
import pet_tracker/domain/owner.{type Owner, type Session, Session}
import pet_tracker/domain/session_token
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
    /// Keys the community map's location fuzzing (and wisp's signing).
    secret_key_base: String,
    /// Reported by `GET /api/v1/auth/me` so the dashboard can offer demo
    /// accounts.
    demo_mode: Bool,
    /// Whether the session cookie carries the `Secure` attribute.
    cookie_secure: Bool,
    /// The alert delivery worker; telemetry handlers wake it up after
    /// storing alerts.
    delivery_worker: Subject(delivery_worker.Message),
    /// The base64url VAPID public key browsers subscribe with, `None` when
    /// Web Push is disabled.
    vapid_public_key: Option(String),
    /// Whether webhook URLs and push endpoints may use `http://`.
    allow_insecure_delivery_urls: Bool,
    /// Attempts per alert delivery before it is dead lettered.
    delivery_max_attempts: Int,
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

/// The response for a request without a valid owner session.
pub fn unauthorized() -> Response {
  error_response(401, "Authentication required")
  |> wisp.set_header("www-authenticate", "Bearer")
}

/// Mark a response that carries a secret (a collar or session token) as not
/// cacheable.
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
    db.InvalidGeometry(message) -> bad_request(message)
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

/// Load a device of `owner`, responding with 404 when it does not exist or
/// belongs to another owner, so device ids of other owners cannot be probed.
pub fn require_owned_device(
  context: Context,
  owner: Owner,
  id: Uuid,
  next: fn(Device) -> Response,
) -> Response {
  case devices.get_owned(context.db, id, owner.id) {
    Ok(device) -> next(device)
    Error(db.NotFound) -> not_found("Device not found")
    Error(error) -> database_error(error)
  }
}

// Owner authentication -----------------------------------------------------------

/// Continue with the authenticated owner, or respond with 401.
pub fn require_owner(
  request: Request,
  context: Context,
  next: fn(Owner) -> Response,
) -> Response {
  use session <- require_session(request, context)
  next(session.owner)
}

/// Continue with the authenticated session, or respond with the error from
/// `authenticate`.
pub fn require_session(
  request: Request,
  context: Context,
  next: fn(Session) -> Response,
) -> Response {
  case authenticate(context, request.method, request.headers) {
    Ok(session) -> next(session)
    Error(response) -> response
  }
}

/// Resolve the owner session presented in request headers.
///
/// The token comes from `Authorization: Bearer pts_...` or the `pt_session`
/// cookie (see `session_token.from_headers`); only its SHA-256 digest is
/// looked up, and only unexpired sessions count. Missing, malformed,
/// unknown and expired tokens, and collar `ptk_` tokens, all get the same
/// `401`.
///
/// Browsers attach the cookie to every same-site request, so a state
/// changing request authenticated by the cookie must also come from this
/// origin when it has an `Origin` header (`403` otherwise). Bearer tokens
/// are never sent automatically, so they need no such check.
pub fn authenticate(
  context: Context,
  method: Method,
  headers: List(#(String, String)),
) -> Result(Session, Response) {
  case session_token.from_headers(headers) {
    None -> Error(unauthorized())
    Some(credential) -> {
      let safe_method = method == http.Get || method == http.Head
      case
        credential.source == session_token.SessionCookie
        && !safe_method
        && !is_same_origin(
          origin: list.key_find(headers, "origin"),
          host: list.key_find(headers, "host"),
        )
      {
        True -> Error(error_response(403, "Cross-origin request rejected"))
        False -> {
          let token_hash = session_token.hash(credential.token)
          case owners.find_by_session(context.db, token_hash) {
            Ok(found) -> Ok(Session(owner: found, token_hash:))
            Error(db.NotFound) -> Error(unauthorized())
            Error(error) -> Error(database_error(error))
          }
        }
      }
    }
  }
}

/// Whether a browser request may proceed, given its `Origin` and `Host`
/// headers.
///
/// Browsers do not apply CORS to WebSockets or to cookies on simple
/// requests, so without this check another web page could act with the
/// owner's session cookie (cross-site WebSocket hijacking, CSRF). Browsers
/// always send `Origin` on WebSocket handshakes and state changing requests;
/// requests without it come from scripts and other non-browser clients and
/// are allowed.
pub fn is_same_origin(
  origin origin: Result(String, Nil),
  host host: Result(String, Nil),
) -> Bool {
  case origin, host {
    Error(Nil), _ -> True
    Ok(origin), Ok(host) ->
      case uri.parse(origin) {
        Ok(uri.Uri(host: Some(origin_host), port:, ..)) ->
          string.lowercase(authority(origin_host, port))
          == string.lowercase(host)
        _ -> False
      }
    Ok(_), Error(Nil) -> False
  }
}

fn authority(host: String, port: Option(Int)) -> String {
  case port {
    Some(port) -> host <> ":" <> int.to_string(port)
    None -> host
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

/// Like `require_json`, for endpoints whose body is optional: an empty body
/// (with any or no content type) continues with `empty`; a non-empty body
/// must be JSON that decodes with `decoder`.
pub fn optional_json(
  request: Request,
  decoder: Decoder(a),
  empty: a,
  next: fn(a) -> Response,
) -> Response {
  case wisp.read_body_bits(request) {
    Error(Nil) -> error_response(413, "Request body is too large")
    Ok(<<>>) -> next(empty)
    Ok(body) -> {
      use <- wisp.require_content_type(request, "application/json")
      case json.parse_bits(body, decoder) {
        Ok(value) -> next(value)
        Error(json.UnableToDecode(errors)) ->
          bad_request(describe_decode_errors(errors))
        Error(_) -> bad_request("Request body must be valid JSON")
      }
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
