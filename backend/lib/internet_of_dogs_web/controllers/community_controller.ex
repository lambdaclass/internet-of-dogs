defmodule InternetOfDogsWeb.CommunityController do
  @moduledoc """
  The community map: other owners' pets, sanitized, and the reports of lost
  and found dogs that wear no collar.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.DB.Community, as: CommunityDB
  alias InternetOfDogs.DB.CommunityReports
  alias InternetOfDogs.Domain.{Community, CommunityReport, QueryParams}
  alias InternetOfDogsWeb.{Auth, Guards, JsonBody, Responses}

  @doc """
  `GET /api/v1/community/pets?lost_only=&limit=&min_lat=&max_lat=&min_lng=&max_lng=`
  or `...?lat=&lng=&radius_m=`

  The query reads only the materialized public projection and filters it
  exactly, so the rows it returns are exactly the response: which pets are
  returned never depends on more than the map shows.
  """
  def index(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, query} <-
           Guards.valid(conn, QueryParams.parse_community(Guards.query_params(conn))) do
      case CommunityDB.list_visible(owner.id, query) do
        {:ok, pets} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"pets", Enum.map(pets, &Community.to_json/1)}])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `GET /api/v1/community/reports?kind=&limit=&min_lat=&max_lat=&min_lng=&max_lng=`

  Open reports, the caller's own included. `truncated` says that more match
  than `limit`.
  """
  def index_reports(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, query} <-
           Guards.valid(conn, QueryParams.parse_community_reports(Guards.query_params(conn))) do
      case CommunityReports.list_open(owner.id, query) do
        {:ok, %{reports: reports, truncated: truncated}} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([
              {"reports", Enum.map(reports, &CommunityReport.to_json(&1, owner.id))},
              {"truncated", truncated}
            ])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`POST /api/v1/community/reports`"
  def create_report(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, conn, payload} <- JsonBody.read(conn, &CommunityReport.decode_request/1),
         {:ok, new} <- Guards.valid(conn, CommunityReport.validate(payload)) do
      case CommunityReports.create(owner.id, new) do
        {:ok, report} -> Responses.json(conn, 201, CommunityReport.to_json(report, owner.id))
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/community/reports/:id/resolve`, without a body. `404` for
  another owner's report, as for one that does not exist.
  """
  def resolve_report(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, report_id} <- Guards.uuid(conn, raw_id, "Report id") do
      case CommunityReports.resolve(owner.id, report_id) do
        {:ok, report} -> Responses.json(conn, 200, CommunityReport.to_json(report, owner.id))
        {:error, :not_found} -> Responses.not_found(conn, "Report not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end
end
