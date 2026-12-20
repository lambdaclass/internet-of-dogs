defmodule PetTrackerWeb.CommunityController do
  @moduledoc """
  The community pet map: other owners' pets, sanitized. A port of
  `backend/src/pet_tracker/handlers/community.gleam`.
  """

  use Phoenix.Controller, formats: [:json]

  alias PetTracker.DB.Community, as: CommunityDB
  alias PetTracker.Domain.{Community, QueryParams}
  alias PetTrackerWeb.{Auth, Guards, Responses}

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
end
