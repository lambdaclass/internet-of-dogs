defmodule InternetOfDogs.Domain.Admin do
  @moduledoc """
  The platform admin API (`/api/v1/admin/*`): the operational status of a
  collar, the query parameters of the admin listings, the role patch, the
  audit log vocabulary, and the JSON of every admin response.

  Everything here is pure. The maps it serializes are built by
  `InternetOfDogs.DB.Admin`; each serializer picks its fields explicitly, so no
  secret (`owners.password_hash`, `owner_sessions.token_hash`,
  `devices.token_hash`, `webhooks.secret`, `push_subscriptions.auth`) can
  ever reach an admin response, even if a row carried one. Neither can a
  linked identity's provider subject (`owner_identities.provider_subject`):
  admins see which providers a member signs in with, not the member's
  account id at Google or Apple.

  ## Operational status

  How recently a collar reported, relative to how often it is expected to
  wake (`operational_status/3`):

  | Status | Condition |
  | --- | --- |
  | `never_seen` | no fix stored yet |
  | `online` | `age_s <= max(2 * effective_s, 600)` |
  | `stale` | `age_s <= max(6 * effective_s, 3600)` |
  | `offline` | older than that |

  `effective_s` is `live_interval_s` in `live` mode, `eco_interval_s` in
  `eco` mode, and `max(normal_interval_s, stationary_max_interval_s)` in
  `normal` mode, since a resting collar backs off up to
  `stationary_max_interval_s` between wakes and must not look stale for it.
  `InternetOfDogs.DB.Admin` evaluates the same rule in SQL (from
  `status_thresholds/0`) to filter and count devices by status.
  """

  alias InternetOfDogs.Domain.{
    Alert,
    Battery,
    CellObservation,
    CommunityReport,
    Decode,
    Delivery,
    DeviceConfig,
    Owner,
    SafeZone,
    Sharing,
    Telemetry,
    Time,
    Uuid,
    Validation
  }

  @online_factor 2
  @online_floor_s 600
  @stale_factor 6
  @stale_floor_s 3600

  @default_limit 50
  @max_limit 200
  @max_offset 1_000_000
  @max_search_length 100

  @statuses [:online, :stale, :offline, :never_seen]
  @audit_actions [
    :owner_role_changed,
    :owner_sessions_revoked,
    :device_lost_cleared,
    :delivery_retried,
    :community_report_removed
  ]
  @role_patch_fields ["role"]

  # Cells of these RATs have an E-UTRAN identity (eNodeB id and sector).
  @lte_rats ~w(lte_cat_m nb_iot lte)

  # Downlink EARFCN ranges (3GPP TS 36.101, table 5.7.3-1) of the bands
  # collars are likely to camp on.
  @lte_bands [
    {0..599, "B1"},
    {600..1199, "B2"},
    {1200..1949, "B3"},
    {1950..2399, "B4"},
    {2400..2649, "B5"},
    {2750..3449, "B7"},
    {3450..3799, "B8"},
    {5010..5179, "B12"},
    {5180..5279, "B13"},
    {5730..5849, "B17"},
    {6150..6449, "B20"},
    {8040..8689, "B25"},
    {8690..9039, "B26"},
    {9210..9659, "B28"},
    {66_436..67_335, "B66"},
    {68_586..68_935, "B71"}
  ]

  @type status :: :online | :stale | :offline | :never_seen

  @type audit_action ::
          :owner_role_changed
          | :owner_sessions_revoked
          | :device_lost_cleared
          | :delivery_retried
          | :community_report_removed

  @type target_type :: :owner | :device | :delivery | :community_report

  @typedoc "Filters of `GET /api/v1/admin/owners`. `q` is trimmed and non-empty."
  @type owners_query :: %{
          q: String.t() | nil,
          role: Owner.role() | nil,
          limit: 1..200,
          offset: non_neg_integer()
        }

  @typedoc "Filters of `GET /api/v1/admin/devices`."
  @type devices_query :: %{
          q: String.t() | nil,
          owner_id: Uuid.t() | nil,
          status: status() | nil,
          battery_tier: Battery.tier() | nil,
          lost_only: boolean(),
          limit: 1..200,
          offset: non_neg_integer()
        }

  @typedoc "Filters of `GET /api/v1/admin/deliveries`."
  @type deliveries_query :: %{
          status: Delivery.status() | nil,
          channel: Delivery.channel() | nil,
          limit: 1..200,
          offset: non_neg_integer()
        }

  @typedoc "Filters of `GET /api/v1/admin/community-reports`."
  @type community_reports_query :: %{
          status: CommunityReport.status() | nil,
          flagged_only: boolean(),
          limit: 1..200,
          offset: non_neg_integer()
        }

  @typedoc "Filters of `GET /api/v1/admin/cells`."
  @type cells_query :: %{
          q: String.t() | nil,
          rat: String.t() | nil,
          device_id: Uuid.t() | nil,
          limit: 1..200,
          offset: non_neg_integer()
        }

  @typedoc "What identifies a cell: observations with the same key are one cell."
  @type cell_key :: %{
          rat: String.t(),
          mcc: non_neg_integer(),
          mnc: non_neg_integer(),
          tac: non_neg_integer(),
          cell_id: non_neg_integer()
        }

  @typedoc "Filters of `GET /api/v1/admin/audit-logs`."
  @type audit_query :: %{action: audit_action() | nil, limit: 1..200, offset: non_neg_integer()}

  @typedoc """
  The raw body of `PATCH /api/v1/admin/owners/:id/role`. `fields` lists every
  key of the JSON object, so unknown keys can be rejected; `role` is `nil`
  when the key is missing.
  """
  @type role_patch_request :: %{fields: [String.t()], role: String.t() | nil}

  @typedoc "A validated role change."
  @type role_patch :: %{role: Owner.role()}

  # Operational status -----------------------------------------------------

  @doc """
  The multipliers and floors (in seconds) of the operational status rule:
  `online` up to `max(online_factor * effective_s, online_floor_s)`, `stale`
  up to `max(stale_factor * effective_s, stale_floor_s)`.
  """
  @spec status_thresholds() :: %{
          online_factor: pos_integer(),
          online_floor_s: pos_integer(),
          stale_factor: pos_integer(),
          stale_floor_s: pos_integer()
        }
  def status_thresholds do
    %{
      online_factor: @online_factor,
      online_floor_s: @online_floor_s,
      stale_factor: @stale_factor,
      stale_floor_s: @stale_floor_s
    }
  end

  @doc "The wake interval a collar is expected to keep, in seconds (see the module doc)."
  @spec effective_interval_s(DeviceConfig.t()) :: pos_integer()
  def effective_interval_s(%DeviceConfig{tracking_mode: :live} = config),
    do: config.live_interval_s

  def effective_interval_s(%DeviceConfig{tracking_mode: :eco} = config), do: config.eco_interval_s

  def effective_interval_s(%DeviceConfig{tracking_mode: :normal} = config),
    do: max(config.normal_interval_s, config.stationary_max_interval_s)

  @doc """
  The operational status of a collar whose newest fix was recorded at
  `last_recorded_at` (`nil` without any), at `now`. Ages are whole seconds
  (`Time.to_unix_seconds/1` of each side); a fix in the future counts as
  age 0.
  """
  @spec operational_status(Time.t() | nil, DeviceConfig.t(), Time.t()) :: status()
  def operational_status(nil, _config, _now), do: :never_seen

  def operational_status(last_recorded_at, %DeviceConfig{} = config, now) do
    effective_s = effective_interval_s(config)
    age_s = max(0, Time.to_unix_seconds(now) - Time.to_unix_seconds(last_recorded_at))

    cond do
      age_s <= max(@online_factor * effective_s, @online_floor_s) -> :online
      age_s <= max(@stale_factor * effective_s, @stale_floor_s) -> :stale
      true -> :offline
    end
  end

  @doc "Every status, in display order."
  @spec statuses() :: [status()]
  def statuses, do: @statuses

  @spec status_to_string(status()) :: String.t()
  def status_to_string(:online), do: "online"
  def status_to_string(:stale), do: "stale"
  def status_to_string(:offline), do: "offline"
  def status_to_string(:never_seen), do: "never_seen"

  @spec status_from_string(term()) :: {:ok, status()} | {:error, String.t()}
  def status_from_string("online"), do: {:ok, :online}
  def status_from_string("stale"), do: {:ok, :stale}
  def status_from_string("offline"), do: {:ok, :offline}
  def status_from_string("never_seen"), do: {:ok, :never_seen}

  def status_from_string(_),
    do: {:error, "status must be one of: online, stale, offline, never_seen"}

  # Audit log --------------------------------------------------------------

  @doc "Every audit action, as stored in `admin_audit_logs.action`."
  @spec audit_actions() :: [audit_action()]
  def audit_actions, do: @audit_actions

  @spec action_to_string(audit_action()) :: String.t()
  def action_to_string(:owner_role_changed), do: "owner_role_changed"
  def action_to_string(:owner_sessions_revoked), do: "owner_sessions_revoked"
  def action_to_string(:device_lost_cleared), do: "device_lost_cleared"
  def action_to_string(:delivery_retried), do: "delivery_retried"
  def action_to_string(:community_report_removed), do: "community_report_removed"

  @spec action_from_string(term()) :: {:ok, audit_action()} | {:error, String.t()}
  def action_from_string("owner_role_changed"), do: {:ok, :owner_role_changed}
  def action_from_string("owner_sessions_revoked"), do: {:ok, :owner_sessions_revoked}
  def action_from_string("device_lost_cleared"), do: {:ok, :device_lost_cleared}
  def action_from_string("delivery_retried"), do: {:ok, :delivery_retried}
  def action_from_string("community_report_removed"), do: {:ok, :community_report_removed}

  def action_from_string(_),
    do:
      {:error,
       "action must be one of: owner_role_changed, owner_sessions_revoked, " <>
         "device_lost_cleared, delivery_retried, community_report_removed"}

  @spec target_type_to_string(target_type()) :: String.t()
  def target_type_to_string(:owner), do: "owner"
  def target_type_to_string(:device), do: "device"
  def target_type_to_string(:delivery), do: "delivery"
  def target_type_to_string(:community_report), do: "community_report"

  @spec target_type_from_string(term()) :: {:ok, target_type()} | :error
  def target_type_from_string("owner"), do: {:ok, :owner}
  def target_type_from_string("device"), do: {:ok, :device}
  def target_type_from_string("delivery"), do: {:ok, :delivery}
  def target_type_from_string("community_report"), do: {:ok, :community_report}
  def target_type_from_string(_), do: :error

  # Query parameters -------------------------------------------------------

  @doc """
  Parse `q` (case-insensitive substring of the email, display name or
  community handle), `role`, `limit` and `offset`.
  """
  @spec parse_owners_query([{String.t(), String.t()}]) ::
          {:ok, owners_query()} | {:error, String.t()}
  def parse_owners_query(params) do
    with {:ok, q} <- search(params),
         {:ok, role} <- optional(params, "role", &Owner.role_from_string/1),
         {:ok, limit} <- limit(params),
         {:ok, offset} <- offset(params) do
      {:ok, %{q: q, role: role, limit: limit, offset: offset}}
    end
  end

  @doc """
  Parse `q` (case-insensitive substring of the pet name, hardware id, or
  owner email or display name), `owner_id`, `status`, `battery_tier`,
  `lost_only` (`true` or `false`), `limit` and `offset`.
  """
  @spec parse_devices_query([{String.t(), String.t()}]) ::
          {:ok, devices_query()} | {:error, String.t()}
  def parse_devices_query(params) do
    with {:ok, q} <- search(params),
         {:ok, owner_id} <- optional(params, "owner_id", &parse_uuid(&1, "owner_id")),
         {:ok, status} <- optional(params, "status", &status_from_string/1),
         {:ok, battery_tier} <- optional(params, "battery_tier", &parse_battery_tier/1),
         {:ok, lost_only} <- boolean(params, "lost_only"),
         {:ok, limit} <- limit(params),
         {:ok, offset} <- offset(params) do
      {:ok,
       %{
         q: q,
         owner_id: owner_id,
         status: status,
         battery_tier: battery_tier,
         lost_only: lost_only,
         limit: limit,
         offset: offset
       }}
    end
  end

  @doc "Parse `status`, `channel`, `limit` and `offset`."
  @spec parse_deliveries_query([{String.t(), String.t()}]) ::
          {:ok, deliveries_query()} | {:error, String.t()}
  def parse_deliveries_query(params) do
    with {:ok, status} <- optional(params, "status", &parse_delivery_status/1),
         {:ok, channel} <- optional(params, "channel", &parse_channel/1),
         {:ok, limit} <- limit(params),
         {:ok, offset} <- offset(params) do
      {:ok, %{status: status, channel: channel, limit: limit, offset: offset}}
    end
  end

  @doc "Parse `action`, `limit` and `offset`."
  @spec parse_audit_query([{String.t(), String.t()}]) ::
          {:ok, audit_query()} | {:error, String.t()}
  def parse_audit_query(params) do
    with {:ok, action} <- optional(params, "action", &action_from_string/1),
         {:ok, limit} <- limit(params),
         {:ok, offset} <- offset(params) do
      {:ok, %{action: action, limit: limit, offset: offset}}
    end
  end

  @doc "Parse `status` (every status by default), `flagged_only`, `limit` and `offset`."
  @spec parse_community_reports_query([{String.t(), String.t()}]) ::
          {:ok, community_reports_query()} | {:error, String.t()}
  def parse_community_reports_query(params) do
    with {:ok, status} <- optional(params, "status", &CommunityReport.status_from_string/1),
         {:ok, flagged_only} <- boolean(params, "flagged_only"),
         {:ok, limit} <- limit(params),
         {:ok, offset} <- offset(params) do
      {:ok, %{status: status, flagged_only: flagged_only, limit: limit, offset: offset}}
    end
  end

  @doc """
  Parse `q` (case-insensitive substring of a cell's numbers), `rat`,
  `device_id`, `limit` and `offset`.
  """
  @spec parse_cells_query([{String.t(), String.t()}]) ::
          {:ok, cells_query()} | {:error, String.t()}
  def parse_cells_query(params) do
    with {:ok, q} <- search(params),
         {:ok, rat} <- optional(params, "rat", &parse_rat/1),
         {:ok, device_id} <- optional(params, "device_id", &parse_uuid(&1, "device_id")),
         {:ok, limit} <- limit(params),
         {:ok, offset} <- offset(params) do
      {:ok, %{q: q, rat: rat, device_id: device_id, limit: limit, offset: offset}}
    end
  end

  @doc """
  Parse the path segments that identify a cell. The numbers are decimal and
  within `CellObservation.bounds/0`; only the first problem is reported.
  """
  @spec parse_cell_key(String.t(), String.t(), String.t(), String.t(), String.t()) ::
          {:ok, cell_key()} | {:error, String.t()}
  def parse_cell_key(raw_rat, raw_mcc, raw_mnc, raw_tac, raw_cell_id) do
    with {:ok, rat} <- parse_rat(raw_rat),
         {:ok, mcc} <- parse_cell_number(raw_mcc, :mcc),
         {:ok, mnc} <- parse_cell_number(raw_mnc, :mnc),
         {:ok, tac} <- parse_cell_number(raw_tac, :tac),
         {:ok, cell_id} <- parse_cell_number(raw_cell_id, :cell_id) do
      {:ok, %{rat: rat, mcc: mcc, mnc: mnc, tac: tac, cell_id: cell_id}}
    end
  end

  @doc "Parse `limit`, how many recent observations the detail of a cell lists."
  @spec parse_cell_detail_query([{String.t(), String.t()}]) ::
          {:ok, %{limit: 1..200}} | {:error, String.t()}
  def parse_cell_detail_query(params) do
    with {:ok, limit} <- limit(params), do: {:ok, %{limit: limit}}
  end

  # The value of the first pair with `key` (a repeated key: the first wins).
  defp param(params, key) do
    case List.keyfind(params, key, 0) do
      {_key, value} -> value
      nil -> nil
    end
  end

  defp optional(params, key, parse) do
    case param(params, key) do
      nil -> {:ok, nil}
      raw -> parse.(raw)
    end
  end

  # A blank `q` means no search. It must be text PostgreSQL accepts (valid
  # UTF-8 without NUL) and at most 100 code points long once trimmed.
  defp search(params) do
    case param(params, "q") do
      nil ->
        {:ok, nil}

      raw ->
        if String.valid?(raw) and not String.contains?(raw, <<0>>),
          do: trimmed_search(Validation.trim(raw)),
          else: {:error, "q must be valid UTF-8 text"}
    end
  end

  defp trimmed_search(""), do: {:ok, nil}

  defp trimmed_search(q) do
    if length(String.to_charlist(q)) <= @max_search_length,
      do: {:ok, q},
      else: {:error, "q must be at most #{@max_search_length} characters long"}
  end

  defp parse_uuid(raw, name) do
    case Uuid.parse(raw) do
      {:ok, id} -> {:ok, id}
      :error -> {:error, name <> " must be a valid UUID"}
    end
  end

  defp parse_battery_tier(raw) do
    case Battery.tier_from_string(raw) do
      {:ok, tier} -> {:ok, tier}
      :error -> {:error, "battery_tier must be one of: normal, low, critical"}
    end
  end

  defp parse_delivery_status(raw) do
    case Delivery.status_from_string(raw) do
      {:ok, status} -> {:ok, status}
      :error -> {:error, "status must be one of: pending, delivered, dead_letter"}
    end
  end

  defp parse_channel(raw) do
    case Delivery.channel_from_string(raw) do
      {:ok, channel} -> {:ok, channel}
      :error -> {:error, "channel must be one of: web_push, webhook, mobile_push"}
    end
  end

  defp parse_rat(raw) do
    rats = CellObservation.rats()

    if raw in rats,
      do: {:ok, raw},
      else: {:error, "rat must be one of: " <> Enum.join(rats, ", ")}
  end

  defp parse_cell_number(raw, field) do
    {min, max} = Keyword.fetch!(CellObservation.bounds(), field)

    case Validation.parse_int(raw) do
      {:ok, value} when value >= min and value <= max -> {:ok, value}
      _ -> {:error, "#{field} must be an integer between #{min} and #{max}"}
    end
  end

  # `false` when absent.
  defp boolean(params, key) do
    case param(params, key) do
      nil -> {:ok, false}
      "false" -> {:ok, false}
      "true" -> {:ok, true}
      _ -> {:error, key <> " must be true or false"}
    end
  end

  defp limit(params) do
    case param(params, "limit") do
      nil ->
        {:ok, @default_limit}

      raw ->
        case Validation.parse_int(raw) do
          {:ok, value} when value >= 1 and value <= @max_limit -> {:ok, value}
          _ -> {:error, "limit must be an integer between 1 and #{@max_limit}"}
        end
    end
  end

  defp offset(params) do
    case param(params, "offset") do
      nil ->
        {:ok, 0}

      raw ->
        case Validation.parse_int(raw) do
          {:ok, value} when value >= 0 and value <= @max_offset -> {:ok, value}
          _ -> {:error, "offset must be an integer between 0 and #{@max_offset}"}
        end
    end
  end

  # Cells ------------------------------------------------------------------

  @doc """
  The E-UTRA band of a downlink EARFCN (`"B28"`), or `nil` for a channel
  outside the known ranges. Only meaningful for LTE: a GSM cell has no
  EARFCN, and `cell_summary_to_json/1` never derives a band for one.
  """
  @spec lte_band_for_earfcn(term()) :: String.t() | nil
  def lte_band_for_earfcn(earfcn) when is_integer(earfcn) do
    Enum.find_value(@lte_bands, fn {range, band} -> if earfcn in range, do: band end)
  end

  def lte_band_for_earfcn(_), do: nil

  @doc """
  The eNodeB id of an LTE cell: the upper 20 bits of its 28-bit E-UTRAN
  cell identity. `nil` for GSM.
  """
  @spec enodeb_id(String.t(), non_neg_integer()) :: non_neg_integer() | nil
  def enodeb_id(rat, cell_id) when rat in @lte_rats, do: Bitwise.bsr(cell_id, 8)
  def enodeb_id(_rat, _cell_id), do: nil

  @doc "The sector of an LTE cell: the lower 8 bits of its identity. `nil` for GSM."
  @spec sector_id(String.t(), non_neg_integer()) :: 0..255 | nil
  def sector_id(rat, cell_id) when rat in @lte_rats, do: Bitwise.band(cell_id, 0xFF)
  def sector_id(_rat, _cell_id), do: nil

  # Role patch -------------------------------------------------------------

  @doc "The fields `PATCH /api/v1/admin/owners/:id/role` accepts."
  @spec role_patch_fields() :: [String.t()]
  def role_patch_fields, do: @role_patch_fields

  @doc """
  Decode the body of `PATCH /api/v1/admin/owners/:id/role`: its keys, then
  an optional `role` string (`null` is rejected).
  """
  @spec decode_role_patch(term()) :: Decode.result(role_patch_request())
  def decode_role_patch(data) do
    with {:ok, fields} <- Decode.object_keys(data),
         {:ok, role} <- Decode.present_field(data, "role", &Decode.string/1) do
      {:ok, %{fields: fields, role: role}}
    end
  end

  @doc "Require exactly the `role` key, set to `owner` or `admin`."
  @spec validate_role_patch(role_patch_request()) :: {:ok, role_patch()} | {:error, String.t()}
  def validate_role_patch(%{fields: fields, role: role}) do
    with :ok <- Validation.check_patch_fields(fields, @role_patch_fields, []),
         {:ok, role} <- Owner.role_from_string(role) do
      {:ok, %{role: role}}
    end
  end

  # JSON -------------------------------------------------------------------

  @doc """
  A page of a listing: the items under `key`, how many match the filters in
  total, and the `limit` and `offset` that selected the page.
  """
  @spec page_to_json(String.t(), [term()], non_neg_integer(), pos_integer(), non_neg_integer()) ::
          Jason.OrderedObject.t()
  def page_to_json(key, items, total, limit, offset) do
    Jason.OrderedObject.new([
      {key, items},
      {"total", total},
      {"limit", limit},
      {"offset", offset}
    ])
  end

  @doc "`GET /api/v1/admin/overview`: platform totals at `generated_at`."
  @spec overview_to_json(map()) :: Jason.OrderedObject.t()
  def overview_to_json(overview) do
    by_status = overview.devices_by_status
    by_tier = overview.devices_by_battery_tier

    Jason.OrderedObject.new([
      {"generated_at", Time.to_rfc3339(overview.generated_at)},
      {"owners_total", overview.owners_total},
      {"admins_total", overview.admins_total},
      {"active_sessions_total", overview.active_sessions_total},
      {"devices_total", overview.devices_total},
      {"devices_by_status",
       Jason.OrderedObject.new(
         Enum.map(@statuses, &{status_to_string(&1), Map.fetch!(by_status, &1)})
       )},
      {"devices_lost_total", overview.devices_lost_total},
      {"devices_by_battery_tier",
       Jason.OrderedObject.new([
         {"normal", by_tier.normal},
         {"low", by_tier.low},
         {"critical", by_tier.critical}
       ])},
      {"alerts_unacknowledged_total", overview.alerts_unacknowledged_total},
      {"deliveries_pending_total", overview.deliveries_pending_total},
      {"deliveries_dead_letter_total", overview.deliveries_dead_letter_total}
    ])
  end

  @doc "A row of `GET /api/v1/admin/owners`."
  @spec owner_summary_to_json(map()) :: Jason.OrderedObject.t()
  def owner_summary_to_json(owner), do: Jason.OrderedObject.new(owner_summary_fields(owner))

  defp owner_summary_fields(owner) do
    [
      {"id", owner.id},
      {"email", owner.email},
      {"display_name", owner.display_name},
      {"community_handle", owner.community_handle},
      {"role", Owner.role_to_string(owner.role)},
      {"created_at", Time.to_rfc3339(owner.created_at)},
      {"device_count", owner.device_count},
      {"active_session_count", owner.active_session_count},
      {"lost_device_count", owner.lost_device_count},
      {"unacknowledged_alerts_count", owner.unacknowledged_alerts_count},
      {"last_seen_at", nullable_time(owner.last_seen_at)}
    ]
  end

  @doc """
  `GET /api/v1/admin/owners/:id`: the summary fields, session and alert
  channel counts (never the tokens, secrets or keys themselves), the
  linked sign-in identities (`identity_to_json/1`; empty for an account
  without Google or Apple sign-in), and every device of the owner.
  """
  @spec owner_detail_to_json(map()) :: Jason.OrderedObject.t()
  def owner_detail_to_json(detail) do
    Jason.OrderedObject.new(
      owner_summary_fields(detail) ++
        [
          {"latest_session_expires_at", nullable_time(detail.latest_session_expires_at)},
          {"webhooks_count", detail.webhooks_count},
          {"active_webhooks_count", detail.active_webhooks_count},
          {"push_subscriptions_count", detail.push_subscriptions_count},
          {"identities", Enum.map(detail.identities, &identity_to_json/1)},
          {"devices", Enum.map(detail.devices, &device_summary_to_json/1)}
        ]
    )
  end

  @doc """
  A Google or Apple identity linked to an owner, as the member detail lists
  it: the provider (`google` or `apple`), the email the provider last
  asserted (`null` if it never sent one; for Apple it may be a Private
  Relay address that differs from the account's email), whether the
  provider verified it, and when it was linked. Never the provider's
  subject (`sub`), which identifies the member at the provider and is not
  needed for support.
  """
  @spec identity_to_json(map()) :: Jason.OrderedObject.t()
  def identity_to_json(identity) do
    Jason.OrderedObject.new([
      {"provider", provider_to_string(identity.provider)},
      {"email", identity.email},
      {"email_verified", identity.email_verified},
      {"created_at", Time.to_rfc3339(identity.created_at)}
    ])
  end

  defp provider_to_string(:google), do: "google"
  defp provider_to_string(:apple), do: "apple"

  @doc """
  A row of `GET /api/v1/admin/devices`. `is_lost` is whether the lost report
  is in force (reported and not expired); `owner` is `null` for the legacy
  devices registered before owner accounts existed.
  """
  @spec device_summary_to_json(map()) :: Jason.OrderedObject.t()
  def device_summary_to_json(device),
    do: Jason.OrderedObject.new(device_fields(device, &owner_reference/1))

  @doc """
  `GET /api/v1/admin/devices/:id`: the summary fields (with the owner's
  handle and role), whether the collar has a token (never the token or its
  digest), the full configuration, the newest telemetry point, the safe
  zones, and the 20 most recent alerts and deliveries.
  """
  @spec device_detail_to_json(map()) :: Jason.OrderedObject.t()
  def device_detail_to_json(detail) do
    device = detail.device

    Jason.OrderedObject.new(
      device_fields(device, &owner_detail_reference/1) ++
        [
          {"has_token", device.has_token},
          {"config", DeviceConfig.to_json(device.config)},
          {"latest_telemetry", nullable(detail.latest_telemetry, &Telemetry.to_json/1)},
          {"safe_zones", Enum.map(detail.safe_zones, &SafeZone.to_json/1)},
          {"recent_alerts", Enum.map(detail.recent_alerts, &Alert.to_json/1)},
          {"recent_deliveries", Enum.map(detail.recent_deliveries, &delivery_to_json/1)}
        ]
    )
  end

  defp device_fields(device, owner_json) do
    [
      {"id", device.id},
      {"name", device.name},
      {"hardware_id", device.hardware_id},
      {"owner", nullable(device.owner, owner_json)},
      {"operational_status", status_to_string(device.operational_status)},
      {"tracking_mode", DeviceConfig.mode_to_string(device.config.tracking_mode)},
      {"battery_tier", Battery.tier_to_string(device.battery_tier)},
      {"map_visibility", Sharing.visibility_to_string(device.map_visibility)},
      {"approximate_location", device.approximate_location},
      {"is_lost", device.is_lost},
      {"lost_since", nullable_time(device.lost_since)},
      {"lost_expires_at", nullable_time(device.lost_expires_at)},
      {"last_location", nullable(device.last_location, &location_to_json/1)},
      {"active_safe_zones_count", device.active_safe_zones_count},
      {"unacknowledged_alerts_count", device.unacknowledged_alerts_count},
      {"dead_letter_deliveries_count", device.dead_letter_deliveries_count},
      {"created_at", Time.to_rfc3339(device.created_at)}
    ]
  end

  defp owner_reference(owner) do
    Jason.OrderedObject.new([
      {"id", owner.id},
      {"email", owner.email},
      {"display_name", owner.display_name}
    ])
  end

  defp owner_detail_reference(owner) do
    Jason.OrderedObject.new([
      {"id", owner.id},
      {"email", owner.email},
      {"display_name", owner.display_name},
      {"community_handle", owner.community_handle},
      {"role", Owner.role_to_string(owner.role)}
    ])
  end

  defp location_to_json(location) do
    Jason.OrderedObject.new([
      {"latitude", location.latitude},
      {"longitude", location.longitude},
      {"recorded_at", Time.to_rfc3339(location.recorded_at)}
    ])
  end

  @doc """
  A delivery as `GET /api/v1/admin/deliveries` lists it: the owner's
  delivery fields (`InternetOfDogs.Domain.Delivery.to_json/1`) plus whose it is
  and which alert and device it carries. Never the webhook secret or the
  push subscription's keys.
  """
  @spec delivery_to_json(map()) :: Jason.OrderedObject.t()
  def delivery_to_json(row) do
    delivery = row.delivery
    [{"id", id} | delivery_fields] = Delivery.to_json(delivery).values

    Jason.OrderedObject.new(
      [
        {"id", id},
        {"owner_id", delivery.owner_id},
        {"owner_email", row.owner_email},
        {"owner_display_name", row.owner_display_name},
        {"device_id", row.device_id},
        {"device_name", row.device_name},
        {"alert_type", Alert.type_to_string(row.alert_type)},
        {"alert_message", row.alert_message}
      ] ++ delivery_fields
    )
  end

  @doc """
  `GET /api/v1/admin/cells`: the totals of every observation matching the
  filters (not only this page's), then the page of cells.
  """
  @spec cells_page_to_json(map(), cells_query()) :: Jason.OrderedObject.t()
  def cells_page_to_json(%{summary: summary, cells: cells, total: total}, query) do
    page =
      page_to_json(
        "cells",
        Enum.map(cells, &cell_summary_to_json/1),
        total,
        query.limit,
        query.offset
      )

    summary_json =
      Jason.OrderedObject.new([
        {"unique_cells", summary.unique_cells},
        {"total_observations", summary.total_observations},
        {"unique_devices", summary.unique_devices},
        {"geolocated_cells", summary.geolocated_cells},
        {"avg_rsrp", summary.avg_rsrp}
      ])

    Jason.OrderedObject.new([{"summary", summary_json} | page.values])
  end

  @doc """
  A cell: its observations grouped by `(rat, mcc, mnc, tac, cell_id)`. The
  radio statistics are `null` where no observation carried the value.
  `centroid_lat`, `centroid_lng` and `spread_radius_m` describe where the
  collars were when they reported the cell, not where its antenna is, and
  are `null` without a GNSS fix (`gnss_samples` 0).
  """
  @spec cell_summary_to_json(map()) :: Jason.OrderedObject.t()
  def cell_summary_to_json(cell) do
    Jason.OrderedObject.new([
      {"rat", cell.rat},
      {"mcc", cell.mcc},
      {"mnc", cell.mnc},
      {"tac", cell.tac},
      {"cell_id", cell.cell_id},
      {"enodeb_id", enodeb_id(cell.rat, cell.cell_id)},
      {"sector_id", sector_id(cell.rat, cell.cell_id)},
      {"pcis", cell.pcis},
      {"earfcns", cell.earfcns},
      {"band", band(cell.rat, cell.primary_earfcn)},
      {"observations_count", cell.observations_count},
      {"devices_count", cell.devices_count},
      {"neighbors_observations", cell.neighbors_observations},
      {"first_seen_at", Time.to_rfc3339(cell.first_seen_at)},
      {"last_seen_at", Time.to_rfc3339(cell.last_seen_at)},
      {"rsrp", signal_stats_to_json(cell.rsrp)},
      {"rsrq", signal_stats_to_json(cell.rsrq)},
      {"rssi", signal_stats_to_json(cell.rssi)},
      {"sinr", signal_stats_to_json(cell.sinr)},
      {"gnss_samples", cell.gnss_samples},
      {"centroid_lat", cell.centroid_lat},
      {"centroid_lng", cell.centroid_lng},
      {"spread_radius_m", cell.spread_radius_m}
    ])
  end

  defp band(rat, earfcn) when rat in @lte_rats, do: lte_band_for_earfcn(earfcn)
  defp band(_rat, _earfcn), do: nil

  defp signal_stats_to_json(stats),
    do: Jason.OrderedObject.new([{"min", stats.min}, {"avg", stats.avg}, {"max", stats.max}])

  @doc """
  `GET /api/v1/admin/cells/:rat/:mcc/:mnc/:tac/:cell_id`: the cell, every
  collar that reported it (with its owner, `null` for a legacy ownerless
  collar) and its newest observations, each with the fix it was stored with.
  """
  @spec cell_detail_to_json(map()) :: Jason.OrderedObject.t()
  def cell_detail_to_json(detail) do
    Jason.OrderedObject.new([
      {"cell", cell_summary_to_json(detail.cell)},
      {"devices", Enum.map(detail.devices, &cell_device_to_json/1)},
      {"observations", Enum.map(detail.observations, &cell_observation_to_json/1)}
    ])
  end

  defp cell_device_to_json(device) do
    Jason.OrderedObject.new([
      {"id", device.id},
      {"name", device.name},
      {"hardware_id", device.hardware_id},
      {"owner_id", device.owner_id},
      {"owner_name", device.owner_name},
      {"owner_email", device.owner_email},
      {"observations_count", device.observations_count},
      {"avg_rsrp", device.avg_rsrp},
      {"last_seen_at", Time.to_rfc3339(device.last_seen_at)}
    ])
  end

  defp cell_observation_to_json(observation) do
    Jason.OrderedObject.new([
      {"id", observation.id},
      {"device_id", observation.device_id},
      {"device_name", observation.device_name},
      {"observed_at", Time.to_rfc3339(observation.observed_at)},
      {"received_at", Time.to_rfc3339(observation.received_at)},
      {"pci", observation.pci},
      {"earfcn", observation.earfcn},
      {"rsrp", observation.rsrp},
      {"rsrq", observation.rsrq},
      {"rssi", observation.rssi},
      {"sinr", observation.sinr},
      {"neighbors", Enum.map(observation.neighbors, &CellObservation.neighbor_to_json/1)},
      {"latitude", observation.latitude},
      {"longitude", observation.longitude},
      {"accuracy_m", observation.accuracy_m}
    ])
  end

  @doc "A row of `GET /api/v1/admin/audit-logs`. `metadata` keys are sorted."
  @spec audit_log_to_json(map()) :: Jason.OrderedObject.t()
  def audit_log_to_json(entry) do
    Jason.OrderedObject.new([
      {"id", entry.id},
      {"actor_owner_id", entry.actor_owner_id},
      {"actor_email", entry.actor_email},
      {"action", action_to_string(entry.action)},
      {"target_type", target_type_to_string(entry.target_type)},
      {"target_id", entry.target_id},
      {"metadata", Jason.OrderedObject.new(Enum.sort(entry.metadata))},
      {"created_at", Time.to_rfc3339(entry.created_at)}
    ])
  end

  defp nullable(nil, _encode), do: nil
  defp nullable(value, encode), do: encode.(value)

  defp nullable_time(nil), do: nil
  defp nullable_time(timestamp), do: Time.to_rfc3339(timestamp)
end
