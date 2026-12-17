//// Telemetry ingestion pipeline, shared by single and batch uploads.
////
//// Everything an upload does happens in one transaction: lock the device
//// row, check the collar token, then for each point (oldest first) store
//// it, evaluate it against the device's safe zones and battery tier, and
//// record any alerts, enqueueing one delivery per push subscription and
//// active webhook of the device's owner for each (the `alert_deliveries`
//// outbox). Finally the newest stored point becomes the device's
//// `last_location` if it is newer than the current one, and the public
//// community projection (`devices.community_*`) is recomputed from it; the
//// projection is only rewritten when what other owners see changes (see
//// `community.has_published_change`). The telemetry rows, per-zone state,
//// battery tier, alerts, their deliveries, last location and projection are
//// committed together or not at all.

import gleam/json.{type Json}
import gleam/list
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/time/timestamp.{type Timestamp}
import pet_tracker/db.{type DbError}
import pet_tracker/db/alerts
import pet_tracker/db/deliveries
import pet_tracker/db/devices
import pet_tracker/db/geofence as geofence_db
import pet_tracker/db/telemetry as telemetry_db
import pet_tracker/domain/alert.{type Alert}
import pet_tracker/domain/battery.{type BatteryTier}
import pet_tracker/domain/community.{
  type CommunityDiff, CommunityUnchanged, LastLocation,
}
import pet_tracker/domain/device.{type Device}
import pet_tracker/domain/device_config.{type DeviceConfig}
import pet_tracker/domain/device_token
import pet_tracker/domain/geofence.{type ZoneStatus, ZoneState}
import pet_tracker/domain/safe_zone
import pet_tracker/domain/telemetry.{type NewTelemetry, type Telemetry}
import pet_tracker/domain/uuid.{type Uuid}
import pog

/// One stored telemetry point and what it triggered.
pub type Ingested {
  Ingested(
    telemetry: Telemetry,
    geofence_status: List(ZoneStatus),
    alerts_triggered: List(Alert),
  )
}

/// The result of a committed upload.
pub type Outcome {
  Outcome(
    /// Stored points, oldest first.
    accepted: List(Ingested),
    /// Points skipped because the device already reported that
    /// `recorded_at`. Geofences and battery are not evaluated for them.
    duplicates: Int,
    /// The device's current configuration, piggybacked on the response.
    config: DeviceConfig,
    /// The device's owner, `None` for devices registered before owners
    /// existed. Live events go to this owner only.
    owner_id: Option(Uuid),
    /// How the upload changed what other owners see of the device.
    /// `CommunityUnchanged` unless it advanced the device's last location
    /// *and* that changed the published projection.
    community: CommunityDiff,
  )
}

pub type IngestError {
  /// The device does not exist (`404`).
  UnknownDevice
  /// The device has a token and the request carries none (`401`).
  MissingToken
  /// The request carries a token that does not match (`403`).
  InvalidToken
  /// Any other database failure (`500`).
  DatabaseFailure(DbError)
}

/// The battery tier as known while a transaction walks through the points.
type BatteryState {
  BatteryState(tier: BatteryTier, updated_at: Option(Timestamp))
}

/// The JSON fields describing an ingested point. Shared by the REST
/// ingestion responses and the WebSocket `telemetry` event so both always
/// carry the same shape.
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

/// Store points uploaded by a collar and evaluate geofences and battery tier
/// for each of them.
///
/// `points` must all belong to `device_id` and are processed in the given
/// order; batch uploads sort them oldest first beforehand. `token` is the
/// collar token presented with the request, if any. `secret_key_base` keys
/// the approximate community positions, `now` decides whether a lost report
/// has expired, and every alert's deliveries get `delivery_max_attempts`
/// attempts.
pub fn ingest(
  conn: pog.Connection,
  device_id: Uuid,
  points: List(NewTelemetry),
  token: Option(String),
  secret_key_base secret_key_base: String,
  now now: Timestamp,
  delivery_max_attempts delivery_max_attempts: Int,
) -> Result(Outcome, IngestError) {
  pog.transaction(conn, fn(tx) {
    // Locking the device row serialises ingestion per device, which makes
    // the read-decide-write cycles on `safe_zone_states` and the battery
    // tier race free.
    use locked <- result.try(
      devices.lock(tx, device_id)
      |> result.map_error(fn(error) {
        case error {
          db.NotFound -> UnknownDevice
          error -> DatabaseFailure(error)
        }
      }),
    )
    use _ <- result.try(authorize(locked, token))
    store_all(tx, locked, points, secret_key_base, now, delivery_max_attempts)
    |> result.map_error(DatabaseFailure)
  })
  |> result.map_error(fn(error) {
    case error {
      pog.TransactionRolledBack(error) -> error
      pog.TransactionQueryError(error) -> DatabaseFailure(db.QueryFailed(error))
    }
  })
}

/// Check the collar token against the locked device's stored digest.
fn authorize(
  locked: devices.Locked,
  token: Option(String),
) -> Result(Nil, IngestError) {
  case
    device_token.authorize(expected_hash: locked.token_hash, provided: token)
  {
    device_token.Authorized -> Ok(Nil)
    device_token.MissingToken -> Error(MissingToken)
    device_token.InvalidToken -> Error(InvalidToken)
  }
}

fn store_all(
  tx: pog.Connection,
  locked: devices.Locked,
  points: List(NewTelemetry),
  secret_key_base: String,
  now: Timestamp,
  max_attempts: Int,
) -> Result(Outcome, DbError) {
  let device = locked.device
  let initial =
    BatteryState(
      tier: device.battery_tier,
      updated_at: locked.battery_tier_updated_at,
    )
  use #(battery_state, accepted, duplicates) <- result.try(
    list.try_fold(points, #(initial, [], 0), fn(acc, point) {
      let #(battery_state, accepted, duplicates) = acc
      use stored <- result.try(store_point(
        tx,
        device,
        battery_state,
        point,
        max_attempts,
      ))
      case stored {
        None -> Ok(#(battery_state, accepted, duplicates + 1))
        Some(#(ingested, battery_state)) ->
          Ok(#(battery_state, [ingested, ..accepted], duplicates))
      }
    }),
  )
  // The tier is written once per upload, after the last point moved it.
  use _ <- result.try(case battery_state == initial, battery_state.updated_at {
    False, Some(updated_at) ->
      devices.save_battery_tier(tx, device.id, battery_state.tier, updated_at)
    _, _ -> Ok(Nil)
  })
  // `accepted` is newest first, so its head is the newest stored point.
  use community <- result.try(case accepted {
    [newest, ..] ->
      advance_last_location(tx, locked, newest.telemetry, secret_key_base, now)
    [] -> Ok(CommunityUnchanged)
  })
  Ok(Outcome(
    accepted: list.reverse(accepted),
    duplicates:,
    config: device.config,
    owner_id: device.owner_id,
    community:,
  ))
}

/// Make `point` the device's last location unless it already has a newer
/// one, and if it moved, refresh what other owners see of the device.
///
/// The projection is recomputed from the new fix and stored only when it
/// changes what other owners see. A non-lost pet that stays in its cell
/// therefore keeps its stored projection, including `community_recorded_at`,
/// and the upload publishes nothing. An expired lost report counts as not
/// lost, so the first fix after expiry also takes the exact position down.
fn advance_last_location(
  tx: pog.Connection,
  locked: devices.Locked,
  point: Telemetry,
  secret_key_base: String,
  now: Timestamp,
) -> Result(CommunityDiff, DbError) {
  let device = locked.device
  use update <- result.try(devices.advance_last_location(
    tx,
    device.id,
    point.latitude,
    point.longitude,
    point.recorded_at,
  ))
  case update {
    devices.Unchanged -> Ok(CommunityUnchanged)
    devices.Advanced -> {
      let moved =
        devices.Locked(
          ..locked,
          last_location: Some(LastLocation(
            latitude: point.latitude,
            longitude: point.longitude,
            recorded_at: point.recorded_at,
          )),
        )
      let next = devices.project(moved, device, now, secret_key_base)
      use _ <- result.try(case community.needs_update(locked.community, next) {
        True -> devices.save_community_projection(tx, device.id, next)
        False -> Ok(Nil)
      })
      devices.diff(tx, device.id, locked.community, next)
    }
  }
}

/// Store one point and evaluate it. Returns `None` for a duplicate.
fn store_point(
  tx: pog.Connection,
  device: Device,
  battery_state: BatteryState,
  point: NewTelemetry,
  max_attempts: Int,
) -> Result(Option(#(Ingested, BatteryState)), DbError) {
  case telemetry_db.insert(tx, point) {
    Error(db.Conflict) -> Ok(None)
    Error(error) -> Error(error)
    Ok(stored) -> {
      use evaluations <- result.try(geofence_db.evaluate(
        tx,
        stored.device_id,
        stored.recorded_at,
      ))
      use zone_alerts <- result.try(
        list.try_map(evaluations, apply_evaluation(
          tx,
          device,
          stored,
          _,
          max_attempts,
        )),
      )
      use #(battery_alert, battery_state) <- result.try(apply_battery(
        tx,
        device,
        battery_state,
        stored,
        max_attempts,
      ))
      let ingested =
        Ingested(
          telemetry: stored,
          geofence_status: list.map(evaluations, fn(evaluation) {
            evaluation.status
          }),
          alerts_triggered: list.append(
            option.values(zone_alerts),
            option.values([battery_alert]),
          ),
        )
      Ok(Some(#(ingested, battery_state)))
    }
  }
}

fn apply_evaluation(
  tx: pog.Connection,
  device: Device,
  point: Telemetry,
  evaluation: geofence_db.Evaluation,
  max_attempts: Int,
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
      insert_alert(
        tx,
        device,
        max_attempts,
        alerts.NewAlert(
          device_id: device.id,
          safe_zone_id: Some(status.safe_zone_id),
          alert_type:,
          message: alert.message(
            alert_type,
            device_name: device.name,
            zone_name: status.name,
            distance: case evaluation.shape {
              safe_zone.CircleShape -> alert.FromCenter(status.distance_m)
              safe_zone.PolygonShape -> alert.FromBoundary(status.distance_m)
            },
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

/// Advance the in-memory battery tier for a stored point, recording an alert
/// when the battery got worse. The tier itself is persisted by `store_all`.
fn apply_battery(
  tx: pog.Connection,
  device: Device,
  state: BatteryState,
  point: Telemetry,
  max_attempts: Int,
) -> Result(#(Option(Alert), BatteryState), DbError) {
  let decision =
    battery.decide(
      prior_tier: state.tier,
      prior_updated_at: state.updated_at,
      battery_pct: point.battery_pct,
      recorded_at: point.recorded_at,
    )
  case decision {
    battery.Keep -> Ok(#(None, state))
    battery.Advance(tier:, alert:) -> {
      let next = BatteryState(tier:, updated_at: Some(point.recorded_at))
      case alert, point.battery_pct {
        Some(alert_type), Some(battery_pct) ->
          insert_alert(
            tx,
            device,
            max_attempts,
            alerts.NewAlert(
              device_id: device.id,
              safe_zone_id: None,
              alert_type:,
              message: battery.alert_message(
                tier,
                device_name: device.name,
                battery_pct:,
              ),
              latitude: point.latitude,
              longitude: point.longitude,
              recorded_at: point.recorded_at,
            ),
          )
          |> result.map(fn(created) { #(Some(created), next) })
        _, _ -> Ok(#(None, next))
      }
    }
  }
}

/// Store an alert and, for a device with an owner, enqueue its external
/// deliveries in the same transaction (`deliveries.enqueue_for_alert`).
fn insert_alert(
  tx: pog.Connection,
  device: Device,
  max_attempts: Int,
  new: alerts.NewAlert,
) -> Result(Alert, DbError) {
  use created <- result.try(alerts.insert(tx, new))
  case device.owner_id {
    Some(owner_id) ->
      deliveries.enqueue_for_alert(tx, owner_id, created.id, max_attempts)
      |> result.replace(created)
    None -> Ok(created)
  }
}
