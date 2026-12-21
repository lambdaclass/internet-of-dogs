defmodule InternetOfDogs.DB.Deliveries do
  @moduledoc """
  The `alert_deliveries` outbox (see `InternetOfDogs.Domain.Delivery`). SQL
  identical to the original Gleam backend's, plus the `mobile_push` channel
  (`mobile_push_tokens` targets).

  `enqueue_for_alert/3` runs inside the telemetry transaction that stores
  the alert. The delivery worker then repeatedly `claim_due/2`s a batch and
  `record_result/4`s each attempt.

  Claiming leases rows instead of holding locks during the HTTP requests: a
  single statement picks due rows with `FOR UPDATE SKIP LOCKED` and moves
  their `next_attempt_at` past the lease, so no other worker (in this or
  another API instance) claims them while they are in flight. If the worker
  dies mid-request, the lease runs out and the delivery is retried: delivery
  is at least once.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.Alerts
  alias InternetOfDogs.Domain.{Delivery, MobilePushToken}

  # The delivery columns `decode/1` reads, qualified with the alias `d`.
  @columns "d.id::text, d.owner_id::text, d.alert_id::text, d.channel,\n  d.target_id::text, d.idempotency_key, d.status, d.attempts, d.max_attempts,\n  d.next_attempt_at, d.last_status_code, d.last_error, d.created_at,\n  d.delivered_at, d.dead_lettered_at"

  # How many columns `@columns` has.
  @column_count 15

  @claim_sql "WITH due AS (\n         SELECT id FROM alert_deliveries\n         WHERE status = 'pending' AND next_attempt_at <= NOW()\n         ORDER BY next_attempt_at, created_at\n         LIMIT $1\n         FOR UPDATE SKIP LOCKED\n       ),\n       claimed AS (\n         UPDATE alert_deliveries AS leased\n         SET next_attempt_at = NOW() + ($2::int * INTERVAL '1 millisecond')\n         FROM due\n         WHERE leased.id = due.id\n         RETURNING leased.*\n       )\n       SELECT " <>
               @columns <>
               ", " <>
               Alerts.qualified_columns("a") <>
               ",\n              w.url, w.secret, w.active, ps.endpoint, ps.p256dh, ps.auth,\n              mpt.provider, mpt.platform, mpt.token\n       FROM claimed d\n       JOIN alerts a ON a.id = d.alert_id\n       LEFT JOIN webhooks w\n         ON d.channel = 'webhook' AND w.id = d.target_id AND w.owner_id = d.owner_id\n       LEFT JOIN push_subscriptions ps\n         ON d.channel = 'web_push' AND ps.id = d.target_id AND ps.owner_id = d.owner_id\n       LEFT JOIN mobile_push_tokens mpt\n         ON d.channel = 'mobile_push' AND mpt.id = d.target_id AND mpt.owner_id = d.owner_id\n       ORDER BY d.created_at, d.id"

  @dead_letter_sql "UPDATE alert_deliveries\n     SET status = 'dead_letter', dead_lettered_at = NOW(), last_error = $2\n     WHERE id = $1 AND status = 'pending'"

  @record_sql "UPDATE alert_deliveries SET\n           status = $2::text,\n           attempts = $3,\n           next_attempt_at = CASE WHEN $2::text = 'pending'\n                                  THEN NOW() + ($4::int * INTERVAL '1 millisecond')\n                                  ELSE next_attempt_at END,\n           last_status_code = $5,\n           last_error = $6,\n           delivered_at = CASE WHEN $2::text = 'delivered' THEN NOW()\n                               ELSE delivered_at END,\n           dead_lettered_at = CASE WHEN $2::text = 'dead_letter' THEN NOW()\n                                   ELSE dead_lettered_at END\n         WHERE id = $1 AND status = 'pending'"

  @list_sql "SELECT " <>
              @columns <>
              "\n     FROM alert_deliveries d\n     WHERE d.owner_id = $1\n       AND ($2::uuid IS NULL OR d.alert_id = $2::uuid)\n       AND ($3::text IS NULL OR d.status = $3::text)\n     ORDER BY d.created_at DESC, d.channel, d.id\n     LIMIT $4"

  @typedoc """
  The outcome of `claim_due/2`: leased deliveries to attempt now, oldest
  first, and how many claimed deliveries were dead lettered instead because
  their webhook, push subscription or mobile push token was deleted, or
  their webhook deactivated, since they were enqueued.
  """
  @type claim :: %{ready: [Delivery.claimed()], dead_lettered: non_neg_integer()}

  @doc """
  Enqueue one delivery of an alert per push subscription, active webhook and
  mobile push token of `owner_id`, in the caller's transaction. The alert id
  is the idempotency key. Returns how many deliveries were enqueued.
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
         UNION ALL
         SELECT $1::uuid, $2::uuid, 'mobile_push', mpt.id, $3::text, $4::int
         FROM mobile_push_tokens mpt
         WHERE mpt.owner_id = $1::uuid
         ON CONFLICT (alert_id, channel, target_id) DO NOTHING\
    """

    params = [DB.uuid_param(owner_id), DB.uuid_param(alert_id), alert_id, max_attempts]

    with {:ok, %{num_rows: count}} <- DB.query(sql, params), do: {:ok, count}
  end

  @doc """
  Lease up to `limit` due pending deliveries for `lease_ms` milliseconds,
  with their alert and target. Claimed deliveries whose target is gone are
  dead lettered right away (see `t:claim/0`).
  """
  @spec claim_due(pos_integer(), pos_integer()) :: {:ok, claim()} | {:error, DB.error()}
  def claim_due(limit, lease_ms) do
    with {:ok, rows} <- DB.all(DB.query(@claim_sql, [limit, lease_ms]), &decode_claimed/1) do
      {ready, gone} =
        Enum.reduce(rows, {[], []}, fn
          {delivery, alert, {:ok, target}}, {ready, gone} ->
            {[%{delivery: delivery, alert: alert, target: target} | ready], gone}

          {delivery, _alert, {:error, reason}}, {ready, gone} ->
            {ready, [{delivery.id, reason} | gone]}
        end)

      gone = Enum.reverse(gone)

      with :ok <- dead_letter_all(gone) do
        {:ok, %{ready: Enum.reverse(ready), dead_lettered: length(gone)}}
      end
    end
  end

  defp dead_letter_all([]), do: :ok

  defp dead_letter_all([{id, reason} | rest]) do
    case DB.query(@dead_letter_sql, [DB.uuid_param(id), reason]) do
      {:ok, _} -> dead_letter_all(rest)
      {:error, _} = error -> error
    end
  end

  @doc """
  Store the outcome of an attempt: `attempts` counts it. A retry becomes due
  `delay_ms` from now; a dead letter caused by a push service reporting the
  subscription or mobile push token gone also deletes it. Only pending
  deliveries change, so a late result never reopens a final one.
  """
  @spec record_result(Delivery.t(), pos_integer(), Delivery.decision(), Delivery.outcome()) ::
          :ok | {:error, DB.error()}
  def record_result(attempted, attempts, decision, outcome) do
    {status, delay_ms, remove_subscription} =
      case decision do
        :mark_delivered -> {:delivered, 0, false}
        {:schedule_retry, delay_ms} -> {:pending, delay_ms, false}
        {:mark_dead_letter, remove_subscription} -> {:dead_letter, 0, remove_subscription}
      end

    {status_code, error} = Delivery.outcome_details(outcome)

    params = [
      DB.uuid_param(attempted.id),
      Delivery.status_to_string(status),
      attempts,
      delay_ms,
      status_code,
      error
    ]

    result =
      DB.transaction(fn ->
        with {:ok, _} <- DB.query(@record_sql, params) do
          case remove_target_sql(remove_subscription, attempted.channel) do
            nil ->
              {:ok, nil}

            sql ->
              with {:ok, _} <-
                     DB.query(sql, [
                       DB.uuid_param(attempted.target_id),
                       DB.uuid_param(attempted.owner_id)
                     ]),
                   do: {:ok, nil}
          end
        end
      end)

    with {:ok, _} <- result, do: :ok
  end

  # The statement that deletes a target its push service reported gone.
  defp remove_target_sql(true, :web_push),
    do: "DELETE FROM push_subscriptions WHERE id = $1 AND owner_id = $2"

  defp remove_target_sql(true, :mobile_push),
    do: "DELETE FROM mobile_push_tokens WHERE id = $1 AND owner_id = $2"

  defp remove_target_sql(_remove, _channel), do: nil

  @doc """
  An owner's deliveries, newest first, optionally only for one alert or in
  one status.
  """
  @spec list_for_owner(String.t(), Delivery.list_query()) ::
          {:ok, [Delivery.t()]} | {:error, DB.error()}
  def list_for_owner(owner_id, query) do
    status = if query.status == nil, do: nil, else: Delivery.status_to_string(query.status)

    params = [DB.uuid_param(owner_id), DB.uuid_param(query.alert_id), status, query.limit]
    DB.all(DB.query(@list_sql, params), &decode/1)
  end

  # Decoders ---------------------------------------------------------------------

  @doc """
  Decode the fifteen delivery columns of a row, in table order (`id`,
  `owner_id`, `alert_id`, `channel`, `target_id`, `idempotency_key`,
  `status`, `attempts`, `max_attempts`, `next_attempt_at`,
  `last_status_code`, `last_error`, `created_at`, `delivered_at`,
  `dead_lettered_at`; ids as text), for queries that read deliveries
  elsewhere, such as the platform admin API.
  """
  @spec decode_row(list()) :: Delivery.t()
  def decode_row(row), do: decode(row)

  defp decode([
         id,
         owner_id,
         alert_id,
         channel,
         target_id,
         idempotency_key,
         status,
         attempts,
         max_attempts,
         next_attempt_at,
         last_status_code,
         last_error,
         created_at,
         delivered_at,
         dead_lettered_at
       ]) do
    {:ok, channel} = Delivery.channel_from_string(channel)
    {:ok, status} = Delivery.status_from_string(status)

    %{
      id: id,
      owner_id: owner_id,
      alert_id: alert_id,
      channel: channel,
      target_id: target_id,
      idempotency_key: idempotency_key,
      status: status,
      attempts: attempts,
      max_attempts: max_attempts,
      next_attempt_at: DB.timestamp(next_attempt_at),
      last_status_code: last_status_code,
      last_error: last_error,
      created_at: DB.timestamp(created_at),
      delivered_at: DB.timestamp(delivered_at),
      dead_lettered_at: DB.timestamp(dead_lettered_at)
    }
  end

  # A claimed delivery, its alert, and its target or why it has none.
  defp decode_claimed(row) do
    {delivery_columns, rest} = Enum.split(row, @column_count)

    {alert_columns, [url, secret, active, endpoint, p256dh, auth, provider, platform, token]} =
      Enum.split(rest, 10)

    delivery = decode(delivery_columns)

    target =
      case delivery.channel do
        :webhook -> webhook_target(url, secret, active)
        :web_push -> push_target(endpoint, p256dh, auth)
        :mobile_push -> mobile_push_target(provider, platform, token)
      end

    {delivery, Alerts.decode_row(alert_columns), target}
  end

  defp webhook_target(url, secret, true) when is_binary(url) and is_binary(secret),
    do: {:ok, {:webhook, url, secret}}

  defp webhook_target(url, secret, _active) when is_binary(url) and is_binary(secret),
    do: {:error, "the webhook was deactivated"}

  defp webhook_target(_url, _secret, _active), do: {:error, "the webhook was deleted"}

  defp push_target(endpoint, p256dh, auth)
       when is_binary(endpoint) and is_binary(p256dh) and is_binary(auth),
       do: {:ok, {:push, endpoint, p256dh, auth}}

  defp push_target(_endpoint, _p256dh, _auth), do: {:error, "the push subscription was deleted"}

  defp mobile_push_target(provider, platform, token)
       when is_binary(provider) and is_binary(platform) and is_binary(token) do
    with {:ok, provider} <- MobilePushToken.provider_from_string(provider),
         {:ok, platform} <- MobilePushToken.platform_from_string(platform) do
      {:ok, {:mobile_push, provider, platform, token}}
    else
      :error -> {:error, "the mobile push token has an unknown provider or platform"}
    end
  end

  defp mobile_push_target(_provider, _platform, _token),
    do: {:error, "the mobile push token was deleted"}
end
