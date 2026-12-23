defmodule InternetOfDogs.DB.Community do
  @moduledoc """
  Community map queries.

  Every query here reads only the materialized public projection
  (`devices.community_*`, written by `InternetOfDogs.DB.Devices` from
  `InternetOfDogs.Domain.Community.project_for_storage/1`) plus the pet's name
  and its owner's optional public handle. None of them references
  `devices.last_*`, so no spatial filter, ordering or `LIMIT` can depend on
  a pet's real location.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.Domain.{Community, QueryParams}

  # The columns `decode_pet/1` reads, in order: the materialized projection
  # only.
  @published_columns """
  d.id::text, d.name, o.community_handle,
    d.community_is_lost, d.community_lat, d.community_lng,
    d.community_is_approximate, d.community_radius_m, d.community_recorded_at\
  """

  @published_from " FROM devices d JOIN owners o ON o.id = d.owner_id"

  # Published, and not a lost report that has expired since it was stored.
  @currently_published """
  d.community_location IS NOT NULL
    AND (NOT d.community_is_lost OR d.lost_expires_at > NOW())\
  """

  @doc """
  Pets of other owners on the community map, most recently published first.

  The spatial filters run on the published point itself, exactly (no
  widening margin), and rows are decoded straight into community pets with
  no post-filter. `LIMIT` therefore truncates exactly the set the response
  shows: which pets come back never depends on more than the map shows.
  """
  @spec list_visible(String.t(), QueryParams.community_query()) ::
          {:ok, [Community.pet()]} | {:error, DB.error()}
  def list_visible(caller_id, query) do
    base =
      "SELECT " <>
        @published_columns <>
        @published_from <>
        " WHERE d.owner_id <> $1 AND " <>
        @currently_published <>
        " AND ($2::bool IS FALSE OR d.community_is_lost)"

    order = " ORDER BY d.community_recorded_at DESC, d.id LIMIT $3"
    params = [DB.uuid_param(caller_id), query.lost_only, query.limit]
    {sql, params} = in_area(base, params, query.area)
    DB.all(DB.query(sql <> order, params), &decode_pet/1)
  end

  @doc """
  Pets their owners reported lost and that are on the community map now,
  most recently published first, for the public Lost & Found (which has no
  caller to leave out). The filters are those of `list_visible/2`.
  """
  @spec list_public_lost(pos_integer(), QueryParams.area()) ::
          {:ok, [Community.pet()]} | {:error, DB.error()}
  def list_public_lost(limit, area) do
    base =
      "SELECT " <>
        @published_columns <>
        @published_from <>
        " WHERE d.community_is_lost AND " <> @currently_published

    {sql, params} = in_area(base, [limit], area)
    order = " ORDER BY d.community_recorded_at DESC, d.id LIMIT $1"
    DB.all(DB.query(sql <> order, params), &decode_pet/1)
  end

  # Add the spatial filter to a query on the published point, with its
  # parameters after the ones it already has.
  defp in_area(sql, params, :anywhere), do: {sql, params}

  defp in_area(sql, params, {:bounding_box, min_lat, max_lat, min_lng, max_lng}) do
    n = length(params)

    {sql <>
       " AND ST_Intersects(d.community_location::geometry, " <>
       "ST_MakeEnvelope($#{n + 1}::float8, $#{n + 2}::float8, " <>
       "$#{n + 3}::float8, $#{n + 4}::float8, 4326))",
     params ++ [min_lng, min_lat, max_lng, max_lat]}
  end

  defp in_area(sql, params, {:circle, latitude, longitude, radius_m}) do
    n = length(params)

    {sql <>
       " AND ST_DWithin(d.community_location, " <>
       "ST_SetSRID(ST_MakePoint($#{n + 1}::float8, $#{n + 2}::float8), 4326)::geography, " <>
       "$#{n + 3}::float8, false)", params ++ [longitude, latitude, radius_m]}
  end

  @doc """
  The currently published pets of one owner, for re-broadcasting them when
  the owner's public handle changes.
  """
  @spec list_published_for_owner(String.t()) :: {:ok, [Community.pet()]} | {:error, DB.error()}
  def list_published_for_owner(owner_id) do
    sql =
      "SELECT " <>
        @published_columns <>
        @published_from <>
        " WHERE d.owner_id = $1 AND " <>
        @currently_published <>
        " ORDER BY d.community_recorded_at DESC, d.id"

    DB.all(DB.query(sql, [DB.uuid_param(owner_id)]), &decode_pet/1)
  end

  @doc """
  The stored projection of one device as other owners see it, or
  `:not_found` when it is not published. Used right after writing the
  projection, inside the same transaction.
  """
  @spec get_published(String.t()) :: {:ok, Community.pet()} | {:error, DB.error()}
  def get_published(device_id) do
    sql =
      "SELECT " <>
        @published_columns <>
        @published_from <> " WHERE d.id = $1 AND d.community_location IS NOT NULL"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(device_id)]), :not_found),
         do: {:ok, decode_pet(row)}
  end

  defp decode_pet([
         pet_id,
         name,
         owner_handle,
         is_lost,
         latitude,
         longitude,
         is_approximate,
         approximate_radius_m,
         recorded_at
       ]) do
    %{
      pet_id: pet_id,
      name: name,
      owner_handle: owner_handle,
      status: Community.status(is_lost),
      is_lost: is_lost,
      latitude: latitude,
      longitude: longitude,
      is_approximate: is_approximate,
      approximate_radius_m: approximate_radius_m,
      recorded_at: DB.timestamp(recorded_at)
    }
  end
end
