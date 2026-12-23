defmodule InternetOfDogs.Events do
  @moduledoc """
  Live API events over `Phoenix.PubSub` (the server named
  `InternetOfDogs.PubSub`).

  HTTP handlers publish an event after the corresponding database write has
  committed, and every subscriber whose filter matches receives it as a
  `{:internet_of_dogs_event, event}` message. WebSocket connections
  (`InternetOfDogsWeb.LiveSocket`) are the subscribers.

  `:device_updated` is published for sharing changes, lost reports, favorite
  toggles and ring requests.

  Events are tenant-scoped. Private events (everything about a device
  except community map updates) carry the device's owner and only reach that
  owner's subscriptions; community events (`:community_pet_updated`,
  `:community_pet_removed`) carry the sanitized community pet and only reach
  *other* owners' account-wide feeds. Lost & Found events
  (`:community_report_*`) are public: they carry what anyone can read
  without an account and only reach the public feed, which receives nothing
  else. Topics:

  | Topic | Carries |
  | --- | --- |
  | `"owner:<owner id>"` | every private event about the owner's devices |
  | `"owner:<owner id>:device:<device id>"` | the private events about one device |
  | `"community"` | every community event, of every owner |
  | `"community:public"` | every Lost & Found report event |

  Topics only narrow the broadcast. Every subscription registers its filter
  with this module as its `Phoenix.PubSub.Sender`, which checks `matches?/2`
  before delivering, so the `"community"` topic never shows an owner their
  own pets and the filters hold whatever the topic layout.

  Each process holds at most one subscription: subscribing again replaces
  it. `Phoenix.PubSub` (a `Registry`) drops the subscriptions of a process
  that exits, for whatever reason, so dead subscribers never accumulate.
  """

  @behaviour Phoenix.PubSub.Sender

  require Logger

  alias InternetOfDogs.Domain.{Alert, Community, CommunityReport, Device, DeviceConfig, SafeZone}
  alias InternetOfDogs.Ingest

  @pubsub InternetOfDogs.PubSub
  @community_topic "community"
  @public_topic "community:public"
  @subscription_key {__MODULE__, :subscription}

  @typedoc """
  Something that changed in the API's data. The second element is the owner
  of the device the event is about, except in the public
  `:community_report_*` events, which have no owner.

  - `:device_updated`: a device's sharing settings or lost report changed,
    the owner set or cleared it as a favorite, or asked its collar to ring;
  - `:config_updated`: a device's remote configuration changed (new
    `config_version`);
  - `:telemetry_ingested`: one stored point (a batch publishes one per
    accepted point, oldest first);
  - `:community_pet_updated`: a pet appeared on, or changed on, the
    community map (only when what other owners see changed);
  - `:community_pet_removed`: a pet left the community map (hidden, found,
    or deleted);
  - `:community_report_created` / `:community_report_updated`: a Lost &
    Found report was posted or edited;
  - `:community_report_resolved`: a report left the map, `:reunited` or
    `:removed` by an admin;
  - `:community_report_update_added`: somebody posted a comment, a sighting
    or a link on the report with this id.
  """
  @type event ::
          {:device_created, String.t(), Device.t()}
          | {:device_updated, String.t(), Device.t()}
          | {:device_deleted, String.t(), String.t()}
          | {:config_updated, String.t(), DeviceConfig.t()}
          | {:safe_zone_created, String.t(), SafeZone.t()}
          | {:safe_zone_updated, String.t(), SafeZone.t()}
          | {:safe_zone_deleted, String.t(), String.t(), String.t()}
          | {:telemetry_ingested, String.t(), Ingest.ingested()}
          | {:alert_acknowledged, String.t(), Alert.t()}
          | {:community_pet_updated, String.t(), Community.pet()}
          | {:community_pet_removed, String.t(), String.t()}
          | {:community_report_created, CommunityReport.t()}
          | {:community_report_updated, CommunityReport.t()}
          | {:community_report_resolved, String.t(), :reunited | :removed}
          | {:community_report_update_added, String.t(), CommunityReport.update()}

  @typedoc """
  Which events a subscriber receives: every private event about the
  owner's devices plus, with `include_community`, community events about
  other owners' pets (`:owner_feed`); only the private events about one
  device of the owner (`:owner_device_only`); or only the public events
  about Lost & Found reports (`:public_reports`).
  """
  @type filter ::
          {:owner_feed, owner_id :: String.t(), include_community :: boolean()}
          | {:owner_device_only, owner_id :: String.t(), device_id :: String.t()}
          | :public_reports

  @typedoc "Who an event is for: the device's owner only, every other owner, or anyone."
  @type audience ::
          {:private, owner_id :: String.t(), device_id :: String.t()}
          | {:other_owners, owner_id :: String.t()}
          | :public

  # Subscribing ---------------------------------------------------------------

  @doc """
  Subscribe the calling process to the events matching `filter`, delivered
  as `{:internet_of_dogs_event, event}` messages.

  Synchronous: once it returns, every event published afterwards reaches
  this process. Subscribing again replaces the previous subscription.
  `server` is the `Phoenix.PubSub` server (another one only in tests).
  """
  @spec subscribe(filter(), atom()) :: :ok
  def subscribe(filter, server \\ @pubsub) do
    unsubscribe()
    topics = topics(filter)
    Enum.each(topics, &(:ok = Phoenix.PubSub.subscribe(server, &1, sender: {__MODULE__, filter})))
    Process.put(@subscription_key, {server, topics})
    :ok
  end

  @doc """
  Remove the calling process's subscription, if any. Safe to call when the
  PubSub server is not running.
  """
  @spec unsubscribe() :: :ok
  def unsubscribe do
    case Process.delete(@subscription_key) do
      nil -> :ok
      {server, topics} -> Enum.each(topics, &safe_unsubscribe(server, &1))
    end
  end

  defp safe_unsubscribe(server, topic) do
    Phoenix.PubSub.unsubscribe(server, topic)
  rescue
    # A restarted server starts without subscribers: nothing to undo.
    ArgumentError -> :ok
  end

  @doc "The topics a subscription with `filter` listens on."
  @spec topics(filter()) :: [String.t()]
  def topics({:owner_feed, owner_id, true}), do: [owner_topic(owner_id), @community_topic]
  def topics({:owner_feed, owner_id, false}), do: [owner_topic(owner_id)]

  def topics({:owner_device_only, owner_id, device_id}),
    do: [device_topic(owner_id, device_id)]

  def topics(:public_reports), do: [@public_topic]

  defp owner_topic(owner_id), do: "owner:" <> owner_id
  defp device_topic(owner_id, device_id), do: "owner:" <> owner_id <> ":device:" <> device_id

  @doc """
  The number of processes with a live subscription. Mainly useful for tests
  and diagnostics.
  """
  @spec subscriber_count(atom()) :: non_neg_integer()
  def subscriber_count(server \\ @pubsub) do
    # Phoenix.PubSub registers subscriptions in a duplicate-keys Registry
    # named after the PubSub server.
    server
    |> Registry.select([{{:_, :"$1", :_}, [], [:"$1"]}])
    |> Enum.uniq()
    |> length()
  end

  # Publishing ----------------------------------------------------------------

  @doc """
  Broadcast an event to every matching subscriber.

  Never raises: publishing happens after a database write has committed,
  and a PubSub restart must not turn that success into an error response.
  If the PubSub server is not running, the event is dropped with a warning.
  """
  @spec publish(event(), atom()) :: :ok
  def publish(event, server \\ @pubsub) do
    message = {:internet_of_dogs_event, event}

    try do
      case audience(event) do
        {:private, owner_id, device_id} ->
          Phoenix.PubSub.broadcast(server, owner_topic(owner_id), message)
          Phoenix.PubSub.broadcast(server, device_topic(owner_id, device_id), message)

        {:other_owners, _owner_id} ->
          Phoenix.PubSub.broadcast(server, @community_topic, message)

        :public ->
          Phoenix.PubSub.broadcast(server, @public_topic, message)
      end

      :ok
    rescue
      ArgumentError ->
        Logger.warning("PubSub is not running; dropping a live update event")
        :ok
    end
  end

  @doc """
  Publish how a committed write changed what other owners see of the pet
  `pet_id` of `owner_id`: `:community_pet_updated`, `:community_pet_removed`
  or nothing.
  """
  @spec publish_community(String.t(), String.t(), Community.diff(), atom()) :: :ok
  def publish_community(owner_id, pet_id, diff, server \\ @pubsub)

  def publish_community(owner_id, _pet_id, {:published, pet}, server),
    do: publish({:community_pet_updated, owner_id, pet}, server)

  def publish_community(owner_id, pet_id, :removed, server),
    do: publish({:community_pet_removed, owner_id, pet_id}, server)

  def publish_community(_owner_id, _pet_id, :unchanged, _server), do: :ok

  @doc false
  # `Phoenix.PubSub.Sender`: deliver an event only to the subscriptions
  # whose filter matches it. Runs in the publishing process.
  @impl Phoenix.PubSub.Sender
  def send(pid, filter, {:internet_of_dogs_event, event} = message, state) do
    if matches?(filter, audience(event)), do: Kernel.send(pid, message)
    state
  end

  # Routing -------------------------------------------------------------------

  @doc "Whether a subscription with `filter` receives an event for `audience`."
  @spec matches?(filter(), audience()) :: boolean()
  def matches?({:owner_feed, subscriber, _}, {:private, owner_id, _device_id}),
    do: subscriber == owner_id

  def matches?({:owner_device_only, subscriber, subscribed}, {:private, owner_id, device_id}),
    do: subscriber == owner_id and subscribed == device_id

  def matches?({:owner_feed, subscriber, include_community}, {:other_owners, owner_id}),
    do: include_community and subscriber != owner_id

  def matches?({:owner_device_only, _, _}, {:other_owners, _}), do: false
  def matches?(:public_reports, audience), do: audience == :public
  def matches?(_owner_filter, :public), do: false

  @doc "Who receives an event."
  @spec audience(event()) :: audience()
  def audience({:community_pet_updated, owner_id, _pet}), do: {:other_owners, owner_id}
  def audience({:community_pet_removed, owner_id, _pet_id}), do: {:other_owners, owner_id}
  def audience({:community_report_created, _report}), do: :public
  def audience({:community_report_updated, _report}), do: :public
  def audience({:community_report_resolved, _report_id, _status}), do: :public
  def audience({:community_report_update_added, _report_id, _update}), do: :public
  def audience(event), do: {:private, event_owner_id(event), event_device_id(event)}

  @doc "The owner of the device an event is about."
  @spec event_owner_id(event()) :: String.t()
  def event_owner_id(event), do: elem(event, 1)

  @doc "The device an event is about (for community events, the pet)."
  @spec event_device_id(event()) :: String.t()
  def event_device_id({:device_created, _, device}), do: device.id
  def event_device_id({:device_updated, _, device}), do: device.id
  def event_device_id({:device_deleted, _, device_id}), do: device_id
  def event_device_id({:config_updated, _, config}), do: config.device_id
  def event_device_id({:safe_zone_created, _, zone}), do: zone.device_id
  def event_device_id({:safe_zone_updated, _, zone}), do: zone.device_id
  def event_device_id({:safe_zone_deleted, _, device_id, _zone_id}), do: device_id
  def event_device_id({:telemetry_ingested, _, ingested}), do: ingested.telemetry.device_id
  def event_device_id({:alert_acknowledged, _, alert}), do: alert.device_id
  def event_device_id({:community_pet_updated, _, pet}), do: pet.pet_id
  def event_device_id({:community_pet_removed, _, pet_id}), do: pet_id

  # JSON ----------------------------------------------------------------------

  @doc """
  The JSON frame sent to WebSocket clients for an event. The `type` field
  discriminates the event kind. No event ever carries a collar token or the
  owner id, and community frames carry only the sanitized community pet.
  """
  @spec to_json(event()) :: Jason.OrderedObject.t()
  def to_json({:device_created, _, device}),
    do: object("device_created", [{"device", Device.to_json(device)}])

  def to_json({:device_updated, _, device}),
    do: object("device_updated", [{"device", Device.to_json(device)}])

  def to_json({:device_deleted, _, device_id}),
    do: object("device_deleted", [{"device_id", device_id}])

  def to_json({:config_updated, _, config}),
    do: object("config_updated", [{"config", DeviceConfig.to_json(config)}])

  def to_json({:safe_zone_created, _, zone}),
    do: object("safe_zone_created", [{"safe_zone", SafeZone.to_json(zone)}])

  def to_json({:safe_zone_updated, _, zone}),
    do: object("safe_zone_updated", [{"safe_zone", SafeZone.to_json(zone)}])

  def to_json({:safe_zone_deleted, _, device_id, zone_id}),
    do: object("safe_zone_deleted", [{"device_id", device_id}, {"safe_zone_id", zone_id}])

  def to_json({:telemetry_ingested, _, ingested}),
    do: object("telemetry", Ingest.to_json_fields(ingested))

  def to_json({:alert_acknowledged, _, alert}),
    do:
      object("alert_acknowledged", [
        {"device_id", alert.device_id},
        {"alert", Alert.to_json(alert)}
      ])

  def to_json({:community_pet_updated, _, pet}),
    do: object("community_pet_updated", [{"pet", Community.to_json(pet)}])

  def to_json({:community_pet_removed, _, pet_id}),
    do: object("community_pet_removed", [{"pet_id", pet_id}])

  def to_json({:community_report_created, report}),
    do: object("community_report_created", [{"report", CommunityReport.summary_to_json(report)}])

  def to_json({:community_report_updated, report}),
    do: object("community_report_updated", [{"report", CommunityReport.summary_to_json(report)}])

  def to_json({:community_report_resolved, report_id, status}),
    do:
      object("community_report_resolved", [
        {"report_id", report_id},
        {"status", CommunityReport.status_to_string(status)}
      ])

  def to_json({:community_report_update_added, report_id, update}),
    do:
      object("community_report_update_added", [
        {"report_id", report_id},
        {"update", CommunityReport.update_to_json(update)}
      ])

  @doc "A frame that carries only a `type`, such as `connected` or `pong`."
  @spec frame(String.t()) :: Jason.OrderedObject.t()
  def frame(type), do: object(type, [])

  defp object(type, fields), do: Jason.OrderedObject.new([{"type", type} | fields])
end
