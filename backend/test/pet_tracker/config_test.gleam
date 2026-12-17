import gleam/dict
import gleam/list
import gleam/option.{None, Some}
import gleam/string
import pet_tracker/config.{type Config, Config}
import pet_tracker/domain/vapid

fn lookup_from(
  pairs: List(#(String, String)),
) -> fn(String) -> Result(String, Nil) {
  let vars = dict.from_list(pairs)
  fn(name) { dict.get(vars, name) }
}

pub fn defaults_test() {
  assert config.from_lookup(lookup_from([]))
    == Ok(Config(
      port: 8080,
      db_host: "localhost",
      db_port: 5432,
      db_name: "pet_tracker",
      db_user: "pet_tracker",
      db_password: None,
      db_pool_size: 10,
      secret_key_base: None,
      app_env: "development",
      demo_mode: False,
      cookie_secure: False,
      vapid: config.VapidEphemeral,
      vapid_subject: "mailto:alerts@pet-tracker.local",
      delivery_retry_base_ms: 2000,
      delivery_max_attempts: 5,
      delivery_poll_ms: 1000,
      allow_insecure_delivery_urls: True,
    ))
}

pub fn overrides_test() {
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("PORT", "9000"),
        #("DB_HOST", "db"),
        #("DB_PASSWORD", "secret"),
        #("DB_POOL_SIZE", "4"),
        #("SECRET_KEY_BASE", "key"),
      ]),
    )
  assert config.port == 9000
  assert config.db_host == "db"
  assert config.db_password == Some("secret")
  assert config.db_pool_size == 4
  assert config.secret_key_base == Some("key")
}

pub fn empty_values_are_unset_test() {
  let assert Ok(config) =
    config.from_lookup(lookup_from([#("DB_PASSWORD", ""), #("PORT", "")]))
  assert config.db_password == None
  assert config.port == 8080
}

pub fn invalid_integers_are_rejected_test() {
  assert config.from_lookup(lookup_from([#("PORT", "http")]))
    == Error("PORT must be an integer between 1 and 65535, got: http")
  let assert Error(_) = config.from_lookup(lookup_from([#("DB_PORT", "0")]))
  let assert Error(_) =
    config.from_lookup(lookup_from([#("DB_POOL_SIZE", "-1")]))
}

pub fn demo_mode_and_cookie_secure_test() {
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([#("DEMO_MODE", "true"), #("COOKIE_SECURE", "1")]),
    )
  assert config.demo_mode
  assert config.cookie_secure
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([#("DEMO_MODE", "0"), #("COOKIE_SECURE", "FALSE")]),
    )
  assert !config.demo_mode
  assert !config.cookie_secure
  assert config.from_lookup(lookup_from([#("DEMO_MODE", "yes")]))
    == Error("DEMO_MODE must be true, false, 1 or 0, got: yes")
}

pub fn production_defaults_to_secure_cookies_test() {
  let assert Ok(config) =
    config.from_lookup(lookup_from([#("APP_ENV", "production")]))
  assert config.app_env == "production"
  assert config.cookie_secure
  // An explicit COOKIE_SECURE wins, for example behind a TLS-less test proxy.
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([#("APP_ENV", "production"), #("COOKIE_SECURE", "false")]),
    )
  assert !config.cookie_secure
}

fn production(secret: List(#(String, String))) -> Config {
  let assert Ok(config) =
    config.from_lookup(lookup_from([#("APP_ENV", "production"), ..secret]))
  config
}

pub fn production_requires_a_strong_secret_test() {
  let assert Error(message) = config.check_production(production([]))
  assert message == "SECRET_KEY_BASE must be set when APP_ENV=production"

  let assert Error(message) =
    config.check_production(production([#("SECRET_KEY_BASE", "short")]))
  assert message
    == "SECRET_KEY_BASE must be at least 32 characters long when APP_ENV=production"

  let assert Error(_) =
    config.check_production(
      production([#("SECRET_KEY_BASE", config.insecure_development_secret)]),
    )

  assert config.check_production(
      production([
        #("SECRET_KEY_BASE", "0123456789abcdef0123456789abcdef"),
      ]),
    )
    == Ok(Nil)
}

pub fn other_environments_skip_the_secret_check_test() {
  let assert Ok(config) = config.from_lookup(lookup_from([]))
  assert config.check_production(config) == Ok(Nil)
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("APP_ENV", "staging"),
        #("SECRET_KEY_BASE", config.insecure_development_secret),
      ]),
    )
  assert config.check_production(config) == Ok(Nil)
}

pub fn production_refuses_demo_mode_test() {
  let secret = #("SECRET_KEY_BASE", "0123456789abcdef0123456789abcdef")
  let refused = Error("DEMO_MODE must not be enabled when APP_ENV=production")
  assert config.check_production(production([secret, #("DEMO_MODE", "true")]))
    == refused
  assert config.check_production(production([secret, #("DEMO_MODE", "1")]))
    == refused
  assert config.check_production(production([secret, #("DEMO_MODE", "false")]))
    == Ok(Nil)
  // A bad secret is still reported first, with its usual message.
  assert config.check_production(production([#("DEMO_MODE", "true")]))
    == Error("SECRET_KEY_BASE must be set when APP_ENV=production")
}

pub fn other_environments_allow_demo_mode_test() {
  let assert Ok(config) =
    config.from_lookup(lookup_from([#("DEMO_MODE", "true")]))
  assert config.app_env == "development"
  assert config.check_production(config) == Ok(Nil)
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([#("APP_ENV", "staging"), #("DEMO_MODE", "true")]),
    )
  assert config.check_production(config) == Ok(Nil)
}

// Alert delivery ------------------------------------------------------------------

/// The application server key pair of RFC 8291, Appendix A.
const public_key = "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"

const private_key = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"

/// A valid public key that belongs to another private key (the RFC's user
/// agent key).
const other_public_key = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"

pub fn vapid_keys_are_validated_and_matched_test() {
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("VAPID_PUBLIC_KEY", public_key),
        #("VAPID_PRIVATE_KEY", private_key),
      ]),
    )
  let assert config.VapidConfigured(keypair) = config.vapid
  assert vapid.public_key_base64url(keypair) == public_key
  assert vapid.private_key_base64url(keypair) == private_key

  // Padded base64url is accepted too.
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("VAPID_PUBLIC_KEY", public_key <> "="),
        #("VAPID_PRIVATE_KEY", private_key <> "="),
      ]),
    )
  let assert config.VapidConfigured(_) = config.vapid
}

pub fn vapid_keys_must_come_in_pairs_test() {
  assert config.from_lookup(lookup_from([#("VAPID_PUBLIC_KEY", public_key)]))
    == Error("VAPID_PRIVATE_KEY must be set together with VAPID_PUBLIC_KEY")
  assert config.from_lookup(
      lookup_from([
        #("APP_ENV", "production"),
        #("VAPID_PRIVATE_KEY", private_key),
      ]),
    )
    == Error("VAPID_PUBLIC_KEY must be set together with VAPID_PRIVATE_KEY")
}

pub fn vapid_keys_must_match_test() {
  assert config.from_lookup(
      lookup_from([
        #("VAPID_PUBLIC_KEY", other_public_key),
        #("VAPID_PRIVATE_KEY", private_key),
      ]),
    )
    == Error("VAPID_PUBLIC_KEY does not match VAPID_PRIVATE_KEY")
}

pub fn vapid_keys_must_have_the_right_size_and_encoding_test() {
  let with = fn(public, private) {
    config.from_lookup(
      lookup_from([
        #("VAPID_PUBLIC_KEY", public),
        #("VAPID_PRIVATE_KEY", private),
      ]),
    )
  }
  assert with(string.drop_end(public_key, 4), private_key)
    == Error("VAPID_PUBLIC_KEY must decode to 65 bytes, got 62")
  assert with(public_key, private_key <> "AAAA")
    == Error("VAPID_PRIVATE_KEY must decode to 32 bytes, got 35")
  // Standard base64 characters are not base64url.
  assert with(string.replace(public_key, "_", "/"), private_key)
    == Error("VAPID_PUBLIC_KEY must be base64url encoded")
  // A zero scalar is not a private key.
  assert with(public_key, string.repeat("A", 43))
    == Error("VAPID_PRIVATE_KEY is not a valid P-256 private key")
}

pub fn production_without_vapid_disables_web_push_test() {
  let assert Ok(config) =
    config.from_lookup(lookup_from([#("APP_ENV", "production")]))
  assert config.vapid == config.VapidDisabled
  assert !config.allow_insecure_delivery_urls
  // Web Push stays optional: the production checks still pass.
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("APP_ENV", "production"),
        #("SECRET_KEY_BASE", "0123456789abcdef0123456789abcdef"),
      ]),
    )
  assert config.check_production(config) == Ok(Nil)
}

pub fn vapid_subject_test() {
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([#("VAPID_SUBJECT", "https://pets.example.com/contact")]),
    )
  assert config.vapid_subject == "https://pets.example.com/contact"
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([#("VAPID_SUBJECT", "mailto:ops@example.com")]),
    )
  assert config.vapid_subject == "mailto:ops@example.com"
  ["http://example.com", "ops@example.com", "mailto:", "https://"]
  |> list.each(fn(subject) {
    let assert Error(message) =
      config.from_lookup(lookup_from([#("VAPID_SUBJECT", subject)]))
    assert string.starts_with(message, "VAPID_SUBJECT must be") as subject
  })
}

pub fn delivery_settings_test() {
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("DELIVERY_RETRY_BASE_MS", "150"),
        #("DELIVERY_MAX_ATTEMPTS", "3"),
        #("DELIVERY_POLL_MS", "100"),
        #("ALLOW_INSECURE_DELIVERY_URLS", "false"),
      ]),
    )
  assert config.delivery_retry_base_ms == 150
  assert config.delivery_max_attempts == 3
  assert config.delivery_poll_ms == 100
  assert !config.allow_insecure_delivery_urls
  // Production may opt in to http:// receivers explicitly.
  let assert Ok(config) =
    config.from_lookup(
      lookup_from([
        #("APP_ENV", "production"),
        #("ALLOW_INSECURE_DELIVERY_URLS", "1"),
      ]),
    )
  assert config.allow_insecure_delivery_urls

  assert config.from_lookup(lookup_from([#("DELIVERY_RETRY_BASE_MS", "49")]))
    == Error(
      "DELIVERY_RETRY_BASE_MS must be an integer between 50 and 60000, got: 49",
    )
  assert config.from_lookup(lookup_from([#("DELIVERY_MAX_ATTEMPTS", "21")]))
    == Error(
      "DELIVERY_MAX_ATTEMPTS must be an integer between 1 and 20, got: 21",
    )
  assert config.from_lookup(lookup_from([#("DELIVERY_MAX_ATTEMPTS", "0")]))
    == Error(
      "DELIVERY_MAX_ATTEMPTS must be an integer between 1 and 20, got: 0",
    )
  assert config.from_lookup(lookup_from([#("DELIVERY_POLL_MS", "60001")]))
    == Error(
      "DELIVERY_POLL_MS must be an integer between 50 and 60000, got: 60001",
    )
  let assert Error(_) =
    config.from_lookup(lookup_from([#("ALLOW_INSECURE_DELIVERY_URLS", "yes")]))
}
