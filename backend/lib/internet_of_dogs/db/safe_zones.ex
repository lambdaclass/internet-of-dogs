defmodule InternetOfDogs.DB.SafeZones do
  @moduledoc """
  Safe zone rows: circles and polygons. SQL identical to the original Gleam
  backend's.

  PostGIS points are built as `ST_MakePoint(longitude, latitude)`. A
  polygon's vertices are read back as two `float8[]` (latitudes, then
  longitudes) in ring order, closing vertex included; both are empty for
  circles.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.Devices
  alias InternetOfDogs.Domain.{Polygon, SafeZone}

  @doc """
  Largest accepted polygon area, in square metres: just under half of the
  Earth's surface (about 510 million km²). A ring that PostGIS read as
  "everything but the drawn shape" would be far larger.
  """
  def max_polygon_area_m2, do: 250_000_000_000_000.0

  @columns """
  id::text, device_id::text, name, shape,
    center_lat, center_lng, radius_m,
    ARRAY(SELECT ST_Y(p.geom) FROM ST_DumpPoints(boundary::geometry) AS p ORDER BY p.path),
    ARRAY(SELECT ST_X(p.geom) FROM ST_DumpPoints(boundary::geometry) AS p ORDER BY p.path),
    active, created_at\
  """

  @doc """
  Create a safe zone for a device. `:not_found` if the device does not
  exist, `{:invalid_geometry, message}` if PostGIS rejects a polygon.
  """
  @spec create(String.t(), SafeZone.new_safe_zone()) :: {:ok, SafeZone.t()} | {:error, DB.error()}
  def create(device_id, %{geometry: {:circle, center_lat, center_lng, radius_m}} = new) do
    sql =
      """
      INSERT INTO safe_zones (device_id, name, shape, center_lat, center_lng, radius_m, center)
               SELECT d.id, $2::text, 'circle', $3::float8, $4::float8, $5::float8,
                      ST_SetSRID(ST_MakePoint($4::float8, $3::float8), 4326)::geography
               FROM devices d
               WHERE d.id = $1
               RETURNING \
      """ <> @columns

    params = [DB.uuid_param(device_id), new.name, center_lat, center_lng, radius_m]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  def create(device_id, %{geometry: {:polygon, vertices}} = new) do
    sql =
      "INSERT INTO safe_zones (device_id, name, shape, boundary)\n" <>
        "         SELECT d.id, $2::text, 'polygon', " <>
        boundary_sql("$3", "$4") <>
        "\n         FROM devices d\n         WHERE d.id = $1\n         RETURNING " <> @columns

    params = [
      DB.uuid_param(device_id),
      new.name,
      Polygon.to_wkt(vertices),
      Polygon.crosses_antimeridian?(vertices)
    ]

    with :ok <- check_polygon(vertices),
         {:ok, row} <- DB.one(DB.query(sql, params), :not_found),
         do: {:ok, decode(row)}
  end

  @doc "All safe zones of a device, oldest first."
  @spec list_for_device(String.t()) :: {:ok, [SafeZone.t()]} | {:error, DB.error()}
  def list_for_device(device_id) do
    sql =
      "SELECT " <>
        @columns <>
        "\n     FROM safe_zones\n     WHERE device_id = $1\n     ORDER BY created_at, id"

    DB.all(DB.query(sql, [DB.uuid_param(device_id)]), &decode/1)
  end

  @doc """
  Apply a validated patch to a safe zone, scoped to its device. `:not_found`
  if the device or the zone does not exist, `{:invalid_geometry, message}`
  if the patch does not fit the zone's shape or PostGIS rejects new polygon
  vertices.

  A circle's center geography is recomputed from the merged coordinates; a
  polygon's boundary only when the patch has new vertices. The device row
  is locked first, like telemetry ingestion does, so a zone never changes
  while one of the device's points is being evaluated against it. When the
  zone moved, was resized or reshaped, or was switched on or off, its
  stored inside/outside state is cleared, so the next point records a fresh
  baseline instead of raising an alert for a crossing that never happened.
  """
  @spec update(String.t(), String.t(), SafeZone.patch()) ::
          {:ok, SafeZone.t()} | {:error, DB.error()}
  def update(device_id, zone_id, patch) do
    DB.transaction(fn ->
      with {:ok, _locked} <- Devices.lock(device_id),
           {:ok, current} <- get_for_update(device_id, zone_id),
           {:ok, merged} <- apply_patch(current, patch),
           new_ring = new_ring(merged.geometry, patch.vertices),
           :ok <- if(new_ring, do: check_polygon(new_ring), else: :ok),
           {:ok, updated} <- store(device_id, zone_id, merged, new_ring),
           :ok <- reset_state(current, updated, zone_id) do
        {:ok, updated}
      end
    end)
  end

  defp apply_patch(current, patch) do
    case SafeZone.apply_patch(current, patch) do
      {:ok, merged} -> {:ok, merged}
      {:error, message} -> {:error, {:invalid_geometry, message}}
    end
  end

  defp new_ring({:polygon, _}, vertices) when is_list(vertices), do: vertices
  defp new_ring(_geometry, _vertices), do: nil

  defp store(device_id, zone_id, merged, new_ring) do
    sql =
      """
      UPDATE safe_zones
               SET name = $3,
                   center_lat = $4::float8,
                   center_lng = $5::float8,
                   radius_m = $6::float8,
                   active = $7,
                   center = ST_SetSRID(ST_MakePoint($5::float8, $4::float8), 4326)::geography,
                   boundary = CASE WHEN $8::text IS NULL THEN boundary
                                   ELSE \
      """ <>
        boundary_sql("$8", "$9") <>
        "\n              END\n         WHERE id = $1 AND device_id = $2\n         RETURNING " <>
        @columns

    {center_lat, center_lng, radius_m} =
      case merged.geometry do
        {:circle, center_lat, center_lng, radius_m} -> {center_lat, center_lng, radius_m}
        {:polygon, _} -> {nil, nil, nil}
      end

    params = [
      DB.uuid_param(zone_id),
      DB.uuid_param(device_id),
      merged.name,
      center_lat,
      center_lng,
      radius_m,
      merged.active,
      new_ring && Polygon.to_wkt(new_ring),
      new_ring != nil and Polygon.crosses_antimeridian?(new_ring)
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  defp reset_state(current, updated, zone_id) do
    if SafeZone.resets_state?(current, updated) do
      sql = "DELETE FROM safe_zone_states WHERE safe_zone_id = $1"
      with {:ok, _} <- DB.query(sql, [DB.uuid_param(zone_id)]), do: :ok
    else
      :ok
    end
  end

  defp get_for_update(device_id, zone_id) do
    sql =
      "SELECT " <>
        @columns <>
        "\n     FROM safe_zones\n     WHERE id = $1 AND device_id = $2\n     FOR UPDATE"

    params = [DB.uuid_param(zone_id), DB.uuid_param(device_id)]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Delete a safe zone, scoped to its device so a zone cannot be deleted
  through another device's URL.

  The device row is locked first, as in `update/3`: telemetry ingestion
  holds that lock while it reads the zones of a device and then writes one
  `safe_zone_states` row per zone. Without it, a zone deleted in between
  fails that write's foreign key, or the two deadlock on the cascading
  delete, and a valid upload or the delete itself fails.
  """
  @spec delete(String.t(), String.t()) :: :ok | {:error, DB.error()}
  def delete(device_id, zone_id) do
    sql = "DELETE FROM safe_zones WHERE id = $1 AND device_id = $2"
    params = [DB.uuid_param(zone_id), DB.uuid_param(device_id)]

    deleted =
      DB.transaction(fn ->
        with {:ok, _locked} <- Devices.lock(device_id),
             :ok <- DB.affected_some(DB.query(sql, params)) do
          {:ok, :deleted}
        end
      end)

    with {:ok, :deleted} <- deleted, do: :ok
  end

  # Polygons -----------------------------------------------------------------

  # SQL for the stored geography of a polygon, given the placeholders of its
  # WKT ring (submitted coordinates) and of whether it crosses the
  # antimeridian.
  #
  # The ring is oriented counter-clockwise in planar coordinates. A ring
  # across the antimeridian is shifted to 0..360 first (otherwise its planar
  # form would wrap around the whole Earth) and shifted back afterwards:
  # `ST_ShiftLongitude` maps -180..0 to 180..360 and back, so the stored
  # longitudes stay within [-180, 180]. Geography edges are great-circle
  # arcs, so an edge from 179.9 to -179.9 is the short way across 180.
  # PostGIS decides geography containment without relying on ring
  # orientation, and the orientation is normalized anyway, so clockwise and
  # counter-clockwise input store the same zone.
  defp boundary_sql(wkt, crosses) do
    ring = "ST_GeomFromText(" <> wkt <> "::text, 4326)"

    "(CASE WHEN " <>
      crosses <>
      "::bool\n        THEN ST_ShiftLongitude(ST_ForcePolygonCCW(ST_ShiftLongitude(" <>
      ring <>
      ")))\n        ELSE ST_ForcePolygonCCW(" <> ring <> ")\n   END)::geography"
  end

  # Check a ring that passed `Polygon.validate/1` with PostGIS before storing
  # it: `ST_IsValid` in planar coordinates (shifted to 0..360 when the ring
  # crosses the antimeridian), then the area of the geography that would be
  # stored, which must be above 0 and below `max_polygon_area_m2/0`.
  defp check_polygon(vertices) do
    sql =
      """
      WITH planar AS (
               SELECT CASE WHEN $2::bool
                           THEN ST_ShiftLongitude(ST_GeomFromText($1::text, 4326))
                           ELSE ST_GeomFromText($1::text, 4326)
                      END AS geom
             )
             SELECT ST_IsValid(geom),
                    ST_IsValidReason(geom),
                    CASE WHEN ST_IsValid(geom)
                         THEN ST_Area(\
      """ <> boundary_sql("$1", "$2") <> ")\n                    END\n             FROM planar"

    params = [Polygon.to_wkt(vertices), Polygon.crosses_antimeridian?(vertices)]

    case DB.one(DB.query(sql, params), :not_found) do
      {:error, _} = error ->
        error

      {:ok, [false, reason, _]} ->
        {:error, {:invalid_geometry, "polygon is not valid: " <> reason}}

      {:ok, [true, _, area_m2]}
      when is_float(area_m2) and area_m2 > 0.0 and area_m2 < 250_000_000_000_000.0 ->
        :ok

      {:ok, [true, _, _]} ->
        {:error,
         {:invalid_geometry,
          "polygon area must be greater than 0 and less than half of the Earth's surface"}}
    end
  end

  defp decode([
         id,
         device_id,
         name,
         shape,
         center_lat,
         center_lng,
         radius_m,
         latitudes,
         longitudes,
         active,
         created_at
       ]) do
    geometry =
      case shape do
        "circle" when is_float(center_lat) and is_float(center_lng) and is_float(radius_m) ->
          {:circle, center_lat, center_lng, radius_m}

        "polygon" ->
          {:polygon,
           Enum.zip_with(latitudes, longitudes, fn lat, lng ->
             %{lat: lat, lng: Polygon.normalize_longitude(lng)}
           end)}
      end

    %{
      id: id,
      device_id: device_id,
      name: name,
      geometry: geometry,
      active: active,
      created_at: DB.timestamp(created_at)
    }
  end
end
