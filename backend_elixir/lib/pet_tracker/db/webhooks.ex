defmodule PetTracker.DB.Webhooks do
  @moduledoc """
  Owner webhooks. Every query is scoped to the owner, so another owner's
  webhook behaves exactly like one that does not exist (`:not_found`). SQL
  identical to `backend/src/pet_tracker/db/webhooks.gleam`.
  """

  alias PetTracker.DB
  alias PetTracker.Domain.Webhook

  @columns "id::text, owner_id::text, name, url, secret, active, created_at"

  @spec create(String.t(), Webhook.new_webhook(), String.t()) ::
          {:ok, Webhook.t()} | {:error, DB.error()}
  def create(owner_id, new, secret) do
    sql =
      "INSERT INTO webhooks (owner_id, name, url, secret, active) " <>
        "VALUES ($1, $2, $3, $4, $5) RETURNING " <> @columns

    params = [DB.uuid_param(owner_id), new.name, new.url, secret, new.active]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc "An owner's webhooks, oldest first."
  @spec list_for_owner(String.t()) :: {:ok, [Webhook.t()]} | {:error, DB.error()}
  def list_for_owner(owner_id) do
    sql =
      "SELECT " <> @columns <> " FROM webhooks WHERE owner_id = $1 " <> "ORDER BY created_at, id"

    DB.all(DB.query(sql, [DB.uuid_param(owner_id)]), &decode/1)
  end

  @doc "Apply a validated patch. Fields the patch leaves out keep their value."
  @spec update(String.t(), String.t(), Webhook.patch()) ::
          {:ok, Webhook.t()} | {:error, DB.error()}
  def update(owner_id, id, patch) do
    sql =
      "UPDATE webhooks SET name = COALESCE($3, name), url = COALESCE($4, url), " <>
        "active = COALESCE($5, active) WHERE id = $1 AND owner_id = $2 " <>
        "RETURNING " <> @columns

    params = [DB.uuid_param(id), DB.uuid_param(owner_id), patch.name, patch.url, patch.active]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Replace a webhook's secret. Deliveries already in flight were signed with
  the old one; every later attempt uses the new one.
  """
  @spec rotate_secret(String.t(), String.t(), String.t()) ::
          {:ok, Webhook.t()} | {:error, DB.error()}
  def rotate_secret(owner_id, id, secret) do
    sql =
      "UPDATE webhooks SET secret = $3 WHERE id = $1 AND owner_id = $2 " <>
        "RETURNING " <> @columns

    params = [DB.uuid_param(id), DB.uuid_param(owner_id), secret]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Delete a webhook. Its pending deliveries are dead lettered when the worker
  next claims them.
  """
  @spec delete(String.t(), String.t()) :: :ok | {:error, DB.error()}
  def delete(owner_id, id) do
    sql = "DELETE FROM webhooks WHERE id = $1 AND owner_id = $2"
    DB.affected_some(DB.query(sql, [DB.uuid_param(id), DB.uuid_param(owner_id)]))
  end

  defp decode([id, owner_id, name, url, secret, active, created_at]) do
    %{
      id: id,
      owner_id: owner_id,
      name: name,
      url: url,
      secret: secret,
      active: active,
      created_at: DB.timestamp(created_at)
    }
  end
end
