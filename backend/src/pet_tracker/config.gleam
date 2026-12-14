//// Runtime configuration read from environment variables.

import envoy
import gleam/int
import gleam/option.{type Option}
import gleam/result

pub type Config {
  Config(
    port: Int,
    db_host: String,
    db_port: Int,
    db_name: String,
    db_user: String,
    db_password: Option(String),
    db_pool_size: Int,
    /// `None` when `SECRET_KEY_BASE` is unset; a random key is used instead.
    secret_key_base: Option(String),
  )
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
  Ok(Config(
    port:,
    db_host: string("DB_HOST", "localhost"),
    db_port:,
    db_name: string("DB_NAME", "pet_tracker"),
    db_user: string("DB_USER", "pet_tracker"),
    db_password: optional("DB_PASSWORD"),
    db_pool_size:,
    secret_key_base: optional("SECRET_KEY_BASE"),
  ))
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
