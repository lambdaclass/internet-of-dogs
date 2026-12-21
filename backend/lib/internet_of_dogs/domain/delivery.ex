defmodule InternetOfDogs.Domain.Delivery do
  @moduledoc """
  Alert deliveries: the transactional outbox behind Web Push, webhooks and
  native mobile push (Expo). Ported from the original Gleam backend; mobile
  push is new.

  When telemetry ingestion stores an alert, the same transaction inserts one
  `pending` delivery per push subscription, per active webhook and per mobile
  push token of the device's owner. The delivery worker (`InternetOfDogs.DeliveryWorker`) then
  sends each one at least once, retrying with exponential backoff, until it
  is `delivered` or, after a permanent failure or too many attempts,
  `dead_letter`.

  The alert id is the idempotency key: every attempt of every channel
  carries it, so receivers can process each alert exactly once.
  """

  alias InternetOfDogs.Domain.{Alert, Time, Uuid, Validation}

  @max_backoff_ms 300_000
  @default_list_limit 50
  @max_list_limit 200

  @type channel :: :web_push | :webhook | :mobile_push
  @type status :: :pending | :delivered | :dead_letter

  @typedoc """
  A delivery row. `target_id` is the push subscription, webhook or mobile
  push token it goes to; `next_attempt_at` is when a pending delivery is due (or, while
  claimed, when its lease ends).
  """
  @type t :: %{
          id: Uuid.t(),
          owner_id: Uuid.t(),
          alert_id: Uuid.t(),
          channel: channel(),
          target_id: Uuid.t(),
          idempotency_key: String.t(),
          status: status(),
          attempts: non_neg_integer(),
          max_attempts: pos_integer(),
          next_attempt_at: Time.t(),
          last_status_code: integer() | nil,
          last_error: String.t() | nil,
          created_at: Time.t(),
          delivered_at: Time.t() | nil,
          dead_lettered_at: Time.t() | nil
        }

  @typedoc "Where a claimed delivery goes, with what sending it needs."
  @type target ::
          {:webhook, url :: String.t(), secret :: String.t()}
          | {:push, endpoint :: String.t(), p256dh :: String.t(), auth :: String.t()}
          | {:mobile_push, provider :: :expo, platform :: :ios | :android, token :: String.t()}

  @typedoc "A delivery claimed by the worker, with its alert and target."
  @type claimed :: %{delivery: t(), alert: Alert.t(), target: target()}

  @typedoc """
  What one attempt achieved: the receiver accepted the message (2xx); a
  transient failure to retry later unless attempts are exhausted; or a
  failure that retrying cannot fix (`remove_subscription` is set when a push
  service reports the subscription or mobile push token gone: Web Push or
  mobile push 404 or 410, or an Expo `DeviceNotRegistered` ticket).
  """
  @type outcome ::
          {:succeeded, status_code :: integer()}
          | {:retry, status_code :: integer() | nil, error :: String.t(),
             retry_after_s :: non_neg_integer() | nil}
          | {:permanent_dead_letter, status_code :: integer() | nil, error :: String.t(),
             remove_subscription :: boolean()}

  @typedoc "What to store after an attempt."
  @type decision ::
          :mark_delivered
          | {:schedule_retry, delay_ms :: non_neg_integer()}
          | {:mark_dead_letter, remove_subscription :: boolean()}

  @typedoc "Filters for `GET /api/v1/deliveries`."
  @type list_query :: %{alert_id: Uuid.t() | nil, status: status() | nil, limit: 1..200}

  @doc "Longest wait between two attempts: 5 minutes."
  def max_backoff_ms, do: @max_backoff_ms

  def default_list_limit, do: @default_list_limit
  def max_list_limit, do: @max_list_limit

  @spec channel_to_string(channel()) :: String.t()
  def channel_to_string(:web_push), do: "web_push"
  def channel_to_string(:webhook), do: "webhook"
  def channel_to_string(:mobile_push), do: "mobile_push"

  @spec channel_from_string(String.t()) :: {:ok, channel()} | :error
  def channel_from_string("web_push"), do: {:ok, :web_push}
  def channel_from_string("webhook"), do: {:ok, :webhook}
  def channel_from_string("mobile_push"), do: {:ok, :mobile_push}
  def channel_from_string(_), do: :error

  @spec status_to_string(status()) :: String.t()
  def status_to_string(:pending), do: "pending"
  def status_to_string(:delivered), do: "delivered"
  def status_to_string(:dead_letter), do: "dead_letter"

  @spec status_from_string(String.t()) :: {:ok, status()} | :error
  def status_from_string("pending"), do: {:ok, :pending}
  def status_from_string("delivered"), do: {:ok, :delivered}
  def status_from_string("dead_letter"), do: {:ok, :dead_letter}
  def status_from_string(_), do: :error

  # Attempts ---------------------------------------------------------------------

  @doc """
  Classify a receiver's HTTP status.

  - 2xx: delivered. (The Expo Push API reports per-message failures in a
    `200` body: mobile push classifies it again with
    `classify_expo_response/2`.)
  - Web Push 404 / 410: the subscription expired or was revoked; dead letter
    and delete the subscription.
  - Mobile push 404 / 410: likewise; dead letter and delete the token.
  - 408, 425, 429 and 5xx: transient; retry, honouring `Retry-After`.
  - Any other status (other 4xx, and 3xx because redirects are never
    followed): permanent; dead letter.
  """
  @spec classify_response(channel(), integer(), String.t() | nil) :: outcome()
  def classify_response(channel, status_code, retry_after_header) do
    error = "HTTP " <> Integer.to_string(status_code)

    cond do
      status_code >= 200 and status_code <= 299 ->
        {:succeeded, status_code}

      channel == :web_push and status_code in [404, 410] ->
        {:permanent_dead_letter, status_code,
         error <> ": the push subscription has expired or was revoked", true}

      channel == :mobile_push and status_code in [404, 410] ->
        {:permanent_dead_letter, status_code,
         error <> ": the mobile push token is no longer registered", true}

      status_code in [408, 425, 429] or (status_code >= 500 and status_code <= 599) ->
        {:retry, status_code, error, retry_after(retry_after_header)}

      status_code >= 300 and status_code <= 399 ->
        {:permanent_dead_letter, status_code, error <> ": redirects are not followed", false}

      status_code >= 400 and status_code <= 499 ->
        {:permanent_dead_letter, status_code, error, false}

      true ->
        {:retry, status_code, error, nil}
    end
  end

  defp retry_after(nil), do: nil
  defp retry_after(header), do: parse_retry_after(header)

  @doc """
  Classify the body of a `2xx` answer of the Expo Push API to one message:
  `{"data": <push ticket>}` (a one-ticket list is accepted too). A ticket is
  `{"status": "ok", "id": ...}` or `{"status": "error", "message": ...,
  "details": {"error": <code>}}`.

  - `ok`: delivered (Expo accepted it for APNs or FCM).
  - `DeviceNotRegistered`: the app was uninstalled or the token expired;
    dead letter and delete the token.
  - `MessageRateExceeded`: the device gets too many messages; retry.
  - Any other error (`MessageTooBig`, `InvalidCredentials`,
    `MismatchSenderId`, none given, ...): dead letter.
  - Anything else (not JSON, no ticket): retry. Expo may have accepted the
    message, but delivery is at least once.

  The error stored on the delivery names the Expo error code only: Expo's
  `message` repeats the token, and deliveries are listed to platform admins.
  """
  @spec classify_expo_response(integer(), binary()) :: outcome()
  def classify_expo_response(status_code, body) do
    case expo_ticket(body) do
      {:ok, %{"status" => "ok"}} ->
        {:succeeded, status_code}

      {:ok, %{"status" => "error"} = ticket} ->
        case expo_error_code(ticket) do
          "DeviceNotRegistered" = code ->
            {:permanent_dead_letter, status_code,
             expo_error(code) <> " (the mobile push token is no longer registered)", true}

          "MessageRateExceeded" = code ->
            {:retry, status_code, expo_error(code), nil}

          code ->
            {:permanent_dead_letter, status_code, expo_error(code), false}
        end

      _ ->
        {:retry, status_code, "Expo push: unexpected response (no push ticket)", nil}
    end
  end

  defp expo_ticket(body) do
    case Jason.decode(body) do
      {:ok, %{"data" => %{"status" => _} = ticket}} -> {:ok, ticket}
      {:ok, %{"data" => [%{"status" => _} = ticket]}} -> {:ok, ticket}
      _ -> :error
    end
  end

  defp expo_error_code(%{"details" => %{"error" => code}}) when is_binary(code) and code != "",
    do: code

  defp expo_error_code(_ticket), do: nil

  defp expo_error(nil), do: "Expo push error"
  defp expo_error(code), do: "Expo push error: " <> expo_error_label(code)

  # Expo's codes are short identifiers; anything else is cut down so a
  # receiver cannot fill `last_error`.
  defp expo_error_label(code) do
    if Regex.match?(~r/\A[A-Za-z0-9_]{1,64}\z/, code), do: code, else: "(unrecognised code)"
  end

  @doc "A failure before any response arrived (DNS, connection, TLS, timeout)."
  @spec transport_failure(String.t()) :: outcome()
  def transport_failure(error), do: {:retry, nil, error, nil}

  @doc """
  The delta-seconds form of `Retry-After`. The HTTP-date form is not
  supported and falls back to the normal backoff.
  """
  @spec parse_retry_after(String.t()) :: non_neg_integer() | nil
  def parse_retry_after(header) do
    case Validation.parse_int(Validation.trim(header)) do
      {:ok, seconds} when seconds >= 0 -> seconds
      _ -> nil
    end
  end

  @doc """
  How long to wait before the next attempt, after `attempts` attempts:
  `base_ms * 2^(attempts - 1)`, but at least `Retry-After` when the receiver
  sent one, and never more than `max_backoff_ms/0`.
  """
  @spec next_backoff_ms(pos_integer(), integer(), non_neg_integer() | nil) :: non_neg_integer()
  def next_backoff_ms(base_ms, attempts, retry_after_s) do
    exponent = max(attempts, 1) - 1
    # Past 2^30 the cap applies anyway; this keeps the integer small.
    exponential = base_ms * Bitwise.bsl(1, min(exponent, 30))
    requested = if retry_after_s == nil, do: 0, else: retry_after_s * 1000
    min(max(exponential, requested), @max_backoff_ms)
  end

  @doc """
  What to do after an attempt. `attempts` counts every attempt made so far,
  including the one that produced `outcome`.
  """
  @spec decide_next_state(integer(), integer(), outcome(), pos_integer()) :: decision()
  def decide_next_state(_attempts, _max_attempts, {:succeeded, _}, _base_ms), do: :mark_delivered

  def decide_next_state(_attempts, _max_attempts, {:permanent_dead_letter, _, _, remove}, _base),
    do: {:mark_dead_letter, remove}

  def decide_next_state(attempts, max_attempts, {:retry, _, _, retry_after_s}, base_ms) do
    if attempts >= max_attempts,
      do: {:mark_dead_letter, false},
      else: {:schedule_retry, next_backoff_ms(base_ms, attempts, retry_after_s)}
  end

  @doc "The status code and error of an outcome, as stored on the delivery."
  @spec outcome_details(outcome()) :: {integer() | nil, String.t() | nil}
  def outcome_details({:succeeded, status_code}), do: {status_code, nil}
  def outcome_details({:retry, status_code, error, _}), do: {status_code, error}
  def outcome_details({:permanent_dead_letter, status_code, error, _}), do: {status_code, error}

  # Listing ------------------------------------------------------------------------

  @doc "Parse `alert_id`, `status` and `limit` (1 to 200, default 50)."
  @spec parse_list_query([{String.t(), String.t()}]) :: {:ok, list_query()} | {:error, String.t()}
  def parse_list_query(params) do
    with {:ok, alert_id} <- list_alert_id(param(params, "alert_id")),
         {:ok, status} <- list_status(param(params, "status")),
         {:ok, limit} <- list_limit(param(params, "limit")) do
      {:ok, %{alert_id: alert_id, status: status, limit: limit}}
    end
  end

  defp param(params, key) do
    case List.keyfind(params, key, 0) do
      {_, value} -> value
      nil -> nil
    end
  end

  defp list_alert_id(nil), do: {:ok, nil}

  defp list_alert_id(raw) do
    case Uuid.parse(raw) do
      {:ok, id} -> {:ok, id}
      :error -> {:error, "alert_id must be a valid UUID"}
    end
  end

  defp list_status(nil), do: {:ok, nil}

  defp list_status(raw) do
    case status_from_string(raw) do
      {:ok, status} -> {:ok, status}
      :error -> {:error, "status must be one of: pending, delivered, dead_letter"}
    end
  end

  defp list_limit(nil), do: {:ok, @default_list_limit}

  defp list_limit(raw) do
    case Validation.parse_int(raw) do
      {:ok, limit} when limit >= 1 and limit <= @max_list_limit -> {:ok, limit}
      _ -> {:error, "limit must be an integer between 1 and #{@max_list_limit}"}
    end
  end

  # JSON ---------------------------------------------------------------------------

  @doc """
  A delivery as the API returns it. `next_attempt_at` is `null` once the
  delivery is final.
  """
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(delivery) do
    next_attempt_at =
      if delivery.status == :pending, do: Time.to_rfc3339(delivery.next_attempt_at), else: nil

    Jason.OrderedObject.new([
      {"id", delivery.id},
      {"alert_id", delivery.alert_id},
      {"channel", channel_to_string(delivery.channel)},
      {"target_id", delivery.target_id},
      {"idempotency_key", delivery.idempotency_key},
      {"status", status_to_string(delivery.status)},
      {"attempts", delivery.attempts},
      {"max_attempts", delivery.max_attempts},
      {"next_attempt_at", next_attempt_at},
      {"last_status_code", delivery.last_status_code},
      {"last_error", delivery.last_error},
      {"created_at", Time.to_rfc3339(delivery.created_at)},
      {"delivered_at", nullable_time(delivery.delivered_at)},
      {"dead_lettered_at", nullable_time(delivery.dead_lettered_at)}
    ])
  end

  defp nullable_time(nil), do: nil
  defp nullable_time(timestamp), do: Time.to_rfc3339(timestamp)
end
