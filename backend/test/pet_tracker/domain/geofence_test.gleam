import gleam/json
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/alert
import pet_tracker/domain/geofence.{
  Advance, IgnoreStale, RecordInitial, ZoneState, ZoneStatus,
}
import pet_tracker/domain/uuid

fn at(seconds: Int) -> timestamp.Timestamp {
  timestamp.from_unix_seconds(1_767_225_600 + seconds)
}

pub fn first_observation_records_state_without_alert_test() {
  assert geofence.decide(prior: None, is_inside: True, recorded_at: at(0))
    == RecordInitial
  assert geofence.decide(prior: None, is_inside: False, recorded_at: at(0))
    == RecordInitial
}

pub fn inside_to_inside_has_no_alert_test() {
  let prior = Some(ZoneState(is_inside: True, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: True, recorded_at: at(30))
    == Advance(alert: None)
}

pub fn inside_to_outside_raises_exit_alert_test() {
  let prior = Some(ZoneState(is_inside: True, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(30))
    == Advance(alert: Some(alert.ExitedSafeZone))
}

pub fn outside_to_outside_has_no_alert_test() {
  let prior = Some(ZoneState(is_inside: False, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(30))
    == Advance(alert: None)
}

pub fn outside_to_inside_raises_enter_alert_test() {
  let prior = Some(ZoneState(is_inside: False, updated_at: at(0)))
  assert geofence.decide(prior:, is_inside: True, recorded_at: at(30))
    == Advance(alert: Some(alert.EnteredSafeZone))
}

pub fn same_timestamp_counts_as_current_test() {
  let prior = Some(ZoneState(is_inside: True, updated_at: at(30)))
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(30))
    == Advance(alert: Some(alert.ExitedSafeZone))
}

pub fn out_of_order_point_is_ignored_test() {
  // The device is known to be outside as of t=60. A late point from t=10 that
  // was inside must neither overwrite the state nor raise "entered".
  let prior = Some(ZoneState(is_inside: False, updated_at: at(60)))
  assert geofence.decide(prior:, is_inside: True, recorded_at: at(10))
    == IgnoreStale
  assert geofence.decide(prior:, is_inside: False, recorded_at: at(10))
    == IgnoreStale
}

pub fn status_to_json_rounds_distance_test() {
  let assert Ok(zone_id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let status =
    ZoneStatus(
      safe_zone_id: zone_id,
      name: "Home Yard",
      inside: True,
      distance_m: 12.34567,
    )
  assert json.to_string(geofence.status_to_json(status))
    == "{\"safe_zone_id\":\"11111111-2222-4333-8444-555555555555\",\"name\":\"Home Yard\",\"inside\":true,\"distance_m\":12.35}"
}
