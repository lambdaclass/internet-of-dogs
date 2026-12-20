defmodule PetTracker.ConfigTest do
  @moduledoc "Ported from the original Gleam backend's tests."

  use ExUnit.Case, async: true

  alias PetTracker.Config
  alias PetTracker.Domain.Vapid

  # The application server key pair of RFC 8291, Appendix A.
  @public_key "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
  @private_key "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"

  # A valid public key that belongs to another private key (the RFC's user
  # agent key).
  @other_public_key "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"

  @strong_secret "0123456789abcdef0123456789abcdef"

  defp from(pairs) do
    vars = Map.new(pairs)
    Config.from_lookup(&Map.fetch(vars, &1))
  end

  defp production(pairs) do
    {:ok, config} = from([{"APP_ENV", "production"} | pairs])
    config
  end

  test "defaults" do
    assert from([]) ==
             {:ok,
              %Config{
                port: 8080,
                db_host: "localhost",
                db_port: 5432,
                db_name: "pet_tracker",
                db_user: "pet_tracker",
                db_password: nil,
                db_pool_size: 10,
                secret_key_base: nil,
                app_env: "development",
                demo_mode: false,
                cookie_secure: false,
                vapid: :ephemeral,
                vapid_subject: "mailto:alerts@pet-tracker.local",
                delivery_retry_base_ms: 2000,
                delivery_max_attempts: 5,
                delivery_poll_ms: 1000,
                allow_insecure_delivery_urls: true,
                admin_emails: []
              }}
  end

  test "overrides" do
    {:ok, config} =
      from([
        {"PORT", "9000"},
        {"DB_HOST", "db"},
        {"DB_PASSWORD", "secret"},
        {"DB_POOL_SIZE", "4"},
        {"SECRET_KEY_BASE", "key"}
      ])

    assert config.port == 9000
    assert config.db_host == "db"
    assert config.db_password == "secret"
    assert config.db_pool_size == 4
    assert config.secret_key_base == "key"
  end

  test "remaining database variables are read" do
    {:ok, config} = from([{"DB_PORT", "6543"}, {"DB_NAME", "pets"}, {"DB_USER", "app"}])
    assert {config.db_port, config.db_name, config.db_user} == {6543, "pets", "app"}
  end

  test "empty values are unset" do
    {:ok, config} = from([{"DB_PASSWORD", ""}, {"PORT", ""}])
    assert config.db_password == nil
    assert config.port == 8080
  end

  test "invalid integers are rejected" do
    assert from([{"PORT", "http"}]) ==
             {:error, "PORT must be an integer between 1 and 65535, got: http"}

    assert {:error, _} = from([{"DB_PORT", "0"}])
    assert {:error, _} = from([{"DB_POOL_SIZE", "-1"}])
    # Like Gleam's `int.parse`: no surrounding whitespace, no decimals.
    assert {:error, _} = from([{"PORT", " 9000"}])
    assert {:error, _} = from([{"PORT", "9000.0"}])
    assert {:ok, %Config{port: 9000}} = from([{"PORT", "+9000"}])
  end

  test "DEMO_MODE and COOKIE_SECURE" do
    {:ok, config} = from([{"DEMO_MODE", "true"}, {"COOKIE_SECURE", "1"}])
    assert config.demo_mode
    assert config.cookie_secure

    {:ok, config} = from([{"DEMO_MODE", "0"}, {"COOKIE_SECURE", "FALSE"}])
    refute config.demo_mode
    refute config.cookie_secure

    assert from([{"DEMO_MODE", "yes"}]) ==
             {:error, "DEMO_MODE must be true, false, 1 or 0, got: yes"}
  end

  test "production defaults to secure cookies" do
    {:ok, config} = from([{"APP_ENV", "production"}])
    assert config.app_env == "production"
    assert config.cookie_secure

    # An explicit COOKIE_SECURE wins, for example behind a TLS-less test proxy.
    {:ok, config} = from([{"APP_ENV", "production"}, {"COOKIE_SECURE", "false"}])
    refute config.cookie_secure
  end

  test "production requires a strong secret" do
    assert Config.check_production(production([])) ==
             {:error, "SECRET_KEY_BASE must be set when APP_ENV=production"}

    assert Config.check_production(production([{"SECRET_KEY_BASE", "short"}])) ==
             {:error,
              "SECRET_KEY_BASE must be at least 32 characters long when APP_ENV=production"}

    assert {:error, _} =
             Config.check_production(
               production([{"SECRET_KEY_BASE", Config.insecure_development_secret()}])
             )

    assert Config.check_production(production([{"SECRET_KEY_BASE", @strong_secret}])) == :ok
  end

  test "other environments skip the secret check" do
    {:ok, config} = from([])
    assert Config.check_production(config) == :ok

    {:ok, config} =
      from([{"APP_ENV", "staging"}, {"SECRET_KEY_BASE", Config.insecure_development_secret()}])

    assert Config.check_production(config) == :ok
  end

  test "production refuses demo mode" do
    secret = {"SECRET_KEY_BASE", @strong_secret}
    refused = {:error, "DEMO_MODE must not be enabled when APP_ENV=production"}
    assert Config.check_production(production([secret, {"DEMO_MODE", "true"}])) == refused
    assert Config.check_production(production([secret, {"DEMO_MODE", "1"}])) == refused
    assert Config.check_production(production([secret, {"DEMO_MODE", "false"}])) == :ok
    # A bad secret is still reported first, with its usual message.
    assert Config.check_production(production([{"DEMO_MODE", "true"}])) ==
             {:error, "SECRET_KEY_BASE must be set when APP_ENV=production"}
  end

  test "other environments allow demo mode" do
    {:ok, config} = from([{"DEMO_MODE", "true"}])
    assert config.app_env == "development"
    assert Config.check_production(config) == :ok

    {:ok, config} = from([{"APP_ENV", "staging"}, {"DEMO_MODE", "true"}])
    assert Config.check_production(config) == :ok
  end

  # Alert delivery ------------------------------------------------------------

  test "VAPID keys are validated and matched" do
    {:ok, config} = from([{"VAPID_PUBLIC_KEY", @public_key}, {"VAPID_PRIVATE_KEY", @private_key}])
    assert {:configured, keypair} = config.vapid
    assert Vapid.public_key_base64url(keypair) == @public_key
    assert Vapid.private_key_base64url(keypair) == @private_key

    # Padded base64url is accepted too.
    {:ok, config} =
      from([{"VAPID_PUBLIC_KEY", @public_key <> "="}, {"VAPID_PRIVATE_KEY", @private_key <> "="}])

    assert {:configured, _} = config.vapid
  end

  test "VAPID keys must come in pairs" do
    assert from([{"VAPID_PUBLIC_KEY", @public_key}]) ==
             {:error, "VAPID_PRIVATE_KEY must be set together with VAPID_PUBLIC_KEY"}

    assert from([{"APP_ENV", "production"}, {"VAPID_PRIVATE_KEY", @private_key}]) ==
             {:error, "VAPID_PUBLIC_KEY must be set together with VAPID_PRIVATE_KEY"}
  end

  test "VAPID keys must match" do
    assert from([{"VAPID_PUBLIC_KEY", @other_public_key}, {"VAPID_PRIVATE_KEY", @private_key}]) ==
             {:error, "VAPID_PUBLIC_KEY does not match VAPID_PRIVATE_KEY"}
  end

  test "VAPID keys must have the right size and encoding" do
    with_keys = fn public, private ->
      from([{"VAPID_PUBLIC_KEY", public}, {"VAPID_PRIVATE_KEY", private}])
    end

    assert with_keys.(String.slice(@public_key, 0..-5//1), @private_key) ==
             {:error, "VAPID_PUBLIC_KEY must decode to 65 bytes, got 62"}

    assert with_keys.(@public_key, @private_key <> "AAAA") ==
             {:error, "VAPID_PRIVATE_KEY must decode to 32 bytes, got 35"}

    # Standard base64 characters are not base64url.
    assert with_keys.(String.replace(@public_key, "_", "/"), @private_key) ==
             {:error, "VAPID_PUBLIC_KEY must be base64url encoded"}

    # A zero scalar is not a private key.
    assert with_keys.(@public_key, String.duplicate("A", 43)) ==
             {:error, "VAPID_PRIVATE_KEY is not a valid P-256 private key"}
  end

  test "production without VAPID disables Web Push" do
    {:ok, config} = from([{"APP_ENV", "production"}])
    assert config.vapid == :disabled
    refute config.allow_insecure_delivery_urls

    # Web Push stays optional: the production checks still pass.
    {:ok, config} = from([{"APP_ENV", "production"}, {"SECRET_KEY_BASE", @strong_secret}])
    assert Config.check_production(config) == :ok
  end

  test "VAPID_SUBJECT" do
    {:ok, config} = from([{"VAPID_SUBJECT", "https://pets.example.com/contact"}])
    assert config.vapid_subject == "https://pets.example.com/contact"

    {:ok, config} = from([{"VAPID_SUBJECT", "mailto:ops@example.com"}])
    assert config.vapid_subject == "mailto:ops@example.com"

    for subject <- ["http://example.com", "ops@example.com", "mailto:", "https://"] do
      assert {:error, message} = from([{"VAPID_SUBJECT", subject}])
      assert String.starts_with?(message, "VAPID_SUBJECT must be"), subject
    end
  end

  test "delivery settings" do
    {:ok, config} =
      from([
        {"DELIVERY_RETRY_BASE_MS", "150"},
        {"DELIVERY_MAX_ATTEMPTS", "3"},
        {"DELIVERY_POLL_MS", "100"},
        {"ALLOW_INSECURE_DELIVERY_URLS", "false"}
      ])

    assert config.delivery_retry_base_ms == 150
    assert config.delivery_max_attempts == 3
    assert config.delivery_poll_ms == 100
    refute config.allow_insecure_delivery_urls

    # Production may opt in to http:// receivers explicitly.
    {:ok, config} = from([{"APP_ENV", "production"}, {"ALLOW_INSECURE_DELIVERY_URLS", "1"}])
    assert config.allow_insecure_delivery_urls

    assert from([{"DELIVERY_RETRY_BASE_MS", "49"}]) ==
             {:error, "DELIVERY_RETRY_BASE_MS must be an integer between 50 and 60000, got: 49"}

    assert from([{"DELIVERY_MAX_ATTEMPTS", "21"}]) ==
             {:error, "DELIVERY_MAX_ATTEMPTS must be an integer between 1 and 20, got: 21"}

    assert from([{"DELIVERY_MAX_ATTEMPTS", "0"}]) ==
             {:error, "DELIVERY_MAX_ATTEMPTS must be an integer between 1 and 20, got: 0"}

    assert from([{"DELIVERY_POLL_MS", "60001"}]) ==
             {:error, "DELIVERY_POLL_MS must be an integer between 50 and 60000, got: 60001"}

    assert {:error, _} = from([{"ALLOW_INSECURE_DELIVERY_URLS", "yes"}])
  end

  # Not in the Gleam suite ------------------------------------------------------

  test "ADMIN_EMAILS is a trimmed, normalised, deduplicated list" do
    {:ok, config} =
      from([{"ADMIN_EMAILS", "  Ops@Example.com , second@example.org,ops@example.com,,"}])

    assert config.admin_emails == ["ops@example.com", "second@example.org"]

    {:ok, config} = from([{"ADMIN_EMAILS", "solo@example.com"}])
    assert config.admin_emails == ["solo@example.com"]

    # Duplicates keep the position of their first occurrence.
    {:ok, config} = from([{"ADMIN_EMAILS", "b@example.com,a@example.com,B@EXAMPLE.COM"}])
    assert config.admin_emails == ["b@example.com", "a@example.com"]
  end

  test "ADMIN_EMAILS without entries means no admins" do
    for raw <- ["", ",", ", ", " , ,\t", "   "] do
      assert {:ok, %Config{admin_emails: []}} = from([{"ADMIN_EMAILS", raw}]), inspect(raw)
    end

    assert {:ok, %Config{admin_emails: []}} = from([])
  end

  test "ADMIN_EMAILS rejects invalid emails" do
    assert from([{"ADMIN_EMAILS", "ops@example.com, not-an-email"}]) ==
             {:error, "ADMIN_EMAILS contains an invalid email: not-an-email"}

    assert from([{"ADMIN_EMAILS", "ops@example"}]) ==
             {:error, "ADMIN_EMAILS contains an invalid email: ops@example"}

    assert from([{"ADMIN_EMAILS", "two words@example.com"}]) ==
             {:error, "ADMIN_EMAILS contains an invalid email: two words@example.com"}

    # Semicolons are not separators: the whole entry is one invalid email.
    assert from([{"ADMIN_EMAILS", "a@example.com;b@example.com"}]) ==
             {:error, "ADMIN_EMAILS contains an invalid email: a@example.com;b@example.com"}
  end

  test "ADMIN_EMAILS reaches the request context as a set" do
    {:ok, config} = from([{"ADMIN_EMAILS", "Ops@Example.com,ops@example.com"}])
    context = PetTracker.Context.new(config, "key", nil)

    assert context.admin_emails == MapSet.new(["ops@example.com"])
    assert PetTracker.Context.admin_email?(context, "ops@example.com")
    refute PetTracker.Context.admin_email?(context, "other@example.com")
    # Lookups take normalised emails, as registration produces them.
    refute PetTracker.Context.admin_email?(context, "Ops@Example.com")
  end
end
