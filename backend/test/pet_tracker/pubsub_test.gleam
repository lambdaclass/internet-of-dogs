import gleam/dynamic/decode
import gleam/erlang/process.{type Subject}
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import gleam/time/timestamp
import pet_tracker/domain/alert.{Alert}
import pet_tracker/domain/battery
import pet_tracker/domain/community.{CommunityPet}
import pet_tracker/domain/device.{Device}
import pet_tracker/domain/device_config.{DeviceConfig}
import pet_tracker/domain/geofence.{ZoneStatus}
import pet_tracker/domain/safe_zone.{SafeZone}
import pet_tracker/domain/sharing
import pet_tracker/domain/telemetry.{Telemetry}
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/ingest.{Ingested}
import pet_tracker/pubsub.{
  type Event, OtherOwners, OwnerDeviceOnly, OwnerFeed, Private,
}

// Fixtures -------------------------------------------------------------------

fn id(raw: String) -> Uuid {
  let assert Ok(id) = uuid.parse(raw)
  id
}

/// Owns `device_a` and `device_a2`.
fn owner_a() -> Uuid {
  id("a0000000-0000-4000-8000-00000000000a")
}

/// Owns `device_b`.
fn owner_b() -> Uuid {
  id("b0000000-0000-4000-8000-00000000000b")
}

fn device_a() -> Uuid {
  id("0f8fad5b-d9cb-469f-a165-70867728950e")
}

fn device_a2() -> Uuid {
  id("3d1c5f0e-2b4a-4c6d-8e9f-0a1b2c3d4e5f")
}

fn device_b() -> Uuid {
  id("7c9e6679-7425-40de-944b-e07fc1f90ae7")
}

/// The owner of a fixture device.
fn owner_of(device_id: Uuid) -> Uuid {
  case device_id == device_b() {
    True -> owner_b()
    False -> owner_a()
  }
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
    owner_id: Some(owner_of(device_id)),
    map_visibility: sharing.Community,
    approximate_location: True,
    is_lost: False,
    lost_since: None,
    lost_expires_at: None,
  )
}

fn make_pet(device_id: Uuid) -> community.CommunityPet {
  CommunityPet(
    pet_id: device_id,
    name: "Luna",
    owner_handle: Some("Ana"),
    status: "community",
    is_lost: False,
    latitude: -34.6012,
    longitude: -58.3811,
    is_approximate: True,
    approximate_radius_m: Some(150),
    recorded_at: at(30),
  )
}

// Event constructors with the fixture owner filled in.

fn created(device_id: Uuid) -> Event {
  pubsub.DeviceCreated(owner_of(device_id), make_device(device_id))
}

fn updated(device_id: Uuid) -> Event {
  pubsub.DeviceUpdated(owner_of(device_id), make_device(device_id))
}

fn deleted(device_id: Uuid) -> Event {
  pubsub.DeviceDeleted(owner_of(device_id), device_id)
}

fn config_updated(device_id: Uuid) -> Event {
  pubsub.ConfigUpdated(owner_of(device_id), make_config(device_id))
}

fn zone_created(device_id: Uuid) -> Event {
  pubsub.SafeZoneCreated(owner_of(device_id), make_zone(device_id))
}

fn zone_updated(device_id: Uuid) -> Event {
  pubsub.SafeZoneUpdated(owner_of(device_id), make_zone(device_id))
}

fn zone_deleted(device_id: Uuid) -> Event {
  pubsub.SafeZoneDeleted(
    owner_id: owner_of(device_id),
    device_id:,
    safe_zone_id: zone_id(),
  )
}

fn telemetry(device_id: Uuid) -> Event {
  pubsub.TelemetryIngested(owner_of(device_id), make_ingested(device_id))
}

fn acknowledged(device_id: Uuid) -> Event {
  pubsub.AlertAcknowledged(
    owner_of(device_id),
    make_acknowledged_alert(device_id),
  )
}

fn pet_updated(device_id: Uuid) -> Event {
  pubsub.CommunityPetUpdated(owner_of(device_id), make_pet(device_id))
}

fn pet_removed(device_id: Uuid) -> Event {
  pubsub.CommunityPetRemoved(owner_of(device_id), device_id)
}

/// Every private event kind about a device.
fn private_events(device_id: Uuid) -> List(Event) {
  [
    created(device_id),
    updated(device_id),
    zone_created(device_id),
    telemetry(device_id),
    config_updated(device_id),
    zone_updated(device_id),
    acknowledged(device_id),
    zone_deleted(device_id),
    deleted(device_id),
  ]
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
    geometry: safe_zone.Circle(
      center_lat: -34.6037,
      center_lng: -58.3816,
      radius_m: 150.0,
    ),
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

pub fn owner_feed_receives_every_private_event_of_the_owner_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, OwnerFeed(owner_a(), include_community: True))

  let published =
    list.append(private_events(device_a()), private_events(device_a2()))
  publish_all(bus, published)

  assert receive_n(events, list.length(published)) == published
  assert_no_event(bus, events)
}

pub fn owner_feed_never_receives_another_owners_private_events_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, OwnerFeed(owner_b(), include_community: True))

  publish_all(
    bus,
    list.append(private_events(device_a()), private_events(device_a2())),
  )
  // Owner B's own device still gets through, and only it.
  pubsub.publish(bus, telemetry(device_b()))

  assert receive(events) == telemetry(device_b())
  assert_no_event(bus, events)
}

pub fn owner_device_only_skips_other_devices_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, OwnerDeviceOnly(owner_a(), device_a()))

  publish_all(bus, [
    created(device_b()),
    telemetry(device_b()),
    telemetry(device_a2()),
    zone_created(device_b()),
    telemetry(device_a()),
    deleted(device_b()),
    config_updated(device_a2()),
    zone_deleted(device_a()),
    pet_updated(device_a()),
  ])

  assert receive_n(events, 2)
    == [telemetry(device_a()), zone_deleted(device_a())]
  assert_no_event(bus, events)
}

pub fn owner_device_only_filters_every_event_type_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, OwnerDeviceOnly(owner_a(), device_a()))

  publish_all(bus, [
    config_updated(device_b()),
    config_updated(device_a()),
    zone_updated(device_b()),
    zone_updated(device_a()),
    acknowledged(device_b()),
    acknowledged(device_a()),
    updated(device_b()),
    updated(device_a()),
  ])

  assert receive_n(events, 4)
    == [
      config_updated(device_a()),
      zone_updated(device_a()),
      acknowledged(device_a()),
      updated(device_a()),
    ]
  assert_no_event(bus, events)
}

pub fn owner_device_only_requires_the_device_owner_test() {
  // The WebSocket layer never builds this filter (another owner's device is
  // 404), but PubSub does not rely on that.
  let bus = start_pubsub()
  let events = subscribe(bus, OwnerDeviceOnly(owner_b(), device_a()))

  publish_all(bus, private_events(device_a()))

  assert_no_event(bus, events)
}

pub fn community_events_reach_only_other_owners_feeds_test() {
  let bus = start_pubsub()
  // Owner B, account-wide with community events: receives them.
  let other = process.new_subject()
  let ready = process.new_subject()
  let _pid =
    process.spawn(fn() {
      let events = subscribe(bus, OwnerFeed(owner_b(), include_community: True))
      process.send(ready, Nil)
      process.send(other, receive_n(events, 2))
    })
  let assert Ok(Nil) = process.receive(ready, 1000)
  // Owner A, the pet's own owner: does not.
  let own = subscribe(bus, OwnerFeed(owner_a(), include_community: True))

  publish_all(bus, [pet_updated(device_a()), pet_removed(device_a())])

  assert process.receive(other, 1000)
    == Ok([pet_updated(device_a()), pet_removed(device_a())])
  assert_no_event(bus, own)
}

/// A write that changed nothing other owners see publishes nothing;
/// published and removed diffs map to the two community events.
pub fn publish_community_maps_diffs_to_events_test() {
  let bus = start_pubsub()
  let other = process.new_subject()
  let ready = process.new_subject()
  let _pid =
    process.spawn(fn() {
      let events = subscribe(bus, OwnerFeed(owner_b(), include_community: True))
      process.send(ready, Nil)
      process.send(other, receive_n(events, 2))
    })
  let assert Ok(Nil) = process.receive(ready, 1000)

  pubsub.publish_community(
    bus,
    owner_a(),
    device_a(),
    community.CommunityUnchanged,
  )
  pubsub.publish_community(
    bus,
    owner_a(),
    device_a(),
    community.CommunityPublished(make_pet(device_a())),
  )
  pubsub.publish_community(
    bus,
    owner_a(),
    device_a(),
    community.CommunityUnchanged,
  )
  pubsub.publish_community(
    bus,
    owner_a(),
    device_a(),
    community.CommunityRemoved,
  )

  assert process.receive(other, 1000)
    == Ok([pet_updated(device_a()), pet_removed(device_a())])
}

pub fn community_events_skip_device_and_private_only_feeds_test() {
  let bus = start_pubsub()
  let without_community =
    subscribe(bus, OwnerFeed(owner_b(), include_community: False))
  publish_all(bus, [pet_updated(device_a()), pet_removed(device_a())])
  assert_no_event(bus, without_community)

  let device_feed = subscribe(bus, OwnerDeviceOnly(owner_b(), device_b()))
  publish_all(bus, [pet_updated(device_a()), pet_updated(device_b())])
  assert_no_event(bus, device_feed)
}

pub fn matches_test() {
  let private_a = Private(owner_id: owner_a(), device_id: device_a())
  let community_a = OtherOwners(owner_id: owner_a())

  assert pubsub.matches(OwnerFeed(owner_a(), True), private_a)
  assert pubsub.matches(OwnerFeed(owner_a(), False), private_a)
  assert !pubsub.matches(OwnerFeed(owner_b(), True), private_a)
  assert pubsub.matches(OwnerDeviceOnly(owner_a(), device_a()), private_a)
  assert !pubsub.matches(OwnerDeviceOnly(owner_a(), device_a2()), private_a)
  assert !pubsub.matches(OwnerDeviceOnly(owner_b(), device_a()), private_a)

  assert pubsub.matches(OwnerFeed(owner_b(), True), community_a)
  assert !pubsub.matches(OwnerFeed(owner_b(), False), community_a)
  assert !pubsub.matches(OwnerFeed(owner_a(), True), community_a)
  assert !pubsub.matches(OwnerDeviceOnly(owner_b(), device_a()), community_a)
}

pub fn audience_test() {
  assert pubsub.audience(telemetry(device_b()))
    == Private(owner_id: owner_b(), device_id: device_b())
  assert pubsub.audience(zone_deleted(device_a2()))
    == Private(owner_id: owner_a(), device_id: device_a2())
  assert pubsub.audience(pet_updated(device_a()))
    == OtherOwners(owner_id: owner_a())
  assert pubsub.audience(pet_removed(device_b()))
    == OtherOwners(owner_id: owner_b())
}

pub fn subscribers_receive_independently_test() {
  let bus = start_pubsub()
  let feed = subscribe(bus, OwnerFeed(owner_a(), include_community: True))
  // A second process subscribes for device A2 only and reports what it gets.
  let reports = process.new_subject()
  let ready = process.new_subject()
  let _pid =
    process.spawn(fn() {
      let events = subscribe(bus, OwnerDeviceOnly(owner_a(), device_a2()))
      process.send(ready, Nil)
      process.send(reports, receive(events))
    })
  let assert Ok(Nil) = process.receive(ready, 1000)

  pubsub.publish(bus, created(device_a()))
  pubsub.publish(bus, created(device_a2()))

  assert receive_n(feed, 2) == [created(device_a()), created(device_a2())]
  assert process.receive(reports, 1000) == Ok(created(device_a2()))
}

pub fn unsubscribe_stops_delivery_test() {
  let bus = start_pubsub()
  let events = subscribe(bus, OwnerFeed(owner_a(), include_community: True))
  assert pubsub.subscriber_count(bus) == 1

  pubsub.unsubscribe(bus, process.self())
  pubsub.publish(bus, created(device_a()))

  assert pubsub.subscriber_count(bus) == 0
  assert_no_event(bus, events)
}

pub fn resubscribing_replaces_the_subscription_test() {
  let bus = start_pubsub()
  let first = subscribe(bus, OwnerDeviceOnly(owner_a(), device_a()))
  let second = subscribe(bus, OwnerDeviceOnly(owner_a(), device_a2()))
  assert pubsub.subscriber_count(bus) == 1

  pubsub.publish(bus, deleted(device_a()))
  pubsub.publish(bus, deleted(device_a2()))

  assert receive(second) == deleted(device_a2())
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
      let _events = subscribe(bus, OwnerFeed(owner_a(), True))
      process.send(ready, Nil)
      process.sleep_forever()
    })
  let assert Ok(Nil) = process.receive(ready, 1000)
  assert pubsub.subscriber_count(bus) == 1

  // Killed processes run no cleanup code, so only the monitor can notice.
  process.kill(subscriber)
  // Publishing while the `Down` message may still be in flight is harmless.
  pubsub.publish(bus, created(device_a()))

  assert eventually(fn() { pubsub.subscriber_count(bus) == 0 }, 100)
  pubsub.publish(bus, deleted(device_a()))
  assert pubsub.subscriber_count(bus) == 0
  assert process.is_alive(bus_pid)
}

pub fn subscriber_that_exits_normally_is_removed_test() {
  let bus = start_pubsub()
  let done = process.new_subject()
  let _pid =
    process.spawn_unlinked(fn() {
      let _events = subscribe(bus, OwnerFeed(owner_a(), True))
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
    filter: OwnerFeed(owner_a(), True),
  )

  assert eventually(fn() { pubsub.subscriber_count(bus) == 0 }, 100)
}

pub fn publish_without_a_running_actor_does_not_panic_test() {
  let missing = process.named_subject(process.new_name("pet_tracker_missing"))
  pubsub.publish(missing, deleted(device_a()))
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
  assert json.parse(encode(created(device_a())), decoder)
    == Ok(#("device_created", uuid.to_string(device_a()), "Luna", "collar-001"))
}

pub fn device_deleted_json_test() {
  assert encode(deleted(device_a()))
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
  assert json.parse(encode(zone_created(device_a())), decoder)
    == Ok(#(
      "safe_zone_created",
      uuid.to_string(zone_id()),
      uuid.to_string(device_a()),
      150.0,
    ))
}

pub fn safe_zone_deleted_json_test() {
  assert encode(zone_deleted(device_a()))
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
  assert json.parse(encode(telemetry(device_a())), decoder)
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
  assert encode(pubsub.TelemetryIngested(owner_a(), event))
    == "{\"type\":\"telemetry\"," <> rest_fields
}

pub fn config_updated_json_test() {
  let decoder = {
    use event_type <- decode.field("type", decode.string)
    use config <- decode.field("config", device_config.decoder())
    decode.success(#(event_type, config))
  }
  assert json.parse(encode(config_updated(device_a())), decoder)
    == Ok(#("config_updated", make_config(device_a())))
  // The frame is exactly {"type": ..., "config": <DeviceConfig>}.
  assert encode(config_updated(device_a()))
    == "{\"type\":\"config_updated\",\"config\":"
    <> json.to_string(device_config.to_json(make_config(device_a())))
    <> "}"
}

pub fn safe_zone_updated_json_test() {
  let zone =
    SafeZone(
      ..make_zone(device_a()),
      active: False,
      geometry: safe_zone.Circle(
        center_lat: -34.6037,
        center_lng: -58.3816,
        radius_m: 80.0,
      ),
    )
  assert encode(pubsub.SafeZoneUpdated(owner_a(), zone))
    == "{\"type\":\"safe_zone_updated\",\"safe_zone\":"
    <> json.to_string(safe_zone.to_json(zone))
    <> "}"
  let decoder = {
    use active <- decode.subfield(["safe_zone", "active"], decode.bool)
    use radius_m <- decode.subfield(["safe_zone", "radius_m"], decode.float)
    decode.success(#(active, radius_m))
  }
  assert json.parse(encode(pubsub.SafeZoneUpdated(owner_a(), zone)), decoder)
    == Ok(#(False, 80.0))
}

pub fn alert_acknowledged_json_test() {
  let acknowledged = make_acknowledged_alert(device_a())
  assert encode(pubsub.AlertAcknowledged(owner_a(), acknowledged))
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
  assert json.parse(
      encode(pubsub.AlertAcknowledged(owner_a(), acknowledged)),
      decoder,
    )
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
  assert json.parse(
      encode(pubsub.TelemetryIngested(owner_a(), ingested)),
      decoder,
    )
    == Ok([#("critical_battery", None)])
}

pub fn device_created_json_never_carries_a_token_test() {
  let encoded = encode(created(device_a()))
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

pub fn device_updated_json_test() {
  assert encode(updated(device_a()))
    == "{\"type\":\"device_updated\",\"device\":"
    <> json.to_string(device.to_json(make_device(device_a())))
    <> "}"
  assert json.parse(
      encode(updated(device_a())),
      decode.at(["device", "map_visibility"], decode.string),
    )
    == Ok("community")
}

pub fn community_pet_updated_json_test() {
  assert encode(pet_updated(device_a()))
    == "{\"type\":\"community_pet_updated\",\"pet\":"
    <> json.to_string(community.to_json(make_pet(device_a())))
    <> "}"
}

pub fn community_pet_removed_json_test() {
  assert encode(pet_removed(device_a()))
    == "{\"type\":\"community_pet_removed\",\"pet_id\":\""
    <> uuid.to_string(device_a())
    <> "\"}"
}

pub fn frames_never_carry_the_owner_id_test() {
  list.each(
    list.append(private_events(device_a()), [
      pet_updated(device_a()),
      pet_removed(device_a()),
    ]),
    fn(event) {
      let encoded = encode(event)
      assert !string.contains(encoded, uuid.to_string(owner_a()))
      assert !string.contains(encoded, "owner_id")
    },
  )
}

pub fn every_event_has_a_type_test() {
  let types = [
    created(device_a()),
    updated(device_a()),
    deleted(device_a()),
    config_updated(device_a()),
    zone_created(device_a()),
    zone_updated(device_a()),
    zone_deleted(device_a()),
    telemetry(device_a()),
    acknowledged(device_a()),
    pet_updated(device_a()),
    pet_removed(device_a()),
  ]
  assert list.map(types, fn(event) { json.parse(encode(event), type_field()) })
    == [
      Ok("device_created"),
      Ok("device_updated"),
      Ok("device_deleted"),
      Ok("config_updated"),
      Ok("safe_zone_created"),
      Ok("safe_zone_updated"),
      Ok("safe_zone_deleted"),
      Ok("telemetry"),
      Ok("alert_acknowledged"),
      Ok("community_pet_updated"),
      Ok("community_pet_removed"),
    ]
}

pub fn event_device_and_owner_id_test() {
  assert pubsub.event_device_id(zone_created(device_b())) == device_b()
  assert pubsub.event_device_id(telemetry(device_a())) == device_a()
  assert pubsub.event_device_id(config_updated(device_b())) == device_b()
  assert pubsub.event_device_id(zone_updated(device_b())) == device_b()
  assert pubsub.event_device_id(acknowledged(device_b())) == device_b()
  assert pubsub.event_device_id(updated(device_a2())) == device_a2()
  assert pubsub.event_device_id(pet_updated(device_b())) == device_b()
  assert pubsub.event_device_id(pet_removed(device_a())) == device_a()
  assert pubsub.event_owner_id(telemetry(device_b())) == owner_b()
  assert pubsub.event_owner_id(pet_removed(device_a2())) == owner_a()
}
