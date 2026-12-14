import gleam/json
import gleam/list
import gleam/time/timestamp
import pet_tracker/db
import pet_tracker/db/telemetry as telemetry_db
import pet_tracker/domain/query_params
import pet_tracker/domain/telemetry
import pet_tracker/domain/uuid
import pet_tracker/ingest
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
  case ingest.ingest(context.db, point) {
    Ok(ingested) -> {
      // The transaction has committed, so the point is safe to broadcast.
      pubsub.publish(context.pubsub, pubsub.TelemetryIngested(ingested))
      json.object(ingest.to_json_fields(ingested))
      |> web.json_response(201)
    }
    Error(db.NotFound) -> web.not_found("Device not found")
    Error(db.Conflict) ->
      web.conflict(
        "Telemetry for this device and recorded_at has already been received",
      )
    Error(error) -> web.database_error(error)
  }
}

/// `GET /api/v1/devices/:id/latest`
pub fn latest(context: Context, raw_id: String) -> Response {
  use device_id <- web.require_uuid(raw_id, "Device id")
  use _device <- web.require_device(context, device_id)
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
  use device_id <- web.require_uuid(raw_id, "Device id")
  use query <- web.require_valid(
    query_params.parse_history(wisp.get_query(request)),
  )
  use _device <- web.require_device(context, device_id)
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
