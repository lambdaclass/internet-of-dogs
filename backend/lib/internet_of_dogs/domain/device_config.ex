defmodule InternetOfDogs.Domain.DeviceConfig do
  @moduledoc """
  Remote collar configuration: the backend-tunable part of the firmware's
  behaviour, mirroring `DeviceConfig` in
  `firmware/crates/tracker-core/src/config.rs` and section 6 of
  `protocol/README.md`.

  Every telemetry upload response piggybacks the current configuration as its
  last member (`"config"`); a collar applies a version strictly newer than the
  one it runs.
  """

  alias InternetOfDogs.Domain.{Decode, Uuid, Validation}

  @enforce_keys [
    :device_id,
    :config_version,
    :tracking_mode,
    :normal_interval_s,
    :live_interval_s,
    :eco_interval_s,
    :stationary_max_interval_s,
    :stationary_radius_m,
    :gnss_timeout_warm_s,
    :gnss_timeout_cold_s,
    :max_batches_per_wake
  ]
  defstruct @enforce_keys

  @type tracking_mode :: :normal | :live | :eco
  @type t :: %__MODULE__{
          device_id: Uuid.t(),
          config_version: integer(),
          tracking_mode: tracking_mode(),
          normal_interval_s: integer(),
          live_interval_s: integer(),
          eco_interval_s: integer(),
          stationary_max_interval_s: integer(),
          stationary_radius_m: integer(),
          gnss_timeout_warm_s: integer(),
          gnss_timeout_cold_s: integer(),
          max_batches_per_wake: integer()
        }

  # Inclusive bounds, identical to `tracker-core::config::bounds` and to the
  # CHECK constraints of migration 003.
  @bounds [
    normal_interval_s: {60, 3600},
    live_interval_s: {15, 300},
    eco_interval_s: {300, 7200},
    stationary_max_interval_s: {60, 7200},
    stationary_radius_m: {5, 500},
    gnss_timeout_warm_s: {10, 300},
    gnss_timeout_cold_s: {10, 300},
    max_batches_per_wake: {1, 32}
  ]

  @editable_fields [
    "tracking_mode",
    "normal_interval_s",
    "live_interval_s",
    "eco_interval_s",
    "stationary_max_interval_s",
    "stationary_radius_m",
    "gnss_timeout_warm_s",
    "gnss_timeout_cold_s",
    "max_batches_per_wake"
  ]

  @read_only_fields ["device_id", "config_version"]

  @int_fields Keyword.keys(@bounds)

  @doc "The bounded integer fields and their inclusive `{min, max}` bounds, in order."
  @spec bounds() :: [{atom(), {integer(), integer()}}]
  def bounds, do: @bounds

  @spec bounds(atom()) :: {integer(), integer()}
  def bounds(field), do: Keyword.fetch!(@bounds, field)

  @doc "The fields `PATCH /api/v1/devices/:id/config` may change."
  @spec editable_fields() :: [String.t()]
  def editable_fields, do: @editable_fields

  @doc "Fields a patch may echo back but never changes."
  @spec read_only_fields() :: [String.t()]
  def read_only_fields, do: @read_only_fields

  @doc """
  Factory defaults, matching `DeviceConfig::DEFAULT` in tracker-core and the
  column defaults of migration 003 (`gnss_timeout_warm_s` since migration
  011: 75 s, raised from 45 s after the first field walk). The backend
  starts at version 1, so the first configuration a collar receives is newer
  than its unprovisioned version 0.
  """
  @spec default(Uuid.t()) :: t()
  def default(device_id) do
    %__MODULE__{
      device_id: device_id,
      config_version: 1,
      tracking_mode: :normal,
      normal_interval_s: 300,
      live_interval_s: 30,
      eco_interval_s: 900,
      stationary_max_interval_s: 1800,
      stationary_radius_m: 25,
      gnss_timeout_warm_s: 75,
      gnss_timeout_cold_s: 90,
      max_batches_per_wake: 8
    }
  end

  # Validation -------------------------------------------------------------

  @doc """
  Check every static bound, then the cross-field rules:

  - `live_interval_s <= normal_interval_s <= eco_interval_s`
  - `normal_interval_s <= stationary_max_interval_s`
  - `gnss_timeout_warm_s <= gnss_timeout_cold_s`

  Only the first violation is reported.
  """
  @spec validate(t()) :: {:ok, t()} | {:error, String.t()}
  def validate(%__MODULE__{} = config) do
    with :ok <- check_bounds(config),
         :ok <- at_most(config, :live_interval_s, :normal_interval_s),
         :ok <- at_most(config, :normal_interval_s, :eco_interval_s),
         :ok <- at_most(config, :normal_interval_s, :stationary_max_interval_s),
         :ok <- at_most(config, :gnss_timeout_warm_s, :gnss_timeout_cold_s) do
      {:ok, config}
    end
  end

  defp check_bounds(config) do
    Enum.reduce_while(@bounds, :ok, fn {field, {min, max}}, :ok ->
      case Validation.int_in_range(Map.fetch!(config, field), Atom.to_string(field), min, max) do
        {:ok, _} -> {:cont, :ok}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  defp at_most(config, lower, upper) do
    lower_value = Map.fetch!(config, lower)
    upper_value = Map.fetch!(config, upper)

    if lower_value <= upper_value,
      do: :ok,
      else:
        {:error,
         "#{lower} must be less than or equal to #{upper} (#{lower_value} > #{upper_value})"}
  end

  # Partial updates --------------------------------------------------------

  @doc """
  Decode a `PATCH /api/v1/devices/:id/config` body. A field that is present
  must have the right type; `null` is rejected because no configuration field
  is nullable. The result keeps every key of the object in `:fields`.
  """
  @spec decode_patch(term()) :: Decode.result(map())
  def decode_patch(body) do
    with {:ok, fields} <- Decode.object_keys(body),
         {:ok, tracking_mode} <- Decode.present_field(body, "tracking_mode", &Decode.string/1),
         {:ok, ints} <- decode_patch_ints(body) do
      {:ok, Map.merge(ints, %{fields: fields, tracking_mode: tracking_mode})}
    end
  end

  defp decode_patch_ints(body) do
    Enum.reduce_while(@int_fields, {:ok, %{}}, fn field, {:ok, acc} ->
      case Decode.present_field(body, Atom.to_string(field), &Decode.int/1) do
        {:ok, value} -> {:cont, {:ok, Map.put(acc, field, value)}}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  @doc """
  Reject unknown keys and empty patches, and parse `tracking_mode`. Read-only
  fields (`device_id`, `config_version`) are ignored, so a client may send
  back a configuration it fetched earlier. `nil` keeps the current value.
  """
  @spec validate_patch(map()) :: {:ok, map()} | {:error, String.t()}
  def validate_patch(%{fields: fields} = request) do
    with :ok <- Validation.check_patch_fields(fields, @editable_fields, @read_only_fields),
         {:ok, mode} <- patch_mode(request.tracking_mode) do
      {:ok, request |> Map.delete(:fields) |> Map.put(:tracking_mode, mode)}
    end
  end

  defp patch_mode(nil), do: {:ok, nil}
  defp patch_mode(raw), do: mode_from_string(raw)

  @doc """
  Merge a validated patch onto the current configuration and validate the
  result. The version is left alone: the database bumps it when it stores the
  result.
  """
  @spec apply_patch(t(), map()) :: {:ok, t()} | {:error, String.t()}
  def apply_patch(%__MODULE__{} = current, patch) do
    [:tracking_mode | @int_fields]
    |> Enum.reduce(current, fn field, config ->
      case Map.get(patch, field) do
        nil -> config
        value -> Map.put(config, field, value)
      end
    end)
    |> validate()
  end

  # Encoding ---------------------------------------------------------------

  @doc "The value stored in `devices.tracking_mode` and sent over the API."
  @spec mode_to_string(tracking_mode()) :: String.t()
  def mode_to_string(:normal), do: "normal"
  def mode_to_string(:live), do: "live"
  def mode_to_string(:eco), do: "eco"

  @spec mode_from_string(term()) :: {:ok, tracking_mode()} | {:error, String.t()}
  def mode_from_string("normal"), do: {:ok, :normal}
  def mode_from_string("live"), do: {:ok, :live}
  def mode_from_string("eco"), do: {:ok, :eco}
  def mode_from_string(_), do: {:error, "tracking_mode must be one of: normal, live, eco"}

  @doc "The canonical `DeviceConfig` JSON object, fields in protocol order."
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(%__MODULE__{} = config) do
    Jason.OrderedObject.new([
      {"device_id", config.device_id},
      {"config_version", config.config_version},
      {"tracking_mode", mode_to_string(config.tracking_mode)},
      {"normal_interval_s", config.normal_interval_s},
      {"live_interval_s", config.live_interval_s},
      {"eco_interval_s", config.eco_interval_s},
      {"stationary_max_interval_s", config.stationary_max_interval_s},
      {"stationary_radius_m", config.stationary_radius_m},
      {"gnss_timeout_warm_s", config.gnss_timeout_warm_s},
      {"gnss_timeout_cold_s", config.gnss_timeout_cold_s},
      {"max_batches_per_wake", config.max_batches_per_wake}
    ])
  end

  @doc """
  Decode the `DeviceConfig` JSON produced by `to_json/1`. Every field is
  required; unknown keys are ignored.
  """
  @spec decode(term()) :: Decode.result(t())
  def decode(data) do
    with {:ok, device_id} <- Decode.field(data, "device_id", &decode_uuid/1),
         {:ok, config_version} <- Decode.field(data, "config_version", &Decode.int/1),
         {:ok, tracking_mode} <- Decode.field(data, "tracking_mode", &decode_mode/1),
         {:ok, ints} <- decode_ints(data) do
      {:ok,
       struct!(
         __MODULE__,
         Map.merge(ints, %{
           device_id: device_id,
           config_version: config_version,
           tracking_mode: tracking_mode
         })
       )}
    end
  end

  defp decode_ints(data) do
    Enum.reduce_while(@int_fields, {:ok, %{}}, fn field, {:ok, acc} ->
      case Decode.field(data, Atom.to_string(field), &Decode.int/1) do
        {:ok, value} -> {:cont, {:ok, Map.put(acc, field, value)}}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  defp decode_uuid(value) do
    with {:ok, raw} <- Decode.string(value) do
      case Uuid.parse(raw) do
        {:ok, uuid} -> {:ok, uuid}
        :error -> {:error, {"UUID", "String", []}}
      end
    end
  end

  @doc "Decode a tracking mode string, as stored in the database or sent in JSON."
  @spec decode_mode(term()) :: Decode.result(tracking_mode())
  def decode_mode(value) do
    with {:ok, raw} <- Decode.string(value) do
      case mode_from_string(raw) do
        {:ok, mode} -> {:ok, mode}
        {:error, _} -> {:error, {"TrackingMode", "String", []}}
      end
    end
  end
end
