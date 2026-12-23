defmodule InternetOfDogsWeb.CommunityReportsController do
  @moduledoc """
  The public community Lost & Found, `/api/v1/community/reports`.

  Nobody needs an account here: reading is public, and a visitor can post a
  report, comment on one and flag one. An owner session is used when there
  is one (`InternetOfDogsWeb.Auth.optional_session/1`), so owners manage
  their reports without a token.

  Writes check, in this order: that a browser request comes from this
  origin (`403`, with or without a session cookie: another site must not
  post through its visitors), the session, the rate limit (`429` with
  `retry-after`, before the body is read), and then the body.

  Limits are per hour, by owner for signed-in requests and by address
  (`InternetOfDogsWeb.ClientIp`) for the rest. Every JSON response is
  `cache-control: no-store`: it depends on who asks, and a removed report
  must not live on in a cache.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.{Context, Events, RateLimiter}
  alias InternetOfDogs.DB.Community, as: CommunityDB
  alias InternetOfDogs.DB.CommunityReports
  alias InternetOfDogs.Domain.{CommunityReport, Time}
  alias InternetOfDogsWeb.{Auth, ClientIp, Guards, JsonBody, Responses}

  @hour_ms 3_600_000
  @flag_once_ms 24 * @hour_ms

  @token_header "x-management-token"

  @doc """
  `GET /api/v1/community/reports?kind=&status=&limit=` and either
  `min_lat=&max_lat=&min_lng=&max_lng=` or `lat=&lng=&radius_m=`

  `reports` are the matching reports, newest first. `lost_pets` are the
  pets their owners reported lost with a collar, at their published
  position; they are only listed among active lost reports.
  """
  def index(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, query} <-
           Guards.valid(conn, CommunityReport.parse_query(Guards.query_params(conn))) do
      with {:ok, reports} <- CommunityReports.list_active(query),
           {:ok, lost_pets} <- lost_pets(query) do
        Responses.json(
          conn,
          200,
          Jason.OrderedObject.new([
            {"reports", Enum.map(reports, &CommunityReport.summary_to_json/1)},
            {"lost_pets", Enum.map(lost_pets, &CommunityReport.lost_pet_to_json/1)}
          ])
        )
      else
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  defp lost_pets(%{kind: :found}), do: {:ok, []}
  defp lost_pets(%{status: :reunited}), do: {:ok, []}
  defp lost_pets(query), do: CommunityDB.list_public_lost(query.limit, query.area)

  @doc """
  `GET /api/v1/community/reports/:id`

  With the owner's session or the report's `x-management-token`,
  `can_manage` is `true`.
  """
  def show(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, session} <- Auth.optional_session(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Report id") do
      case CommunityReports.get_detail(id, caller(conn, session, nil)) do
        {:ok, detail} ->
          Responses.json(
            conn,
            200,
            report_body(
              CommunityReport.detail_to_json(detail.report, detail.updates, detail.can_manage)
            )
          )

        {:error, error} ->
          report_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/community/reports/:id/photos/:photo_id`

  The stored photo, with the content type its bytes were checked to have. A
  photo never changes, so browsers and proxies may keep it for a day.
  """
  def photo(conn, %{"id" => raw_id, "photo_id" => raw_photo_id}) do
    with {:ok, id} <- Guards.uuid(conn, raw_id, "Report id"),
         {:ok, photo_id} <- Guards.uuid(conn, raw_photo_id, "Photo id") do
      case CommunityReports.get_photo(id, photo_id) do
        {:ok, photo} ->
          conn
          |> put_resp_header("content-type", photo.content_type)
          |> put_resp_header("cache-control", "public, max-age=86400")
          |> put_resp_header("x-content-type-options", "nosniff")
          |> put_resp_header("content-disposition", "inline")
          |> send_resp(200, photo.data)

        {:error, :not_found} ->
          Responses.not_found(conn, "Photo not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/community/reports`

  `201 {"report": ..., "management_token": "crt_..."}`. The token is the
  only way for a visitor to manage the report, and is returned only here;
  an owner's report has none (`management_token` is left out).
  """
  def create(conn, _params) do
    conn = Responses.no_store(conn)

    with {:ok, session} <- begin_write(conn, :create_report),
         {:ok, conn, payload} <-
           JsonBody.read(conn, &CommunityReport.decode_create/1,
             max_body_bytes: CommunityReport.max_body_bytes()
           ),
         {:ok, new} <-
           Guards.valid(
             conn,
             CommunityReport.validate_create(payload, session == nil, Time.now())
           ) do
      token = if session == nil, do: CommunityReport.generate_token()

      case CommunityReports.create(new, owner_id(session), token && hash(token)) do
        {:ok, report} ->
          Events.publish({:community_report_created, report})
          body = [{"report", CommunityReport.detail_to_json(report, [], true)}]
          body = if token, do: body ++ [{"management_token", token}], else: body
          Responses.json(conn, 201, Jason.OrderedObject.new(body))

        {:error, :device_not_found} ->
          Responses.not_found(conn, "Device not found")

        {:error, :already_reported} ->
          Responses.conflict(conn, "This pet already has an active report")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `PATCH /api/v1/community/reports/:id`

  Edits the fields present in the body, which keeps the report on the map
  for another 30 days. `403` unless the caller manages the report.
  """
  def update(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, session} <- begin_managing(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Report id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &CommunityReport.decode_patch/1),
         {:ok, fields} <- Guards.valid(conn, CommunityReport.validate_patch(payload)) do
      caller = caller(conn, session, payload.token)

      case CommunityReports.update(id, caller, fields, Time.now()) do
        {:ok, report} ->
          Events.publish({:community_report_updated, report})
          respond_managed(conn, report, caller)

        {:error, error} ->
          report_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/community/reports/:id/resolve`, with an optional
  `{"management_token": "crt_..."}` body

  The dog is back home. `403` unless the caller manages the report;
  resolving it again changes nothing.
  """
  def resolve(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, session} <- begin_managing(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Report id"),
         {:ok, conn, payload} <-
           JsonBody.read_optional(conn, &CommunityReport.decode_manage/1, %{token: nil}) do
      caller = caller(conn, session, payload.token)

      case CommunityReports.resolve(id, caller) do
        {:ok, %{report: report, changed: changed}} ->
          if changed, do: Events.publish({:community_report_resolved, report.id, :reunited})
          respond_managed(conn, report, caller)

        {:error, error} ->
          report_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  # The report after a change its manager made.
  defp respond_managed(conn, report, caller) do
    case CommunityReports.get_detail(report.id, caller) do
      {:ok, detail} ->
        Responses.json(
          conn,
          200,
          report_body(
            CommunityReport.detail_to_json(detail.report, detail.updates, detail.can_manage)
          )
        )

      {:error, error} ->
        report_error(conn, error)
    end
  end

  @doc """
  `POST /api/v1/community/reports/:id/updates`: a `comment`, a `sighting`
  with its pin, or a `match_link` between a found and a lost report.
  """
  def add_update(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, session} <- begin_write(conn, :create_update),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Report id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &CommunityReport.decode_update/1),
         {:ok, new} <-
           Guards.valid(
             conn,
             CommunityReport.validate_update(payload, id, default_author(session), Time.now())
           ) do
      case CommunityReports.add_update(id, new, owner_id(session)) do
        {:ok, update} ->
          Events.publish({:community_report_update_added, id, update})

          Responses.json(
            conn,
            201,
            Jason.OrderedObject.new([{"update", CommunityReport.update_to_json(update)}])
          )

        {:error, :link_not_found} ->
          Responses.not_found(conn, "Linked report not found")

        {:error, :same_kind} ->
          Responses.bad_request(conn, "A found report can only be linked to a lost one")

        {:error, error} ->
          report_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  # An owner who gives no name goes by their public handle, never by their
  # account name.
  defp default_author(nil), do: nil
  defp default_author(%{owner: owner}), do: owner.community_handle || "Member"

  @doc """
  `POST /api/v1/community/reports/:id/flag`: ask the platform admins to look
  at a report.

  One client counts once a day per report; flagging again succeeds without
  counting, so nobody can push a report up the queue alone.
  """
  def flag(conn, %{"id" => raw_id}) do
    conn = Responses.no_store(conn)

    with {:ok, session} <- begin_write(conn, :flag_report),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Report id") do
      case count_flag(id, client(conn, session)) do
        :ok -> Responses.json(conn, 200, Jason.OrderedObject.new([{"flagged", true}]))
        {:error, error} -> report_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  defp count_flag(id, client) do
    case RateLimiter.hit({:flag_once, id, client}, 1, @flag_once_ms) do
      :ok -> CommunityReports.increment_flag(id)
      {:limited, _seconds} -> :ok
    end
  end

  # Shared -------------------------------------------------------------------

  defp begin_managing(conn) do
    with :ok <- require_same_origin(conn), do: Auth.optional_session(conn)
  end

  defp begin_write(conn, action) do
    with {:ok, session} <- begin_managing(conn),
         :ok <- check_rate(conn, action, session),
         do: {:ok, session}
  end

  defp require_same_origin(conn) do
    if Auth.same_origin?(header(conn, "origin"), header(conn, "host")),
      do: :ok,
      else: {:halt, Responses.error(conn, 403, "Cross-origin request rejected")}
  end

  defp check_rate(conn, action, session) do
    limit = Map.fetch!(Context.get().community_rate_limits, action)

    case RateLimiter.hit({action, client(conn, session)}, limit, @hour_ms) do
      :ok ->
        :ok

      {:limited, seconds} ->
        {:halt,
         conn
         |> put_resp_header("retry-after", Integer.to_string(seconds))
         |> Responses.error(429, "Too many requests, try again later")}
    end
  end

  defp client(conn, nil), do: {:address, ClientIp.key(conn, Context.get().trusted_proxy_count)}
  defp client(_conn, %{owner: owner}), do: {:owner, owner.id}

  defp caller(conn, session, body_token),
    do: %{owner_id: owner_id(session), token: header(conn, @token_header) || body_token}

  defp owner_id(nil), do: nil
  defp owner_id(%{owner: owner}), do: owner.id

  defp hash(token), do: CommunityReport.hash_token(token)

  defp report_body(json), do: Jason.OrderedObject.new([{"report", json}])

  defp report_error(conn, :not_found), do: Responses.not_found(conn, "Report not found")

  defp report_error(conn, :forbidden),
    do: Responses.error(conn, 403, "Only whoever posted this report can change it")

  defp report_error(conn, :not_active),
    do: Responses.conflict(conn, "This report is no longer active")

  defp report_error(conn, {:invalid, message}), do: Responses.bad_request(conn, message)
  defp report_error(conn, error), do: Responses.database_error(conn, error)

  # The first header with this (lowercase) name.
  defp header(conn, name) do
    case get_req_header(conn, name) do
      [value | _] -> value
      [] -> nil
    end
  end
end
