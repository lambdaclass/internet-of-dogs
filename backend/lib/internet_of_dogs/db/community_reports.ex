defmodule InternetOfDogs.DB.CommunityReports do
  @moduledoc """
  Community reports of lost and found dogs. Everybody signed in can list the
  open ones; resolving is scoped to the reporter, so another owner's report
  behaves exactly like one that does not exist (`:not_found`).
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.Domain.{CommunityReport, QueryParams}

  # The columns `decode/1` reads, in order, of a report `r` and its reporter
  # `o`.
  @columns """
  r.id::text, r.reporter_id::text, o.community_handle, r.kind, r.pet_name,
    r.description, r.contact_note, r.latitude, r.longitude, r.status,
    r.expires_at, r.created_at, r.resolved_at\
  """

  @typedoc "`truncated`: more reports match than `limit` lets through."
  @type page :: %{reports: [CommunityReport.t()], truncated: boolean()}

  @doc """
  The open, unexpired reports that match `query`: the viewer's own first, so
  that `limit` never hides a report from the one person who can resolve it,
  then the newest.
  """
  @spec list_open(String.t(), QueryParams.community_reports_query()) ::
          {:ok, page()} | {:error, DB.error()}
  def list_open(viewer_id, query) do
    base =
      "SELECT " <>
        @columns <>
        " FROM community_reports r JOIN owners o ON o.id = r.reporter_id" <>
        " WHERE r.status = 'open' AND r.expires_at > NOW()" <>
        " AND ($2::text IS NULL OR r.kind = $2)"

    order = " ORDER BY (r.reporter_id = $1) DESC, r.created_at DESC, r.id LIMIT $3"
    kind = if query.kind, do: CommunityReport.kind_to_string(query.kind)
    # One more than asked for tells whether there are more.
    params = [DB.uuid_param(viewer_id), kind, query.limit + 1]

    {sql, params} =
      case query.area do
        :anywhere ->
          {base <> order, params}

        # Compared as numbers, which is exact: the edges of a box in
        # `geography` would be great circles, not parallels.
        {:bounding_box, min_lat, max_lat, min_lng, max_lng} ->
          {base <>
             " AND r.latitude BETWEEN $4 AND $5 AND r.longitude BETWEEN $6 AND $7" <>
             order, params ++ [min_lat, max_lat, min_lng, max_lng]}
      end

    with {:ok, reports} <- DB.all(DB.query(sql, params), &decode/1) do
      {:ok,
       %{
         reports: Enum.take(reports, query.limit),
         truncated: length(reports) > query.limit
       }}
    end
  end

  @doc "Store a validated report. It expires `ttl_hours` from now."
  @spec create(String.t(), CommunityReport.new_report()) ::
          {:ok, CommunityReport.t()} | {:error, DB.error()}
  def create(reporter_id, new) do
    sql =
      "WITH r AS (INSERT INTO community_reports " <>
        "(reporter_id, kind, pet_name, description, contact_note, " <>
        "latitude, longitude, location, expires_at) " <>
        "VALUES ($1, $2, $3, $4, $5, $6::float8, $7::float8, " <>
        "ST_SetSRID(ST_MakePoint($7::float8, $6::float8), 4326)::geography, " <>
        "NOW() + make_interval(hours => $8::int)) RETURNING *) " <>
        "SELECT " <> @columns <> " FROM r JOIN owners o ON o.id = r.reporter_id"

    params = [
      DB.uuid_param(reporter_id),
      CommunityReport.kind_to_string(new.kind),
      new.pet_name,
      new.description,
      new.contact_note,
      new.latitude,
      new.longitude,
      new.ttl_hours
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Mark a report of `reporter_id` as resolved, which takes it off the map.
  Idempotent: resolving it again keeps the first `resolved_at`.
  """
  @spec resolve(String.t(), String.t()) :: {:ok, CommunityReport.t()} | {:error, DB.error()}
  def resolve(reporter_id, report_id) do
    sql =
      "UPDATE community_reports r SET status = 'resolved', " <>
        "resolved_at = COALESCE(r.resolved_at, NOW()) FROM owners o " <>
        "WHERE r.id = $1 AND r.reporter_id = $2 AND o.id = r.reporter_id " <>
        "RETURNING " <> @columns

    params = [DB.uuid_param(report_id), DB.uuid_param(reporter_id)]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  defp decode([
         id,
         reporter_id,
         reporter_handle,
         kind,
         pet_name,
         description,
         contact_note,
         latitude,
         longitude,
         status,
         expires_at,
         created_at,
         resolved_at
       ]) do
    # The table's checks allow no other values.
    {:ok, kind} = CommunityReport.kind_from_string(kind)
    {:ok, status} = CommunityReport.status_from_string(status)

    %{
      id: id,
      reporter_id: reporter_id,
      reporter_handle: reporter_handle,
      kind: kind,
      pet_name: pet_name,
      description: description,
      contact_note: contact_note,
      latitude: latitude,
      longitude: longitude,
      status: status,
      expires_at: DB.timestamp(expires_at),
      created_at: DB.timestamp(created_at),
      resolved_at: DB.timestamp(resolved_at)
    }
  end
end
