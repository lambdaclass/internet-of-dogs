defmodule InternetOfDogs.Domain.WebhookTest do
  @moduledoc "Ported from the original Gleam backend's tests."

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Time, Webhook}

  @secret "whsec_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

  defp sample_alert do
    %{
      id: "6f1c2b0e-8a8e-4d7a-9a51-0c2f3e9b1d42",
      device_id: "0f8fad5b-d9cb-469f-a165-70867728950e",
      safe_zone_id: nil,
      alert_type: :low_battery,
      message: "Luna's battery is low (19%)",
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: Time.from_unix_seconds(1_765_000_000),
      created_at: Time.from_unix_seconds(1_765_000_001),
      acknowledged_at: nil
    }
  end

  # Signatures -------------------------------------------------------------------

  test "sign matches an independent HMAC-SHA256" do
    # Python: hmac.new(secret, b"1700000000." + body, hashlib.sha256).hexdigest()
    assert Webhook.sign(@secret, 1_700_000_000, ~s({"event":"alert"})) ==
             "sha256=ab57c73c04edf0b0095d746026df4765f89462ca2cbe78cad9a23c1c68dcd463"
  end

  test "verify accepts its own signature" do
    body = Webhook.payload(sample_alert())
    header = Webhook.sign(@secret, 1_765_000_005, body)
    assert Webhook.verify(@secret, 1_765_000_005, body, header)
    # Upper-case hex and surrounding whitespace are tolerated.
    "sha256=" <> hex = header
    assert Webhook.verify(@secret, 1_765_000_005, body, " sha256=" <> String.upcase(hex) <> " ")
  end

  test "verify rejects tampering" do
    body = Webhook.payload(sample_alert())
    header = Webhook.sign(@secret, 1_765_000_005, body)
    "sha256=" <> hex = header
    # Another body, timestamp or secret.
    refute Webhook.verify(@secret, 1_765_000_005, body <> " ", header)
    refute Webhook.verify(@secret, 1_765_000_006, body, header)
    refute Webhook.verify(Webhook.generate_secret(), 1_765_000_005, body, header)
    # Malformed headers.
    refute Webhook.verify(@secret, 1_765_000_005, body, "")
    refute Webhook.verify(@secret, 1_765_000_005, body, hex)
    refute Webhook.verify(@secret, 1_765_000_005, body, "sha1=" <> hex)
    refute Webhook.verify(@secret, 1_765_000_005, body, String.slice(header, 0..-3//1))
    refute Webhook.verify(@secret, 1_765_000_005, body, "sha256=zz")
  end

  test "generate secret" do
    first = Webhook.generate_secret()
    assert String.length(first) == 70
    assert String.starts_with?(first, "whsec_")
    assert String.slice(first, 6..-1//1) =~ ~r/\A[0-9a-f]{64}\z/
    assert first != Webhook.generate_secret()
  end

  # Payload and headers --------------------------------------------------------------

  test "payload carries the alert and its id" do
    sample = sample_alert()
    decoded = Jason.decode!(Webhook.payload(sample))
    assert decoded["event"] == "alert"
    assert decoded["delivery_id"] == sample.id
    assert decoded["alert"]["id"] == sample.id
    assert decoded["alert"]["alert_type"] == "low_battery"
  end

  # Not in the Gleam suite: the exact bytes, which receivers sign over.
  test "payload is the alert JSON in the Gleam field order" do
    assert Webhook.payload(sample_alert()) ==
             ~s[{"event":"alert","delivery_id":"6f1c2b0e-8a8e-4d7a-9a51-0c2f3e9b1d42",] <>
               ~s["alert":{"id":"6f1c2b0e-8a8e-4d7a-9a51-0c2f3e9b1d42",] <>
               ~s["device_id":"0f8fad5b-d9cb-469f-a165-70867728950e","safe_zone_id":null,] <>
               ~s["alert_type":"low_battery","message":"Luna's battery is low (19%)",] <>
               ~s["latitude":-34.6037,"longitude":-58.3816,"recorded_at":"2025-12-06T05:46:40Z",] <>
               ~s["created_at":"2025-12-06T05:46:41Z","acknowledged_at":null}}]
  end

  test "request headers" do
    sample = sample_alert()
    body = Webhook.payload(sample)
    headers = Webhook.request_headers(@secret, sample.id, 1_765_000_005, body)
    find = &List.keyfind(headers, &1, 0)

    assert find.("x-internet-of-dogs-delivery-id") ==
             {"x-internet-of-dogs-delivery-id", sample.id}

    assert find.("idempotency-key") == {"idempotency-key", sample.id}
    assert find.("x-internet-of-dogs-event") == {"x-internet-of-dogs-event", "alert"}
    assert find.("x-internet-of-dogs-timestamp") == {"x-internet-of-dogs-timestamp", "1765000005"}
    {_, signature} = find.("x-internet-of-dogs-signature")
    assert Webhook.verify(@secret, 1_765_000_005, body, signature)
    # No header ever carries the secret itself.
    refute Enum.any?(headers, fn {_, value} -> String.contains?(value, @secret) end)
    # Not in the Gleam suite: the user agent and the order.
    assert Enum.map(headers, &elem(&1, 0)) == [
             "user-agent",
             "x-internet-of-dogs-event",
             "x-internet-of-dogs-delivery-id",
             "idempotency-key",
             "x-internet-of-dogs-timestamp",
             "x-internet-of-dogs-signature"
           ]

    assert find.("user-agent") == {"user-agent", "internet-of-dogs-webhooks/1.0"}
  end

  # JSON ---------------------------------------------------------------------------

  test "to_json never includes the secret" do
    hook = %{
      id: "7c9e6679-7425-40de-944b-e07fc1f90ae7",
      owner_id: "0f8fad5b-d9cb-469f-a165-70867728950e",
      name: "Home automation",
      url: "https://hooks.example.com/pets",
      secret: @secret,
      active: true,
      created_at: Time.from_unix_seconds(1_765_000_000)
    }

    listed = Jason.encode!(Webhook.to_json(hook))
    refute String.contains?(listed, @secret)
    refute String.contains?(listed, "secret")
    # The owner id is not part of the API shape either.
    refute String.contains?(listed, hook.owner_id)
    assert Jason.decode!(listed)["url"] == "https://hooks.example.com/pets"

    created = Jason.encode!(Webhook.created_to_json(hook))
    assert Jason.decode!(created)["secret"] == @secret

    # Not in the Gleam suite: the exact shape.
    assert created ==
             ~s({"id":"7c9e6679-7425-40de-944b-e07fc1f90ae7","name":"Home automation",) <>
               ~s("url":"https://hooks.example.com/pets","active":true,) <>
               ~s("created_at":"2025-12-06T05:46:40Z","secret":"#{@secret}"})
  end

  # URLs -------------------------------------------------------------------------

  test "validate_url accepts https" do
    for url <- [
          "https://hooks.example.com/pets",
          "https://hooks.example.com:8443/a?b=c",
          "HTTPS://Hooks.Example.com/",
          "https://192.0.2.10/hook"
        ] do
      assert Webhook.validate_url(url, false) === {:ok, url}, url
      assert Webhook.validate_url(url, true) === {:ok, url}, url
    end
  end

  test "validate_url requires https unless insecure is allowed" do
    url = "http://host.docker.internal:8099/hook"
    assert Webhook.validate_url(url, false) === {:error, "url must start with https://"}
    assert Webhook.validate_url(url, true) === {:ok, url}
    assert Webhook.validate_url("http://127.0.0.1/", true) === {:ok, "http://127.0.0.1/"}
  end

  test "validate_url rejects unsafe urls" do
    rejected = fn url, message ->
      assert Webhook.validate_url(url, true) === {:error, message}, url
    end

    rejected.("", "url must not be empty")
    rejected.("ftp://example.com/", "url must start with http:// or https://")
    rejected.("javascript:alert(1)", "url must start with http:// or https://")
    rejected.("file:///etc/passwd", "url must start with http:// or https://")
    rejected.("//example.com/hook", "url must start with http:// or https://")
    rejected.("https:///path", "url must include a host")
    rejected.("https://user:pass@example.com/", "url must not include credentials")
    rejected.("https://user@example.com/", "url must not include credentials")
    rejected.("https://example.com/hook#frag", "url must not include a fragment")
    rejected.(" https://example.com/", "url must not contain whitespace or control characters")
    rejected.("https://example.com/a b", "url must not contain whitespace or control characters")
    rejected.("https://example.com/\n", "url must not contain whitespace or control characters")

    rejected.(
      "https://example.com/\u0000",
      "url must not contain whitespace or control characters"
    )

    rejected.(
      "https://example.com/" <> String.duplicate("a", 2048),
      "url must be at most 2048 characters"
    )

    # The field name is part of the message.
    assert Webhook.validate_url_field("http://push.example.net/x", "endpoint", false) ===
             {:error, "endpoint must start with https://"}
  end

  # Requests ---------------------------------------------------------------------

  defp decode_request(body), do: body |> Jason.decode!() |> Webhook.decode_request()

  test "validate request" do
    {:ok, request} =
      decode_request(~s({"name":"  Home  ","url":"https://hooks.example.com/pets"}))

    assert Webhook.validate(request, false) ===
             {:ok, %{name: "Home", url: "https://hooks.example.com/pets", active: true}}

    {:ok, request} = decode_request(~s({"name":"","url":"https://hooks.example.com/pets"}))
    assert Webhook.validate(request, false) === {:error, "name must not be empty"}

    {:ok, request} =
      decode_request(~s({"name":"x","url":"http://hooks.example.com","active":false}))

    assert Webhook.validate(request, false) === {:error, "url must start with https://"}

    assert Webhook.validate(request, true) ===
             {:ok, %{name: "x", url: "http://hooks.example.com", active: false}}
  end

  # Not in the Gleam suite: names are limited to 100 graphemes, and the
  # first decode error is the one reported.
  test "names are limited and decode errors come in field order" do
    {:ok, request} =
      decode_request(Jason.encode!(%{name: String.duplicate("é", 101), url: "https://a.example"}))

    assert Webhook.validate(request, false) === {:error, "name must be at most 100 characters"}

    assert decode_request(~s({"url":1})) === {:error, {"Field", "Nothing", ["name"]}}
    assert decode_request(~s({"name":"x","url":1})) === {:error, {"String", "Int", ["url"]}}

    assert decode_request(~s({"name":"x","url":"u","active":null})) ===
             {:error, {"Bool", "Nil", ["active"]}}
  end

  test "validate patch" do
    patch = fn body, allow_insecure ->
      {:ok, request} = body |> Jason.decode!() |> Webhook.decode_patch()
      Webhook.validate_patch(request, allow_insecure)
    end

    assert patch.(~s({"active":false}), false) === {:ok, %{name: nil, url: nil, active: false}}

    assert patch.(~s({"name":" Renamed ","url":"https://a.example/x"}), false) ===
             {:ok, %{name: "Renamed", url: "https://a.example/x", active: nil}}

    assert patch.("{}", false) ===
             {:error, "Request body must include at least one of: active, name, url"}

    assert patch.(~s({"secret":"mine"}), false) ===
             {:error, "Unknown field: secret (allowed: active, name, url)"}

    assert patch.(~s({"url":"http://a.example/x"}), false) ===
             {:error, "url must start with https://"}

    assert patch.(~s({"name":"   "}), true) === {:error, "name must not be empty"}
  end
end
