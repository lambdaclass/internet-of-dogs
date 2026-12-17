//// An in-memory HTTP receiver for delivery tests, with no sockets.
////
//// It is an actor that answers every request from a script of responses
//// per delivery id, after checking the request with a channel-specific
//// `check` (a webhook signature, or VAPID plus RFC 8291 decryption) that
//// also extracts the delivery id. Like a well-behaved receiver, it processes
//// each delivery id at most once: retries of an alert it already processed
//// are acknowledged without processing it again.

import gleam/dict.{type Dict}
import gleam/erlang/process.{type Subject}
import gleam/list
import gleam/otp/actor
import pet_tracker/http_client.{type OutgoingRequest, type Response, Response}

pub type Step {
  /// Answer with this status and headers. A 2xx means the receiver
  /// processed the alert.
  Respond(status: Int, headers: List(#(String, String)))
  /// Process the alert, then lose the response (the connection resets), so
  /// the sender cannot know it arrived.
  ProcessThenDrop
}

pub type Report {
  Report(
    /// The delivery id of every accepted request, in order of arrival.
    received: List(String),
    /// Delivery ids processed, in order. Never contains duplicates.
    processed: List(String),
    /// Why requests that failed `check` were refused (with a 401).
    rejected: List(String),
  )
}

pub opaque type Message {
  Receive(request: OutgoingRequest, reply: Subject(Result(Response, String)))
  GetReport(reply: Subject(Report))
}

type State {
  State(
    check: fn(OutgoingRequest) -> Result(String, String),
    scripts: Dict(String, List(Step)),
    /// Played once a delivery id's script is exhausted.
    default: Step,
    report: Report,
  )
}

/// Start a receiver. `scripts` maps delivery ids to the responses of their
/// successive attempts.
pub fn start(
  check check: fn(OutgoingRequest) -> Result(String, String),
  scripts scripts: List(#(String, List(Step))),
  default default: Step,
) -> Subject(Message) {
  let assert Ok(started) =
    State(
      check:,
      scripts: dict.from_list(scripts),
      default:,
      report: Report(received: [], processed: [], rejected: []),
    )
    |> actor.new
    |> actor.on_message(handle_message)
    |> actor.start
  started.data
}

/// A `Sender` that delivers to this receiver.
pub fn sender(receiver: Subject(Message)) -> http_client.Sender {
  fn(request) { process.call(receiver, 5000, Receive(request, _)) }
}

pub fn report(receiver: Subject(Message)) -> Report {
  process.call(receiver, 5000, GetReport)
}

fn handle_message(state: State, message: Message) -> actor.Next(State, Message) {
  case message {
    GetReport(reply:) -> {
      process.send(reply, state.report)
      actor.continue(state)
    }
    Receive(request:, reply:) ->
      case state.check(request) {
        Error(reason) -> {
          process.send(
            reply,
            Ok(Response(status: 401, headers: [], body: <<>>)),
          )
          let report =
            Report(..state.report, rejected: [reason, ..state.report.rejected])
          actor.continue(State(..state, report:))
        }
        Ok(delivery_id) -> {
          let #(step, rest) = case dict.get(state.scripts, delivery_id) {
            Ok([step, ..rest]) -> #(step, rest)
            _ -> #(state.default, [])
          }
          let processes = case step {
            Respond(status:, ..) -> status >= 200 && status <= 299
            ProcessThenDrop -> True
          }
          let report = state.report
          let processed = case
            processes && !list.contains(report.processed, delivery_id)
          {
            True -> list.append(report.processed, [delivery_id])
            False -> report.processed
          }
          let report =
            Report(
              ..report,
              received: list.append(report.received, [delivery_id]),
              processed:,
            )
          process.send(reply, case step {
            Respond(status:, headers:) ->
              Ok(Response(status:, headers:, body: <<>>))
            ProcessThenDrop -> Error("connection reset by peer")
          })
          actor.continue(
            State(
              ..state,
              scripts: dict.insert(state.scripts, delivery_id, rest),
              report:,
            ),
          )
        }
      }
  }
}
