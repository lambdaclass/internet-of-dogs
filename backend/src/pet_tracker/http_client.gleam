//// Outgoing HTTP POST requests, used by the alert delivery worker.
////
//// `send` goes through OTP's built-in `httpc` and `ssl`
//// (`pet_tracker_http_ffi`): redirects are never followed and HTTPS peers
//// are verified against the system CA store. The worker takes a `Sender`
//// function instead of calling `send` directly, so tests can drive the
//// whole delivery pipeline against an in-memory receiver without sockets.

import gleam/bit_array
import gleam/list
import gleam/string

/// A request the delivery worker wants to make. Header names are lowercase;
/// `content-type` goes in `content_type`, not in `headers`.
pub type OutgoingRequest {
  OutgoingRequest(
    url: String,
    headers: List(#(String, String)),
    content_type: String,
    body: BitArray,
  )
}

/// A response from a receiver. Header names are lowercase.
pub type Response {
  Response(status: Int, headers: List(#(String, String)), body: BitArray)
}

/// Sends a request: the response, whatever its status, or a transport
/// error (DNS, connection, TLS, timeout) as a readable message.
pub type Sender =
  fn(OutgoingRequest) -> Result(Response, String)

/// How long a delivery request may take, connection included.
pub const default_timeout_ms = 10_000

/// Send a request with `httpc`, waiting at most `timeout_ms`.
pub fn send(
  request: OutgoingRequest,
  timeout_ms timeout_ms: Int,
) -> Result(Response, String) {
  post(
    request.url,
    request.headers,
    request.content_type,
    request.body,
    timeout_ms,
  )
  |> unwrap_response
}

/// The `Sender` used in production: `send` with `default_timeout_ms`.
pub fn sender() -> Sender {
  send(_, timeout_ms: default_timeout_ms)
}

/// The first value of a response header (`name` in lowercase).
pub fn header(response: Response, name: String) -> Result(String, Nil) {
  list.key_find(response.headers, name)
}

/// A short, printable excerpt of a response body for error messages.
pub fn body_excerpt(response: Response) -> String {
  case bit_array.to_string(response.body) {
    Ok(text) -> string.slice(string.trim(text), 0, 200)
    Error(Nil) -> ""
  }
}

fn unwrap_response(
  result: Result(#(Int, List(#(String, String)), BitArray), String),
) -> Result(Response, String) {
  case result {
    Ok(#(status, headers, body)) -> Ok(Response(status:, headers:, body:))
    Error(reason) -> Error(reason)
  }
}

@external(erlang, "pet_tracker_http_ffi", "post")
fn post(
  url: String,
  headers: List(#(String, String)),
  content_type: String,
  body: BitArray,
  timeout_ms: Int,
) -> Result(#(Int, List(#(String, String)), BitArray), String)
