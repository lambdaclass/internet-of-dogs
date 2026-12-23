defmodule InternetOfDogs.Domain.Telemetry do
  @moduledoc """
  GPS fixes and device health readings reported by a collar
  (`POST /api/v1/telemetry`, section 3.1 of `protocol/README.md`).

  A request is decoded (JSON types, required fields) and then validated
  (ranges, UUID, timestamp); both stages reject with `400`.
  """

  alias InternetOfDogs.Domain.{CellObservation, Decode, Time, Uuid, Validation}

  @max_clock_skew_minutes 5
  # Range of the PostgreSQL `SMALLINT` column backing `signal_rssi`.
  @smallint_min -32_768
  @smallint_max 32_767

  @typedoc """
  A decoded request, before validation. `device_id` and `recorded_at` are
  raw strings; absent and `null` optional fields are both `nil`. `cell` is
  always `nil` in a point of a batch, whose cell is in the envelope
  (`InternetOfDogs.Domain.TelemetryBatch`).
  """
  @type request :: %{
          device_id: String.t(),
          recorded_at: String.t() | nil,
          latitude: float(),
          longitude: float(),
          altitude_m: float() | nil,
          accuracy_m: float() | nil,
          speed_mps: float() | nil,
          battery_pct: integer() | nil,
          signal_rssi: integer() | nil,
          cell: CellObservation.request() | nil
        }

  @typedoc """
  A validated point. A `recorded_at` of `nil` means "use the database clock
  at ingestion time". `cell` is stored apart, privately, and is not part of
  the stored point (`t:t/0`).
  """
  @type new_point :: %{
          device_id: Uuid.t(),
          recorded_at: Time.t() | nil,
          latitude: float(),
          longitude: float(),
          altitude_m: float() | nil,
          accuracy_m: float() | nil,
          speed_mps: float() | nil,
          battery_pct: integer() | nil,
          signal_rssi: integer() | nil,
          cell: CellObservation.new_observation() | nil
        }

  @typedoc "A stored telemetry row."
  @type t :: %{
          device_id: Uuid.t(),
          recorded_at: Time.t(),
          received_at: Time.t(),
          latitude: float(),
          longitude: float(),
          altitude_m: float() | nil,
          accuracy_m: float() | nil,
          speed_mps: float() | nil,
          battery_pct: integer() | nil,
          signal_rssi: integer() | nil
        }

  @doc """
  How far ahead of the server clock a `recorded_at` may be. Points from the
  far future would pin the geofence state and suppress later alerts.
  """
  def max_clock_skew_minutes, do: @max_clock_skew_minutes

  @doc """
  Decode a single-upload body: `device_id`, the per-point fields and the
  optional `cell`.
  """
  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(body) do
    with {:ok, device_id} <- Decode.field(body, "device_id", &Decode.string/1),
         {:ok, point} <- decode_point(body, device_id),
         {:ok, cell} <- Decode.nullable_field(body, "cell", &CellObservation.decode/1) do
      {:ok, %{point | cell: cell}}
    end
  end

  @doc """
  Decode the per-point fields of a telemetry payload (everything except
  `device_id`, which the caller supplies). Batch uploads use this for each
  item of `points`. Fields are checked in a fixed order, so a payload with
  several problems always reports the same one. A `cell` is not a per-point
  field: here it is an unknown key, ignored like any other.
  """
  @spec decode_point(term(), String.t()) :: Decode.result(request())
  def decode_point(data, device_id) do
    with {:ok, latitude} <- Decode.field(data, "latitude", &Decode.number/1),
         {:ok, longitude} <- Decode.field(data, "longitude", &Decode.number/1),
         {:ok, recorded_at} <- Decode.nullable_field(data, "recorded_at", &Decode.string/1),
         {:ok, altitude_m} <- Decode.nullable_field(data, "altitude_m", &Decode.number/1),
         {:ok, accuracy_m} <- Decode.nullable_field(data, "accuracy_m", &Decode.number/1),
         {:ok, speed_mps} <- Decode.nullable_field(data, "speed_mps", &Decode.number/1),
         {:ok, battery_pct} <- Decode.nullable_field(data, "battery_pct", &Decode.int/1),
         {:ok, signal_rssi} <- Decode.nullable_field(data, "signal_rssi", &Decode.int/1) do
      {:ok,
       %{
         device_id: device_id,
         recorded_at: recorded_at,
         latitude: latitude,
         longitude: longitude,
         altitude_m: altitude_m,
         accuracy_m: accuracy_m,
         speed_mps: speed_mps,
         battery_pct: battery_pct,
         signal_rssi: signal_rssi,
         cell: nil
       }}
    end
  end

  @doc """
  Validate a decoded request. `now` is the server time used to reject
  timestamps more than `max_clock_skew_minutes/0` in the future (exactly that
  far ahead is accepted).
  """
  @spec validate(request(), Time.t()) :: {:ok, new_point()} | {:error, String.t()}
  def validate(request, now) do
    with {:ok, device_id} <- parse_device_id(request.device_id),
         {:ok, latitude} <- Validation.latitude(request.latitude, "latitude"),
         {:ok, longitude} <- Validation.longitude(request.longitude, "longitude"),
         {:ok, recorded_at} <- validate_recorded_at(request.recorded_at, now),
         {:ok, accuracy_m} <- Validation.optional_non_negative(request.accuracy_m, "accuracy_m"),
         {:ok, speed_mps} <- Validation.optional_non_negative(request.speed_mps, "speed_mps"),
         {:ok, battery_pct} <-
           Validation.optional_int_in_range(request.battery_pct, "battery_pct", 0, 100),
         {:ok, signal_rssi} <-
           Validation.optional_int_in_range(
             request.signal_rssi,
             "signal_rssi",
             @smallint_min,
             @smallint_max
           ),
         {:ok, cell} <- CellObservation.validate_optional(request.cell) do
      {:ok,
       %{
         device_id: device_id,
         recorded_at: recorded_at,
         latitude: latitude,
         longitude: longitude,
         altitude_m: request.altitude_m,
         accuracy_m: accuracy_m,
         speed_mps: speed_mps,
         battery_pct: battery_pct,
         signal_rssi: signal_rssi,
         cell: cell
       }}
    end
  end

  @doc false
  def parse_device_id(raw) do
    case Uuid.parse(raw) do
      {:ok, uuid} -> {:ok, uuid}
      :error -> {:error, "device_id must be a valid UUID"}
    end
  end

  defp validate_recorded_at(nil, _now), do: {:ok, nil}

  defp validate_recorded_at(raw, now) do
    with {:ok, recorded_at} <- Validation.rfc3339(raw, "recorded_at") do
      if recorded_at > Time.add_minutes(now, @max_clock_skew_minutes),
        do: {:error, "recorded_at must not be in the future"},
        else: {:ok, recorded_at}
    end
  end

  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(point) do
    Jason.OrderedObject.new([
      {"device_id", point.device_id},
      {"recorded_at", Time.to_rfc3339(point.recorded_at)},
      {"received_at", Time.to_rfc3339(point.received_at)},
      {"latitude", point.latitude},
      {"longitude", point.longitude},
      {"altitude_m", point.altitude_m},
      {"accuracy_m", point.accuracy_m},
      {"speed_mps", point.speed_mps},
      {"battery_pct", point.battery_pct},
      {"signal_rssi", point.signal_rssi}
    ])
  end
end
