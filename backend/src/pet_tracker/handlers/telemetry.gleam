import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/db
import pet_tracker/db/telemetry as telemetry_db
import pet_tracker/delivery_worker
import pet_tracker/domain/alert
import pet_tracker/domain/community
import pet_tracker/domain/device_config
import pet_tracker/domain/device_token
import pet_tracker/domain/geofence
import pet_tracker/domain/query_params
import pet_tracker/domain/telemetry
import pet_tracker/domain/telemetry_batch
import pet_tracker/domain/uuid
import pet_tracker/ingest.{type Outcome}
import pet_tracker/pubsub
import pet_tracker/web.{type Context}
import wisp.{type Request, type Response}

/// `POST /api/v1/telemetry`
pub fn create(request: Request, context: Context) -> Response {
  use payload <- web.require_json(request, telemetry.request_decoder())
  use point <- web.require_valid(telemetry.validate(
    payload,
    now: timestamp.system_time(),
  ))
  use outcome <- require_ingested(ingest.ingest(
    context.db,
    point.device_id,
    [point],
    device_token.from_headers(request.headers),
    delivery_max_attempts: context.delivery_max_attempts,
  ))
  let config = #("config", device_config.to_json(outcome.config))
  case outcome.accepted {
    [ingested, ..] -> {
      // The transaction has committed, so the point is safe to broadcast.
      publish(context, outcome)
      json.object(list.append(ingest.to_json_fields(ingested), [config]))
      |> web.json_response(201)
    }
    [] ->
      json.object([
        #(
          "error",
          json.string(
            "Telemetry for this device and recorded_at has already been received",
          ),
        ),
        config,
      ])
      |> web.json_response(409)
  }
}

/// `POST /api/v1/telemetry/batch`
pub fn create_batch(request: Request, context: Context) -> Response {
  use payload <- web.require_json(request, telemetry_batch.request_decoder())
  let now = timestamp.system_time()
  use batch <- web.require_valid(telemetry_batch.validate(payload, now:))
  use outcome <- require_ingested(ingest.ingest(
    context.db,
    batch.device_id,
    telemetry_batch.in_chronological_order(batch.points, now:),
    device_token.from_headers(request.headers),
    delivery_max_attempts: context.delivery_max_attempts,
  ))
  let counts = [
    #("accepted", json.int(list.length(outcome.accepted))),
    #("duplicates", json.int(outcome.duplicates)),
  ]
  let config = #("config", device_config.to_json(outcome.config))
  case list.last(outcome.accepted) {
    Error(Nil) ->
      json.object([
        #(
          "error",
          json.string(
            "All telemetry points in batch have already been received",
          ),
        ),
        ..list.append(counts, [config])
      ])
      |> web.json_response(409)
    Ok(newest) -> {
      publish(context, outcome)
      json.object(
        list.flatten([
          counts,
          [
            #(
              "telemetry",
              json.array(outcome.accepted, fn(ingested) {
                telemetry.to_json(ingested.telemetry)
              }),
            ),
            #(
              "geofence_status",
              json.array(newest.geofence_status, geofence.status_to_json),
            ),
            #(
              "alerts_triggered",
              json.array(
                list.flat_map(outcome.accepted, fn(ingested) {
                  ingested.alerts_triggered
                }),
                alert.to_json,
              ),
            ),
            config,
          ],
        ]),
      )
      |> web.json_response(201)
    }
  }
}

/// Broadcast a committed upload: one private `telemetry` event per stored
/// point (oldest first, so live clients draw the trail and alerts in order)
/// to the device's owner, then, if the device's last location moved and
/// other owners may see it, one `community_pet_updated` with its sanitized,
/// possibly approximate, position. Devices without an owner publish nothing.
///
/// If the upload raised alerts, the delivery worker is woken up to send
/// their Web Push and webhook deliveries, enqueued by the same transaction.
fn publish(context: Context, outcome: Outcome) -> Nil {
  case outcome.owner_id {
    None -> Nil
    Some(owner_id) -> {
      case
        list.any(outcome.accepted, fn(ingested) {
          ingested.alerts_triggered != []
        })
      {
        True -> delivery_worker.notify(context.delivery_worker)
        False -> Nil
      }
      list.each(outcome.accepted, fn(ingested) {
        pubsub.publish(
          context.pubsub,
          pubsub.TelemetryIngested(owner_id, ingested),
        )
      })
      let pet = case outcome.community {
        Some(snapshot) ->
          community.from_device_snapshot(snapshot, context.secret_key_base)
        None -> None
      }
      case pet {
        Some(pet) ->
          pubsub.publish(
            context.pubsub,
            pubsub.CommunityPetUpdated(owner_id:, pet:),
          )
        None -> Nil
      }
    }
  }
}

fn require_ingested(
  result: Result(Outcome, ingest.IngestError),
  next: fn(Outcome) -> Response,
) -> Response {
  case result {
    Ok(outcome) -> next(outcome)
    Error(error) -> ingest_error_response(error)
  }
}

/// The response for an ingestion failure. The device is checked before the
/// token, so an unknown device is `404` whether or not a token was sent. The
/// status codes are part of the collar protocol
/// (`protocol/vectors/status_outcomes.json`).
pub fn ingest_error_response(error: ingest.IngestError) -> Response {
  case error {
    ingest.UnknownDevice -> web.not_found("Device not found")
    ingest.MissingToken ->
      web.error_response(401, "Missing device token")
      |> wisp.set_header("www-authenticate", "Bearer")
    ingest.InvalidToken -> web.error_response(403, "Invalid device token")
    ingest.DatabaseFailure(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id/latest`
pub fn latest(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_id, "Device id")
  use _device <- web.require_owned_device(context, owner, device_id)
  case telemetry_db.latest(context.db, device_id) {
    Ok(point) ->
      json.object([#("telemetry", telemetry.to_json(point))])
      |> web.json_response(200)
    Error(db.NotFound) -> web.not_found("No telemetry found for device")
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id/history?from=&to=&limit=`
pub fn history(request: Request, context: Context, raw_id: String) -> Response {
  use owner <- web.require_owner(request, context)
  use device_id <- web.require_uuid(raw_id, "Device id")
  use query <- web.require_valid(
    query_params.parse_history(wisp.get_query(request)),
  )
  use _device <- web.require_owned_device(context, owner, device_id)
  case telemetry_db.history(context.db, device_id, query) {
    Ok(points) ->
      json.object([
        #("device_id", uuid.to_json(device_id)),
        #("count", json.int(list.length(points))),
        #("points", json.array(points, telemetry.to_json)),
      ])
      |> web.json_response(200)
    Error(error) -> web.database_error(error)
  }
}
