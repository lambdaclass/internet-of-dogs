defmodule InternetOfDogsWeb.DeliveriesController do
  @moduledoc """
  The caller's alert deliveries (Web Push and webhooks), for checking what
  reached where. Ported from the original Gleam backend.
  """

  use Phoenix.Controller, formats: [:json]

  alias InternetOfDogs.DB.Deliveries
  alias InternetOfDogs.Domain.Delivery
  alias InternetOfDogsWeb.{Auth, Guards, Responses}

  @doc "`GET /api/v1/deliveries?alert_id=&status=&limit=`, newest first."
  def index(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, query} <-
           Guards.valid(conn, Delivery.parse_list_query(Guards.query_params(conn))) do
      case Deliveries.list_for_owner(owner.id, query) do
        {:ok, found} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"deliveries", Enum.map(found, &Delivery.to_json/1)}])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end
end
