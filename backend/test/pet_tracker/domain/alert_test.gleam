import gleam/dynamic/decode
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/alert.{
  Alert, CriticalBattery, EnteredSafeZone, ExitedSafeZone, LowBattery,
}
import pet_tracker/domain/uuid

pub fn type_string_round_trip_test() {
  assert alert.type_to_string(ExitedSafeZone) == "exited_safe_zone"
  assert alert.type_to_string(EnteredSafeZone) == "entered_safe_zone"
  assert alert.type_from_string("exited_safe_zone") == Ok(ExitedSafeZone)
  assert alert.type_from_string("entered_safe_zone") == Ok(EnteredSafeZone)
  assert alert.type_from_string("battery") == Error(Nil)
  assert alert.type_from_string("LOW_BATTERY") == Error(Nil)
}

pub fn battery_type_strings_match_migration_003_test() {
  assert alert.type_to_string(LowBattery) == "low_battery"
  assert alert.type_to_string(CriticalBattery) == "critical_battery"
  [ExitedSafeZone, EnteredSafeZone, LowBattery, CriticalBattery]
  |> list.each(fn(alert_type) {
    assert alert.type_from_string(alert.type_to_string(alert_type))
      == Ok(alert_type)
  })
}

pub fn message_test() {
  assert alert.message(
      ExitedSafeZone,
      device_name: "Luna",
      zone_name: "Home Yard",
      distance: alert.FromCenter(312.46),
    )
    == "Luna left safe zone 'Home Yard' (312.5 m from center)"
  assert alert.message(
      EnteredSafeZone,
      device_name: "Luna",
      zone_name: "Home Yard",
      distance: alert.FromCenter(42.0),
    )
    == "Luna entered safe zone 'Home Yard' (42.0 m from center)"
}

pub fn polygon_message_test() {
  // Outside a polygon, distance_m is the distance to its nearest edge.
  assert alert.message(
      ExitedSafeZone,
      device_name: "Luna",
      zone_name: "Park",
      distance: alert.FromBoundary(137.04),
    )
    == "Luna left safe zone 'Park' (137.0 m outside the boundary)"
  // Inside it is 0, so an entry reads without a distance.
  assert alert.message(
      EnteredSafeZone,
      device_name: "Luna",
      zone_name: "Park",
      distance: alert.FromBoundary(0.0),
    )
    == "Luna entered safe zone 'Park' (inside the boundary)"
}

pub fn to_json_with_deleted_zone_test() {
  let assert Ok(id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let created = timestamp.from_unix_seconds(1_767_225_600)
  let encoded =
    Alert(
      id:,
      device_id:,
      safe_zone_id: None,
      alert_type: ExitedSafeZone,
      message: "Luna left safe zone 'Home Yard' (312.5 m from center)",
      latitude: -34.6,
      longitude: -58.38,
      recorded_at: created,
      created_at: created,
      acknowledged_at: None,
    )
    |> alert.to_json
    |> json.to_string

  let decoder = {
    use safe_zone_id <- decode.field(
      "safe_zone_id",
      decode.optional(decode.string),
    )
    use alert_type <- decode.field("alert_type", decode.string)
    use recorded_at <- decode.field("recorded_at", decode.string)
    use acknowledged_at <- decode.field(
      "acknowledged_at",
      decode.optional(decode.string),
    )
    decode.success(#(safe_zone_id, alert_type, recorded_at, acknowledged_at))
  }
  assert json.parse(encoded, decoder)
    == Ok(#(None, "exited_safe_zone", "2026-01-01T00:00:00Z", None))
}

pub fn to_json_battery_alert_acknowledged_test() {
  let assert Ok(id) = uuid.parse("11111111-2222-4333-8444-555555555555")
  let assert Ok(device_id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  let created = timestamp.from_unix_seconds(1_767_225_600)
  let encoded =
    Alert(
      id:,
      device_id:,
      safe_zone_id: None,
      alert_type: CriticalBattery,
      message: "Luna battery is critical (9%)",
      latitude: -34.6,
      longitude: -58.38,
      recorded_at: created,
      created_at: created,
      acknowledged_at: Some(timestamp.from_unix_seconds(1_767_225_660)),
    )
    |> alert.to_json
    |> json.to_string

  let decoder = {
    use safe_zone_id <- decode.field(
      "safe_zone_id",
      decode.optional(decode.string),
    )
    use alert_type <- decode.field("alert_type", decode.string)
    use acknowledged_at <- decode.field("acknowledged_at", decode.string)
    decode.success(#(safe_zone_id, alert_type, acknowledged_at))
  }
  assert json.parse(encoded, decoder)
    == Ok(#(None, "critical_battery", "2026-01-01T00:01:00Z"))
}
