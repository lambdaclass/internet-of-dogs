//// Runtime configuration read from environment variables.

import envoy
import gleam/int
import gleam/option.{type Option, None, Some}
import gleam/result
import gleam/string
import pet_tracker/domain/vapid.{type KeyPair}

/// The `SECRET_KEY_BASE` shipped in `docker-compose.yml` for local
/// development. Production refuses to start with it.
pub const insecure_development_secret = "dev-only-insecure-secret-key-base-0123456789abcdef0123456789abcdef"

/// Shortest `SECRET_KEY_BASE` accepted in production.
pub const min_production_secret_length = 32

pub type Config {
  Config(
    port: Int,
    db_host: String,
    db_port: Int,
    db_name: String,
    db_user: String,
    db_password: Option(String),
    db_pool_size: Int,
    /// `None` when `SECRET_KEY_BASE` is unset; a random key is used instead
    /// (never in production, see `check_production`).
    secret_key_base: Option(String),
    /// `APP_ENV`, `"development"` by default. `"production"` enables the
    /// startup checks of `check_production` and secure cookies.
    app_env: String,
    /// `DEMO_MODE`: advertised to the dashboard by `GET /api/v1/auth/me`;
    /// enables `GET /api/v1/auth/demo-accounts` and the demo user switcher.
    /// Refused in production (see `check_production`).
    demo_mode: Bool,
    /// `COOKIE_SECURE`: whether the session cookie gets the `Secure`
    /// attribute. Defaults to `True` in production, `False` otherwise.
    cookie_secure: Bool,
    /// The VAPID key pair that signs Web Push messages
    /// (`VAPID_PUBLIC_KEY` / `VAPID_PRIVATE_KEY`).
    vapid: Vapid,
    /// `VAPID_SUBJECT`: the `mailto:` or `https://` contact sent to push
    /// services in every VAPID JWT.
    vapid_subject: String,
    /// `DELIVERY_RETRY_BASE_MS`: the first retry delay of an alert delivery;
    /// each further retry doubles it (capped at 5 minutes).
    delivery_retry_base_ms: Int,
    /// `DELIVERY_MAX_ATTEMPTS`: attempts per delivery before it is dead
    /// lettered.
    delivery_max_attempts: Int,
    /// `DELIVERY_POLL_MS`: how often the delivery worker looks for due
    /// deliveries (retries, and rows left over from a restart).
    delivery_poll_ms: Int,
    /// `ALLOW_INSECURE_DELIVERY_URLS`: whether webhook URLs and push
    /// endpoints may use `http://`. Defaults to `False` in production.
    allow_insecure_delivery_urls: Bool,
  )
}

/// Where the VAPID key pair comes from.
pub type Vapid {
  /// Both keys are set, and they belong together.
  VapidConfigured(KeyPair)
  /// Neither key is set outside production: a random key pair is generated
  /// at startup. Browsers must subscribe again after every restart.
  VapidEphemeral
  /// Neither key is set in production: Web Push is disabled and
  /// `GET /api/v1/push/vapid-public-key` answers `503`.
  VapidDisabled
}

/// Load configuration from the process environment.
pub fn load() -> Result(Config, String) {
  from_lookup(envoy.get)
}

/// Build configuration from an arbitrary variable lookup function, which keeps
/// parsing testable without touching the real environment. Variables set to
/// an empty string are treated as unset.
pub fn from_lookup(
  lookup: fn(String) -> Result(String, Nil),
) -> Result(Config, String) {
  let lookup = fn(name) {
    case lookup(name) {
      Ok("") -> Error(Nil)
      other -> other
    }
  }
  let string = fn(name, default) { lookup(name) |> result.unwrap(default) }
  let optional = fn(name) { lookup(name) |> option.from_result }

  use port <- result.try(int_var(lookup, "PORT", 8080, min: 1, max: 65_535))
  use db_port <- result.try(int_var(
    lookup,
    "DB_PORT",
    5432,
    min: 1,
    max: 65_535,
  ))
  use db_pool_size <- result.try(int_var(
    lookup,
    "DB_POOL_SIZE",
    10,
    min: 1,
    max: 1000,
  ))
  let app_env = string("APP_ENV", "development")
  use demo_mode <- result.try(bool_var(lookup, "DEMO_MODE", False))
  use cookie_secure <- result.try(bool_var(
    lookup,
    "COOKIE_SECURE",
    app_env == "production",
  ))
  use vapid_keys <- result.try(vapid_setting(
    lookup("VAPID_PUBLIC_KEY"),
    lookup("VAPID_PRIVATE_KEY"),
    production: app_env == "production",
  ))
  use vapid_subject <- result.try(
    lookup("VAPID_SUBJECT")
    |> result.unwrap(vapid.default_subject)
    |> vapid.validate_subject,
  )
  use delivery_retry_base_ms <- result.try(int_var(
    lookup,
    "DELIVERY_RETRY_BASE_MS",
    2000,
    min: 50,
    max: 60_000,
  ))
  use delivery_max_attempts <- result.try(int_var(
    lookup,
    "DELIVERY_MAX_ATTEMPTS",
    5,
    min: 1,
    max: 20,
  ))
  use delivery_poll_ms <- result.try(int_var(
    lookup,
    "DELIVERY_POLL_MS",
    1000,
    min: 50,
    max: 60_000,
  ))
  use allow_insecure_delivery_urls <- result.try(bool_var(
    lookup,
    "ALLOW_INSECURE_DELIVERY_URLS",
    app_env != "production",
  ))
  Ok(Config(
    port:,
    db_host: string("DB_HOST", "localhost"),
    db_port:,
    db_name: string("DB_NAME", "pet_tracker"),
    db_user: string("DB_USER", "pet_tracker"),
    db_password: optional("DB_PASSWORD"),
    db_pool_size:,
    secret_key_base: optional("SECRET_KEY_BASE"),
    app_env:,
    demo_mode:,
    cookie_secure:,
    vapid: vapid_keys,
    vapid_subject:,
    delivery_retry_base_ms:,
    delivery_max_attempts:,
    delivery_poll_ms:,
    allow_insecure_delivery_urls:,
  ))
}

/// Both VAPID keys, or neither: one without the other is an error.
fn vapid_setting(
  public_key: Result(String, Nil),
  private_key: Result(String, Nil),
  production production: Bool,
) -> Result(Vapid, String) {
  case public_key, private_key, production {
    Ok(public_key), Ok(private_key), _ ->
      vapid.from_env(public_key:, private_key:) |> result.map(VapidConfigured)
    Ok(_), Error(Nil), _ ->
      Error("VAPID_PRIVATE_KEY must be set together with VAPID_PUBLIC_KEY")
    Error(Nil), Ok(_), _ ->
      Error("VAPID_PUBLIC_KEY must be set together with VAPID_PRIVATE_KEY")
    Error(Nil), Error(Nil), True -> Ok(VapidDisabled)
    Error(Nil), Error(Nil), False -> Ok(VapidEphemeral)
  }
}

/// Refuse to run in production with a missing, short, or development
/// `SECRET_KEY_BASE`, or with `DEMO_MODE=true`. The key seeds the community
/// map's location fuzzing, so a guessable key would let anyone undo it. Demo
/// mode lists the demo accounts at `GET /api/v1/auth/demo-accounts` and turns
/// on the dashboard's user switcher. Other environments always pass.
pub fn check_production(config: Config) -> Result(Nil, String) {
  use _ <- result.try(check_production_secret(config))
  case config.app_env, config.demo_mode {
    "production", True ->
      Error("DEMO_MODE must not be enabled when APP_ENV=production")
    _, _ -> Ok(Nil)
  }
}

fn check_production_secret(config: Config) -> Result(Nil, String) {
  case config.app_env, config.secret_key_base {
    "production", None ->
      Error("SECRET_KEY_BASE must be set when APP_ENV=production")
    "production", Some(key) if key == insecure_development_secret ->
      Error(
        "SECRET_KEY_BASE is the insecure development default; set a long random value when APP_ENV=production",
      )
    "production", Some(key) ->
      case string.length(key) < min_production_secret_length {
        True ->
          Error(
            "SECRET_KEY_BASE must be at least "
            <> int.to_string(min_production_secret_length)
            <> " characters long when APP_ENV=production",
          )
        False -> Ok(Nil)
      }
    _, _ -> Ok(Nil)
  }
}

/// `true`/`1` and `false`/`0` (case-insensitive); anything else is an error.
fn bool_var(
  lookup: fn(String) -> Result(String, Nil),
  name: String,
  default: Bool,
) -> Result(Bool, String) {
  case lookup(name) {
    Error(Nil) -> Ok(default)
    Ok(raw) ->
      case string.lowercase(string.trim(raw)) {
        "true" | "1" -> Ok(True)
        "false" | "0" -> Ok(False)
        _ -> Error(name <> " must be true, false, 1 or 0, got: " <> raw)
      }
  }
}

fn int_var(
  lookup: fn(String) -> Result(String, Nil),
  name: String,
  default: Int,
  min min: Int,
  max max: Int,
) -> Result(Int, String) {
  case lookup(name) {
    Error(Nil) -> Ok(default)
    Ok(raw) ->
      case int.parse(raw) {
        Ok(value) if value >= min && value <= max -> Ok(value)
        _ ->
          Error(
            name
            <> " must be an integer between "
            <> int.to_string(min)
            <> " and "
            <> int.to_string(max)
            <> ", got: "
            <> raw,
          )
      }
  }
}
