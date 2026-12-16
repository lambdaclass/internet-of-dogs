import gleam/dict
import gleam/option.{None, Some}
import pet_tracker/config.{type Config, Config}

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
