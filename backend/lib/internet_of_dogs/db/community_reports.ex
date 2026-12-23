defmodule InternetOfDogs.DB.CommunityReports do
  @moduledoc """
  Queries of the community Lost & Found: reports, their photos and their
  updates.

  A report's position is the pin its author dropped. The only thing read
  from `devices` is whether a linked collar's pet is itself published as
  lost, from the public projection (`devices.community_*`); no query here
  references `devices.last_*`.

  An active report ends by itself at `expires_at`: `status_sql/1` reads it
  as `expired` from then on, and nothing needs to update the row.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.Admin, as: AdminDB
  alias InternetOfDogs.Domain.{CommunityReport, Owner, Photo, Time}

  # Longer threads show their newest updates.
  @max_updates 200

  @typedoc "Why managing a report was refused, beyond a database error."
  @type manage_error ::
          :not_found | :forbidden | :not_active | {:invalid, String.t()} | DB.error()

  @typedoc "Why posting to a report was refused, beyond a database error."
  @type update_error :: :not_found | :not_active | :link_not_found | :same_kind | DB.error()

  # The status of a report row right now.
  defp status_sql(report) do
    "(CASE WHEN #{report}.status = 'active' AND #{report}.expires_at <= NOW() " <>
      "THEN 'expired' ELSE #{report}.status END)"
  end

  # The columns `decode_report/1` reads, in order, of a report aliased `r`.
  defp columns do
    """
    r.id::text, r.kind, #{status_sql("r")}, r.owner_id::text, r.linked_device_id::text,
    EXISTS (SELECT 1 FROM devices d
             WHERE d.id = r.linked_device_id AND d.community_location IS NOT NULL
               AND d.community_is_lost AND d.lost_expires_at > NOW()),
    r.pet_name, r.size, r.colors, r.breed, r.has_collar, r.custody_state, r.description,
    r.lat, r.lng, r.location_note, r.observed_at, r.expires_at, r.contact_name,
    r.contact_info, r.flag_count, r.created_at, r.updated_at,
    ARRAY(SELECT p.id::text FROM community_report_photos p
           WHERE p.report_id = r.id ORDER BY p.position),
    ARRAY(SELECT p.content_type FROM community_report_photos p
           WHERE p.report_id = r.id ORDER BY p.position),
    (SELECT count(*)::int FROM community_report_updates u WHERE u.report_id = r.id)\
    """
  end

  # Reading ------------------------------------------------------------------

  @doc "Active (or reunited) reports matching `query`, newest first."
  @spec list_active(CommunityReport.reports_query()) ::
          {:ok, [CommunityReport.t()]} | {:error, DB.error()}
  def list_active(query) do
    current = if query.status == :active, do: "r.status = 'active' AND r.expires_at > NOW()"
    current = current || "r.status = 'reunited'"

    base =
      "SELECT #{columns()} FROM community_reports r WHERE #{current} " <>
        "AND ($1::text IS NULL OR r.kind = $1::text)"

    order = " ORDER BY r.created_at DESC, r.id LIMIT $2"
    params = [query.kind && CommunityReport.kind_to_string(query.kind), query.limit]

    {sql, params} =
      case query.area do
        :anywhere ->
          {base <> order, params}

        {:bounding_box, min_lat, max_lat, min_lng, max_lng} ->
          {base <>
             " AND ST_Intersects(r.location::geometry, " <>
             "ST_MakeEnvelope($3::float8, $4::float8, $5::float8, $6::float8, 4326))" <>
             order, params ++ [min_lng, min_lat, max_lng, max_lat]}

        {:circle, latitude, longitude, radius_m} ->
          {base <>
             " AND ST_DWithin(r.location, " <>
             "ST_SetSRID(ST_MakePoint($3::float8, $4::float8), 4326)::geography, " <>
             "$5::float8, false)" <> order, params ++ [longitude, latitude, radius_m]}
      end

    DB.all(DB.query(sql, params), &decode_report/1)
  end

  @doc """
  A report with its updates, oldest first, and whether `caller` manages it.
  `:not_found` for a removed report, whoever asks.
  """
  @spec get_detail(String.t(), CommunityReport.caller()) ::
          {:ok, %{report: CommunityReport.t(), updates: [map()], can_manage: boolean()}}
          | {:error, DB.error()}
  def get_detail(id, caller) do
    sql =
      "SELECT r.management_token_hash, #{columns()} FROM community_reports r " <>
        "WHERE r.id = $1 AND r.status <> 'removed'"

    with {:ok, [token_hash | row]} <- DB.one(DB.query(sql, [DB.uuid_param(id)]), :not_found),
         {:ok, updates} <- list_updates(id) do
      report = decode_report(row)
      can_manage = CommunityReport.manages?(caller, report.owner_id, token_hash)
      {:ok, %{report: report, updates: updates, can_manage: can_manage}}
    end
  end

  # A match link belongs to both of its reports: each one's thread shows the
  # other as `linked_report`. Links to a removed report lose that end, and
  # links posted on one disappear with it.
  defp list_updates(report_id) do
    sql = """
    SELECT * FROM (
      SELECT #{update_columns("l")}
      FROM community_report_updates u
      LEFT JOIN community_reports l ON l.id = u.linked_report_id AND l.status <> 'removed'
      WHERE u.report_id = $1
      UNION ALL
      SELECT #{update_columns("l")}
      FROM community_report_updates u
      JOIN community_reports l ON l.id = u.report_id AND l.status <> 'removed'
      WHERE u.linked_report_id = $1
      ORDER BY created_at DESC, id
      LIMIT #{@max_updates}
    ) newest
    ORDER BY created_at, id\
    """

    DB.all(DB.query(sql, [DB.uuid_param(report_id)]), &decode_update/1)
  end

  defp update_columns(linked) do
    "u.id::text AS id, u.kind, u.author_name, u.body, u.lat, u.lng, u.observed_at, " <>
      "u.created_at AS created_at, #{linked}.id::text AS linked_id, " <>
      "#{linked}.kind AS linked_kind, #{status_sql(linked)} AS linked_status, " <>
      "#{linked}.pet_name AS linked_pet_name"
  end

  @doc "A photo of a report that was not removed."
  @spec get_photo(String.t(), String.t()) :: {:ok, Photo.t()} | {:error, DB.error()}
  def get_photo(report_id, photo_id) do
    sql =
      "SELECT p.content_type, p.byte_size, p.data FROM community_report_photos p " <>
        "JOIN community_reports r ON r.id = p.report_id " <>
        "WHERE p.id = $1 AND p.report_id = $2 AND r.status <> 'removed'"

    params = [DB.uuid_param(photo_id), DB.uuid_param(report_id)]

    with {:ok, [content_type, byte_size, data]} <- DB.one(DB.query(sql, params), :not_found),
         do: {:ok, %{content_type: content_type, byte_size: byte_size, data: data}}
  end

  # Writing ------------------------------------------------------------------

  @doc """
  Store a new report and its photos. `owner_id` is `nil` for a visitor,
  whose report then has a `token_hash`.

  A linked report needs a device of the owner (`:device_not_found`
  otherwise), takes that pet's name unless it brings one, and is the only
  active report of the device (`:already_reported`).
  """
  @spec create(CommunityReport.new_report(), String.t() | nil, binary() | nil) ::
          {:ok, CommunityReport.t()}
          | {:error, :device_not_found | :already_reported | DB.error()}
  def create(new, owner_id, token_hash) do
    DB.transaction(fn ->
      with {:ok, pet_name} <- linked_pet_name(new, owner_id),
           {:ok, id} <- insert_report(%{new | pet_name: pet_name}, owner_id, token_hash),
           :ok <- insert_photos(id, new.photos),
           do: get(id)
    end)
  end

  defp linked_pet_name(%{linked_device_id: nil} = new, _owner_id), do: {:ok, new.pet_name}

  defp linked_pet_name(%{linked_device_id: device_id} = new, owner_id) do
    # The row lock makes concurrent reports of one device take turns.
    device_sql = "SELECT name FROM devices WHERE id = $1 AND owner_id = $2 FOR UPDATE"

    active_sql =
      "SELECT 1 FROM community_reports WHERE linked_device_id = $1 " <>
        "AND status = 'active' AND expires_at > NOW()"

    device_param = DB.uuid_param(device_id)

    with {:ok, [name]} <-
           DB.one(
             DB.query(device_sql, [device_param, DB.uuid_param(owner_id)]),
             :device_not_found
           ),
         {:ok, %{num_rows: 0}} <- DB.query(active_sql, [device_param]) do
      {:ok, new.pet_name || device_pet_name(name)}
    else
      {:ok, _reported} -> {:error, :already_reported}
      {:error, _} = error -> error
    end
  end

  # Device names have no length limit; `pet_name` has.
  defp device_pet_name(name) do
    name |> String.codepoints() |> Enum.take(80) |> Enum.join()
  end

  defp insert_report(new, owner_id, token_hash) do
    sql = """
    INSERT INTO community_reports
      (kind, owner_id, linked_device_id, management_token_hash, pet_name, size, colors, breed,
       has_collar, custody_state, description, lat, lng, location, location_note, observed_at,
       expires_at, contact_name, contact_info)
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12::float8, $13::float8,
            ST_SetSRID(ST_MakePoint($13::float8, $12::float8), 4326)::geography,
            $14, $15, $16, $17, $18)
    RETURNING id::text\
    """

    params = [
      CommunityReport.kind_to_string(new.kind),
      DB.uuid_param(owner_id),
      DB.uuid_param(new.linked_device_id),
      token_hash,
      new.pet_name,
      new.size,
      new.colors,
      new.breed,
      new.has_collar,
      new.custody_state,
      new.description,
      new.latitude,
      new.longitude,
      new.location_note,
      DB.timestamp_param(new.observed_at),
      DB.timestamp_param(new.expires_at),
      new.contact_name,
      new.contact_info
    ]

    with {:ok, [id]} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, id}
  end

  defp insert_photos(report_id, photos) do
    sql =
      "INSERT INTO community_report_photos (report_id, position, content_type, byte_size, data) " <>
        "VALUES ($1, $2, $3, $4, $5)"

    photos
    |> Enum.with_index()
    |> Enum.reduce_while(:ok, fn {photo, position}, :ok ->
      params = [
        DB.uuid_param(report_id),
        position,
        photo.content_type,
        photo.byte_size,
        photo.data
      ]

      case DB.query(sql, params) do
        {:ok, _} -> {:cont, :ok}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  @doc """
  Apply a validated patch (`InternetOfDogs.Domain.CommunityReport.validate_patch/1`)
  for a caller who manages the report. An expired report comes back to the
  map; one that was reunited is `:not_active`.
  """
  @spec update(String.t(), CommunityReport.caller(), map(), Time.t()) ::
          {:ok, CommunityReport.t()} | {:error, manage_error()}
  def update(id, caller, fields, now) do
    DB.transaction(fn ->
      with {:ok, {report, guest}} <- lock_managed(id, caller),
           :ok <- check_editable(report),
           {:ok, patched} <- apply_patch(report, fields, guest, now),
           :ok <- store(patched),
           do: get(id)
    end)
  end

  defp check_editable(%{status: status}) when status in [:active, :expired], do: :ok
  defp check_editable(_report), do: {:error, :not_active}

  defp apply_patch(report, fields, guest, now) do
    case CommunityReport.apply_patch(report, fields, guest, now) do
      {:ok, patched} -> {:ok, patched}
      {:error, message} -> {:error, {:invalid, message}}
    end
  end

  defp store(report) do
    sql = """
    UPDATE community_reports SET
      pet_name = $2, size = $3, colors = $4, breed = $5, has_collar = $6, custody_state = $7,
      description = $8, lat = $9::float8, lng = $10::float8,
      location = ST_SetSRID(ST_MakePoint($10::float8, $9::float8), 4326)::geography,
      location_note = $11, observed_at = $12, expires_at = $13, contact_name = $14,
      contact_info = $15, updated_at = NOW()
    WHERE id = $1\
    """

    params = [
      DB.uuid_param(report.id),
      report.pet_name,
      report.size,
      report.colors,
      report.breed,
      report.has_collar,
      report.custody_state,
      report.description,
      report.latitude,
      report.longitude,
      report.location_note,
      DB.timestamp_param(report.observed_at),
      DB.timestamp_param(report.expires_at),
      report.contact_name,
      report.contact_info
    ]

    DB.affected_some(DB.query(sql, params))
  end

  @doc """
  Mark a report as reunited for a caller who manages it. `changed` is
  `false` when it already was.
  """
  @spec resolve(String.t(), CommunityReport.caller()) ::
          {:ok, %{report: CommunityReport.t(), changed: boolean()}} | {:error, manage_error()}
  def resolve(id, caller) do
    sql =
      "UPDATE community_reports SET status = 'reunited', updated_at = NOW() " <>
        "WHERE id = $1 AND status <> 'reunited'"

    DB.transaction(fn ->
      with {:ok, _managed} <- lock_managed(id, caller),
           {:ok, %{num_rows: changed}} <- DB.query(sql, [DB.uuid_param(id)]),
           {:ok, report} <- get(id),
           do: {:ok, %{report: report, changed: changed > 0}}
    end)
  end

  # The report with its row locked, and whether a visitor posted it.
  defp lock_managed(id, caller) do
    sql =
      "SELECT r.management_token_hash, #{columns()} FROM community_reports r " <>
        "WHERE r.id = $1 AND r.status <> 'removed' FOR UPDATE OF r"

    with {:ok, [token_hash | row]} <- DB.one(DB.query(sql, [DB.uuid_param(id)]), :not_found) do
      report = decode_report(row)

      if CommunityReport.manages?(caller, report.owner_id, token_hash),
        do: {:ok, {report, token_hash != nil}},
        else: {:error, :forbidden}
    end
  end

  @doc """
  Mark the active reports about a device as reunited, because its lost
  report was cleared. Returns their ids.
  """
  @spec resolve_for_device(String.t()) :: {:ok, [String.t()]} | {:error, DB.error()}
  def resolve_for_device(device_id) do
    sql =
      "UPDATE community_reports SET status = 'reunited', updated_at = NOW() " <>
        "WHERE linked_device_id = $1 AND status = 'active' RETURNING id::text"

    DB.all(DB.query(sql, [DB.uuid_param(device_id)]), fn [id] -> id end)
  end

  @doc """
  Post a comment, a sighting or a match link to an active report. A match
  link must point at an active report (`:link_not_found`) of the other kind
  (`:same_kind`).
  """
  @spec add_update(String.t(), map(), String.t() | nil) ::
          {:ok, CommunityReport.update()} | {:error, update_error()}
  def add_update(report_id, new, owner_id) do
    insert_sql = """
    INSERT INTO community_report_updates
      (report_id, owner_id, author_name, kind, body, lat, lng, location, linked_report_id,
       observed_at)
    VALUES ($1, $2, $3, $4, $5, $6::float8, $7::float8,
            ST_SetSRID(ST_MakePoint($7::float8, $6::float8), 4326)::geography, $8, $9)
    RETURNING id::text\
    """

    params = [
      DB.uuid_param(report_id),
      DB.uuid_param(owner_id),
      new.author_name,
      CommunityReport.update_kind_to_string(new.kind),
      new.body,
      new.latitude,
      new.longitude,
      DB.uuid_param(new.linked_report_id),
      DB.timestamp_param(new.observed_at)
    ]

    DB.transaction(fn ->
      with {:ok, kind} <- active_kind(report_id, :not_found),
           :ok <- check_link(new.linked_report_id, kind),
           {:ok, [id]} <- DB.one(DB.query(insert_sql, params), :not_found),
           do: get_update(id)
    end)
  end

  defp active_kind(report_id, when_missing) do
    sql =
      "SELECT r.kind, #{status_sql("r")} FROM community_reports r " <>
        "WHERE r.id = $1 AND r.status <> 'removed' FOR SHARE"

    case DB.one(DB.query(sql, [DB.uuid_param(report_id)]), when_missing) do
      {:ok, [kind, "active"]} -> {:ok, kind}
      {:ok, _ended} when when_missing == :not_found -> {:error, :not_active}
      {:ok, _ended} -> {:error, when_missing}
      {:error, _} = error -> error
    end
  end

  defp check_link(nil, _kind), do: :ok

  defp check_link(linked_report_id, kind) do
    case active_kind(linked_report_id, :link_not_found) do
      {:ok, ^kind} -> {:error, :same_kind}
      {:ok, _other} -> :ok
      {:error, _} = error -> error
    end
  end

  defp get_update(id) do
    sql =
      "SELECT #{update_columns("l")} FROM community_report_updates u " <>
        "LEFT JOIN community_reports l ON l.id = u.linked_report_id WHERE u.id = $1"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(id)]), :not_found),
         do: {:ok, decode_update(row)}
  end

  @doc "Count one more flag on an active report."
  @spec increment_flag(String.t()) :: :ok | {:error, DB.error()}
  def increment_flag(id) do
    sql =
      "UPDATE community_reports SET flag_count = flag_count + 1 " <>
        "WHERE id = $1 AND status = 'active' AND expires_at > NOW()"

    DB.affected_some(DB.query(sql, [DB.uuid_param(id)]))
  end

  # Platform admins ------------------------------------------------------------

  @doc """
  One page of reports for moderation, the most flagged first, then the
  newest, each with its owner's email (`owner_email`). `query` comes from
  `InternetOfDogs.Domain.Admin.parse_community_reports_query/1`.
  """
  @spec admin_list(map()) ::
          {:ok, %{reports: [map()], total: non_neg_integer()}} | {:error, DB.error()}
  def admin_list(query) do
    sql = """
    WITH filtered AS (
      SELECT r.id FROM community_reports r
      WHERE ($1::text IS NULL OR #{status_sql("r")} = $1::text)
        AND ($2::bool IS FALSE OR r.flag_count > 0)
    ),
    page AS (
      SELECT r.*, o.email AS owner_email
      FROM community_reports r JOIN filtered USING (id) LEFT JOIN owners o ON o.id = r.owner_id
      ORDER BY r.flag_count DESC, r.created_at DESC, r.id LIMIT $3 OFFSET $4
    )
    SELECT total.n, page_rows.*
    FROM (SELECT count(*)::int AS n FROM filtered) AS total
    LEFT JOIN (
      SELECT #{columns()}, r.owner_email FROM page r
    ) AS page_rows (#{admin_aliases()}) ON TRUE
    ORDER BY page_rows.flag_count DESC, page_rows.created_at DESC, page_rows.id\
    """

    params = [
      query.status && CommunityReport.status_to_string(query.status),
      query.flagged_only,
      query.limit,
      query.offset
    ]

    with {:ok, {reports, total}} <- AdminDB.paged(DB.query(sql, params), &decode_admin_report/1),
         do: {:ok, %{reports: reports, total: total}}
  end

  # Names for the columns of `columns/0`, which has unnamed expressions.
  defp admin_aliases do
    "id, kind, status, owner_id, linked_device_id, linked_pet_public, pet_name, size, colors, " <>
      "breed, has_collar, custody_state, description, lat, lng, location_note, observed_at, " <>
      "expires_at, contact_name, contact_info, flag_count, created_at, updated_at, photo_ids, " <>
      "photo_types, update_count, owner_email"
  end

  defp decode_admin_report(row) do
    {columns, [owner_email]} = Enum.split(row, -1)
    columns |> decode_report() |> Map.put(:owner_email, owner_email)
  end

  @doc """
  Take a report off the public site, as `actor`: nobody can read it (or its
  photos) any more. Writes the audit entry in the same transaction. A
  report already removed changes nothing and is not audited again
  (`changed: false`).
  """
  @spec admin_remove(Owner.t(), String.t()) ::
          {:ok, %{report: map(), changed: boolean()}} | {:error, DB.error()}
  def admin_remove(actor, id) do
    lock_sql =
      "SELECT #{columns()}, (SELECT o.email FROM owners o WHERE o.id = r.owner_id) " <>
        "FROM community_reports r WHERE r.id = $1 FOR UPDATE OF r"

    DB.transaction(fn ->
      with {:ok, row} <- DB.one(DB.query(lock_sql, [DB.uuid_param(id)]), :not_found),
           do: remove(actor, decode_admin_report(row))
    end)
  end

  defp remove(_actor, %{status: :removed} = report), do: {:ok, %{report: report, changed: false}}

  defp remove(actor, report) do
    sql = "UPDATE community_reports SET status = 'removed', updated_at = NOW() WHERE id = $1"

    metadata = %{
      kind: CommunityReport.kind_to_string(report.kind),
      previous_status: CommunityReport.status_to_string(report.status),
      pet_name: report.pet_name,
      flag_count: report.flag_count,
      owner_id: report.owner_id
    }

    with :ok <- DB.affected_some(DB.query(sql, [DB.uuid_param(report.id)])),
         :ok <-
           AdminDB.audit(actor, :community_report_removed, :community_report, report.id, metadata),
         do: {:ok, %{report: %{report | status: :removed}, changed: true}}
  end

  # Rows -----------------------------------------------------------------------

  defp get(id) do
    sql = "SELECT #{columns()} FROM community_reports r WHERE r.id = $1"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(id)]), :not_found),
         do: {:ok, decode_report(row)}
  end

  defp decode_report([
         id,
         kind,
         status,
         owner_id,
         linked_device_id,
         linked_pet_public,
         pet_name,
         size,
         colors,
         breed,
         has_collar,
         custody_state,
         description,
         latitude,
         longitude,
         location_note,
         observed_at,
         expires_at,
         contact_name,
         contact_info,
         flag_count,
         created_at,
         updated_at,
         photo_ids,
         photo_types,
         update_count
       ]) do
    {:ok, kind} = CommunityReport.kind_from_string(kind)
    {:ok, status} = CommunityReport.status_from_string(status)

    %{
      id: id,
      kind: kind,
      status: status,
      owner_id: owner_id,
      linked_device_id: linked_device_id,
      linked_pet_public: linked_pet_public,
      pet_name: pet_name,
      size: size,
      colors: colors,
      breed: breed,
      has_collar: has_collar,
      custody_state: custody_state,
      description: description,
      latitude: latitude,
      longitude: longitude,
      location_note: location_note,
      observed_at: DB.timestamp(observed_at),
      expires_at: DB.timestamp(expires_at),
      contact_name: contact_name,
      contact_info: contact_info,
      flag_count: flag_count,
      created_at: DB.timestamp(created_at),
      updated_at: DB.timestamp(updated_at),
      photos:
        Enum.zip_with(photo_ids, photo_types, fn id, type -> %{id: id, content_type: type} end),
      update_count: update_count
    }
  end

  defp decode_update([
         id,
         kind,
         author_name,
         body,
         latitude,
         longitude,
         observed_at,
         created_at,
         linked_id,
         linked_kind,
         linked_status,
         linked_pet_name
       ]) do
    {:ok, kind} = CommunityReport.update_kind_from_string(kind)

    %{
      id: id,
      kind: kind,
      author_name: author_name,
      body: body,
      latitude: latitude,
      longitude: longitude,
      observed_at: DB.timestamp(observed_at),
      created_at: DB.timestamp(created_at),
      linked_report: decode_linked(linked_id, linked_kind, linked_status, linked_pet_name)
    }
  end

  defp decode_linked(nil, _kind, _status, _pet_name), do: nil

  defp decode_linked(id, kind, status, pet_name) do
    {:ok, kind} = CommunityReport.kind_from_string(kind)
    {:ok, status} = CommunityReport.status_from_string(status)
    %{id: id, kind: kind, status: status, pet_name: pet_name}
  end
end
