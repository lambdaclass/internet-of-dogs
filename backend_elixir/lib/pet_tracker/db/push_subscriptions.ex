defmodule PetTracker.DB.PushSubscriptions do
  @moduledoc """
  Owner Web Push subscriptions. Every query is scoped to the owner, so
  another owner's subscription behaves exactly like one that does not exist
  (`:not_found`). SQL identical to
  `backend/src/pet_tracker/db/push_subscriptions.gleam`.
  """

  alias PetTracker.DB
  alias PetTracker.Domain.PushSubscription

  @columns "id::text, owner_id::text, endpoint, p256dh, auth, user_agent,\n  created_at"

  @doc """
  Store a subscription. Subscribing the same endpoint again (a browser
  renewing its keys) updates the existing row and keeps its id.
  """
  @spec upsert(String.t(), PushSubscription.new_subscription()) ::
          {:ok, PushSubscription.t()} | {:error, DB.error()}
  def upsert(owner_id, new) do
    sql =
      "INSERT INTO push_subscriptions (owner_id, endpoint, p256dh, auth, user_agent)\n" <>
        "     VALUES ($1, $2, $3, $4, $5)\n" <>
        "     ON CONFLICT (owner_id, endpoint) DO UPDATE\n" <>
        "       SET p256dh = EXCLUDED.p256dh,\n" <>
        "           auth = EXCLUDED.auth,\n" <>
        "           user_agent = EXCLUDED.user_agent\n" <>
        "     RETURNING " <> @columns

    params = [DB.uuid_param(owner_id), new.endpoint, new.p256dh, new.auth, new.user_agent]
    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc "An owner's subscriptions, oldest first."
  @spec list_for_owner(String.t()) :: {:ok, [PushSubscription.t()]} | {:error, DB.error()}
  def list_for_owner(owner_id) do
    sql =
      "SELECT " <>
        @columns <> " FROM push_subscriptions WHERE owner_id = $1 " <> "ORDER BY created_at, id"

    DB.all(DB.query(sql, [DB.uuid_param(owner_id)]), &decode/1)
  end

  @spec delete(String.t(), String.t()) :: :ok | {:error, DB.error()}
  def delete(owner_id, id) do
    sql = "DELETE FROM push_subscriptions WHERE id = $1 AND owner_id = $2"
    DB.affected_some(DB.query(sql, [DB.uuid_param(id), DB.uuid_param(owner_id)]))
  end

  defp decode([id, owner_id, endpoint, p256dh, auth, user_agent, created_at]) do
    %{
      id: id,
      owner_id: owner_id,
      endpoint: endpoint,
      p256dh: p256dh,
      auth: auth,
      user_agent: user_agent,
      created_at: DB.timestamp(created_at)
    }
  end
end
