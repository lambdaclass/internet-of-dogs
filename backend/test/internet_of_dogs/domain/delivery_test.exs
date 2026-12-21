defmodule InternetOfDogs.Domain.DeliveryTest do
  @moduledoc """
  Ported from the original Gleam backend's tests:
  classification, backoff, list queries and JSON, then the delivery pipeline
  (`InternetOfDogs.DeliveryWorker.attempt/4`) against the in-memory
  `InternetOfDogs.FakeReceiver`.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.{DeliveryWorker, FakeReceiver}
  alias InternetOfDogs.Domain.{Delivery, P256, Time, Vapid, WebPush, Webhook}

  # Classification ------------------------------------------------------------------

  test "classify success" do
    assert Delivery.classify_response(:webhook, 200, nil) == {:succeeded, 200}
    assert Delivery.classify_response(:web_push, 201, nil) == {:succeeded, 201}
    assert Delivery.classify_response(:webhook, 299, nil) == {:succeeded, 299}
  end

  test "classify transient failures" do
    for code <- [408, 425, 429, 500, 502, 503, 504, 599] do
      expected = {:retry, code, "HTTP #{code}", nil}
      assert Delivery.classify_response(:webhook, code, nil) == expected
      assert Delivery.classify_response(:web_push, code, nil) == expected
    end

    assert Delivery.classify_response(:webhook, 429, "0") == {:retry, 429, "HTTP 429", 0}
    assert Delivery.classify_response(:web_push, 503, " 120 ") == {:retry, 503, "HTTP 503", 120}
    # The HTTP-date form is not supported: plain backoff.
    assert Delivery.classify_response(:webhook, 503, "Wed, 21 Oct 2026 07:28:00 GMT") ==
             {:retry, 503, "HTTP 503", nil}
  end

  test "classify gone push subscriptions" do
    for code <- [404, 410] do
      assert {:permanent_dead_letter, ^code, _, true} =
               Delivery.classify_response(:web_push, code, nil)

      # A webhook answering 404 or 410 is dead lettered too, but it is not a
      # push subscription.
      assert {:permanent_dead_letter, _, _, false} =
               Delivery.classify_response(:webhook, code, nil)
    end

    # Not in the Gleam suite: the message.
    assert Delivery.classify_response(:web_push, 410, nil) ==
             {:permanent_dead_letter, 410,
              "HTTP 410: the push subscription has expired or was revoked", true}
  end

  test "classify permanent failures" do
    for code <- [400, 401, 403, 405, 413, 422] do
      assert Delivery.classify_response(:webhook, code, "5") ==
               {:permanent_dead_letter, code, "HTTP #{code}", false}
    end

    # Redirects are never followed, so they cannot succeed.
    assert {:permanent_dead_letter, 301, error, false} =
             Delivery.classify_response(:webhook, 301, nil)

    assert error =~ "redirects are not followed"
  end

  # Not in the Gleam suite: statuses outside 200..599 are retried.
  test "classify unexpected statuses as transient" do
    assert Delivery.classify_response(:webhook, 102, "3") == {:retry, 102, "HTTP 102", nil}
    assert Delivery.classify_response(:web_push, 600, nil) == {:retry, 600, "HTTP 600", nil}
  end

  test "transport failures are retried" do
    assert Delivery.transport_failure("timeout") == {:retry, nil, "timeout", nil}
  end

  # Backoff and decisions -----------------------------------------------------------

  test "backoff doubles from the base" do
    assert Enum.map(1..6, &Delivery.next_backoff_ms(2000, &1, nil)) ==
             [2000, 4000, 8000, 16_000, 32_000, 64_000]

    assert Enum.map(1..4, &Delivery.next_backoff_ms(150, &1, nil)) == [150, 300, 600, 1200]
  end

  test "backoff is capped at five minutes" do
    assert Delivery.next_backoff_ms(2000, 8, nil) == 256_000
    assert Delivery.next_backoff_ms(2000, 9, nil) == 300_000
    assert Delivery.next_backoff_ms(60_000, 20, nil) == 300_000
    assert Delivery.next_backoff_ms(60_000, 1000, nil) == 300_000
  end

  test "backoff respects Retry-After" do
    # Retry-After never shortens the backoff...
    assert Delivery.next_backoff_ms(150, 2, 0) == 300
    # ...but lengthens it, up to the cap.
    assert Delivery.next_backoff_ms(150, 1, 2) == 2000
    assert Delivery.next_backoff_ms(150, 1, 3600) == 300_000
  end

  test "decide next state" do
    retry = {:retry, 500, "HTTP 500", nil}
    assert Delivery.decide_next_state(1, 5, {:succeeded, 200}, 2000) == :mark_delivered
    assert Delivery.decide_next_state(1, 5, retry, 2000) == {:schedule_retry, 2000}
    assert Delivery.decide_next_state(4, 5, retry, 2000) == {:schedule_retry, 16_000}
    # The last allowed attempt failed: dead letter.
    assert Delivery.decide_next_state(5, 5, retry, 2000) == {:mark_dead_letter, false}
    assert Delivery.decide_next_state(1, 1, retry, 2000) == {:mark_dead_letter, false}
    # Permanent failures never retry, whatever the budget left.
    assert Delivery.decide_next_state(1, 5, {:permanent_dead_letter, 410, "gone", true}, 2000) ==
             {:mark_dead_letter, true}
  end

  # Listing ---------------------------------------------------------------------------

  test "parse list query" do
    assert Delivery.parse_list_query([]) == {:ok, %{alert_id: nil, status: nil, limit: 50}}

    assert Delivery.parse_list_query([
             {"alert_id", "6F1C2B0E-8A8E-4D7A-9A51-0C2F3E9B1D42"},
             {"status", "dead_letter"},
             {"limit", "200"}
           ]) ==
             {:ok,
              %{
                alert_id: "6f1c2b0e-8a8e-4d7a-9a51-0c2f3e9b1d42",
                status: :dead_letter,
                limit: 200
              }}

    assert Delivery.parse_list_query([{"alert_id", "nope"}]) ==
             {:error, "alert_id must be a valid UUID"}

    assert Delivery.parse_list_query([{"status", "failed"}]) ==
             {:error, "status must be one of: pending, delivered, dead_letter"}

    assert Delivery.parse_list_query([{"limit", "0"}]) ==
             {:error, "limit must be an integer between 1 and 200"}

    assert Delivery.parse_list_query([{"limit", "201"}]) ==
             {:error, "limit must be an integer between 1 and 200"}
  end

  test "to_json" do
    pending = claimed_webhook(sample_alert(1), "http://receiver/hook", 3)
    encode = &Jason.decode!(Jason.encode!(Delivery.to_json(&1)))
    found = encode.(pending.delivery)
    assert %{"status" => "pending", "channel" => "webhook", "next_attempt_at" => next} = found
    assert is_binary(next)
    assert found["idempotency_key"] == pending.alert.id
    # Final deliveries have no next attempt.
    assert %{"status" => "delivered", "next_attempt_at" => nil} =
             encode.(%{pending.delivery | status: :delivered})

    # Not in the Gleam suite: the exact shape.
    assert Jason.encode!(Delivery.to_json(pending.delivery)) ==
             ~s({"id":"11111111-2222-4333-8444-555555555555",) <>
               ~s("alert_id":"6f1c2b0e-8a8e-4d7a-9a51-000000000001",) <>
               ~s("channel":"webhook","target_id":"11111111-2222-4333-8444-555555555555",) <>
               ~s("idempotency_key":"6f1c2b0e-8a8e-4d7a-9a51-000000000001","status":"pending",) <>
               ~s("attempts":0,"max_attempts":3,"next_attempt_at":"2025-12-06T05:46:40Z",) <>
               ~s("last_status_code":null,"last_error":null,"created_at":"2025-12-06T05:46:40Z",) <>
               ~s("delivered_at":null,"dead_lettered_at":null})
  end

  # The delivery pipeline against a fake receiver ---------------------------------

  @now 1_765_000_000
  @secret "whsec_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff"

  defp sample_alert(index) do
    %{
      id: "6f1c2b0e-8a8e-4d7a-9a51-" <> String.pad_leading(Integer.to_string(index), 12, "0"),
      device_id: "0f8fad5b-d9cb-469f-a165-70867728950e",
      safe_zone_id: nil,
      alert_type: :exited_safe_zone,
      message: "Luna left safe zone 'Home' (180.0 m from center)",
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: Time.from_unix_seconds(@now - 60),
      created_at: Time.from_unix_seconds(@now - 59),
      acknowledged_at: nil
    }
  end

  defp new_delivery(alert, channel, max_attempts) do
    id = "11111111-2222-4333-8444-555555555555"

    %{
      id: id,
      owner_id: "7c9e6679-7425-40de-944b-e07fc1f90ae7",
      alert_id: alert.id,
      channel: channel,
      target_id: id,
      idempotency_key: alert.id,
      status: :pending,
      attempts: 0,
      max_attempts: max_attempts,
      next_attempt_at: Time.from_unix_seconds(@now),
      last_status_code: nil,
      last_error: nil,
      created_at: Time.from_unix_seconds(@now),
      delivered_at: nil,
      dead_lettered_at: nil
    }
  end

  defp claimed_webhook(alert, url, max_attempts) do
    %{
      delivery: new_delivery(alert, :webhook, max_attempts),
      alert: alert,
      target: {:webhook, url, @secret}
    }
  end

  defp settings(vapid) do
    %{
      vapid: vapid,
      vapid_subject: "mailto:alerts@internet-of-dogs.local",
      retry_base_ms: 150,
      poll_ms: 100,
      allow_insecure_urls: true,
      batch_size: 16,
      lease_ms: 60_000,
      batch_timeout_ms: 20_000,
      push_ttl_s: 86_400
    }
  end

  # Run the worker's attempt, decision and bookkeeping until the delivery is
  # final, like successive batches would. Returns the attempts made and every
  # decision.
  defp run_to_completion(claimed, settings, sender, decisions \\ []) do
    attempts = claimed.delivery.attempts + 1
    outcome = DeliveryWorker.attempt(claimed, settings, sender, @now + attempts)

    decision =
      Delivery.decide_next_state(
        attempts,
        claimed.delivery.max_attempts,
        outcome,
        settings.retry_base_ms
      )

    decisions = [decision | decisions]

    case decision do
      {:schedule_retry, _} ->
        claimed = %{claimed | delivery: %{claimed.delivery | attempts: attempts}}
        run_to_completion(claimed, settings, sender, decisions)

      _final ->
        {attempts, Enum.reverse(decisions)}
    end
  end

  # A webhook receiver's check: the signature must verify, and the delivery id
  # header must match the payload.
  defp check_webhook(request) do
    with {:ok, signature} <- header(request, "x-internet-of-dogs-signature"),
         {:ok, raw_timestamp} <- header(request, "x-internet-of-dogs-timestamp"),
         {:ok, delivery_id} <- header(request, "x-internet-of-dogs-delivery-id"),
         {timestamp_s, ""} <- Integer.parse(raw_timestamp),
         true <- String.valid?(request.body) || {:error, "not UTF-8"},
         true <-
           Webhook.verify(@secret, timestamp_s, request.body, signature) ||
             {:error, "bad signature"},
         true <- request.content_type == "application/json" || {:error, "not JSON"},
         {:ok, %{"delivery_id" => payload_id}} <- Jason.decode(request.body),
         true <- payload_id == delivery_id || {:error, "delivery id mismatch"} do
      {:ok, delivery_id}
    else
      {:error, reason} when is_binary(reason) -> {:error, reason}
      other -> {:error, inspect(other)}
    end
  end

  defp header(request, name) do
    case List.keyfind(request.headers, name, 0) do
      {_, value} -> {:ok, value}
      nil -> {:error, "missing " <> name}
    end
  end

  test "webhook retries until delivered and is processed exactly once" do
    alerts = [sample_alert(1), sample_alert(2), sample_alert(3)]
    script = [{:respond, 500, []}, {:respond, 429, [{"retry-after", "0"}]}, {:respond, 200, []}]

    receiver =
      FakeReceiver.start(
        &check_webhook/1,
        Enum.map(alerts, &{&1.id, script}),
        {:respond, 200, []}
      )

    for alert <- alerts do
      result =
        run_to_completion(
          claimed_webhook(alert, "http://receiver.test/hook", 5),
          settings(nil),
          FakeReceiver.sender(receiver)
        )

      # 500 -> retry after 150 ms; 429 with Retry-After: 0 -> retry after the
      # 300 ms backoff; 200 -> delivered.
      assert result == {3, [{:schedule_retry, 150}, {:schedule_retry, 300}, :mark_delivered]}
    end

    ids = Enum.map(alerts, & &1.id)
    report = FakeReceiver.report(receiver)
    assert report.rejected == []
    # At least once: every attempt reached the receiver with the same id...
    assert report.received == Enum.flat_map(ids, &[&1, &1, &1])
    # ...and exactly once: each alert was processed a single time.
    assert report.processed == ids
  end

  test "a lost response is retried and deduplicated" do
    alert = sample_alert(4)

    receiver =
      FakeReceiver.start(
        &check_webhook/1,
        [{alert.id, [:process_then_drop, {:respond, 200, []}]}],
        {:respond, 200, []}
      )

    result =
      run_to_completion(
        claimed_webhook(alert, "http://receiver.test/hook", 5),
        settings(nil),
        FakeReceiver.sender(receiver)
      )

    # The worker never saw the first response, so it retried.
    assert result == {2, [{:schedule_retry, 150}, :mark_delivered]}
    report = FakeReceiver.report(receiver)
    assert report.received == [alert.id, alert.id]
    # The receiver used the delivery id to process the alert only once.
    assert report.processed == [alert.id]
  end

  test "webhook is dead lettered after max attempts" do
    receiver = FakeReceiver.start(&check_webhook/1, [], {:respond, 500, []})

    result =
      run_to_completion(
        claimed_webhook(sample_alert(5), "http://receiver.test/hook", 3),
        settings(nil),
        FakeReceiver.sender(receiver)
      )

    assert result ==
             {3, [{:schedule_retry, 150}, {:schedule_retry, 300}, {:mark_dead_letter, false}]}

    report = FakeReceiver.report(receiver)
    assert length(report.received) == 3
    assert report.processed == []
  end

  test "permanent failures stop at the first attempt" do
    receiver = FakeReceiver.start(&check_webhook/1, [], {:respond, 400, []})

    assert run_to_completion(
             claimed_webhook(sample_alert(6), "http://receiver.test/hook", 5),
             settings(nil),
             FakeReceiver.sender(receiver)
           ) == {1, [{:mark_dead_letter, false}]}
  end

  test "unreachable receivers are retried then dead lettered" do
    unreachable = fn _request -> {:error, "econnrefused"} end
    claimed = claimed_webhook(sample_alert(7), "http://receiver.test/h", 2)

    assert DeliveryWorker.attempt(claimed, settings(nil), unreachable, @now) ==
             {:retry, nil, "econnrefused", nil}

    assert run_to_completion(claimed, settings(nil), unreachable) ==
             {2, [{:schedule_retry, 150}, {:mark_dead_letter, false}]}
  end

  test "webhook urls are rechecked before sending" do
    # The webhook was registered while http:// was allowed; it no longer is.
    claimed = claimed_webhook(sample_alert(8), "http://receiver.test/h", 5)
    strict = %{settings(nil) | allow_insecure_urls: false}
    never = fn _request -> flunk("nothing may be sent") end

    assert DeliveryWorker.attempt(claimed, strict, never, @now) ==
             {:permanent_dead_letter, nil, "url must start with https://", false}
  end

  # Not in the Gleam suite: the request a webhook attempt sends.
  test "webhook requests are signed JSON posts to the webhook url" do
    alert = sample_alert(15)

    assert {:ok, request} =
             DeliveryWorker.build_request(
               claimed_webhook(alert, "https://hooks.example.com/x", 5),
               settings(nil),
               @now
             )

    assert request.url == "https://hooks.example.com/x"
    assert request.content_type == "application/json"
    assert request.body == Webhook.payload(alert)
    assert request.headers == Webhook.request_headers(@secret, alert.id, @now, request.body)
  end

  # Web Push ---------------------------------------------------------------------------

  defp browser do
    {public, private} = P256.generate_keypair()
    %{public: public, private: private, auth: :crypto.strong_rand_bytes(16)}
  end

  defp claimed_push(alert, browser, endpoint) do
    %{
      delivery: new_delivery(alert, :web_push, 3),
      alert: alert,
      target:
        {:push, endpoint, Vapid.base64url_encode(browser.public),
         Vapid.base64url_encode(browser.auth)}
    }
  end

  # A push service's check (VAPID) plus the browser's (decryption).
  defp check_push(server, browser) do
    fn request ->
      with {:ok, authorization} <- header(request, "authorization"),
           {:ok, {jwt, key}} <- Vapid.parse_authorization(authorization),
           true <- key == server.public_key || {:error, "unknown VAPID key"},
           {:ok, claims} <- Vapid.verify_jwt(jwt, key),
           true <- claims.audience == "http://push.test" || {:error, "wrong aud"},
           true <- claims.expires_at > @now || {:error, "expired"},
           true <- claims.subject == "mailto:alerts@internet-of-dogs.local" || {:error, "sub"},
           {:ok, encoding} <- header(request, "content-encoding"),
           true <- encoding == "aes128gcm" || {:error, "not aes128gcm"},
           {:ok, ttl} <- header(request, "ttl"),
           true <- ttl == "86400" || {:error, "ttl"},
           {:ok, topic} <- header(request, "topic"),
           {:ok, delivery_id} <- header(request, "x-internet-of-dogs-delivery-id"),
           true <- String.length(topic) <= 32 || {:error, "topic too long"},
           true <-
             topic == String.replace(delivery_id, "-", "") ||
               {:error, "topic is not the alert id"},
           {:ok, plaintext} <-
             WebPush.decrypt(request.body, browser.private, browser.public, browser.auth),
           true <- String.valid?(plaintext) || {:error, "not UTF-8"},
           {:ok, %{"delivery_id" => payload_id}} <- Jason.decode(plaintext),
           true <- payload_id == delivery_id || {:error, "delivery id mismatch"} do
        {:ok, delivery_id}
      else
        {:error, reason} when is_binary(reason) -> {:error, reason}
        other -> {:error, inspect(other)}
      end
    end
  end

  test "web push retries until delivered and decrypts" do
    server = Vapid.generate()
    device = browser()
    alert = sample_alert(9)

    receiver =
      FakeReceiver.start(
        check_push(server, device),
        [{alert.id, [{:respond, 503, []}, {:respond, 201, []}]}],
        {:respond, 201, []}
      )

    assert run_to_completion(
             claimed_push(alert, device, "http://push.test/wpush/abc"),
             settings(server),
             FakeReceiver.sender(receiver)
           ) == {2, [{:schedule_retry, 150}, :mark_delivered]}

    report = FakeReceiver.report(receiver)
    assert report.rejected == []
    assert report.received == [alert.id, alert.id]
    assert report.processed == [alert.id]
  end

  test "web push gone subscription is dead lettered and removed" do
    server = Vapid.generate()
    device = browser()
    receiver = FakeReceiver.start(check_push(server, device), [], {:respond, 410, []})

    assert run_to_completion(
             claimed_push(sample_alert(10), device, "http://push.test/wpush/gone"),
             settings(server),
             FakeReceiver.sender(receiver)
           ) == {1, [{:mark_dead_letter, true}]}
  end

  test "web push from another server key is refused" do
    # The push service only accepts the key the browser subscribed with.
    device = browser()
    receiver = FakeReceiver.start(check_push(Vapid.generate(), device), [], {:respond, 201, []})

    outcome =
      DeliveryWorker.attempt(
        claimed_push(sample_alert(11), device, "http://push.test/wpush/abc"),
        settings(Vapid.generate()),
        FakeReceiver.sender(receiver),
        @now
      )

    assert {:permanent_dead_letter, 401, _, _} = outcome
    assert FakeReceiver.report(receiver).rejected == ["unknown VAPID key"]
  end

  test "web push without VAPID keys is dead lettered" do
    never = fn _request -> flunk("nothing may be sent") end

    assert DeliveryWorker.attempt(
             claimed_push(sample_alert(12), browser(), "https://push.test/x"),
             settings(nil),
             never,
             @now
           ) ==
             {:permanent_dead_letter, nil, "Web Push is not configured (no VAPID keys)", false}
  end

  # Not in the Gleam suite: corrupt stored subscriptions and refused endpoints
  # are dead lettered without sending anything.
  test "web push with a refused endpoint or corrupt keys is dead lettered" do
    never = fn _request -> flunk("nothing may be sent") end
    device = browser()
    strict = %{settings(Vapid.generate()) | allow_insecure_urls: false}

    assert DeliveryWorker.attempt(
             claimed_push(sample_alert(16), device, "http://push.test/x"),
             strict,
             never,
             @now
           ) == {:permanent_dead_letter, nil, "endpoint must start with https://", false}

    corrupt = %{
      claimed_push(sample_alert(17), device, "https://push.test/x")
      | target: {:push, "https://push.test/x", "AQID", Vapid.base64url_encode(device.auth)}
    }

    assert DeliveryWorker.attempt(corrupt, strict, never, @now) ==
             {:permanent_dead_letter, nil,
              "keys.p256dh must be a base64url-encoded uncompressed P-256 public key (65 bytes)",
              false}
  end

  # Not in the Gleam suite: the request a push attempt sends.
  test "web push requests carry VAPID, aes128gcm, TTL, urgency and topic" do
    server = Vapid.generate()
    device = browser()
    alert = sample_alert(18)

    assert {:ok, request} =
             DeliveryWorker.build_request(
               claimed_push(alert, device, "https://push.test/wpush/1"),
               settings(server),
               @now
             )

    assert request.url == "https://push.test/wpush/1"
    assert request.content_type == "application/octet-stream"

    assert Enum.map(request.headers, &elem(&1, 0)) ==
             [
               "authorization",
               "content-encoding",
               "ttl",
               "urgency",
               "topic",
               "x-internet-of-dogs-delivery-id"
             ]

    assert List.keyfind(request.headers, "urgency", 0) == {"urgency", "high"}

    assert List.keyfind(request.headers, "x-internet-of-dogs-delivery-id", 0) ==
             {"x-internet-of-dogs-delivery-id", alert.id}

    assert WebPush.decrypt(request.body, device.private, device.public, device.auth) ==
             {:ok, Webhook.payload(alert)}
  end

  test "long alert messages are shortened for web push" do
    long = %{sample_alert(13) | message: String.duplicate("🐕", 2000)}
    payload = DeliveryWorker.push_payload(long)
    assert byte_size(payload) <= WebPush.max_payload_size()
    message = Jason.decode!(payload)["alert"]["message"]
    assert String.length(message) == 401
    # Not in the Gleam suite: 400 graphemes and an ellipsis.
    assert message == String.duplicate("🐕", 400) <> "…"
    # Short messages are sent unchanged, exactly like the webhook payload.
    short = sample_alert(14)
    assert DeliveryWorker.push_payload(short) == Webhook.payload(short)
  end
end
