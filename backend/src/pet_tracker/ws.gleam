//// WebSocket endpoints for live updates.
////
//// `wisp` only handles plain HTTP requests, so `handle_request` sits in front
//// of the wisp handler: WebSocket routes are upgraded here with
//// `mist.websocket`, and every other request is passed on unchanged.
////
//// - `GET /api/v1/ws`: every event about the owner's devices, plus
////   community map events about other owners' pets.
//// - `GET /api/v1/devices/:id/ws`: only events about that device of the
////   owner.
////
//// Both require an owner session (the `pt_session` cookie, which browsers
//// send with the handshake, or `Authorization: Bearer pts_...`) and are
//// checked before upgrading: `401` without one, and `404` for a device the
//// owner does not have.
////
//// Each connection subscribes its own process to the PubSub actor. The
//// subscription is removed in `on_close`, and the PubSub actor also monitors
//// the connection, so a crashed connection cannot leak a subscriber.

import gleam/bytes_tree
import gleam/erlang/process.{type Pid, type Selector, type Subject}
import gleam/http
import gleam/http/request.{type Request}
import gleam/http/response.{type Response}
import gleam/int
import gleam/json
import gleam/option.{type Option, Some}
import gleam/string
import mist.{type Connection, type ResponseData}
import pet_tracker/db
import pet_tracker/db/devices
import pet_tracker/domain/owner.{type Owner}
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp

type State {
  State(pid: Pid, pubsub: Subject(pubsub.Message))
}

/// Messages a connection receives from outside the socket.
type Message {
  /// An event from the PubSub actor.
  Event(pubsub.Event)
  /// The PubSub actor exited. Its replacement starts without subscribers, so
  /// this connection would silently stop receiving events.
  PubSubDown
}

/// Handle WebSocket routes, delegating every other request to `next`.
pub fn handle_request(
  request: Request(Connection),
  context: Context,
  next: fn(Request(Connection)) -> Response(ResponseData),
) -> Response(ResponseData) {
  case request.path_segments(request) {
    ["api", "v1", "ws"] -> {
      use <- log_request(request)
      use <- require_get(request)
      use <- require_same_origin(request)
      use owner <- require_owner(request, context)
      use <- require_upgrade(request)
      upgrade(
        request,
        context,
        pubsub.OwnerFeed(owner_id: owner.id, include_community: True),
      )
    }
    ["api", "v1", "devices", raw_id, "ws"] -> {
      use <- log_request(request)
      use <- require_get(request)
      use <- require_same_origin(request)
      use owner <- require_owner(request, context)
      use device_id <- require_device(context, owner, raw_id)
      use <- require_upgrade(request)
      upgrade(
        request,
        context,
        pubsub.OwnerDeviceOnly(owner_id: owner.id, device_id:),
      )
    }
    _ -> next(request)
  }
}

// Pre-upgrade checks -----------------------------------------------------------

/// Log in the same format as `wisp.log_request`.
fn log_request(
  request: Request(Connection),
  handler: fn() -> Response(ResponseData),
) -> Response(ResponseData) {
  let response = handler()
  // On success mist has already written `101 Switching Protocols` to the
  // socket; the returned response is only a marker.
  let status = case response.body {
    mist.Websocket -> 101
    _ -> response.status
  }
  wisp.log_info(
    int.to_string(status)
    <> " "
    <> string.uppercase(http.method_to_string(request.method))
    <> " "
    <> request.path,
  )
  response
}

fn require_get(
  request: Request(Connection),
  next: fn() -> Response(ResponseData),
) -> Response(ResponseData) {
  case request.method {
    http.Get -> next()
    _ -> reject(web.method_not_allowed([http.Get]))
  }
}

fn require_same_origin(
  request: Request(Connection),
  next: fn() -> Response(ResponseData),
) -> Response(ResponseData) {
  let origin = request.get_header(request, "origin")
  let host = request.get_header(request, "host")
  case is_same_origin(origin:, host:) {
    True -> next()
    False ->
      reject(web.error_response(
        403,
        "Cross-origin WebSocket connections are not allowed",
      ))
  }
}

/// Whether a WebSocket handshake may proceed, given its `Origin` and `Host`
/// headers (see `web.is_same_origin`). Without this check any web page could
/// open a socket to a locally running backend with the owner's session
/// cookie and read live pet positions (cross-site WebSocket hijacking).
pub fn is_same_origin(
  origin origin: Result(String, Nil),
  host host: Result(String, Nil),
) -> Bool {
  web.is_same_origin(origin:, host:)
}

fn require_owner(
  request: Request(Connection),
  context: Context,
  next: fn(Owner) -> Response(ResponseData),
) -> Response(ResponseData) {
  case web.authenticate(context, request.method, request.headers) {
    Ok(session) -> next(session.owner)
    Error(response) -> reject(response)
  }
}

/// Resolve a device of `owner`. Another owner's device is `404`, exactly
/// like a device that does not exist.
fn require_device(
  context: Context,
  owner: Owner,
  raw_id: String,
  next: fn(Uuid) -> Response(ResponseData),
) -> Response(ResponseData) {
  case uuid.parse(raw_id) {
    Error(Nil) -> reject(web.bad_request("Device id must be a valid UUID"))
    Ok(id) ->
      case devices.get_owned(context.db, id, owner.id) {
        Ok(_device) -> next(id)
        Error(db.NotFound) -> reject(web.not_found("Device not found"))
        Error(error) -> reject(web.database_error(error))
      }
  }
}

/// Answer plain HTTP requests to a WebSocket route with a JSON error rather
/// than mist's empty `400`.
fn require_upgrade(
  request: Request(Connection),
  next: fn() -> Response(ResponseData),
) -> Response(ResponseData) {
  let is_upgrade = case request.get_header(request, "upgrade") {
    Ok(value) -> string.contains(string.lowercase(value), "websocket")
    Error(Nil) -> False
  }
  case is_upgrade {
    True -> next()
    False ->
      web.error_response(426, "Expected a WebSocket upgrade request")
      |> response.set_header("upgrade", "websocket")
      |> reject
  }
}

/// Convert a JSON error response built with the `web` helpers into a mist
/// response.
fn reject(response: wisp.Response) -> Response(ResponseData) {
  let body = case response.body {
    wisp.Text(text) -> bytes_tree.from_string(text)
    wisp.Bytes(bytes) -> bytes
    wisp.File(..) -> bytes_tree.new()
  }
  response.set_body(response, mist.Bytes(body))
}

// Connection -------------------------------------------------------------------

fn upgrade(
  request: Request(Connection),
  context: Context,
  filter: pubsub.Filter,
) -> Response(ResponseData) {
  mist.websocket(
    request:,
    on_init: fn(connection) { init(connection, context.pubsub, filter) },
    handler: handle_message,
    on_close: fn(state: State) { pubsub.unsubscribe(state.pubsub, state.pid) },
  )
}

fn init(
  connection: mist.WebsocketConnection,
  pubsub_subject: Subject(pubsub.Message),
  filter: pubsub.Filter,
) -> #(State, Option(Selector(Message))) {
  let pid = process.self()
  let events = process.new_subject()

  // Watch the PubSub actor so this connection closes (and the client
  // reconnects and subscribes again) if it is ever restarted.
  let assert Ok(pubsub_pid) = process.subject_owner(pubsub_subject)
    as "PubSub actor is not running"
  let pubsub_monitor = process.monitor(pubsub_pid)

  // Synchronous: once it returns, every later event reaches this process, so
  // clients can rely on receiving everything published after `connected`.
  pubsub.subscribe(pubsub_subject, pid:, subject: events, filter:)
  let _ = mist.send_text_frame(connection, frame("connected"))

  let selector =
    process.new_selector()
    |> process.select_map(events, Event)
    |> process.select_specific_monitor(pubsub_monitor, fn(_down) { PubSubDown })
  #(State(pid:, pubsub: pubsub_subject), Some(selector))
}

fn handle_message(
  state: State,
  message: mist.WebsocketMessage(Message),
  connection: mist.WebsocketConnection,
) -> mist.Next(State, Message) {
  case message {
    mist.Custom(Event(event)) ->
      send(state, connection, json.to_string(pubsub.event_to_json(event)))
    mist.Custom(PubSubDown) -> mist.stop()
    // Application-level heartbeat, for clients that cannot send protocol
    // pings (browsers). Protocol pings are answered by mist itself.
    mist.Text("ping") -> send(state, connection, frame("pong"))
    mist.Text(_) | mist.Binary(_) -> mist.continue(state)
    mist.Closed | mist.Shutdown -> mist.stop()
  }
}

fn send(
  state: State,
  connection: mist.WebsocketConnection,
  text: String,
) -> mist.Next(State, Message) {
  case mist.send_text_frame(connection, text) {
    Ok(Nil) -> mist.continue(state)
    Error(_) -> mist.stop()
  }
}

/// A frame that carries only a `type`, such as `connected` or `pong`.
fn frame(event_type: String) -> String {
  json.to_string(json.object([#("type", json.string(event_type))]))
}
