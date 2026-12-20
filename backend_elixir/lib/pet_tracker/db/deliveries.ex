defmodule PetTracker.DB.Deliveries do
  @moduledoc """
  The `alert_deliveries` outbox. Only enqueueing lives here for now: it runs
  inside the ingestion transaction. SQL identical to
  `backend/src/pet_tracker/db/deliveries.gleam`.
  """

  alias PetTracker.DB

  @doc """
  Enqueue one delivery of an alert per push subscription and active webhook
  of `owner_id`, in the caller's transaction. The alert id is the
  idempotency key. Returns how many deliveries were enqueued.
  """
  @spec enqueue_for_alert(String.t(), String.t(), pos_integer()) ::
          {:ok, non_neg_integer()} | {:error, DB.error()}
  def enqueue_for_alert(owner_id, alert_id, max_attempts) do
    sql = """
    INSERT INTO alert_deliveries
           (owner_id, alert_id, channel, target_id, idempotency_key, max_attempts)
         SELECT $1::uuid, $2::uuid, 'web_push', ps.id, $3::text, $4::int
         FROM push_subscriptions ps
         WHERE ps.owner_id = $1::uuid
         UNION ALL
         SELECT $1::uuid, $2::uuid, 'webhook', w.id, $3::text, $4::int
         FROM webhooks w
         WHERE w.owner_id = $1::uuid AND w.active
         ON CONFLICT (alert_id, channel, target_id) DO NOTHING\
    """

    params = [DB.uuid_param(owner_id), DB.uuid_param(alert_id), alert_id, max_attempts]

    with {:ok, %{num_rows: count}} <- DB.query(sql, params), do: {:ok, count}
  end
end
