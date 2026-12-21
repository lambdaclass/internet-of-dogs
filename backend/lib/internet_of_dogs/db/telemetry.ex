defmodule InternetOfDogs.DB.Telemetry do
  @moduledoc """
  Telemetry rows: ingestion writes and the dashboard reads. SQL identical to
  the original Gleam backend's.

  PostGIS points are built as `ST_MakePoint(longitude, latitude)`.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.Domain.Telemetry

  @doc """
  Store a telemetry point. `:conflict` if the device already has a point with
  the same `recorded_at`, `:not_found` if the device does not exist. A
  `recorded_at` of `nil` stores the database clock.
  """
  @spec insert(Telemetry.new_point()) :: {:ok, Telemetry.t()} | {:error, DB.error()}
  def insert(point) do
    sql = """
    INSERT INTO telemetry (
             device_id, recorded_at, location, latitude, longitude,
             altitude_m, accuracy_m, speed_mps, battery_pct, signal_rssi
           )
           VALUES (
             $1, COALESCE($2::timestamptz, NOW()),
             ST_SetSRID(ST_MakePoint($4::float8, $3::float8), 4326)::geography,
             $3, $4, $5, $6, $7, $8, $9
           )
           ON CONFLICT (device_id, recorded_at) DO NOTHING
           RETURNING device_id::text, recorded_at, received_at, latitude,
                     longitude, altitude_m, accuracy_m, speed_mps, battery_pct,
                     signal_rssi\
    """

    params = [
      DB.uuid_param(point.device_id),
      DB.timestamp_param(point.recorded_at),
      point.latitude,
      point.longitude,
      point.altitude_m,
      point.accuracy_m,
      point.speed_mps,
      point.battery_pct,
      point.signal_rssi
    ]

    case DB.query(sql, params) do
      {:error, {:query_failed, %Postgrex.Error{postgres: %{code: :foreign_key_violation} = pg}}} =
          error ->
        if String.ends_with?(to_string(pg[:constraint]), "telemetry_device_id_fkey"),
          do: {:error, :not_found},
          else: error

      result ->
        with {:ok, row} <- DB.one(result, :conflict), do: {:ok, decode(row)}
    end
  end

  @doc "The newest point of a device, or `:not_found` when it has none."
  @spec latest(String.t()) :: {:ok, Telemetry.t()} | {:error, DB.error()}
  def latest(device_id) do
    sql = """
    SELECT device_id::text, recorded_at, received_at, latitude, longitude,
                altitude_m, accuracy_m, speed_mps, battery_pct, signal_rssi
         FROM telemetry
         WHERE device_id = $1
         ORDER BY recorded_at DESC
         LIMIT 1\
    """

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(device_id)]), :not_found),
         do: {:ok, decode(row)}
  end

  @doc """
  Points of a device in chronological order, filtered by an inclusive
  `[from, to]` range. Missing bounds are open-ended.
  """
  @spec history(String.t(), InternetOfDogs.Domain.QueryParams.history_query()) ::
          {:ok, [Telemetry.t()]} | {:error, DB.error()}
  def history(device_id, query) do
    sql = """
    SELECT device_id::text, recorded_at, received_at, latitude, longitude,
                altitude_m, accuracy_m, speed_mps, battery_pct, signal_rssi
         FROM telemetry
         WHERE device_id = $1
           AND recorded_at >= COALESCE($2::timestamptz, '-infinity'::timestamptz)
           AND recorded_at <= COALESCE($3::timestamptz, 'infinity'::timestamptz)
         ORDER BY recorded_at ASC
         LIMIT $4\
    """

    params = [
      DB.uuid_param(device_id),
      DB.timestamp_param(query.from),
      DB.timestamp_param(query.to),
      query.limit
    ]

    DB.all(DB.query(sql, params), &decode/1)
  end

  defp decode([
         device_id,
         recorded_at,
         received_at,
         latitude,
         longitude,
         altitude_m,
         accuracy_m,
         speed_mps,
         battery_pct,
         signal_rssi
       ]) do
    %{
      device_id: device_id,
      recorded_at: DB.timestamp(recorded_at),
      received_at: DB.timestamp(received_at),
      latitude: latitude,
      longitude: longitude,
      altitude_m: altitude_m,
      accuracy_m: accuracy_m,
      speed_mps: speed_mps,
      battery_pct: battery_pct,
      signal_rssi: signal_rssi
    }
  end
end
