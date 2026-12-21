defmodule InternetOfDogs.Domain.Device do
  @moduledoc """
  GPS collars registered with the backend: registration requests, the device
  JSON sent to its owner, and lost reports. Ported from the original Gleam
  backend.

  A device is the plain map `InternetOfDogs.DB.Devices` decodes from a
  `devices` row (`t:t/0`).
  """

  alias InternetOfDogs.Domain.{Battery, Decode, DeviceConfig, Sharing, Time, Uuid, Validation}

  @default_lost_ttl_hours 24
  @max_lost_ttl_hours 168
  @lost_request_fields ["ttl_hours"]

  @typedoc """
  A registered device.

  - `has_token`: whether the collar must authenticate its telemetry uploads.
    Devices registered before migration 003 have no token until one is
    rotated in. The token itself is never stored, only its SHA-256 digest.
  - `battery_tier`: as of the newest telemetry point that carried a reading.
  - `owner_id`: the owning account; `nil` only for devices registered before
    migration 004, which no owner can see.
  - `map_visibility`: who else may see the device on the community map.
  - `approximate_location`: whether the community map shows an approximate
    (~150 m) position instead of the exact one while the pet is not lost.
  - `is_lost`: whether the owner reported the pet lost
    (`POST .../lost`). The report stops counting at `lost_expires_at`, even
    while this is still `true`.
  - `lost_since` / `lost_expires_at`: when the current lost report started
    and expires; `nil` while not lost.
  """
  @type t :: %{
          id: Uuid.t(),
          name: String.t(),
          hardware_id: String.t(),
          created_at: Time.t(),
          has_token: boolean(),
          battery_tier: Battery.tier(),
          config: DeviceConfig.t(),
          owner_id: Uuid.t() | nil,
          map_visibility: Sharing.visibility(),
          approximate_location: boolean(),
          is_lost: boolean(),
          lost_since: Time.t() | nil,
          lost_expires_at: Time.t() | nil
        }

  @typedoc "The raw body of a `POST /api/v1/devices` request, before validation."
  @type request :: %{
          name: String.t(),
          hardware_id: String.t(),
          map_visibility: String.t() | nil,
          approximate_location: boolean() | nil
        }

  @typedoc "A validated device registration with trimmed, non-empty fields."
  @type new_device :: %{
          name: String.t(),
          hardware_id: String.t(),
          map_visibility: Sharing.visibility(),
          approximate_location: boolean()
        }

  @typedoc """
  The raw body of `POST /api/v1/devices/:id/lost`. `fields` lists every key
  of the JSON object, so unknown keys can be rejected.
  """
  @type lost_request :: %{fields: [String.t()], ttl_hours: integer() | nil}

  # Registration -----------------------------------------------------------

  @doc """
  Decode a `POST /api/v1/devices` body. `map_visibility` and
  `approximate_location` are optional; when present they must have the right
  type (`null` is rejected).
  """
  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(body) do
    with {:ok, name} <- Decode.field(body, "name", &Decode.string/1),
         {:ok, hardware_id} <- Decode.field(body, "hardware_id", &Decode.string/1),
         {:ok, map_visibility} <- Decode.present_field(body, "map_visibility", &Decode.string/1),
         {:ok, approximate_location} <-
           Decode.present_field(body, "approximate_location", &Decode.bool/1) do
      {:ok,
       %{
         name: name,
         hardware_id: hardware_id,
         map_visibility: map_visibility,
         approximate_location: approximate_location
       }}
    end
  end

  @doc """
  Trim and require `name` and `hardware_id`, and parse `map_visibility`. New
  devices appear on the community map only while reported lost
  (`:lost_only`), at an approximate position when they do appear without
  being lost, unless the request says otherwise.
  """
  @spec validate(request()) :: {:ok, new_device()} | {:error, String.t()}
  def validate(request) do
    with {:ok, name} <- Validation.non_empty(request.name, "name"),
         {:ok, hardware_id} <- Validation.non_empty(request.hardware_id, "hardware_id"),
         {:ok, map_visibility} <- Sharing.parse_optional(request.map_visibility) do
      {:ok,
       %{
         name: name,
         hardware_id: hardware_id,
         map_visibility: unwrap(map_visibility, :lost_only),
         approximate_location: unwrap(request.approximate_location, true)
       }}
    end
  end

  # `option.unwrap`: `false` is a value, not an absent one.
  defp unwrap(nil, default), do: default
  defp unwrap(value, _default), do: value

  # JSON -------------------------------------------------------------------

  @doc """
  The public fields of a device, in the Gleam key order. Never includes the
  collar token or its digest (nor the owner id), so the result is safe to
  send over REST and WebSockets to the device's owner. Other owners only ever
  see a `t:InternetOfDogs.Domain.Community.pet/0`.
  """
  @spec to_json_fields(t()) :: [{String.t(), term()}]
  def to_json_fields(device) do
    [
      {"id", device.id},
      {"name", device.name},
      {"hardware_id", device.hardware_id},
      {"created_at", Time.to_rfc3339(device.created_at)},
      {"has_token", device.has_token},
      {"battery_tier", Battery.tier_to_string(device.battery_tier)},
      {"config", DeviceConfig.to_json(device.config)},
      {"map_visibility", Sharing.visibility_to_string(device.map_visibility)},
      {"approximate_location", device.approximate_location},
      {"is_lost", device.is_lost},
      {"lost_since", nullable_time(device.lost_since)},
      {"lost_expires_at", nullable_time(device.lost_expires_at)}
    ]
  end

  @doc "The device JSON object (`to_json_fields/1`)."
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(device), do: Jason.OrderedObject.new(to_json_fields(device))

  @doc """
  The `POST /api/v1/devices` response: the device plus its freshly generated
  collar token, first. This is the only response that carries a token.
  """
  @spec with_token_to_json(t(), String.t()) :: Jason.OrderedObject.t()
  def with_token_to_json(device, device_token),
    do: Jason.OrderedObject.new([{"device_token", device_token} | to_json_fields(device)])

  defp nullable_time(nil), do: nil
  defp nullable_time(timestamp), do: Time.to_rfc3339(timestamp)

  # Lost reports -----------------------------------------------------------

  @doc "How long a lost report lasts unless the request says otherwise."
  @spec default_lost_ttl_hours() :: pos_integer()
  def default_lost_ttl_hours, do: @default_lost_ttl_hours

  @doc "The longest lost report a request may ask for, in hours."
  @spec max_lost_ttl_hours() :: pos_integer()
  def max_lost_ttl_hours, do: @max_lost_ttl_hours

  @doc "The fields `POST /api/v1/devices/:id/lost` accepts."
  @spec lost_request_fields() :: [String.t()]
  def lost_request_fields, do: @lost_request_fields

  @doc "An empty body means \"use the defaults\"."
  @spec empty_lost_request() :: lost_request()
  def empty_lost_request, do: %{fields: [], ttl_hours: nil}

  @doc """
  Decode a `POST /api/v1/devices/:id/lost` body. `ttl_hours` is optional;
  when present it must be an integer (`null` is rejected).
  """
  @spec decode_lost_request(term()) :: Decode.result(lost_request())
  def decode_lost_request(body) do
    with {:ok, fields} <- Decode.object_keys(body),
         {:ok, ttl_hours} <- Decode.present_field(body, "ttl_hours", &Decode.int/1) do
      {:ok, %{fields: fields, ttl_hours: ttl_hours}}
    end
  end

  @doc """
  The validated report duration in hours: `default_lost_ttl_hours/0` unless
  the request sets 1 to `max_lost_ttl_hours/0`. Unknown keys are rejected.
  """
  @spec validate_lost_request(lost_request()) :: {:ok, pos_integer()} | {:error, String.t()}
  def validate_lost_request(%{fields: fields, ttl_hours: ttl_hours}) do
    case Enum.find(fields, &(&1 not in @lost_request_fields)) do
      nil when ttl_hours == nil ->
        {:ok, @default_lost_ttl_hours}

      nil ->
        Validation.int_in_range(ttl_hours, "ttl_hours", 1, @max_lost_ttl_hours)

      field ->
        {:error, "Unknown field: " <> field <> " (allowed: ttl_hours)"}
    end
  end
end
