defmodule InternetOfDogs.ConfigTest do
  @moduledoc "Tests for `InternetOfDogs.Config`."

  use ExUnit.Case, async: true

  alias InternetOfDogs.Config
  alias InternetOfDogs.Domain.Vapid

  # The application server key pair of RFC 8291, Appendix A.
  @public_key "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
  @private_key "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"

  # A valid public key that belongs to another private key (the RFC's user
  # agent key).
  @other_public_key "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"

  @strong_secret "0123456789abcdef0123456789abcdef"

  # What every production configuration needs besides a strong secret: a
  # sign-in provider (Google here) and an https:// PUBLIC_BASE_URL.
  @signable [
    {"GOOGLE_CLIENT_ID", "client.apps.googleusercontent.com"},
    {"GOOGLE_CLIENT_SECRET", "gsecret"},
    {"PUBLIC_BASE_URL", "https://pets.example.com"}
  ]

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
                db_name: "internet_of_dogs",
                db_user: "internet_of_dogs",
                db_password: nil,
                db_pool_size: 10,
                secret_key_base: nil,
                app_env: "development",
                demo_mode: false,
                cookie_secure: false,
                vapid: :ephemeral,
                vapid_subject: "mailto:alerts@internet-of-dogs.local",
                delivery_retry_base_ms: 2000,
                delivery_max_attempts: 5,
                delivery_poll_ms: 1000,
                allow_insecure_delivery_urls: true,
                admin_emails: [],
                public_base_url: "http://localhost:8080",
                google_oauth: nil,
                apple_oauth: nil,
                google_oidc_base_url: nil,
                apple_oidc_base_url: nil,
                dev_auth_enabled: false,
                expo_push_url: "https://exp.host/--/api/v2/push/send",
                expo_access_token: nil,
                community_rate_limits: %{
                  create_report: 10,
                  create_update: 60,
                  flag_report: 30
                },
                request_rate_limits: %{telemetry: 1200, auth: 300},
                cors_allowed_origins: [],
                trusted_proxy_count: 0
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
    # Only a plain integer is read: no surrounding whitespace, no decimals.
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

    assert Config.check_production(production([{"SECRET_KEY_BASE", @strong_secret} | @signable])) ==
             :ok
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

    assert Config.check_production(production([secret, {"DEMO_MODE", "false"} | @signable])) ==
             :ok

    # Refused even with a provider and an https:// base URL.
    assert Config.check_production(production([secret, {"DEMO_MODE", "true"} | @signable])) ==
             refused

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
    {:ok, config} =
      from([{"APP_ENV", "production"}, {"SECRET_KEY_BASE", @strong_secret} | @signable])

    assert config.vapid == :disabled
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

  # Admin accounts --------------------------------------------------------------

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
    context = InternetOfDogs.Context.new(config, "key", nil)

    assert context.admin_emails == MapSet.new(["ops@example.com"])
    assert InternetOfDogs.Context.admin_email?(context, "ops@example.com")
    refute InternetOfDogs.Context.admin_email?(context, "other@example.com")
    # Lookups take normalised emails, as registration produces them.
    refute InternetOfDogs.Context.admin_email?(context, "Ops@Example.com")
  end

  # Sign in with Google and Apple ---------------------------------------------------

  @google_pair [
    {"GOOGLE_CLIENT_ID", "client.apps.googleusercontent.com"},
    {"GOOGLE_CLIENT_SECRET", "gsecret"}
  ]

  defp apple_quad(pem) do
    [
      {"APPLE_CLIENT_ID", "com.example.internetofdogs.web"},
      {"APPLE_TEAM_ID", "ABCDE12345"},
      {"APPLE_KEY_ID", "KEY1234567"},
      {"APPLE_PRIVATE_KEY", pem}
    ]
  end

  test "PUBLIC_BASE_URL defaults to the local listener outside production" do
    assert {:ok, %Config{public_base_url: "http://localhost:8080"}} = from([])
    assert {:ok, %Config{public_base_url: "http://localhost:9000"}} = from([{"PORT", "9000"}])
    assert {:ok, %Config{public_base_url: nil}} = from([{"APP_ENV", "production"}])
  end

  test "PUBLIC_BASE_URL is an origin, trailing slashes removed" do
    for {raw, expected} <- [
          {"https://pets.example.com", "https://pets.example.com"},
          {"https://pets.example.com/", "https://pets.example.com"},
          {" https://pets.example.com// ", "https://pets.example.com"},
          {"http://localhost:18089", "http://localhost:18089"},
          {"http://[::1]:8080/", "http://[::1]:8080"}
        ] do
      assert {:ok, %Config{public_base_url: ^expected}} = from([{"PUBLIC_BASE_URL", raw}]), raw
    end

    for raw <- [
          "pets.example.com",
          "/relative",
          "ftp://pets.example.com",
          "https://",
          "https://pets.example.com/app",
          "https://pets.example.com?x=1",
          "https://pets.example.com#top",
          "https://user:pass@pets.example.com",
          "HTTPS://pets.example.com",
          "javascript:alert(1)"
        ] do
      assert from([{"PUBLIC_BASE_URL", raw}]) ==
               {:error,
                "PUBLIC_BASE_URL must be an absolute http:// or https:// URL without a path, " <>
                  "query, fragment or credentials, got: " <> raw},
             raw
    end
  end

  test "Google sign-in needs both credentials, and gets Google's endpoints" do
    {:ok, config} = from(@google_pair)

    assert config.google_oauth == %{
             client_id: "client.apps.googleusercontent.com",
             client_secret: "gsecret",
             authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
             token_url: "https://oauth2.googleapis.com/token",
             jwks_url: "https://www.googleapis.com/oauth2/v3/certs",
             issuer: "https://accounts.google.com"
           }

    assert config.apple_oauth == nil

    assert from([{"GOOGLE_CLIENT_ID", "id"}]) ==
             {:error, "GOOGLE_CLIENT_SECRET must be set together with GOOGLE_CLIENT_ID"}

    assert from([{"GOOGLE_CLIENT_SECRET", "secret"}]) ==
             {:error, "GOOGLE_CLIENT_ID must be set together with GOOGLE_CLIENT_SECRET"}

    # Blank values count as unset; values are trimmed.
    assert {:ok, %Config{google_oauth: nil}} =
             from([{"GOOGLE_CLIENT_ID", "  "}, {"GOOGLE_CLIENT_SECRET", "\t"}])

    assert {:ok, %Config{google_oauth: %{client_id: "id", client_secret: "s"}}} =
             from([{"GOOGLE_CLIENT_ID", " id "}, {"GOOGLE_CLIENT_SECRET", "s\n"}])
  end

  test "Apple sign-in needs all four variables, and gets Apple's endpoints" do
    pem = InternetOfDogs.OidcFixtures.p256_pem()
    {:ok, config} = from(apple_quad(pem.pkcs8))

    assert config.apple_oauth == %{
             client_id: "com.example.internetofdogs.web",
             team_id: "ABCDE12345",
             key_id: "KEY1234567",
             private_key: pem.scalar,
             authorize_url: "https://appleid.apple.com/auth/authorize",
             token_url: "https://appleid.apple.com/auth/token",
             jwks_url: "https://appleid.apple.com/auth/keys",
             issuer: "https://appleid.apple.com"
           }

    # Escaped newlines and base64-encoded PEM work too.
    escaped = pem.pkcs8 |> String.trim() |> String.replace("\n", "\\n")
    assert {:ok, %Config{apple_oauth: %{private_key: scalar}}} = from(apple_quad(escaped))
    assert scalar == pem.scalar

    assert {:ok, %Config{apple_oauth: %{private_key: ^scalar}}} =
             from(apple_quad(Base.encode64(pem.pkcs8)))
  end

  test "a partial Apple configuration names the missing variable" do
    pem = InternetOfDogs.OidcFixtures.p256_pem().pkcs8
    all = apple_quad(pem)

    for {name, _} <- all do
      assert {:error, message} = from(List.keydelete(all, name, 0)), name
      others = Enum.map_join(List.keydelete(all, name, 0), ", ", &elem(&1, 0))

      assert message ==
               name <>
                 " must be set together with " <> others <> " (Sign in with Apple needs all four)"
    end

    assert {:error, "APPLE_TEAM_ID must be set together with " <> _} =
             from([{"APPLE_CLIENT_ID", "com.example.web"}])
  end

  test "an invalid APPLE_PRIVATE_KEY stops startup" do
    p384 = :public_key.generate_key({:namedCurve, :secp384r1})
    p384_pem = :public_key.pem_encode([:public_key.pem_entry_encode(:PrivateKeyInfo, p384)])

    for key <- ["not a key", p384_pem, Base.encode64("garbage")] do
      assert {:error, "APPLE_PRIVATE_KEY must be a P-256 private key in PEM format" <> _} =
               from(apple_quad(key))
    end
  end

  test "OIDC base URL overrides point every endpoint at a fake provider" do
    pem = InternetOfDogs.OidcFixtures.p256_pem().pkcs8

    {:ok, config} =
      from(
        @google_pair ++
          apple_quad(pem) ++
          [
            {"GOOGLE_OIDC_BASE_URL", "http://host.docker.internal:19090/google/"},
            {"APPLE_OIDC_BASE_URL", "http://host.docker.internal:19090/apple"}
          ]
      )

    assert config.google_oidc_base_url == "http://host.docker.internal:19090/google"
    assert config.apple_oidc_base_url == "http://host.docker.internal:19090/apple"

    assert Map.take(config.google_oauth, [:authorize_url, :token_url, :jwks_url, :issuer]) == %{
             authorize_url: "http://host.docker.internal:19090/google/authorize",
             token_url: "http://host.docker.internal:19090/google/token",
             jwks_url: "http://host.docker.internal:19090/google/jwks",
             issuer: "http://host.docker.internal:19090/google"
           }

    assert config.apple_oauth.issuer == "http://host.docker.internal:19090/apple"
    assert config.apple_oauth.token_url == "http://host.docker.internal:19090/apple/token"

    for bad <- ["idp:19090", "ftp://idp/google", "http://idp/google?x=1", "http://u:p@idp/"] do
      assert {:error, "GOOGLE_OIDC_BASE_URL must be an absolute http:// or https:// URL" <> _} =
               from([{"GOOGLE_OIDC_BASE_URL", bad}]),
             bad
    end
  end

  test "DEV_AUTH_ENABLED" do
    assert {:ok, %Config{dev_auth_enabled: false}} = from([])
    assert {:ok, %Config{dev_auth_enabled: true}} = from([{"DEV_AUTH_ENABLED", "true"}])
    assert {:ok, %Config{dev_auth_enabled: true}} = from([{"DEV_AUTH_ENABLED", "1"}])
    assert {:ok, %Config{dev_auth_enabled: false}} = from([{"DEV_AUTH_ENABLED", "FALSE"}])

    assert from([{"DEV_AUTH_ENABLED", "on"}]) ==
             {:error, "DEV_AUTH_ENABLED must be true, false, 1 or 0, got: on"}
  end

  test "production refuses development sign-in and OIDC endpoint overrides" do
    secret = {"SECRET_KEY_BASE", @strong_secret}

    assert Config.check_production(production([secret, {"DEV_AUTH_ENABLED", "true"}])) ==
             {:error, "DEV_AUTH_ENABLED must not be enabled when APP_ENV=production"}

    # Refused even with a provider and an https:// base URL.
    assert Config.check_production(production([secret, {"DEV_AUTH_ENABLED", "true"} | @signable])) ==
             {:error, "DEV_AUTH_ENABLED must not be enabled when APP_ENV=production"}

    assert Config.check_production(
             production([secret, {"DEV_AUTH_ENABLED", "false"} | @signable])
           ) ==
             :ok

    # Refused with or without credentials, and even with an https:// URL.
    for extra <- [[], @signable] do
      assert Config.check_production(
               production([
                 secret,
                 {"GOOGLE_OIDC_BASE_URL", "https://idp.example/google"} | extra
               ])
             ) == {:error, "GOOGLE_OIDC_BASE_URL must not be set when APP_ENV=production"}

      assert Config.check_production(
               production([secret, {"APPLE_OIDC_BASE_URL", "https://idp.example/apple"} | extra])
             ) == {:error, "APPLE_OIDC_BASE_URL must not be set when APP_ENV=production"}
    end

    # The secret is still checked first.
    assert Config.check_production(production([{"DEV_AUTH_ENABLED", "true"}])) ==
             {:error, "SECRET_KEY_BASE must be set when APP_ENV=production"}
  end

  test "production requires at least one sign-in provider" do
    secret = {"SECRET_KEY_BASE", @strong_secret}
    pem = InternetOfDogs.OidcFixtures.p256_pem().pkcs8

    refused =
      {:error,
       "At least one OAuth provider (Google or Apple) must be configured when APP_ENV=production"}

    # Google and Apple are the only way to sign in: without either, nobody
    # could, whatever else is set.
    assert Config.check_production(production([secret])) == refused

    assert Config.check_production(
             production([secret, {"PUBLIC_BASE_URL", "https://pets.example.com"}])
           ) == refused

    # Blank credentials count as unset.
    assert Config.check_production(
             production([
               secret,
               {"PUBLIC_BASE_URL", "https://pets.example.com"},
               {"GOOGLE_CLIENT_ID", " "},
               {"GOOGLE_CLIENT_SECRET", ""}
             ])
           ) == refused

    # Either provider alone, or both, is enough.
    for providers <- [@google_pair, apple_quad(pem), @google_pair ++ apple_quad(pem)] do
      assert Config.check_production(
               production([secret, {"PUBLIC_BASE_URL", "https://pets.example.com"} | providers])
             ) == :ok
    end

    # The secret and the development switches are still reported first.
    assert Config.check_production(production([])) ==
             {:error, "SECRET_KEY_BASE must be set when APP_ENV=production"}

    assert Config.check_production(production([secret, {"DEMO_MODE", "true"}])) ==
             {:error, "DEMO_MODE must not be enabled when APP_ENV=production"}

    assert Config.check_production(production([secret, {"DEV_AUTH_ENABLED", "true"}])) ==
             {:error, "DEV_AUTH_ENABLED must not be enabled when APP_ENV=production"}

    # Other environments need no provider.
    assert {:ok, config} = from([])
    assert Config.check_production(config) == :ok
  end

  test "production requires an https:// PUBLIC_BASE_URL" do
    secret = {"SECRET_KEY_BASE", @strong_secret}
    pem = InternetOfDogs.OidcFixtures.p256_pem().pkcs8

    refused = {:error, "PUBLIC_BASE_URL must be set to an https:// URL when APP_ENV=production"}

    for providers <- [@google_pair, apple_quad(pem), @google_pair ++ apple_quad(pem)] do
      assert Config.check_production(production([secret | providers])) == refused

      assert Config.check_production(
               production([secret, {"PUBLIC_BASE_URL", "http://pets.example.com"} | providers])
             ) == refused

      assert Config.check_production(
               production([secret, {"PUBLIC_BASE_URL", "https://pets.example.com/"} | providers])
             ) == :ok
    end

    # The missing provider is reported before the base URL.
    assert Config.check_production(
             production([secret, {"PUBLIC_BASE_URL", "http://pets.example.com"}])
           ) ==
             {:error,
              "At least one OAuth provider (Google or Apple) must be configured when APP_ENV=production"}
  end

  test "development allows overrides, development sign-in and plain-HTTP base URLs" do
    {:ok, config} =
      from(
        @google_pair ++
          [
            {"DEV_AUTH_ENABLED", "true"},
            {"GOOGLE_OIDC_BASE_URL", "http://127.0.0.1:19090/google"}
          ]
      )

    assert Config.check_production(config) == :ok

    {:ok, config} = from([{"APP_ENV", "staging"}, {"DEV_AUTH_ENABLED", "true"} | @google_pair])
    assert Config.check_production(config) == :ok
  end

  # Native mobile push (Expo) ---------------------------------------------------

  test "EXPO_PUSH_URL defaults to the Expo Push API" do
    assert Config.default_expo_push_url() == "https://exp.host/--/api/v2/push/send"
    assert {:ok, %Config{expo_push_url: url}} = from([])
    assert url == Config.default_expo_push_url()
    # Also in production, where http:// delivery URLs are refused by default.
    assert {:ok, %Config{expo_push_url: ^url}} = from([{"APP_ENV", "production"}])
    assert {:ok, %Config{expo_push_url: ^url}} = from([{"EXPO_PUSH_URL", ""}])
  end

  test "EXPO_PUSH_URL can point at another receiver" do
    for {raw, expected} <- [
          {"https://push.example.com/--/api/v2/push/send",
           "https://push.example.com/--/api/v2/push/send"},
          {"  https://push.example.com:8443/send?x=1 ", "https://push.example.com:8443/send?x=1"},
          {"http://host.docker.internal:19099/expo", "http://host.docker.internal:19099/expo"}
        ] do
      assert {:ok, %Config{expo_push_url: ^expected}} = from([{"EXPO_PUSH_URL", raw}]), raw
    end
  end

  test "EXPO_PUSH_URL follows the delivery URL rules" do
    for {raw, message} <- [
          {"exp.host/--/api/v2/push/send", "must start with http:// or https://"},
          {"ftp://exp.host/send", "must start with http:// or https://"},
          {"https://", "must include a host"},
          {"https://user:pw@exp.host/send", "must not include credentials"},
          {"https://exp.host/send#x", "must not include a fragment"},
          {"https://exp.host/push send", "must not contain whitespace or control characters"},
          {"https://exp.host:70000/send", "has an invalid port"}
        ] do
      assert from([{"EXPO_PUSH_URL", raw}]) ==
               {:error, "EXPO_PUSH_URL " <> message <> ", got: " <> raw},
             raw
    end
  end

  test "EXPO_PUSH_URL must be https:// unless insecure delivery URLs are allowed" do
    http = "http://expo.test/send"

    assert from([{"EXPO_PUSH_URL", http}, {"ALLOW_INSECURE_DELIVERY_URLS", "false"}]) ==
             {:error, "EXPO_PUSH_URL must start with https://, got: " <> http}

    assert from([{"APP_ENV", "production"}, {"EXPO_PUSH_URL", http}]) ==
             {:error, "EXPO_PUSH_URL must start with https://, got: " <> http}

    # Production may opt in explicitly, like for webhooks and push endpoints.
    assert {:ok, %Config{expo_push_url: ^http}} =
             from([
               {"APP_ENV", "production"},
               {"ALLOW_INSECURE_DELIVERY_URLS", "true"},
               {"EXPO_PUSH_URL", http}
             ])

    assert {:ok, %Config{expo_push_url: "https://expo.test/send"}} =
             from([{"EXPO_PUSH_URL", "https://expo.test/send"}, {"APP_ENV", "production"}])
  end

  test "EXPO_ACCESS_TOKEN is optional and trimmed" do
    assert {:ok, %Config{expo_access_token: nil}} = from([])
    assert {:ok, %Config{expo_access_token: nil}} = from([{"EXPO_ACCESS_TOKEN", ""}])
    assert {:ok, %Config{expo_access_token: nil}} = from([{"EXPO_ACCESS_TOKEN", "  \n"}])

    assert {:ok, %Config{expo_access_token: "expo-AbC_123.xyz"}} =
             from([{"EXPO_ACCESS_TOKEN", " expo-AbC_123.xyz\n"}])
  end

  test "EXPO_ACCESS_TOKEN must be a single header-safe word, and is never echoed" do
    for raw <- ["two words", "line\nbreak", "tab\there", "ünïcode", "nul\0byte"] do
      assert {:error, message} = from([{"EXPO_ACCESS_TOKEN", raw}]), inspect(raw)

      assert message ==
               "EXPO_ACCESS_TOKEN must be printable ASCII without whitespace or control characters"

      refute message =~ raw
    end
  end

  test "the Lost & Found limits and the proxy count" do
    {:ok, config} =
      from([
        {"COMMUNITY_REPORTS_PER_HOUR", "1"},
        {"COMMUNITY_UPDATES_PER_HOUR", "2"},
        {"COMMUNITY_FLAGS_PER_HOUR", "3"},
        {"TRUSTED_PROXY_COUNT", "2"}
      ])

    assert config.community_rate_limits == %{create_report: 1, create_update: 2, flag_report: 3}
    assert config.trusted_proxy_count == 2

    context = InternetOfDogs.Context.new(config, @strong_secret, nil)
    assert context.community_rate_limits == config.community_rate_limits
    assert context.trusted_proxy_count == 2

    assert {:error, "COMMUNITY_REPORTS_PER_HOUR must be" <> _} =
             from([{"COMMUNITY_REPORTS_PER_HOUR", "0"}])

    assert {:error, "TRUSTED_PROXY_COUNT must be" <> _} = from([{"TRUSTED_PROXY_COUNT", "-1"}])

    # Production sits behind the proxy that terminates TLS; elsewhere the
    # header would let a client choose its address.
    assert production([]).trusted_proxy_count == 1
    assert production([{"TRUSTED_PROXY_COUNT", "0"}]).trusted_proxy_count == 0
  end

  test "the per-minute limits of uploads and sign-in" do
    {:ok, config} =
      from([{"TELEMETRY_UPLOADS_PER_MINUTE", "5"}, {"AUTH_REQUESTS_PER_MINUTE", "7"}])

    assert config.request_rate_limits == %{telemetry: 5, auth: 7}
    context = InternetOfDogs.Context.new(config, @strong_secret, nil)
    assert context.request_rate_limits == config.request_rate_limits

    # A limit cannot be turned off by accident.
    for name <- ["TELEMETRY_UPLOADS_PER_MINUTE", "AUTH_REQUESTS_PER_MINUTE"],
        value <- ["0", "-1", "many"] do
      assert from([{name, value}]) ==
               {:error, "#{name} must be an integer between 1 and 1000000, got: #{value}"}
    end
  end

  test "CORS_ALLOWED_ORIGINS is a list of origins, stored as browsers write them" do
    {:ok, config} =
      from([
        {"CORS_ALLOWED_ORIGINS",
         " https://App.Example.com , http://localhost:5173,, https://a.example:8443," <>
           "https://b.example:443/,http://c.example:80,https://[::1]:3000,https://app.example.com"}
      ])

    origins = [
      "https://app.example.com",
      "http://localhost:5173",
      "https://a.example:8443",
      "https://b.example",
      "http://c.example",
      "https://[::1]:3000"
    ]

    assert config.cors_allowed_origins == origins
    context = InternetOfDogs.Context.new(config, @strong_secret, nil)
    assert context.cors_allowed_origins == origins
  end

  test "CORS_ALLOWED_ORIGINS denies everyone by default, in production too" do
    for value <- [nil, "", " ", " , ,"] do
      pairs = if value, do: [{"CORS_ALLOWED_ORIGINS", value}], else: []
      assert {:ok, %Config{cors_allowed_origins: []}} = from(pairs)
      assert production(pairs).cors_allowed_origins == []
    end
  end

  test "CORS_ALLOWED_ORIGINS refuses wildcards and anything that is not an origin" do
    for entry <- [
          "*",
          "null",
          "https://*",
          "https://*.example.com",
          "app.example.com",
          "//app.example.com",
          "ftp://app.example.com",
          "file:///index.html",
          "https://",
          "https://app.example.com/path",
          "https://app.example.com?x=1",
          "https://app.example.com#x",
          "https://user@app.example.com",
          "https://app.example.com:0",
          "https://app.example.com:65536",
          "https://app.example.com:http",
          "https://app example.com",
          "https://münchen.example"
        ] do
      assert {:error, message} =
               from([{"CORS_ALLOWED_ORIGINS", "https://ok.example, " <> entry}]),
             entry

      assert message ==
               "CORS_ALLOWED_ORIGINS must list http:// or https:// origins " <>
                 "(scheme://host[:port], without a path or wildcard), got: " <> entry
    end
  end

  test "the Expo settings reach the delivery worker" do
    {:ok, config} =
      from([
        {"EXPO_PUSH_URL", "https://expo.test/send"},
        {"EXPO_ACCESS_TOKEN", "secret-token"}
      ])

    settings = InternetOfDogs.DeliveryWorker.settings(config, nil)
    assert settings.expo_push_url == "https://expo.test/send"
    assert settings.expo_access_token == "secret-token"

    {:ok, config} = from([])
    settings = InternetOfDogs.DeliveryWorker.settings(config, nil)
    assert settings.expo_push_url == "https://exp.host/--/api/v2/push/send"
    assert settings.expo_access_token == nil
  end

  test "the sign-in settings reach the request context" do
    {:ok, config} =
      from([
        {"PUBLIC_BASE_URL", "https://pets.example.com"},
        {"DEV_AUTH_ENABLED", "1"} | @google_pair
      ])

    context = InternetOfDogs.Context.new(config, "key", nil)
    assert context.app_env == "development"
    assert context.public_base_url == "https://pets.example.com"
    assert context.google_oauth == config.google_oauth
    assert context.apple_oauth == nil
    assert context.dev_auth_enabled
  end
end
