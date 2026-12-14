//// Telemetry ingestion pipeline.
////
//// A point is stored and evaluated against the device's safe zones inside a
//// single transaction, so the telemetry row, the per-zone state and any
//// alerts are committed together or not at all.

import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import pet_tracker/db.{type DbError}
import pet_tracker/db/alerts
import pet_tracker/db/devices
import pet_tracker/db/geofence as geofence_db
import pet_tracker/db/telemetry as telemetry_db
import pet_tracker/domain/alert.{type Alert}
import pet_tracker/domain/device.{type Device}
import pet_tracker/domain/geofence.{type ZoneStatus, ZoneState}
import pet_tracker/domain/telemetry.{type NewTelemetry, type Telemetry}
import pog

pub type Ingested {
  Ingested(
    telemetry: Telemetry,
    geofence_status: List(ZoneStatus),
    alerts_triggered: List(Alert),
  )
}

/// The JSON fields describing an ingested point. Shared by the
/// `POST /api/v1/telemetry` response and the WebSocket `telemetry` event so
/// both always carry the same shape.
pub fn to_json_fields(ingested: Ingested) -> List(#(String, Json)) {
  [
    #("telemetry", telemetry.to_json(ingested.telemetry)),
    #(
      "geofence_status",
      json.array(ingested.geofence_status, geofence.status_to_json),
    ),
    #("alerts_triggered", json.array(ingested.alerts_triggered, alert.to_json)),
  ]
}

/// Store a telemetry point and update geofence state.
///
/// Errors:
/// - `NotFound` when the device does not exist.
/// - `Conflict` when the device already reported a point with the same
///   `recorded_at`; geofences are not evaluated again in that case.
pub fn ingest(
  conn: pog.Connection,
  point: NewTelemetry,
) -> Result(Ingested, DbError) {
  pog.transaction(conn, fn(tx) {
    // Locking the device row serialises ingestion per device, which makes
    // the read-decide-write cycle on `safe_zone_states` race free.
    use device <- result.try(devices.lock(tx, point.device_id))
    use stored <- result.try(telemetry_db.insert(tx, point))
    use evaluations <- result.try(geofence_db.evaluate(
      tx,
      stored.device_id,
      stored.recorded_at,
    ))
    use alerts_triggered <- result.try(
      list.try_map(evaluations, apply_evaluation(tx, device, stored, _)),
    )
    Ok(Ingested(
      telemetry: stored,
      geofence_status: list.map(evaluations, fn(evaluation) {
        evaluation.status
      }),
      alerts_triggered: option.values(alerts_triggered),
    ))
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> db.QueryFailed(error)
    }
  })
}

fn apply_evaluation(
  tx: pog.Connection,
  device: Device,
  point: Telemetry,
  evaluation: geofence_db.Evaluation,
) -> Result(Option(Alert), DbError) {
  let status = evaluation.status
  let save_state = fn() {
    geofence_db.save_state(
      tx,
      device.id,
      status.safe_zone_id,
      ZoneState(is_inside: status.inside, updated_at: point.recorded_at),
    )
  }
  let decision =
    geofence.decide(
      prior: evaluation.prior,
      is_inside: status.inside,
      recorded_at: point.recorded_at,
    )
  case decision {
    geofence.IgnoreStale -> Ok(None)
    geofence.RecordInitial | geofence.Advance(alert: None) ->
      save_state() |> result.replace(None)
    geofence.Advance(alert: Some(alert_type)) -> {
      use _ <- result.try(save_state())
      alerts.insert(
        tx,
        alerts.NewAlert(
          device_id: device.id,
          safe_zone_id: status.safe_zone_id,
          alert_type:,
          message: alert.message(
            alert_type,
            device_name: device.name,
            zone_name: status.name,
            distance_m: status.distance_m,
          ),
          latitude: point.latitude,
          longitude: point.longitude,
          recorded_at: point.recorded_at,
        ),
      )
      |> result.map(Some)
    }
  }
}
