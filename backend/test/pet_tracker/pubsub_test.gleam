import gleam/dynamic/decode
import gleam/erlang/process.{type Subject}
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/alert.{Alert}
import pet_tracker/domain/battery
import pet_tracker/domain/device.{Device}
import pet_tracker/domain/device_config.{DeviceConfig}
import pet_tracker/domain/geofence.{ZoneStatus}
import pet_tracker/domain/safe_zone.{SafeZone}
import pet_tracker/domain/telemetry.{Telemetry}
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/ingest.{Ingested}
import pet_tracker/pubsub.{type Event, AllDevices, DeviceOnly}

// Fixtures -------------------------------------------------------------------

fn id(raw: String) -> Uuid {
  let assert Ok(id) = uuid.parse(raw)
  id
}

fn device_a() -> Uuid {
  id("0f8fad5b-d9cb-469f-a165-70867728950e")
}

fn device_b() -> Uuid {
  id("7c9e6679-7425-40de-944b-e07fc1f90ae7")
}

fn zone_id() -> Uuid {
  id("16fd2706-8baf-433b-82eb-8c7fada847da")
}

fn at(seconds: Int) -> timestamp.Timestamp {
  timestamp.from_unix_seconds(1_767_225_600 + seconds)
}

fn make_device(device_id: Uuid) -> device.Device {
  Device(
    id: device_id,
    name: "Luna",
    hardware_id: "collar-001",
    created_at: at(0),
    has_token: True,
    battery_tier: battery.Normal,
    config: device_config.default(device_id),
  )
}

fn make_config(device_id: Uuid) -> device_config.DeviceConfig {
  DeviceConfig(
    ..device_config.default(device_id),
    config_version: 2,
    tracking_mode: device_config.Live,
  )
}

fn make_acknowledged_alert(device_id: Uuid) -> alert.Alert {
  Alert(
    id: id("9b2f4c1e-3d5a-4e6f-8a7b-1c2d3e4f5a6b"),
    device_id:,
    safe_zone_id: None,
    alert_type: alert.LowBattery,
    message: "Luna battery is low (19%)",
    latitude: -34.6007,
    longitude: -58.3806,
    recorded_at: at(30),
    created_at: at(31),
    acknowledged_at: Some(at(90)),
  )
}

fn make_zone(device_id: Uuid) -> safe_zone.SafeZone {
  SafeZone(
    id: zone_id(),
    device_id:,
    name: "Home Yard",
    center_lat: -34.6037,
    center_lng: -58.3816,
    radius_m: 150.0,
    active: True,
    created_at: at(0),
  )
}

fn make_ingested(device_id: Uuid) -> ingest.Ingested {
  Ingested(
    telemetry: Telemetry(
      device_id:,
      recorded_at: at(30),
      received_at: at(31),
      latitude: -34.6007,
      longitude: -58.3806,
      altitude_m: None,
      accuracy_m: Some(4.5),
      speed_mps: Some(1.2),
      battery_pct: Some(92),
      signal_rssi: None,
    ),
    geofence_status: [
      ZoneStatus(
        safe_zone_id: zone_id(),
        name: "Home Yard",
        inside: False,
        distance_m: 345.21,
      ),
    ],
    alerts_triggered: [
      Alert(
        id: id("9b2f4c1e-3d5a-4e6f-8a7b-1c2d3e4f5a6b"),
        device_id:,
        safe_zone_id: Some(zone_id()),
        alert_type: alert.ExitedSafeZone,
        message: "Luna left safe zone 'Home Yard' (345.2 m from center)",
        latitude: -34.6007,
        longitude: -58.3806,
        recorded_at: at(30),
        created_at: at(31),
        acknowledged_at: None,
      ),
    ],
  )
}

/// Start a PubSub actor under a fresh name, linked to the test process.
fn start_pubsub() -> Subject(pubsub.Message) {
  let assert Ok(started) =
    pubsub.start(process.new_name("pet_tracker_pubsub_test"))
  started.data
}

fn subscribe(
  bus: Subject(pubsub.Message),
  filter: pubsub.Filter,
) -> Subject(Event) {
  let events = process.new_subject()
  pubsub.subscribe(bus, pid: process.self(), subject: events, filter:)
  events
}

fn receive(events: Subject(Event)) -> Event {
  let assert Ok(event) = process.receive(events, 1000)
  event
}

/// Assert that nothing is waiting on `events`. Call it after a synchronous
/// `subscriber_count`, which guarantees earlier publishes were processed.
fn assert_no_event(bus: Subject(pubsub.Message), events: Subject(Event)) {
  let _ = pubsub.subscriber_count(bus)
  assert process.receive(events, 0) == Error(Nil)
}

/// Retry `check` until it holds, for messages that arrive from other
/// processes in no guaranteed order (such as monitor `Down` messages).
fn eventually(check: fn() -> Bool, attempts: Int) -> Bool {
  case check(), attempts {
    True, _ -> True
    False, 0 -> False
    False, _ -> {
      process.sleep(10)
      eventually(check, attempts - 1)
    }
  }
}

// Delivery -------------------------------------------------------------------

pub fn all_devices_receives_every_event_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, AllDevices)

  let published = [
    pubsub.DeviceCreated(make_device(device_a())),
    pubsub.SafeZoneCreated(make_zone(device_a())),
    pubsub.TelemetryIngested(make_ingested(device_a())),
    pubsub.ConfigUpdated(make_config(device_a())),
    pubsub.SafeZoneUpdated(make_zone(device_b())),
    pubsub.AlertAcknowledged(make_acknowledged_alert(device_b())),
    pubsub.SafeZoneDeleted(device_id: device_b(), safe_zone_id: zone_id()),
    pubsub.DeviceDeleted(device_b()),
  ]
  publish_all(bus, published)

  assert receive_n(events, 8) == published
  assert_no_event(bus, events)
}

pub fn device_only_skips_other_devices_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, DeviceOnly(device_a()))

  publish_all(bus, [
    pubsub.DeviceCreated(make_device(device_b())),
    pubsub.TelemetryIngested(make_ingested(device_b())),
    pubsub.SafeZoneCreated(make_zone(device_b())),
    pubsub.TelemetryIngested(make_ingested(device_a())),
    pubsub.DeviceDeleted(device_b()),
    pubsub.SafeZoneDeleted(device_id: device_a(), safe_zone_id: zone_id()),
  ])

  assert receive_n(events, 2)
    == [
      pubsub.TelemetryIngested(make_ingested(device_a())),
      pubsub.SafeZoneDeleted(device_id: device_a(), safe_zone_id: zone_id()),
    ]
  assert_no_event(bus, events)
}

pub fn device_only_filters_new_event_types_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, DeviceOnly(device_a()))

  publish_all(bus, [
    pubsub.ConfigUpdated(make_config(device_b())),
    pubsub.ConfigUpdated(make_config(device_a())),
    pubsub.SafeZoneUpdated(make_zone(device_b())),
    pubsub.SafeZoneUpdated(make_zone(device_a())),
    pubsub.AlertAcknowledged(make_acknowledged_alert(device_b())),
    pubsub.AlertAcknowledged(make_acknowledged_alert(device_a())),
  ])

  assert receive_n(events, 3)
    == [
      pubsub.ConfigUpdated(make_config(device_a())),
      pubsub.SafeZoneUpdated(make_zone(device_a())),
      pubsub.AlertAcknowledged(make_acknowledged_alert(device_a())),
    ]
  assert_no_event(bus, events)
}

pub fn subscribers_receive_independently_test() {
  let bus = start_pubsub()
  let all = subscribe(bus, AllDevices)
  // A second process subscribes for device B only and reports what it gets.
  let reports = process.new_subject()
  let ready = process.new_subject()
  let _pid =
    process.spawn(fn() {
      let events = subscribe(bus, DeviceOnly(device_b()))
      process.send(ready, Nil)
      process.send(reports, receive(events))
    })
  let assert Ok(Nil) = process.receive(ready, 1000)

  pubsub.publish(bus, pubsub.DeviceCreated(make_device(device_a())))
  pubsub.publish(bus, pubsub.DeviceCreated(make_device(device_b())))

  assert receive_n(all, 2)
    == [
      pubsub.DeviceCreated(make_device(device_a())),
      pubsub.DeviceCreated(make_device(device_b())),
    ]
  assert process.receive(reports, 1000)
    == Ok(pubsub.DeviceCreated(make_device(device_b())))
}

pub fn unsubscribe_stops_delivery_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, AllDevices)
  assert pubsub.subscriber_count(bus) == 1

  pubsub.unsubscribe(bus, process.self())
  pubsub.publish(bus, pubsub.DeviceCreated(make_device(device_a())))

  assert pubsub.subscriber_count(bus) == 0
  assert_no_event(bus, events)
}

pub fn resubscribing_replaces_the_subscription_test() {
  let bus = start_pubsub()
  let first = subscribe(bus, DeviceOnly(device_a()))
  let second = subscribe(bus, DeviceOnly(device_b()))
  assert pubsub.subscriber_count(bus) == 1

  pubsub.publish(bus, pubsub.DeviceDeleted(device_a()))
  pubsub.publish(bus, pubsub.DeviceDeleted(device_b()))

  assert receive(second) == pubsub.DeviceDeleted(device_b())
  assert_no_event(bus, first)
  assert_no_event(bus, second)
}

// Monitoring -------------------------------------------------------------------

pub fn crashed_subscriber_is_removed_test() {
  let bus = start_pubsub()
  let assert Ok(bus_pid) = process.subject_owner(bus)
  let ready = process.new_subject()
  let subscriber =
    process.spawn_unlinked(fn() {
      let _events = subscribe(bus, AllDevices)
      process.send(ready, Nil)
      process.sleep_forever()
    })
  let assert Ok(Nil) = process.receive(ready, 1000)
  assert pubsub.subscriber_count(bus) == 1

  // Killed processes run no cleanup code, so only the monitor can notice.
  process.kill(subscriber)
  // Publishing while the `Down` message may still be in flight is harmless.
  pubsub.publish(bus, pubsub.DeviceCreated(make_device(device_a())))

  assert eventually(fn() { pubsub.subscriber_count(bus) == 0 }, 100)
  pubsub.publish(bus, pubsub.DeviceDeleted(device_a()))
  assert pubsub.subscriber_count(bus) == 0
  assert process.is_alive(bus_pid)
}

pub fn subscriber_that_exits_normally_is_removed_test() {
  let bus = start_pubsub()
  let done = process.new_subject()
  let _pid =
    process.spawn_unlinked(fn() {
      let _events = subscribe(bus, AllDevices)
      process.send(done, Nil)
    })
  let assert Ok(Nil) = process.receive(done, 1000)

  assert eventually(fn() { pubsub.subscriber_count(bus) == 0 }, 100)
}

pub fn subscribing_a_dead_process_is_cleaned_up_test() {
  let bus = start_pubsub()
  let dead = process.spawn_unlinked(fn() { Nil })
  assert eventually(fn() { !process.is_alive(dead) }, 100)

  pubsub.subscribe(
    bus,
    pid: dead,
    subject: process.new_subject(),
    filter: AllDevices,
  )

  assert eventually(fn() { pubsub.subscriber_count(bus) == 0 }, 100)
}

pub fn publish_without_a_running_actor_does_not_panic_test() {
  let missing = process.named_subject(process.new_name("pet_tracker_missing"))
  pubsub.publish(missing, pubsub.DeviceDeleted(device_a()))
  pubsub.unsubscribe(missing, process.self())
}

fn publish_all(bus: Subject(pubsub.Message), events: List(Event)) -> Nil {
  list.each(events, pubsub.publish(bus, _))
}

fn receive_n(events: Subject(Event), count: Int) -> List(Event) {
  case count {
    0 -> []
    _ -> [receive(events), ..receive_n(events, count - 1)]
  }
}

// JSON -----------------------------------------------------------------------

fn encode(event: Event) -> String {
  json.to_string(pubsub.event_to_json(event))
}

fn type_field() -> decode.Decoder(String) {
  decode.at(["type"], decode.string)
}

pub fn device_created_json_test() {
  let decoder = {
    use event_type <- decode.field("type", decode.string)
    use device_id <- decode.subfield(["device", "id"], decode.string)
    use name <- decode.subfield(["device", "name"], decode.string)
    use hardware_id <- decode.subfield(["device", "hardware_id"], decode.string)
    decode.success(#(event_type, device_id, name, hardware_id))
  }
  assert json.parse(
      encode(pubsub.DeviceCreated(make_device(device_a()))),
      decoder,
    )
    == Ok(#("device_created", uuid.to_string(device_a()), "Luna", "collar-001"))
}

pub fn device_deleted_json_test() {
  assert encode(pubsub.DeviceDeleted(device_a()))
    == "{\"type\":\"device_deleted\",\"device_id\":\""
    <> uuid.to_string(device_a())
    <> "\"}"
}

pub fn safe_zone_created_json_test() {
  let decoder = {
    use event_type <- decode.field("type", decode.string)
    use zone_id <- decode.subfield(["safe_zone", "id"], decode.string)
    use device_id <- decode.subfield(["safe_zone", "device_id"], decode.string)
    use radius_m <- decode.subfield(["safe_zone", "radius_m"], decode.float)
    decode.success(#(event_type, zone_id, device_id, radius_m))
  }
  assert json.parse(
      encode(pubsub.SafeZoneCreated(make_zone(device_a()))),
      decoder,
    )
    == Ok(#(
      "safe_zone_created",
      uuid.to_string(zone_id()),
      uuid.to_string(device_a()),
      150.0,
    ))
}

pub fn safe_zone_deleted_json_test() {
  assert encode(pubsub.SafeZoneDeleted(
      device_id: device_a(),
      safe_zone_id: zone_id(),
    ))
    == "{\"type\":\"safe_zone_deleted\",\"device_id\":\""
    <> uuid.to_string(device_a())
    <> "\",\"safe_zone_id\":\""
    <> uuid.to_string(zone_id())
    <> "\"}"
}

pub fn telemetry_json_test() {
  let decoder = {
    use event_type <- decode.field("type", decode.string)
    use device_id <- decode.subfield(["telemetry", "device_id"], decode.string)
    use latitude <- decode.subfield(["telemetry", "latitude"], decode.float)
    use battery <- decode.subfield(["telemetry", "battery_pct"], decode.int)
    use inside <- decode.field(
      "geofence_status",
      decode.list(decode.at(["inside"], decode.bool)),
    )
    use alert_types <- decode.field(
      "alerts_triggered",
      decode.list(decode.at(["alert_type"], decode.string)),
    )
    decode.success(#(
      event_type,
      device_id,
      latitude,
      battery,
      inside,
      alert_types,
    ))
  }
  assert json.parse(
      encode(pubsub.TelemetryIngested(make_ingested(device_a()))),
      decoder,
    )
    == Ok(
      #("telemetry", uuid.to_string(device_a()), -34.6007, 92, [False], [
        "exited_safe_zone",
      ]),
    )
}

pub fn telemetry_json_matches_rest_response_test() {
  // The WebSocket event is the REST ingestion response plus a `type` field.
  let event = make_ingested(device_a())
  let rest = json.to_string(json.object(ingest.to_json_fields(event)))
  let assert "{" <> rest_fields = rest
  assert encode(pubsub.TelemetryIngested(event))
    == "{\"type\":\"telemetry\"," <> rest_fields
}

pub fn config_updated_json_test() {
  let decoder = {
    use event_type <- decode.field("type", decode.string)
    use config <- decode.field("config", device_config.decoder())
    decode.success(#(event_type, config))
  }
  assert json.parse(
      encode(pubsub.ConfigUpdated(make_config(device_a()))),
      decoder,
    )
    == Ok(#("config_updated", make_config(device_a())))
  // The frame is exactly {"type": ..., "config": <DeviceConfig>}.
  assert encode(pubsub.ConfigUpdated(make_config(device_a())))
    == "{\"type\":\"config_updated\",\"config\":"
    <> json.to_string(device_config.to_json(make_config(device_a())))
    <> "}"
}

pub fn safe_zone_updated_json_test() {
  let zone = SafeZone(..make_zone(device_a()), active: False, radius_m: 80.0)
  assert encode(pubsub.SafeZoneUpdated(zone))
    == "{\"type\":\"safe_zone_updated\",\"safe_zone\":"
    <> json.to_string(safe_zone.to_json(zone))
    <> "}"
  let decoder = {
    use active <- decode.subfield(["safe_zone", "active"], decode.bool)
    use radius_m <- decode.subfield(["safe_zone", "radius_m"], decode.float)
    decode.success(#(active, radius_m))
  }
  assert json.parse(encode(pubsub.SafeZoneUpdated(zone)), decoder)
    == Ok(#(False, 80.0))
}

pub fn alert_acknowledged_json_test() {
  let acknowledged = make_acknowledged_alert(device_a())
  assert encode(pubsub.AlertAcknowledged(acknowledged))
    == "{\"type\":\"alert_acknowledged\",\"device_id\":\""
    <> uuid.to_string(device_a())
    <> "\",\"alert\":"
    <> json.to_string(alert.to_json(acknowledged))
    <> "}"
  let decoder = {
    use alert_type <- decode.subfield(["alert", "alert_type"], decode.string)
    use acknowledged_at <- decode.subfield(
      ["alert", "acknowledged_at"],
      decode.string,
    )
    decode.success(#(alert_type, acknowledged_at))
  }
  assert json.parse(encode(pubsub.AlertAcknowledged(acknowledged)), decoder)
    == Ok(#("low_battery", "2026-01-01T00:01:30Z"))
}

pub fn telemetry_json_carries_battery_alerts_test() {
  let ingested =
    Ingested(..make_ingested(device_a()), alerts_triggered: [
      Alert(
        ..make_acknowledged_alert(device_a()),
        alert_type: alert.CriticalBattery,
        acknowledged_at: None,
      ),
    ])
  let decoder =
    decode.at(
      ["alerts_triggered"],
      decode.list({
        use alert_type <- decode.field("alert_type", decode.string)
        use safe_zone_id <- decode.field(
          "safe_zone_id",
          decode.optional(decode.string),
        )
        decode.success(#(alert_type, safe_zone_id))
      }),
    )
  assert json.parse(encode(pubsub.TelemetryIngested(ingested)), decoder)
    == Ok([#("critical_battery", None)])
}

pub fn device_created_json_never_carries_a_token_test() {
  let encoded = encode(pubsub.DeviceCreated(make_device(device_a())))
  assert !string.contains(encoded, "device_token")
  assert !string.contains(encoded, "token_hash")
  assert json.parse(encoded, decode.at(["device", "has_token"], decode.bool))
    == Ok(True)
  assert json.parse(
      encoded,
      decode.at(["device", "config", "config_version"], decode.int),
    )
    == Ok(1)
}

pub fn every_event_has_a_type_test() {
  let types = [
    pubsub.DeviceCreated(make_device(device_a())),
    pubsub.DeviceDeleted(device_a()),
    pubsub.ConfigUpdated(make_config(device_a())),
    pubsub.SafeZoneCreated(make_zone(device_a())),
    pubsub.SafeZoneUpdated(make_zone(device_a())),
    pubsub.SafeZoneDeleted(device_id: device_a(), safe_zone_id: zone_id()),
    pubsub.TelemetryIngested(make_ingested(device_a())),
    pubsub.AlertAcknowledged(make_acknowledged_alert(device_a())),
  ]
  assert list.map(types, fn(event) { json.parse(encode(event), type_field()) })
    == [
      Ok("device_created"),
      Ok("device_deleted"),
      Ok("config_updated"),
      Ok("safe_zone_created"),
      Ok("safe_zone_updated"),
      Ok("safe_zone_deleted"),
      Ok("telemetry"),
      Ok("alert_acknowledged"),
    ]
}

pub fn event_device_id_test() {
  assert pubsub.event_device_id(pubsub.SafeZoneCreated(make_zone(device_b())))
    == device_b()
  assert pubsub.event_device_id(
      pubsub.TelemetryIngested(make_ingested(device_a())),
    )
    == device_a()
  assert pubsub.event_device_id(pubsub.ConfigUpdated(make_config(device_b())))
    == device_b()
  assert pubsub.event_device_id(pubsub.SafeZoneUpdated(make_zone(device_b())))
    == device_b()
  assert pubsub.event_device_id(
      pubsub.AlertAcknowledged(make_acknowledged_alert(device_b())),
    )
    == device_b()
}
