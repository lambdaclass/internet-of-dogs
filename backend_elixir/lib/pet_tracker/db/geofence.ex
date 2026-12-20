defmodule PetTracker.DB.Geofence do
  @moduledoc """
  Safe zone evaluation and per-zone state. SQL identical to
  `backend/src/pet_tracker/db/geofence.gleam`.
  """

  alias PetTracker.DB
  alias PetTracker.Domain.{Geofence, Time}

  @typedoc """
  A stored telemetry point measured against one active safe zone, together
  with the zone's shape and previously recorded state (if any).
  """
  @type evaluation :: %{
          status: Geofence.zone_status(),
          shape: :circle | :polygon,
          prior: Geofence.zone_state() | nil
        }

  @doc """
  Measure a stored telemetry point against every active safe zone of its
  device using PostGIS geography (metres, WGS 84 spheroid).

  A circle contains the points within `radius_m` of its center, and
  `distance_m` is the distance from the center. A polygon covers the points
  inside it or on its boundary, and `distance_m` is the distance from the
  polygon: 0 inside, the distance to the nearest edge outside.
  """
  @spec evaluate(String.t(), Time.t()) :: {:ok, [evaluation()]} | {:error, DB.error()}
  def evaluate(device_id, recorded_at) do
    sql = """
    SELECT sz.id::text,
                sz.name,
                CASE WHEN sz.shape = 'polygon'
                     THEN ST_Covers(sz.boundary, t.location)
                     ELSE ST_DWithin(t.location, sz.center, sz.radius_m)
                END AS inside,
                CASE WHEN sz.shape = 'polygon'
                     THEN ST_Distance(t.location, sz.boundary)
                     ELSE ST_Distance(t.location, sz.center)
                END AS distance_m,
                st.is_inside,
                st.updated_at,
                sz.shape
         FROM telemetry t
         JOIN safe_zones sz
           ON sz.device_id = t.device_id AND sz.active
         LEFT JOIN safe_zone_states st
           ON st.device_id = sz.device_id AND st.safe_zone_id = sz.id
         WHERE t.device_id = $1 AND t.recorded_at = $2
         ORDER BY sz.created_at, sz.id\
    """

    with {:ok, %{rows: rows}} <-
           DB.query(sql, [DB.uuid_param(device_id), DB.timestamp_param(recorded_at)]) do
      {:ok, Enum.map(rows, &decode/1)}
    end
  end

  defp decode([safe_zone_id, name, inside, distance_m, prior_inside, prior_updated_at, shape]) do
    prior =
      if is_boolean(prior_inside) and prior_updated_at != nil,
        do: %{is_inside: prior_inside, updated_at: DB.timestamp(prior_updated_at)}

    %{
      status: %{safe_zone_id: safe_zone_id, name: name, inside: inside, distance_m: distance_m},
      shape: decode_shape(shape),
      prior: prior
    }
  end

  defp decode_shape("polygon"), do: :polygon
  defp decode_shape("circle"), do: :circle

  @doc "Insert or overwrite the stored state of a device for one safe zone."
  @spec save_state(String.t(), String.t(), Geofence.zone_state()) :: :ok | {:error, DB.error()}
  def save_state(device_id, safe_zone_id, state) do
    sql = """
    INSERT INTO safe_zone_states (device_id, safe_zone_id, is_inside, updated_at)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (device_id, safe_zone_id)
         DO UPDATE SET is_inside = EXCLUDED.is_inside,
                       updated_at = EXCLUDED.updated_at\
    """

    params = [
      DB.uuid_param(device_id),
      DB.uuid_param(safe_zone_id),
      state.is_inside,
      DB.timestamp_param(state.updated_at)
    ]

    with {:ok, _} <- DB.query(sql, params), do: :ok
  end
end
