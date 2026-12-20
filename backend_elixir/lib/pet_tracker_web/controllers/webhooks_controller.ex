defmodule PetTrackerWeb.WebhooksController do
  @moduledoc """
  Webhook endpoints, scoped to the caller: another owner's webhook answers
  `404`, exactly like one that does not exist. The signing secret appears
  only in the responses that create a webhook or rotate its secret, which
  are `cache-control: no-store`. A port of
  `backend/src/pet_tracker/handlers/webhooks.gleam`.
  """

  use Phoenix.Controller, formats: [:json]

  alias PetTracker.Context
  alias PetTracker.DB.Webhooks
  alias PetTracker.Domain.Webhook
  alias PetTrackerWeb.{Auth, Guards, JsonBody, Responses}

  @doc "`GET /api/v1/webhooks`"
  def index(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn) do
      case Webhooks.list_for_owner(owner.id) do
        {:ok, found} ->
          Responses.json(
            conn,
            200,
            Jason.OrderedObject.new([{"webhooks", Enum.map(found, &Webhook.to_json/1)}])
          )

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`POST /api/v1/webhooks`"
  def create(conn, _params) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, conn, payload} <- JsonBody.read(conn, &Webhook.decode_request/1),
         {:ok, new} <-
           Guards.valid(
             conn,
             Webhook.validate(payload, Context.get().allow_insecure_delivery_urls)
           ) do
      case Webhooks.create(owner.id, new, Webhook.generate_secret()) do
        {:ok, created} ->
          conn |> Responses.no_store() |> Responses.json(201, Webhook.created_to_json(created))

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`PATCH /api/v1/webhooks/:id`: change `name`, `url` or `active`."
  def update(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Webhook id"),
         {:ok, conn, payload} <- JsonBody.read(conn, &Webhook.decode_patch/1),
         {:ok, patch} <-
           Guards.valid(
             conn,
             Webhook.validate_patch(payload, Context.get().allow_insecure_delivery_urls)
           ) do
      case Webhooks.update(owner.id, id, patch) do
        {:ok, updated} -> Responses.json(conn, 200, Webhook.to_json(updated))
        {:error, :not_found} -> Responses.not_found(conn, "Webhook not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc """
  `POST /api/v1/webhooks/:id/rotate-secret`: the old secret stops signing
  immediately.
  """
  def rotate_secret(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Webhook id") do
      case Webhooks.rotate_secret(owner.id, id, Webhook.generate_secret()) do
        {:ok, rotated} ->
          conn |> Responses.no_store() |> Responses.json(200, Webhook.created_to_json(rotated))

        {:error, :not_found} ->
          Responses.not_found(conn, "Webhook not found")

        {:error, error} ->
          Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end

  @doc "`DELETE /api/v1/webhooks/:id`"
  def delete(conn, %{"id" => raw_id}) do
    with {:ok, owner} <- Auth.require_owner(conn),
         {:ok, id} <- Guards.uuid(conn, raw_id, "Webhook id") do
      case Webhooks.delete(owner.id, id) do
        :ok -> Responses.no_content(conn)
        {:error, :not_found} -> Responses.not_found(conn, "Webhook not found")
        {:error, error} -> Responses.database_error(conn, error)
      end
    else
      {:halt, conn} -> conn
    end
  end
end
