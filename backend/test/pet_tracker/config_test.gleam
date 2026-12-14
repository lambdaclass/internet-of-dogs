import gleam/dict
import gleam/option.{None, Some}
import pet_tracker/config.{Config}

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
