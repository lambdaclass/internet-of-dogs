defmodule InternetOfDogs.DeliveryWorker do
  @moduledoc """
  The supervised process that sends alert deliveries (Web Push, webhooks and
  native mobile push through Expo) from the `alert_deliveries` outbox, ported
  from the original Gleam backend's delivery actor.

  It runs a batch right after it starts (deliveries left pending by a
  restart go out without waiting for a new alert), whenever a telemetry
  handler reports new alerts (`notify/0`), and every `DELIVERY_POLL_MS`
  (retries that came due). A batch leases up to `batch_size` due deliveries
  (`InternetOfDogs.DB.Deliveries.claim_due/2`), attempts them concurrently, one
  process each, and records every outcome: delivered, a retry with
  exponential backoff, or a dead letter. Batches run one at a time; a
  notification during a batch starts another one right after it, and so
  does a full batch (it may have left more due deliveries behind).

  Batches and attempts run in their own monitored, unlinked processes with
  every crash rescued and logged, so a bad row can never crash-loop the
  worker; a batch process that dies anyway (killed) only ends that batch.
  Attempts still running when a batch gives up waiting
  (`batch_timeout_ms`) record their own results; their leases keep them
  from being claimed again meanwhile.

  Requests go through an injected sender (`t:InternetOfDogs.HttpClient.sender/0`),
  and the outbox through an injected store module, so tests drive
  `attempt/4` (the same request building, signing, encryption and
  classification the worker uses) and the worker itself without sockets or a
  database.
  """

  use GenServer

  require Logger

  alias InternetOfDogs.{Config, HttpClient}
  alias InternetOfDogs.DB.Deliveries

  alias InternetOfDogs.Domain.{
    Alert,
    Delivery,
    MobilePushToken,
    PushSubscription,
    Time,
    Vapid,
    WebPush,
    Webhook
  }

  # The Expo Push API refuses messages of more than 4096 bytes
  # (`MessageTooBig`), the APNs limit.
  @expo_max_message_bytes 4096

  @typedoc """
  - `vapid`: the key pair push messages are signed with; `nil` disables Web
    Push (push deliveries are dead lettered).
  - `allow_insecure_urls`: whether `http://` targets are still accepted
    when sending.
  - `batch_size`: deliveries leased per batch.
  - `lease_ms`: how long a claimed delivery stays leased; longer than a
    request can take, so a delivery in flight is never claimed twice.
  - `batch_timeout_ms`: how long a batch waits for its next attempt to
    finish before letting the next batch start.
  - `push_ttl_s`: the Web Push `TTL`, how long a push service keeps a
    message for an offline browser.
  - `expo_push_url`: where mobile push messages are posted (`EXPO_PUSH_URL`).
  - `expo_access_token`: sent as a Bearer token to the Expo Push API, or
    `nil` (`EXPO_ACCESS_TOKEN`).
  """
  @type settings :: %{
          vapid: Vapid.keypair() | nil,
          vapid_subject: String.t(),
          retry_base_ms: pos_integer(),
          poll_ms: pos_integer(),
          allow_insecure_urls: boolean(),
          batch_size: pos_integer(),
          lease_ms: pos_integer(),
          batch_timeout_ms: pos_integer(),
          push_ttl_s: pos_integer(),
          expo_push_url: String.t(),
          expo_access_token: String.t() | nil
        }

  @doc "Worker settings from the runtime configuration and the resolved VAPID key pair."
  @spec settings(Config.t(), Vapid.keypair() | nil) :: settings()
  def settings(%Config{} = config, vapid) do
    %{
      vapid: vapid,
      vapid_subject: config.vapid_subject,
      retry_base_ms: config.delivery_retry_base_ms,
      poll_ms: config.delivery_poll_ms,
      allow_insecure_urls: config.allow_insecure_delivery_urls,
      batch_size: 16,
      lease_ms: 60_000,
      batch_timeout_ms: HttpClient.default_timeout_ms() + 10_000,
      push_ttl_s: 86_400,
      expo_push_url: config.expo_push_url,
      expo_access_token: config.expo_access_token
    }
  end

  # Lifecycle ------------------------------------------------------------------

  @doc """
  Start the worker. Options: `settings` (required), `sender` (default
  `InternetOfDogs.HttpClient.sender/0`), `store` (a module with `claim_due/2`
  and `record_result/4`, default `InternetOfDogs.DB.Deliveries`) and `name`
  (default `InternetOfDogs.DeliveryWorker`).
  """
  def start_link(opts) do
    {name, opts} = Keyword.pop(opts, :name, __MODULE__)
    GenServer.start_link(__MODULE__, opts, name: name)
  end

  @doc """
  Wake the worker up because deliveries were enqueued. Never fails: if the
  worker is not running (restarting, or the test environment), its periodic
  poll picks them up.
  """
  @spec notify(GenServer.server()) :: :ok
  def notify(server \\ __MODULE__), do: GenServer.cast(server, :notify)

  @impl true
  def init(opts) do
    state = %{
      settings: Keyword.fetch!(opts, :settings),
      sender: Keyword.get_lazy(opts, :sender, &HttpClient.sender/0),
      store: Keyword.get(opts, :store, Deliveries),
      # The running batch, `{pid, monitor}`, or `nil`.
      batch: nil,
      # Something was enqueued while the batch ran: run another one.
      again: false
    }

    send(self(), :tick)
    {:ok, state}
  end

  @impl true
  def handle_cast(:notify, state), do: {:noreply, run_or_queue(state)}

  @impl true
  def handle_info(:tick, state) do
    Process.send_after(self(), :tick, state.settings.poll_ms)
    {:noreply, run_or_queue(state)}
  end

  def handle_info({:batch_done, pid, claimed}, %{batch: {pid, monitor}} = state) do
    Process.demonitor(monitor, [:flush])
    {:noreply, batch_finished(state, claimed)}
  end

  def handle_info({:DOWN, monitor, :process, _pid, reason}, %{batch: {_, monitor}} = state) do
    Logger.error("Alert delivery batch exited: " <> inspect(reason))
    {:noreply, batch_finished(state, 0)}
  end

  def handle_info(_message, state), do: {:noreply, state}

  defp batch_finished(state, claimed) do
    state = %{state | batch: nil}

    # A full batch may have left more due deliveries behind.
    if state.again or claimed >= state.settings.batch_size,
      do: start_batch(state),
      else: state
  end

  defp run_or_queue(%{batch: nil} = state), do: start_batch(state)
  defp run_or_queue(state), do: %{state | again: true}

  # Run one batch in its own process, which reports back with `:batch_done`.
  defp start_batch(state) do
    worker = self()
    %{settings: settings, sender: sender, store: store} = state

    batch =
      spawn_monitor(fn ->
        claimed =
          try do
            run_batch(settings, sender, store)
          catch
            kind, reason ->
              Logger.error(
                "Alert delivery batch crashed: " <> Exception.format(kind, reason, __STACKTRACE__)
              )

              0
          end

        send(worker, {:batch_done, self(), claimed})
      end)

    %{state | batch: batch, again: false}
  end

  # Batches --------------------------------------------------------------------

  @doc """
  Claim due deliveries and attempt them concurrently. Returns how many were
  claimed (including ones dead lettered because their target is gone).
  """
  @spec run_batch(settings(), HttpClient.sender(), module()) :: non_neg_integer()
  def run_batch(settings, sender, store \\ Deliveries) do
    case store.claim_due(settings.batch_size, settings.lease_ms) do
      {:error, error} ->
        Logger.warning("Could not claim alert deliveries: " <> inspect(error))
        0

      {:ok, %{ready: ready, dead_lettered: dead_lettered}} ->
        if dead_lettered > 0 do
          Logger.warning("Dead lettered #{dead_lettered} alert deliveries whose target is gone")
        end

        batch = self()
        tag = make_ref()

        Enum.each(ready, fn claimed ->
          spawn(fn ->
            try do
              deliver(settings, sender, store, claimed)
            catch
              kind, reason ->
                Logger.error(
                  "Alert delivery #{claimed.delivery.id} crashed: " <>
                    Exception.format(kind, reason, __STACKTRACE__)
                )
            end

            send(batch, {tag, :attempted})
          end)
        end)

        await_all(tag, length(ready), settings.batch_timeout_ms)
        length(ready) + dead_lettered
    end
  end

  defp await_all(_tag, 0, _timeout_ms), do: :ok

  defp await_all(tag, remaining, timeout_ms) do
    receive do
      {^tag, :attempted} -> await_all(tag, remaining - 1, timeout_ms)
    after
      # Still running attempts record their own results; their leases keep
      # them from being claimed again meanwhile.
      timeout_ms -> :ok
    end
  end

  # Attempt one claimed delivery and store the outcome.
  defp deliver(settings, sender, store, claimed) do
    outcome = attempt(claimed, settings, sender, Time.to_unix_seconds(Time.now()))
    attempts = claimed.delivery.attempts + 1

    decision =
      Delivery.decide_next_state(
        attempts,
        claimed.delivery.max_attempts,
        outcome,
        settings.retry_base_ms
      )

    case store.record_result(claimed.delivery, attempts, decision, outcome) do
      :ok ->
        log_attempt(claimed, attempts, outcome, decision)

      {:error, error} ->
        Logger.error("Could not record alert delivery #{claimed.delivery.id}: " <> inspect(error))
    end
  end

  defp log_attempt(claimed, attempts, outcome, decision) do
    subject =
      Delivery.channel_to_string(claimed.delivery.channel) <>
        " delivery of alert " <>
        claimed.alert.id <>
        " (attempt #{attempts}/#{claimed.delivery.max_attempts})"

    error =
      case outcome do
        {:succeeded, _} -> ""
        {:retry, _, error, _} -> ": " <> error
        {:permanent_dead_letter, _, error, _} -> ": " <> error
      end

    case decision do
      :mark_delivered ->
        Logger.info("Delivered " <> subject)

      {:schedule_retry, delay_ms} ->
        Logger.warning("Retrying #{subject} in #{delay_ms} ms#{error}")

      {:mark_dead_letter, _} ->
        Logger.warning("Dead lettered " <> subject <> error)
    end
  end

  # Attempts -------------------------------------------------------------------

  @doc """
  Make one attempt: build the request, send it, and classify the result.
  `now_unix_s` stamps webhook signatures and VAPID JWTs.
  """
  @spec attempt(Delivery.claimed(), settings(), HttpClient.sender(), integer()) ::
          Delivery.outcome()
  def attempt(claimed, settings, sender, now_unix_s) do
    case build_request(claimed, settings, now_unix_s) do
      {:error, outcome} ->
        outcome

      {:ok, request} ->
        case sender.(request) do
          {:ok, response} ->
            retry_after =
              case HttpClient.header(response, "retry-after") do
                {:ok, value} -> value
                :error -> nil
              end

            claimed.delivery.channel
            |> Delivery.classify_response(response.status, retry_after)
            |> classify_body(claimed.delivery.channel, response)

          {:error, error} ->
            Delivery.transport_failure(error)
        end
    end
  end

  # The Expo Push API answers `200` even when it refuses the message: the
  # push ticket in the body tells.
  defp classify_body({:succeeded, status}, :mobile_push, response),
    do: Delivery.classify_expo_response(status, response.body)

  defp classify_body(outcome, _channel, _response), do: outcome

  @doc """
  The HTTP request of an attempt, or the permanent failure that prevents it
  (a target URL the current policy refuses, a corrupt subscription key or
  mobile push token, Web Push without VAPID keys).
  """
  @spec build_request(Delivery.claimed(), settings(), integer()) ::
          {:ok, HttpClient.request()} | {:error, Delivery.outcome()}
  def build_request(%{alert: alert, target: {:webhook, url, secret}}, settings, now_unix_s) do
    with {:ok, url} <- permanent(Webhook.validate_url(url, settings.allow_insecure_urls)) do
      body = Webhook.payload(alert)

      {:ok,
       %{
         url: url,
         headers: Webhook.request_headers(secret, alert.id, now_unix_s, body),
         content_type: "application/json",
         body: body
       }}
    end
  end

  def build_request(
        %{alert: alert, target: {:push, endpoint, p256dh, auth}},
        settings,
        now_unix_s
      ) do
    with {:ok, keypair} <- vapid_keypair(settings.vapid),
         {:ok, endpoint} <-
           permanent(
             Webhook.validate_url_field(endpoint, "endpoint", settings.allow_insecure_urls)
           ),
         {:ok, subscriber_public} <- permanent(PushSubscription.validate_p256dh(p256dh)),
         {:ok, subscriber_auth} <- permanent(PushSubscription.validate_auth(auth)),
         {:ok, body} <-
           permanent(WebPush.encrypt(push_payload(alert), subscriber_public, subscriber_auth)),
         {:ok, authorization} <-
           permanent(
             Vapid.authorization_header(keypair, settings.vapid_subject, endpoint, now_unix_s)
           ) do
      {:ok,
       %{
         url: endpoint,
         headers: [
           {"authorization", authorization},
           {"content-encoding", "aes128gcm"},
           {"ttl", Integer.to_string(settings.push_ttl_s)},
           {"urgency", "high"},
           {"topic", WebPush.push_topic(alert.id)},
           {Webhook.delivery_id_header(), alert.id}
         ],
         content_type: "application/octet-stream",
         body: body
       }}
    end
  end

  def build_request(
        %{alert: alert, target: {:mobile_push, :expo, _platform, token}},
        settings,
        _now_unix_s
      ) do
    with {:ok, url} <-
           permanent(
             Webhook.validate_url_field(
               settings.expo_push_url,
               "EXPO_PUSH_URL",
               settings.allow_insecure_urls
             )
           ),
         {:ok, token} <- permanent(MobilePushToken.validate_token(token, :expo)) do
      authorization =
        case settings.expo_access_token do
          nil -> []
          access_token -> [{"authorization", "Bearer " <> access_token}]
        end

      {:ok,
       %{
         url: url,
         headers:
           [{"accept", "application/json"}] ++
             authorization ++ [{Webhook.delivery_id_header(), alert.id}],
         content_type: "application/json",
         body: expo_message(alert, token)
       }}
    end
  end

  defp vapid_keypair(nil),
    do: {:error, permanent_outcome("Web Push is not configured (no VAPID keys)")}

  defp vapid_keypair(keypair), do: {:ok, keypair}

  @doc """
  The plaintext of an alert's push message: the webhook payload, with the
  alert message shortened if needed so it fits the 3993-byte limit of an
  encrypted push message. The message is the only unbounded field (it
  embeds device and zone names).
  """
  @spec push_payload(Alert.t()) :: String.t()
  def push_payload(alert) do
    payload = Webhook.payload(alert)

    if byte_size(payload) <= WebPush.max_payload_size() do
      payload
    else
      Webhook.payload(%{alert | message: slice(alert.message, 400) <> "…"})
    end
  end

  @doc """
  The JSON body of an alert's Expo push message to `token`: a title for the
  alert type, the alert message as the body, the alert's ids in `data` for
  the app, the default sound, high priority, and the Android notification
  channel (`geofence_alerts` or `battery_alerts`, which the app must
  create). Expo refuses messages of more than 4096 bytes, so a longer
  message has its body shortened (whole grapheme clusters, then `…`).
  """
  @spec expo_message(Alert.t(), String.t()) :: String.t()
  def expo_message(alert, token) do
    message = Jason.encode!(expo_fields(alert, token, alert.message))

    if byte_size(message) <= @expo_max_message_bytes do
      message
    else
      without_body = byte_size(Jason.encode!(expo_fields(alert, token, "")))
      budget = @expo_max_message_bytes - without_body - byte_size("…")
      Jason.encode!(expo_fields(alert, token, json_prefix(alert.message, budget) <> "…"))
    end
  end

  defp expo_fields(alert, token, body) do
    Jason.OrderedObject.new([
      {"to", token},
      {"title", expo_title(alert.alert_type)},
      {"body", body},
      {"data",
       Jason.OrderedObject.new([
         {"alert_id", alert.id},
         {"device_id", alert.device_id},
         {"safe_zone_id", alert.safe_zone_id},
         {"alert_type", Alert.type_to_string(alert.alert_type)},
         {"recorded_at", Time.to_rfc3339(alert.recorded_at)}
       ])},
      {"sound", "default"},
      {"priority", "high"},
      {"channelId", expo_channel_id(alert.alert_type)}
    ])
  end

  defp expo_title(:exited_safe_zone), do: "Left safe zone"
  defp expo_title(:entered_safe_zone), do: "Entered safe zone"
  defp expo_title(:low_battery), do: "Low battery"
  defp expo_title(:critical_battery), do: "Critical battery"

  defp expo_channel_id(type) when type in [:exited_safe_zone, :entered_safe_zone],
    do: "geofence_alerts"

  defp expo_channel_id(type) when type in [:low_battery, :critical_battery],
    do: "battery_alerts"

  # The longest prefix of `string`, in whole grapheme clusters, whose JSON
  # encoding (escapes included, quotes excluded) fits in `budget` bytes.
  defp json_prefix(string, budget), do: json_prefix(string, budget, [])

  defp json_prefix(string, budget, acc) do
    case String.next_grapheme(string) do
      {grapheme, rest} ->
        size = byte_size(Jason.encode!(grapheme)) - 2

        if size <= budget,
          do: json_prefix(rest, budget - size, [acc | grapheme]),
          else: IO.iodata_to_binary(acc)

      nil ->
        IO.iodata_to_binary(acc)
    end
  end

  # `string.slice(message, 0, length)`: grapheme clusters, via `string:slice/3`.
  defp slice(string, length) do
    case :string.slice(string, 0, length) do
      binary when is_binary(binary) -> binary
      chardata -> :unicode.characters_to_binary(chardata)
    end
  end

  defp permanent({:ok, value}), do: {:ok, value}
  defp permanent({:error, error}), do: {:error, permanent_outcome(error)}

  defp permanent_outcome(error), do: {:permanent_dead_letter, nil, error, false}
end
