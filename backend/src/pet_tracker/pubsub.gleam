//// In-process publish/subscribe for live API events.
////
//// A single supervised actor keeps the set of subscribers. HTTP handlers
//// publish an `Event` after the corresponding database write has succeeded,
//// and every subscriber whose `Filter` matches receives it on its own
//// `Subject(Event)`. WebSocket connections are the main subscribers.
////
//// Events are tenant-scoped. Private events (everything about a device
//// except community map updates) carry the device's owner and only reach
//// that owner's subscriptions. Community events (`CommunityPetUpdated`,
//// `CommunityPetRemoved`) carry the sanitized `CommunityPet` and only reach
//// *other* owners' account-wide feeds.
////
//// Subscribers are keyed by process: each process holds at most one
//// subscription, and the actor monitors it. When a subscriber exits for any
//// reason, including a crash that skips its cleanup code, the `Down` message
//// removes it, so dead subscribers never accumulate.

import gleam/dict.{type Dict}
import gleam/erlang/process.{type Monitor, type Name, type Pid, type Subject}
import gleam/json.{type Json}
import gleam/otp/actor
import gleam/otp/supervision.{type ChildSpecification}
import pet_tracker/domain/alert.{type Alert}
import pet_tracker/domain/community.{
  type CommunityDiff, type CommunityPet, CommunityPublished, CommunityRemoved,
  CommunityUnchanged,
}
import pet_tracker/domain/device.{type Device}
import pet_tracker/domain/device_config.{type DeviceConfig}
import pet_tracker/domain/safe_zone.{type SafeZone}
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/ingest.{type Ingested}
import wisp

/// Something that changed in the API's data. `owner_id` is always the
/// owner of the device the event is about.
pub type Event {
  DeviceCreated(owner_id: Uuid, device: Device)
  DeviceDeleted(owner_id: Uuid, device_id: Uuid)
  /// A device's sharing settings or lost report changed (`PATCH
  /// .../sharing`, `POST`/`DELETE .../lost`).
  DeviceUpdated(owner_id: Uuid, device: Device)
  /// A device's remote configuration changed (new `config_version`).
  ConfigUpdated(owner_id: Uuid, config: DeviceConfig)
  SafeZoneCreated(owner_id: Uuid, safe_zone: SafeZone)
  SafeZoneUpdated(owner_id: Uuid, safe_zone: SafeZone)
  SafeZoneDeleted(owner_id: Uuid, device_id: Uuid, safe_zone_id: Uuid)
  /// One stored telemetry point. A batch upload publishes one event per
  /// accepted point, oldest first.
  TelemetryIngested(owner_id: Uuid, ingested: Ingested)
  AlertAcknowledged(owner_id: Uuid, alert: Alert)
  /// A pet appeared on, or changed on, the community map. Published only
  /// when what other owners see actually changed. Only reaches other owners.
  CommunityPetUpdated(owner_id: Uuid, pet: CommunityPet)
  /// A pet left the community map (hidden, found, or deleted). Only reaches
  /// other owners.
  CommunityPetRemoved(owner_id: Uuid, pet_id: Uuid)
}

/// Which events a subscriber receives.
pub type Filter {
  /// Every private event about the owner's devices and, when
  /// `include_community` is set, community events about other owners' pets.
  OwnerFeed(owner_id: Uuid, include_community: Bool)
  /// Only private events about one device of the owner.
  OwnerDeviceOnly(owner_id: Uuid, device_id: Uuid)
}

/// Who an event is for.
pub type Audience {
  /// The device's owner only.
  Private(owner_id: Uuid, device_id: Uuid)
  /// Every owner except `owner_id`, through their account-wide feed.
  OtherOwners(owner_id: Uuid)
}

/// Messages handled by the PubSub actor. Use `subscribe`, `unsubscribe`,
/// `publish` and `subscriber_count` rather than sending these directly.
pub opaque type Message {
  Subscribe(
    pid: Pid,
    subject: Subject(Event),
    filter: Filter,
    reply: Subject(Nil),
  )
  Unsubscribe(pid: Pid)
  Publish(Event)
  SubscriberDown(process.Down)
  CountSubscribers(reply: Subject(Int))
}

type Subscriber {
  Subscriber(subject: Subject(Event), filter: Filter, monitor: Monitor)
}

type State {
  State(subscribers: Dict(Pid, Subscriber))
}

/// How long `subscribe` waits for the actor to confirm a subscription. It is
/// kept well below mist's 500 ms WebSocket initialisation timeout.
const subscribe_timeout_ms = 250

// Lifecycle ------------------------------------------------------------------

/// Child specification for the PubSub actor, registered under `name`.
pub fn supervised(name: Name(Message)) -> ChildSpecification(Subject(Message)) {
  supervision.worker(fn() { start(name) })
}

/// Start the PubSub actor registered under `name`. The returned subject is
/// the named subject, so it stays valid if the actor is restarted.
pub fn start(name: Name(Message)) -> actor.StartResult(Subject(Message)) {
  actor.new_with_initialiser(1000, fn(subject) {
    // `subject` is the named subject because of `actor.named` below. The
    // custom selector must select it explicitly, plus every monitor `Down`.
    let selector =
      process.new_selector()
      |> process.select(subject)
      |> process.select_monitors(SubscriberDown)
    State(subscribers: dict.new())
    |> actor.initialised
    |> actor.selecting(selector)
    |> actor.returning(subject)
    |> Ok
  })
  |> actor.named(name)
  |> actor.on_message(handle_message)
  |> actor.start
}

fn handle_message(state: State, message: Message) -> actor.Next(State, Message) {
  case message {
    Subscribe(pid:, subject:, filter:, reply:) -> {
      // Re-subscribing replaces the previous subscription of that process.
      let subscribers = remove(state.subscribers, pid)
      let monitor = process.monitor(pid)
      let subscribers =
        dict.insert(subscribers, pid, Subscriber(subject:, filter:, monitor:))
      process.send(reply, Nil)
      actor.continue(State(subscribers:))
    }

    Unsubscribe(pid:) ->
      actor.continue(State(subscribers: remove(state.subscribers, pid)))

    SubscriberDown(process.ProcessDown(pid:, ..)) ->
      // The monitor has already fired, so there is nothing to demonitor.
      actor.continue(State(subscribers: dict.delete(state.subscribers, pid)))

    SubscriberDown(process.PortDown(..)) -> actor.continue(state)

    Publish(event) -> {
      let audience = audience(event)
      dict.each(state.subscribers, fn(_pid, subscriber) {
        case matches(subscriber.filter, audience) {
          True -> process.send(subscriber.subject, event)
          False -> Nil
        }
      })
      actor.continue(state)
    }

    CountSubscribers(reply:) -> {
      process.send(reply, dict.size(state.subscribers))
      actor.continue(state)
    }
  }
}

/// Drop a subscriber and its monitor, if present.
fn remove(subscribers: Dict(Pid, Subscriber), pid: Pid) -> Dict(Pid, Subscriber) {
  case dict.get(subscribers, pid) {
    Ok(subscriber) -> {
      process.demonitor_process(subscriber.monitor)
      dict.delete(subscribers, pid)
    }
    Error(Nil) -> subscribers
  }
}

/// Whether a subscription with `filter` receives an event for `audience`.
pub fn matches(filter: Filter, audience: Audience) -> Bool {
  case audience, filter {
    Private(owner_id:, ..), OwnerFeed(owner_id: subscriber, ..) ->
      subscriber == owner_id
    Private(owner_id:, device_id:),
      OwnerDeviceOnly(owner_id: subscriber, device_id: subscribed)
    -> subscriber == owner_id && subscribed == device_id
    OtherOwners(owner_id:), OwnerFeed(owner_id: subscriber, include_community:) ->
      include_community && subscriber != owner_id
    OtherOwners(..), OwnerDeviceOnly(..) -> False
  }
}

/// Who receives an event.
pub fn audience(event: Event) -> Audience {
  case event {
    CommunityPetUpdated(owner_id:, ..) | CommunityPetRemoved(owner_id:, ..) ->
      OtherOwners(owner_id:)
    _ ->
      Private(
        owner_id: event_owner_id(event),
        device_id: event_device_id(event),
      )
  }
}

/// The owner of the device an event is about.
pub fn event_owner_id(event: Event) -> Uuid {
  event.owner_id
}

/// The device an event is about (for community events, the pet).
pub fn event_device_id(event: Event) -> Uuid {
  case event {
    DeviceCreated(device:, ..) | DeviceUpdated(device:, ..) -> device.id
    DeviceDeleted(device_id:, ..) -> device_id
    ConfigUpdated(config:, ..) -> config.device_id
    SafeZoneCreated(safe_zone:, ..) | SafeZoneUpdated(safe_zone:, ..) ->
      safe_zone.device_id
    SafeZoneDeleted(device_id:, ..) -> device_id
    TelemetryIngested(ingested:, ..) -> ingested.telemetry.device_id
    AlertAcknowledged(alert:, ..) -> alert.device_id
    CommunityPetUpdated(pet:, ..) -> pet.pet_id
    CommunityPetRemoved(pet_id:, ..) -> pet_id
  }
}

// Client API -----------------------------------------------------------------

/// Subscribe `pid` to events matching `filter`, delivered on `subject`.
///
/// This waits until the actor has registered the subscription, so every event
/// published after it returns is delivered. Each process holds at most one
/// subscription; subscribing again replaces the previous one.
///
/// Panics if the PubSub actor is not running or does not answer in time.
pub fn subscribe(
  pubsub: Subject(Message),
  pid pid: Pid,
  subject subject: Subject(Event),
  filter filter: Filter,
) -> Nil {
  process.call(pubsub, subscribe_timeout_ms, Subscribe(pid, subject, filter, _))
}

/// Remove the subscription of `pid`, if any. Safe to call when the actor is
/// not running (for example while it is being restarted).
pub fn unsubscribe(pubsub: Subject(Message), pid: Pid) -> Nil {
  // A restarted actor starts without subscribers, so there is nothing to undo
  // when it is down.
  let _sent = send_if_running(pubsub, Unsubscribe(pid))
  Nil
}

/// Broadcast an event to all matching subscribers.
///
/// Never panics: publishing happens after a database write has succeeded, and
/// a PubSub restart must not turn that success into an error response. If the
/// actor is not running the event is dropped with a warning.
pub fn publish(pubsub: Subject(Message), event: Event) -> Nil {
  case send_if_running(pubsub, Publish(event)) {
    True -> Nil
    False ->
      wisp.log_warning("PubSub is not running; dropping a live update event")
  }
}

/// Publish how a committed write changed what other owners see of the pet
/// `pet_id` of `owner_id`: `community_pet_updated`, `community_pet_removed`
/// or nothing.
pub fn publish_community(
  pubsub: Subject(Message),
  owner_id: Uuid,
  pet_id: Uuid,
  diff: CommunityDiff,
) -> Nil {
  case diff {
    CommunityPublished(pet:) ->
      publish(pubsub, CommunityPetUpdated(owner_id:, pet:))
    CommunityRemoved -> publish(pubsub, CommunityPetRemoved(owner_id:, pet_id:))
    CommunityUnchanged -> Nil
  }
}

/// The number of live subscriptions. Mainly useful for tests and diagnostics.
pub fn subscriber_count(pubsub: Subject(Message)) -> Int {
  process.call(pubsub, 1000, CountSubscribers)
}

/// `process.send` panics when a named subject has no registered process, so
/// check first. The remaining window between the check and the send is a
/// single function call long; sends to a process that has since exited are
/// silently dropped by the runtime.
fn send_if_running(pubsub: Subject(Message), message: Message) -> Bool {
  case process.subject_owner(pubsub) {
    Ok(_pid) -> {
      process.send(pubsub, message)
      True
    }
    Error(Nil) -> False
  }
}

// JSON -----------------------------------------------------------------------

/// Encode an event as the JSON frame sent to WebSocket clients. The `type`
/// field discriminates the event kind. No event ever carries a collar token
/// or the owner id, and community frames carry only the sanitized
/// `CommunityPet`.
pub fn event_to_json(event: Event) -> Json {
  case event {
    DeviceCreated(device: created, ..) ->
      json.object([
        #("type", json.string("device_created")),
        #("device", device.to_json(created)),
      ])
    DeviceUpdated(device: updated, ..) ->
      json.object([
        #("type", json.string("device_updated")),
        #("device", device.to_json(updated)),
      ])
    DeviceDeleted(device_id:, ..) ->
      json.object([
        #("type", json.string("device_deleted")),
        #("device_id", uuid.to_json(device_id)),
      ])
    ConfigUpdated(config:, ..) ->
      json.object([
        #("type", json.string("config_updated")),
        #("config", device_config.to_json(config)),
      ])
    SafeZoneCreated(safe_zone: zone, ..) ->
      json.object([
        #("type", json.string("safe_zone_created")),
        #("safe_zone", safe_zone.to_json(zone)),
      ])
    SafeZoneUpdated(safe_zone: zone, ..) ->
      json.object([
        #("type", json.string("safe_zone_updated")),
        #("safe_zone", safe_zone.to_json(zone)),
      ])
    SafeZoneDeleted(device_id:, safe_zone_id:, ..) ->
      json.object([
        #("type", json.string("safe_zone_deleted")),
        #("device_id", uuid.to_json(device_id)),
        #("safe_zone_id", uuid.to_json(safe_zone_id)),
      ])
    TelemetryIngested(ingested:, ..) ->
      json.object([
        #("type", json.string("telemetry")),
        ..ingest.to_json_fields(ingested)
      ])
    AlertAcknowledged(alert: acknowledged, ..) ->
      json.object([
        #("type", json.string("alert_acknowledged")),
        #("device_id", uuid.to_json(acknowledged.device_id)),
        #("alert", alert.to_json(acknowledged)),
      ])
    CommunityPetUpdated(pet:, ..) ->
      json.object([
        #("type", json.string("community_pet_updated")),
        #("pet", community.to_json(pet)),
      ])
    CommunityPetRemoved(pet_id:, ..) ->
      json.object([
        #("type", json.string("community_pet_removed")),
        #("pet_id", uuid.to_json(pet_id)),
      ])
  }
}
