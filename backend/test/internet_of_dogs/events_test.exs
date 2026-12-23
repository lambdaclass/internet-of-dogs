defmodule InternetOfDogs.EventsTest do
  @moduledoc """
  Tests for `InternetOfDogs.Events`.

  Every test starts its own `Phoenix.PubSub` server under a unique name and
  passes it to `InternetOfDogs.Events`. `Phoenix.PubSub` dispatches a local
  broadcast from the publishing process before `publish/2` returns, so
  "nothing else arrived" is `refute_received` right after publishing.

  Assertions compare with `===`.

  `Phoenix.PubSub` only subscribes the calling process, so a dead process
  can never be subscribed; `subscriber that exits normally is removed` and
  `crashed subscriber is removed` cover the cleanup.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Events
  alias InternetOfDogs.Domain.{DeviceConfig, Device, SafeZone, Time, Uuid}
  alias InternetOfDogs.Ingest

  # Fixtures ------------------------------------------------------------------

  defp id(raw) do
    {:ok, id} = Uuid.parse(raw)
    id
  end

  # Owns `device_a` and `device_a2`.
  defp owner_a, do: id("a0000000-0000-4000-8000-00000000000a")
  # Owns `device_b`.
  defp owner_b, do: id("b0000000-0000-4000-8000-00000000000b")
  defp device_a, do: id("0f8fad5b-d9cb-469f-a165-70867728950e")
  defp device_a2, do: id("3d1c5f0e-2b4a-4c6d-8e9f-0a1b2c3d4e5f")
  defp device_b, do: id("7c9e6679-7425-40de-944b-e07fc1f90ae7")
  defp zone_id, do: id("16fd2706-8baf-433b-82eb-8c7fada847da")

  # The owner of a fixture device.
  defp owner_of(device_id), do: if(device_id == device_b(), do: owner_b(), else: owner_a())

  defp at(seconds), do: Time.from_unix_seconds(1_767_225_600 + seconds)

  defp make_device(device_id) do
    %{
      id: device_id,
      name: "Luna",
      hardware_id: "collar-001",
      created_at: at(0),
      has_token: true,
      battery_tier: :normal,
      config: DeviceConfig.default(device_id),
      owner_id: owner_of(device_id),
      map_visibility: :community,
      approximate_location: true,
      is_lost: false,
      lost_since: nil,
      lost_expires_at: nil,
      is_favorite: false,
      ring_requested_at: nil
    }
  end

  defp make_pet(device_id) do
    %{
      pet_id: device_id,
      name: "Luna",
      owner_handle: "Ana",
      status: "community",
      is_lost: false,
      latitude: -34.6012,
      longitude: -58.3811,
      is_approximate: true,
      approximate_radius_m: 150,
      recorded_at: at(30)
    }
  end

  # Event constructors with the fixture owner filled in.

  defp created(device_id), do: {:device_created, owner_of(device_id), make_device(device_id)}
  defp updated(device_id), do: {:device_updated, owner_of(device_id), make_device(device_id)}
  defp deleted(device_id), do: {:device_deleted, owner_of(device_id), device_id}

  defp config_updated(device_id),
    do: {:config_updated, owner_of(device_id), make_config(device_id)}

  defp zone_created(device_id),
    do: {:safe_zone_created, owner_of(device_id), make_zone(device_id)}

  defp zone_updated(device_id),
    do: {:safe_zone_updated, owner_of(device_id), make_zone(device_id)}

  defp zone_deleted(device_id),
    do: {:safe_zone_deleted, owner_of(device_id), device_id, zone_id()}

  defp telemetry(device_id),
    do: {:telemetry_ingested, owner_of(device_id), make_ingested(device_id)}

  defp acknowledged(device_id),
    do: {:alert_acknowledged, owner_of(device_id), make_acknowledged_alert(device_id)}

  defp pet_updated(device_id),
    do: {:community_pet_updated, owner_of(device_id), make_pet(device_id)}

  defp pet_removed(device_id), do: {:community_pet_removed, owner_of(device_id), device_id}

  # Every private event kind about a device.
  defp private_events(device_id) do
    [
      created(device_id),
      updated(device_id),
      zone_created(device_id),
      telemetry(device_id),
      config_updated(device_id),
      zone_updated(device_id),
      acknowledged(device_id),
      zone_deleted(device_id),
      deleted(device_id)
    ]
  end

  defp make_config(device_id),
    do: %{DeviceConfig.default(device_id) | config_version: 2, tracking_mode: :live}

  defp make_acknowledged_alert(device_id) do
    %{
      id: id("9b2f4c1e-3d5a-4e6f-8a7b-1c2d3e4f5a6b"),
      device_id: device_id,
      safe_zone_id: nil,
      alert_type: :low_battery,
      message: "Luna battery is low (19%)",
      latitude: -34.6007,
      longitude: -58.3806,
      recorded_at: at(30),
      created_at: at(31),
      acknowledged_at: at(90)
    }
  end

  defp make_zone(device_id) do
    %{
      id: zone_id(),
      device_id: device_id,
      name: "Home Yard",
      geometry: {:circle, -34.6037, -58.3816, 150.0},
      active: true,
      created_at: at(0)
    }
  end

  defp make_ingested(device_id) do
    %{
      telemetry: %{
        device_id: device_id,
        recorded_at: at(30),
        received_at: at(31),
        latitude: -34.6007,
        longitude: -58.3806,
        altitude_m: nil,
        accuracy_m: 4.5,
        speed_mps: 1.2,
        battery_pct: 92,
        signal_rssi: nil
      },
      geofence_status: [
        %{safe_zone_id: zone_id(), name: "Home Yard", inside: false, distance_m: 345.21}
      ],
      alerts_triggered: [
        %{
          id: id("9b2f4c1e-3d5a-4e6f-8a7b-1c2d3e4f5a6b"),
          device_id: device_id,
          safe_zone_id: zone_id(),
          alert_type: :exited_safe_zone,
          message: "Luna left safe zone 'Home Yard' (345.2 m from center)",
          latitude: -34.6007,
          longitude: -58.3806,
          recorded_at: at(30),
          created_at: at(31),
          acknowledged_at: nil
        }
      ]
    }
  end

  # A PubSub server under a fresh name, stopped with the test.
  defp start_pubsub do
    name = :"internet_of_dogs_pubsub_test_#{System.unique_integer([:positive])}"
    start_supervised!({Phoenix.PubSub, name: name})
    name
  end

  defp publish_all(bus, events), do: Enum.each(events, &Events.publish(&1, bus))

  defp receive_event do
    receive do
      {:internet_of_dogs_event, event} -> event
    after
      1000 -> flunk("no event received")
    end
  end

  defp receive_n(count), do: Enum.map(List.duplicate(nil, count), fn _ -> receive_event() end)

  defp assert_no_event, do: refute_received({:internet_of_dogs_event, _})

  # Run `body` in a new process subscribed with `filter`, and wait until it
  # has subscribed. It sends `{:report, events}` with the first `count`
  # events it receives.
  defp spawn_subscriber(bus, filter, count) do
    test = self()

    pid =
      spawn(fn ->
        Events.subscribe(filter, bus)
        send(test, :ready)
        send(test, {:report, receive_n(count)})
      end)

    assert_receive :ready, 1000
    pid
  end

  # Retry `check` until it holds, for state that changes in other processes
  # in no guaranteed order (such as a Registry noticing an exit).
  defp eventually(check, attempts \\ 100) do
    cond do
      check.() ->
        true

      attempts == 0 ->
        false

      true ->
        Process.sleep(10)
        eventually(check, attempts - 1)
    end
  end

  # Delivery ------------------------------------------------------------------

  test "owner feed receives every private event of the owner" do
    bus = start_pubsub()
    Events.subscribe({:owner_feed, owner_a(), true}, bus)

    published = private_events(device_a()) ++ private_events(device_a2())
    publish_all(bus, published)

    assert receive_n(length(published)) === published
    assert_no_event()
  end

  test "owner feed never receives another owner's private events" do
    bus = start_pubsub()
    Events.subscribe({:owner_feed, owner_b(), true}, bus)

    publish_all(bus, private_events(device_a()) ++ private_events(device_a2()))
    # Owner B's own device still gets through, and only it.
    Events.publish(telemetry(device_b()), bus)

    assert receive_event() === telemetry(device_b())
    assert_no_event()
  end

  test "owner device only skips other devices" do
    bus = start_pubsub()
    Events.subscribe({:owner_device_only, owner_a(), device_a()}, bus)

    publish_all(bus, [
      created(device_b()),
      telemetry(device_b()),
      telemetry(device_a2()),
      zone_created(device_b()),
      telemetry(device_a()),
      deleted(device_b()),
      config_updated(device_a2()),
      zone_deleted(device_a()),
      pet_updated(device_a())
    ])

    assert receive_n(2) === [telemetry(device_a()), zone_deleted(device_a())]
    assert_no_event()
  end

  test "owner device only filters every event type" do
    bus = start_pubsub()
    Events.subscribe({:owner_device_only, owner_a(), device_a()}, bus)

    publish_all(bus, [
      config_updated(device_b()),
      config_updated(device_a()),
      zone_updated(device_b()),
      zone_updated(device_a()),
      acknowledged(device_b()),
      acknowledged(device_a()),
      updated(device_b()),
      updated(device_a())
    ])

    assert receive_n(4) === [
             config_updated(device_a()),
             zone_updated(device_a()),
             acknowledged(device_a()),
             updated(device_a())
           ]

    assert_no_event()
  end

  test "owner device only requires the device owner" do
    # The WebSocket layer never builds this filter (another owner's device
    # is 404), but the events layer does not rely on that.
    bus = start_pubsub()
    Events.subscribe({:owner_device_only, owner_b(), device_a()}, bus)

    publish_all(bus, private_events(device_a()))

    assert_no_event()
  end

  test "community events reach only other owners' feeds" do
    bus = start_pubsub()
    # Owner B, account-wide with community events: receives them.
    spawn_subscriber(bus, {:owner_feed, owner_b(), true}, 2)
    # Owner A, the pet's own owner: does not.
    Events.subscribe({:owner_feed, owner_a(), true}, bus)

    publish_all(bus, [pet_updated(device_a()), pet_removed(device_a())])

    assert_receive {:report, report}, 1000
    assert report === [pet_updated(device_a()), pet_removed(device_a())]
    assert_no_event()
  end

  test "publish_community maps diffs to events" do
    # A write that changed nothing other owners see publishes nothing;
    # published and removed diffs map to the two community events.
    bus = start_pubsub()
    spawn_subscriber(bus, {:owner_feed, owner_b(), true}, 2)

    Events.publish_community(owner_a(), device_a(), :unchanged, bus)
    Events.publish_community(owner_a(), device_a(), {:published, make_pet(device_a())}, bus)
    Events.publish_community(owner_a(), device_a(), :unchanged, bus)
    Events.publish_community(owner_a(), device_a(), :removed, bus)

    assert_receive {:report, report}, 1000
    assert report === [pet_updated(device_a()), pet_removed(device_a())]
  end

  test "community events skip device and private-only feeds" do
    bus = start_pubsub()
    Events.subscribe({:owner_feed, owner_b(), false}, bus)
    publish_all(bus, [pet_updated(device_a()), pet_removed(device_a())])
    assert_no_event()

    Events.subscribe({:owner_device_only, owner_b(), device_b()}, bus)
    publish_all(bus, [pet_updated(device_a()), pet_updated(device_b())])
    assert_no_event()
  end

  test "matches?" do
    private_a = {:private, owner_a(), device_a()}
    community_a = {:other_owners, owner_a()}

    assert Events.matches?({:owner_feed, owner_a(), true}, private_a)
    assert Events.matches?({:owner_feed, owner_a(), false}, private_a)
    refute Events.matches?({:owner_feed, owner_b(), true}, private_a)
    assert Events.matches?({:owner_device_only, owner_a(), device_a()}, private_a)
    refute Events.matches?({:owner_device_only, owner_a(), device_a2()}, private_a)
    refute Events.matches?({:owner_device_only, owner_b(), device_a()}, private_a)

    assert Events.matches?({:owner_feed, owner_b(), true}, community_a)
    refute Events.matches?({:owner_feed, owner_b(), false}, community_a)
    refute Events.matches?({:owner_feed, owner_a(), true}, community_a)
    refute Events.matches?({:owner_device_only, owner_b(), device_a()}, community_a)
  end

  test "audience" do
    assert Events.audience(telemetry(device_b())) === {:private, owner_b(), device_b()}
    assert Events.audience(zone_deleted(device_a2())) === {:private, owner_a(), device_a2()}
    assert Events.audience(pet_updated(device_a())) === {:other_owners, owner_a()}
    assert Events.audience(pet_removed(device_b())) === {:other_owners, owner_b()}
  end

  test "subscribers receive independently" do
    bus = start_pubsub()
    Events.subscribe({:owner_feed, owner_a(), true}, bus)
    # A second process subscribes for device A2 only and reports what it gets.
    spawn_subscriber(bus, {:owner_device_only, owner_a(), device_a2()}, 1)

    Events.publish(created(device_a()), bus)
    Events.publish(created(device_a2()), bus)

    assert receive_n(2) === [created(device_a()), created(device_a2())]
    assert_receive {:report, report}, 1000
    assert report === [created(device_a2())]
  end

  test "unsubscribe stops delivery" do
    bus = start_pubsub()
    Events.subscribe({:owner_feed, owner_a(), true}, bus)
    assert Events.subscriber_count(bus) === 1

    Events.unsubscribe()
    Events.publish(created(device_a()), bus)

    assert Events.subscriber_count(bus) === 0
    assert_no_event()
  end

  test "resubscribing replaces the subscription" do
    bus = start_pubsub()
    Events.subscribe({:owner_device_only, owner_a(), device_a()}, bus)
    Events.subscribe({:owner_device_only, owner_a(), device_a2()}, bus)
    assert Events.subscriber_count(bus) === 1

    Events.publish(deleted(device_a()), bus)
    Events.publish(deleted(device_a2()), bus)

    assert receive_event() === deleted(device_a2())
    assert_no_event()
  end

  # Monitoring ------------------------------------------------------------------

  test "crashed subscriber is removed" do
    bus = start_pubsub()
    test = self()

    subscriber =
      spawn(fn ->
        Events.subscribe({:owner_feed, owner_a(), true}, bus)
        send(test, :ready)
        Process.sleep(:infinity)
      end)

    assert_receive :ready, 1000
    assert Events.subscriber_count(bus) === 1

    # Killed processes run no cleanup code, so only the Registry can notice.
    Process.exit(subscriber, :kill)
    # Publishing while the exit may still be in flight is harmless.
    Events.publish(created(device_a()), bus)

    assert eventually(fn -> Events.subscriber_count(bus) === 0 end)
    Events.publish(deleted(device_a()), bus)
    assert Events.subscriber_count(bus) === 0
    assert Process.alive?(Process.whereis(bus))
  end

  test "subscriber that exits normally is removed" do
    bus = start_pubsub()
    test = self()

    spawn(fn ->
      Events.subscribe({:owner_feed, owner_a(), true}, bus)
      send(test, :done)
    end)

    assert_receive :done, 1000
    assert eventually(fn -> Events.subscriber_count(bus) === 0 end)
  end

  test "publish without a running PubSub does not raise" do
    missing = :internet_of_dogs_missing_pubsub
    assert Events.publish(deleted(device_a()), missing) === :ok
    Process.put({Events, :subscription}, {missing, ["owner:" <> owner_a()]})
    assert Events.unsubscribe() === :ok
  end

  # JSON ----------------------------------------------------------------------

  defp encode(event), do: Jason.encode!(Events.to_json(event))
  defp parse(event), do: Jason.decode!(encode(event))

  test "device_created JSON" do
    json = parse(created(device_a()))

    assert {json["type"], json["device"]["id"], json["device"]["name"],
            json["device"]["hardware_id"]} ===
             {"device_created", device_a(), "Luna", "collar-001"}
  end

  test "device_deleted JSON" do
    assert encode(deleted(device_a())) ===
             ~s({"type":"device_deleted","device_id":"#{device_a()}"})
  end

  test "safe_zone_created JSON" do
    json = parse(zone_created(device_a()))

    assert {json["type"], json["safe_zone"]["id"], json["safe_zone"]["device_id"],
            json["safe_zone"]["radius_m"]} ===
             {"safe_zone_created", zone_id(), device_a(), 150.0}
  end

  test "safe_zone_deleted JSON" do
    assert encode(zone_deleted(device_a())) ===
             ~s({"type":"safe_zone_deleted","device_id":"#{device_a()}","safe_zone_id":"#{zone_id()}"})
  end

  test "telemetry JSON" do
    json = parse(telemetry(device_a()))

    assert {json["type"], json["telemetry"]["device_id"], json["telemetry"]["latitude"],
            json["telemetry"]["battery_pct"], Enum.map(json["geofence_status"], & &1["inside"]),
            Enum.map(json["alerts_triggered"], & &1["alert_type"])} ===
             {"telemetry", device_a(), -34.6007, 92, [false], ["exited_safe_zone"]}
  end

  test "telemetry JSON matches the REST response" do
    # The WebSocket event is the REST ingestion response plus a `type` field.
    event = make_ingested(device_a())
    "{" <> rest_fields = Jason.encode!(Jason.OrderedObject.new(Ingest.to_json_fields(event)))

    assert encode({:telemetry_ingested, owner_a(), event}) ===
             ~s({"type":"telemetry",) <> rest_fields
  end

  test "config_updated JSON" do
    json = parse(config_updated(device_a()))
    assert json["type"] === "config_updated"
    assert DeviceConfig.decode(json["config"]) === {:ok, make_config(device_a())}
    # The frame is exactly {"type": ..., "config": <DeviceConfig>}.
    assert encode(config_updated(device_a())) ===
             ~s({"type":"config_updated","config":) <>
               Jason.encode!(DeviceConfig.to_json(make_config(device_a()))) <> "}"
  end

  test "safe_zone_updated JSON" do
    zone = %{make_zone(device_a()) | active: false, geometry: {:circle, -34.6037, -58.3816, 80.0}}

    assert encode({:safe_zone_updated, owner_a(), zone}) ===
             ~s({"type":"safe_zone_updated","safe_zone":) <>
               Jason.encode!(SafeZone.to_json(zone)) <> "}"

    json = parse({:safe_zone_updated, owner_a(), zone})
    assert {json["safe_zone"]["active"], json["safe_zone"]["radius_m"]} === {false, 80.0}
  end

  test "alert_acknowledged JSON" do
    acknowledged = make_acknowledged_alert(device_a())

    assert encode({:alert_acknowledged, owner_a(), acknowledged}) ===
             ~s({"type":"alert_acknowledged","device_id":"#{device_a()}","alert":) <>
               Jason.encode!(InternetOfDogs.Domain.Alert.to_json(acknowledged)) <> "}"

    json = parse({:alert_acknowledged, owner_a(), acknowledged})

    assert {json["alert"]["alert_type"], json["alert"]["acknowledged_at"]} ===
             {"low_battery", "2026-01-01T00:01:30Z"}
  end

  test "telemetry JSON carries battery alerts" do
    ingested = %{
      make_ingested(device_a())
      | alerts_triggered: [
          %{
            make_acknowledged_alert(device_a())
            | alert_type: :critical_battery,
              acknowledged_at: nil
          }
        ]
    }

    json = parse({:telemetry_ingested, owner_a(), ingested})

    assert Enum.map(json["alerts_triggered"], &{&1["alert_type"], &1["safe_zone_id"]}) ===
             [{"critical_battery", nil}]
  end

  test "device_created JSON never carries a token" do
    encoded = encode(created(device_a()))
    refute String.contains?(encoded, "device_token")
    refute String.contains?(encoded, "token_hash")
    json = Jason.decode!(encoded)
    assert json["device"]["has_token"] === true
    assert json["device"]["config"]["config_version"] === 1
  end

  test "device_updated JSON" do
    assert encode(updated(device_a())) ===
             ~s({"type":"device_updated","device":) <>
               Jason.encode!(Device.to_json(make_device(device_a()))) <> "}"

    assert parse(updated(device_a()))["device"]["map_visibility"] === "community"
  end

  test "device_updated JSON carries favorite toggles and ring requests" do
    device = %{make_device(device_a()) | is_favorite: true, ring_requested_at: at(90)}
    json = parse({:device_updated, owner_a(), device})

    assert {json["type"], json["device"]["is_favorite"], json["device"]["ring_requested_at"]} ===
             {"device_updated", true, "2026-01-01T00:01:30Z"}

    # Neither is something other owners hear about.
    assert Events.audience({:device_updated, owner_a(), device}) ===
             {:private, owner_a(), device_a()}
  end

  test "community_pet_updated JSON" do
    assert encode(pet_updated(device_a())) ===
             ~s({"type":"community_pet_updated","pet":) <>
               Jason.encode!(InternetOfDogs.Domain.Community.to_json(make_pet(device_a()))) <> "}"
  end

  test "community_pet_removed JSON" do
    assert encode(pet_removed(device_a())) ===
             ~s({"type":"community_pet_removed","pet_id":"#{device_a()}"})
  end

  test "frames never carry the owner id" do
    for event <- private_events(device_a()) ++ [pet_updated(device_a()), pet_removed(device_a())] do
      encoded = encode(event)
      refute String.contains?(encoded, owner_a())
      refute String.contains?(encoded, "owner_id")
    end
  end

  test "every event has a type" do
    events = [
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
      pet_removed(device_a())
    ]

    assert Enum.map(events, &parse(&1)["type"]) === [
             "device_created",
             "device_updated",
             "device_deleted",
             "config_updated",
             "safe_zone_created",
             "safe_zone_updated",
             "safe_zone_deleted",
             "telemetry",
             "alert_acknowledged",
             "community_pet_updated",
             "community_pet_removed"
           ]
  end

  test "event device and owner id" do
    assert Events.event_device_id(zone_created(device_b())) === device_b()
    assert Events.event_device_id(telemetry(device_a())) === device_a()
    assert Events.event_device_id(config_updated(device_b())) === device_b()
    assert Events.event_device_id(zone_updated(device_b())) === device_b()
    assert Events.event_device_id(acknowledged(device_b())) === device_b()
    assert Events.event_device_id(updated(device_a2())) === device_a2()
    assert Events.event_device_id(pet_updated(device_b())) === device_b()
    assert Events.event_device_id(pet_removed(device_a())) === device_a()
    assert Events.event_owner_id(telemetry(device_b())) === owner_b()
    assert Events.event_owner_id(pet_removed(device_a2())) === owner_a()
  end

  # Topics --------------------------------------------------------------------

  # Lost & Found -----------------------------------------------------------------

  defp make_report do
    %{
      id: zone_id(),
      kind: :lost,
      status: :active,
      owner_id: owner_a(),
      linked_device_id: device_a(),
      linked_pet_public: false,
      pet_name: "Luna",
      size: "small",
      colors: "brown",
      breed: nil,
      has_collar: "no",
      custody_state: nil,
      description: "Shy",
      latitude: 1.0,
      longitude: 2.0,
      location_note: nil,
      observed_at: at(0),
      expires_at: at(60),
      contact_name: "Ana",
      contact_info: "555 0100",
      flag_count: 4,
      created_at: at(0),
      updated_at: at(0),
      photos: [],
      update_count: 0
    }
  end

  defp report_events do
    update = %{
      id: device_b(),
      kind: :comment,
      author_name: "Leo",
      body: "Seen her",
      latitude: nil,
      longitude: nil,
      observed_at: nil,
      created_at: at(1),
      linked_report: nil
    }

    [
      {:community_report_created, make_report()},
      {:community_report_updated, make_report()},
      {:community_report_resolved, zone_id(), :reunited},
      {:community_report_update_added, zone_id(), update}
    ]
  end

  test "report events reach the public feed only, and nothing else does" do
    server = :"#{__MODULE__}.PublicReports"
    start_supervised!({Phoenix.PubSub, name: server})

    owner_filters = [
      {:owner_feed, owner_a(), true},
      {:owner_feed, owner_b(), true},
      {:owner_device_only, owner_a(), device_a()}
    ]

    Events.subscribe(:public_reports, server)

    for event <- report_events() do
      Events.publish(event, server)
      assert_received {:internet_of_dogs_event, ^event}
      for filter <- owner_filters, do: refute(Events.matches?(filter, Events.audience(event)))
    end

    for event <- [created(device_a()), telemetry(device_a()), pet_updated(device_a())] do
      Events.publish(event, server)
      refute Events.matches?(:public_reports, Events.audience(event))
    end

    refute_received {:internet_of_dogs_event, _}
  end

  test "report events carry nothing private" do
    frames = Enum.map(report_events(), &Jason.encode!(Events.to_json(&1)))

    assert Enum.map(frames, &Jason.decode!(&1)["type"]) == [
             "community_report_created",
             "community_report_updated",
             "community_report_resolved",
             "community_report_update_added"
           ]

    for frame <- frames,
        secret <- [owner_a(), device_a(), "555 0100", "contact", "flag", "token"],
        do: refute(frame =~ secret, "#{frame} has #{secret}")

    assert Jason.decode!(Enum.at(frames, 2)) == %{
             "type" => "community_report_resolved",
             "report_id" => zone_id(),
             "status" => "reunited"
           }
  end

  test "topics" do
    assert Events.topics(:public_reports) === ["community:public"]

    assert Events.topics({:owner_feed, owner_a(), true}) === ["owner:" <> owner_a(), "community"]
    assert Events.topics({:owner_feed, owner_a(), false}) === ["owner:" <> owner_a()]

    assert Events.topics({:owner_device_only, owner_a(), device_a()}) ===
             ["owner:" <> owner_a() <> ":device:" <> device_a()]
  end
end
