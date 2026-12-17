import gleam/dict
import gleam/list
import gleam/string
import pet_tracker/db/migrations.{type Migration}
import simplifile
import wisp

// split_statements ------------------------------------------------------------

pub fn split_single_statement_test() {
  assert migrations.split_statements("SELECT 1") == ["SELECT 1"]
}

pub fn split_trailing_semicolon_test() {
  assert migrations.split_statements("SELECT 1;") == ["SELECT 1"]
  assert migrations.split_statements("  SELECT 1 ;  \n") == ["SELECT 1"]
}

pub fn split_multiple_statements_test() {
  assert migrations.split_statements("SELECT 1; SELECT 2;\nSELECT 3")
    == ["SELECT 1", "SELECT 2", "SELECT 3"]
}

pub fn split_keeps_multiline_statement_intact_test() {
  let sql = "CREATE TABLE t (\n    id INT,\n    name TEXT\n);\n"
  assert migrations.split_statements(sql)
    == ["CREATE TABLE t (\n    id INT,\n    name TEXT\n)"]
}

pub fn split_drops_empty_statements_test() {
  assert migrations.split_statements("") == []
  assert migrations.split_statements(" \n\t ") == []
  assert migrations.split_statements(";;\n ; SELECT 1;; ;") == ["SELECT 1"]
}

pub fn split_handles_crlf_line_endings_test() {
  assert migrations.split_statements("SELECT 1;\r\nSELECT 2;\r\n")
    == ["SELECT 1", "SELECT 2"]
}

pub fn split_comment_only_input_test() {
  assert migrations.split_statements("-- only a comment; nothing else\n") == []
  assert migrations.split_statements("/* block; comment */") == []
  assert migrations.split_statements("-- a;\n/* b; */\n-- c") == []
}

pub fn split_line_comment_with_semicolon_test() {
  assert migrations.split_statements("SELECT 1 -- not; a split\n+ 1; SELECT 2")
    == ["SELECT 1 -- not; a split\n+ 1", "SELECT 2"]
}

pub fn split_drops_leading_and_trailing_comments_test() {
  let sql = "-- header;\n/* block; */\nSELECT 1; -- trailing; comment"
  assert migrations.split_statements(sql) == ["SELECT 1"]
}

pub fn split_block_comment_with_semicolon_test() {
  assert migrations.split_statements("SELECT /* a; b */ 1; SELECT 2")
    == ["SELECT /* a; b */ 1", "SELECT 2"]
}

pub fn split_nested_block_comment_test() {
  let sql = "SELECT /* outer /* inner; */ still a comment; */ 1; SELECT 2"
  assert migrations.split_statements(sql)
    == ["SELECT /* outer /* inner; */ still a comment; */ 1", "SELECT 2"]
}

pub fn split_single_quoted_string_test() {
  assert migrations.split_statements("SELECT 'a;b'; SELECT 'it''s; fine'")
    == ["SELECT 'a;b'", "SELECT 'it''s; fine'"]
}

pub fn split_comment_markers_inside_string_test() {
  assert migrations.split_statements("SELECT '-- no; /* comment'; SELECT 2")
    == ["SELECT '-- no; /* comment'", "SELECT 2"]
}

pub fn split_backslash_is_literal_in_standard_string_test() {
  // With standard_conforming_strings (the default), '\' is a complete string.
  assert migrations.split_statements("SELECT 'C:\\'; SELECT 2")
    == ["SELECT 'C:\\'", "SELECT 2"]
}

pub fn split_escape_string_with_backslash_quote_test() {
  assert migrations.split_statements("SELECT E'it\\'s; fine'; SELECT 2")
    == ["SELECT E'it\\'s; fine'", "SELECT 2"]
  assert migrations.split_statements("SELECT e'a\\\\'; SELECT 2")
    == ["SELECT e'a\\\\'", "SELECT 2"]
}

pub fn split_double_quoted_identifier_test() {
  let sql = "CREATE TABLE \"odd;\"\"name\" (id INT); SELECT 1"
  assert migrations.split_statements(sql)
    == ["CREATE TABLE \"odd;\"\"name\" (id INT)", "SELECT 1"]
}

pub fn split_dollar_quoted_body_test() {
  let function =
    "CREATE FUNCTION one() RETURNS INT AS $$ SELECT 1; $$ LANGUAGE sql"
  assert migrations.split_statements(function <> "; SELECT 2")
    == [function, "SELECT 2"]
}

pub fn split_tagged_dollar_quoted_body_test() {
  // The tagged body contains `$$`, quotes and comments that must not end it.
  let block =
    "DO $body$\nBEGIN\n  PERFORM 1; -- it's fine\n  RAISE NOTICE '$$;';\nEND\n$body$"
  assert migrations.split_statements(block <> ";\nSELECT 2;")
    == [block, "SELECT 2"]
}

pub fn split_dollar_quote_with_other_tag_inside_test() {
  let sql = "SELECT $fn$ a $x$ ; $x$ b $fn$; SELECT 2"
  assert migrations.split_statements(sql)
    == ["SELECT $fn$ a $x$ ; $x$ b $fn$", "SELECT 2"]
}

pub fn split_dollar_outside_quotes_test() {
  // `$1` is a parameter and `$` inside an identifier opens no quote.
  assert migrations.split_statements("SELECT $1; SELECT 2")
    == ["SELECT $1", "SELECT 2"]
  assert migrations.split_statements("SELECT price$usd$ FROM t; SELECT 2")
    == ["SELECT price$usd$ FROM t", "SELECT 2"]
}

pub fn split_preserves_utf8_test() {
  assert migrations.split_statements("SELECT 'ñandú; 🐕'; SELECT \"café\"")
    == ["SELECT 'ñandú; 🐕'", "SELECT \"café\""]
}

pub fn split_keeps_unterminated_constructs_test() {
  // They run to the end of the script and are sent to PostgreSQL, which
  // rejects them, instead of being silently dropped.
  assert migrations.split_statements("SELECT 1; SELECT 'oops; SELECT 2")
    == ["SELECT 1", "SELECT 'oops; SELECT 2"]
  assert migrations.split_statements("SELECT 1; /* oops; SELECT 2")
    == ["SELECT 1", "/* oops; SELECT 2"]
  assert migrations.split_statements("SELECT 1; SELECT $$ oops; SELECT 2")
    == ["SELECT 1", "SELECT $$ oops; SELECT 2"]
}

// File names, ordering and validation -----------------------------------------

pub fn parse_file_name_test() {
  assert migrations.parse_file_name("001_initial_schema.sql")
    == Ok(#("001", "001_initial_schema"))
  assert migrations.parse_file_name("042_add_index_2.sql")
    == Ok(#("042", "042_add_index_2"))
}

pub fn parse_file_name_rejects_malformed_names_test() {
  [
    "", ".sql", "001.sql", "001_.sql", "1_short.sql", "0001_long.sql",
    "abc_letters.sql", "001-dash.sql", "001_Upper.sql", "001_with space.sql",
    "001_with-dash.sql", "001_x.SQL", "001_x.sql.bak", "001_x",
  ]
  |> list.each(fn(name) {
    assert migrations.parse_file_name(name)
      == Error(migrations.InvalidFileName(file_name: name))
  })
}

pub fn from_files_sorts_by_file_name_test() {
  let assert Ok(loaded) =
    migrations.from_files([
      #("010_c.sql", "SELECT 10"),
      #("002_b.sql", "SELECT 2"),
      #("001_a.sql", "SELECT 1"),
    ])
  assert versions(loaded) == ["001_a", "002_b", "010_c"]
  assert list.map(loaded, fn(migration) { migration.number })
    == ["001", "002", "010"]
}

pub fn from_files_splits_statements_test() {
  let assert Ok([migration]) =
    migrations.from_files([#("001_a.sql", "-- note\nSELECT 1;\nSELECT 2;\n")])
  assert migration.statements == ["SELECT 1", "SELECT 2"]
  assert migration.checksum
    == migrations.checksum("-- note\nSELECT 1;\nSELECT 2;\n")
}

pub fn from_files_rejects_duplicate_numbers_test() {
  assert migrations.from_files([
      #("002_b.sql", "SELECT 2"),
      #("001_x.sql", "SELECT 1"),
      #("001_a.sql", "SELECT 1"),
    ])
    == Error(migrations.DuplicateNumber(
      number: "001",
      first: "001_a",
      second: "001_x",
    ))
}

pub fn from_files_rejects_invalid_file_name_test() {
  assert migrations.from_files([
      #("001_a.sql", "SELECT 1"),
      #("2_b.sql", "SELECT 2"),
    ])
    == Error(migrations.InvalidFileName(file_name: "2_b.sql"))
}

pub fn from_files_rejects_empty_migration_test() {
  assert migrations.from_files([#("001_a.sql", "-- nothing yet;\n")])
    == Error(migrations.EmptyMigration(version: "001_a"))
}

pub fn from_files_rejects_transaction_control_test() {
  assert migrations.from_files([
      #("001_a.sql", "BEGIN;\nCREATE TABLE t (id INT);\nCOMMIT;"),
    ])
    == Error(migrations.TransactionControl(version: "001_a", statement: "BEGIN"))
  assert migrations.from_files([
      #("001_a.sql", "CREATE TABLE t (id INT);\ncommit work;"),
    ])
    == Error(migrations.TransactionControl(
      version: "001_a",
      statement: "commit work",
    ))
}

pub fn from_files_allows_transaction_words_inside_bodies_test() {
  let sql = "DO $$ BEGIN PERFORM 1; END $$;\nCREATE TABLE begin_log (id INT);"
  let assert Ok([migration]) = migrations.from_files([#("001_a.sql", sql)])
  assert list.length(migration.statements) == 2
}

// Checksums -------------------------------------------------------------------

pub fn checksum_is_lowercase_sha256_hex_test() {
  assert migrations.checksum("")
    == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  assert migrations.checksum("abc")
    == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
}

pub fn checksum_is_deterministic_and_sensitive_test() {
  let sql = "CREATE TABLE t (id INT);\n"
  assert migrations.checksum(sql) == migrations.checksum(sql)
  // Any edit, even whitespace, changes the checksum.
  assert migrations.checksum(sql) != migrations.checksum(sql <> "\n")
}

// Planning --------------------------------------------------------------------

fn fixture() -> List(Migration) {
  let assert Ok(loaded) =
    migrations.from_files([
      #("001_a.sql", "SELECT 1"),
      #("002_b.sql", "SELECT 2"),
      #("003_c.sql", "SELECT 3"),
    ])
  loaded
}

fn recorded(loaded: List(Migration)) -> dict.Dict(String, String) {
  loaded
  |> list.map(fn(migration) { #(migration.version, migration.checksum) })
  |> dict.from_list
}

pub fn pending_on_empty_database_test() {
  let loaded = fixture()
  let assert Ok(to_apply) = migrations.pending(loaded, dict.new())
  assert versions(to_apply) == ["001_a", "002_b", "003_c"]
}

pub fn pending_when_all_applied_test() {
  let loaded = fixture()
  assert migrations.pending(loaded, recorded(loaded)) == Ok([])
}

pub fn pending_after_partial_apply_test() {
  let loaded = fixture()
  let assert Ok(to_apply) =
    migrations.pending(loaded, recorded(list.take(loaded, 1)))
  assert versions(to_apply) == ["002_b", "003_c"]
}

pub fn pending_ignores_unknown_applied_versions_test() {
  // A newer build may have applied migrations this build does not have.
  let loaded = fixture()
  let applied = recorded(loaded) |> dict.insert("004_newer", "abc")
  assert migrations.pending(loaded, applied) == Ok([])
}

pub fn pending_detects_modified_applied_migration_test() {
  let loaded = fixture()
  let tampered =
    recorded(loaded)
    |> dict.insert("002_b", migrations.checksum("SELECT 2 -- original"))
  assert migrations.pending(loaded, tampered)
    == Error(migrations.ChecksumMismatch(
      version: "002_b",
      expected: migrations.checksum("SELECT 2 -- original"),
      actual: migrations.checksum("SELECT 2"),
    ))
}

pub fn pending_detects_renamed_applied_migration_test() {
  let loaded = fixture()
  let applied =
    dict.from_list([
      #("001_a", migrations.checksum("SELECT 1")),
      #("002_old_name", migrations.checksum("SELECT 2")),
    ])
  assert migrations.pending(loaded, applied)
    == Error(migrations.NumberAlreadyApplied(
      version: "002_b",
      applied_version: "002_old_name",
    ))
}

pub fn describe_checksum_mismatch_test() {
  let message =
    migrations.describe_error(migrations.ChecksumMismatch(
      version: "001_a",
      expected: "aaa",
      actual: "bbb",
    ))
  assert string.contains(message, "001_a")
  assert string.contains(message, "aaa")
  assert string.contains(message, "bbb")
}

// Loading from disk -----------------------------------------------------------

pub fn load_bundled_migrations_test() {
  let assert Ok(priv) = wisp.priv_directory("pet_tracker")
  let directory = priv <> "/migrations"
  let assert Ok(loaded) = migrations.load(directory)

  assert versions(loaded)
    == [
      "001_initial_schema",
      "002_drop_redundant_telemetry_index",
      "003_device_config_auth_and_battery_alerts",
      "004_owners_sessions_and_community_map",
      "005_polygon_safe_zones",
      "006_alert_deliveries_push_and_webhooks",
      "007_community_privacy_hardening",
    ]

  list.each(loaded, fn(migration) {
    let assert Ok(contents) =
      simplifile.read(directory <> "/" <> migration.version <> ".sql")
    assert migration.checksum == migrations.checksum(contents)
    assert string.length(migration.checksum) == 64
    assert migration.statements != []
    list.each(migration.statements, fn(statement) {
      assert string.trim(statement) == statement
      assert statement != ""
    })
  })

  let assert [
    initial,
    drop_index,
    collar_protocol,
    owners,
    polygons,
    deliveries,
    privacy,
  ] = loaded
  // 3 extensions, 5 tables, the hypertable and 5 indexes.
  assert list.length(initial.statements) == 14
  assert list.first(initial.statements)
    == Ok("CREATE EXTENSION IF NOT EXISTS timescaledb")
  assert list.contains(
    initial.statements,
    "SELECT create_hypertable('telemetry', by_range('recorded_at'), if_not_exists => TRUE)",
  )
  assert drop_index.statements
    == ["DROP INDEX IF EXISTS idx_telemetry_device_recorded_desc"]

  // One ALTER TABLE adding every devices column, three cross-field
  // constraints (each dropped first so the file is idempotent), the alert
  // type check swap, and acknowledged_at.
  assert list.length(collar_protocol.statements) == 10
  let assert Ok(add_columns) = list.first(collar_protocol.statements)
  assert string.starts_with(add_columns, "ALTER TABLE devices\n")
  [
    "token_hash TEXT", "tracking_mode TEXT NOT NULL DEFAULT 'normal'",
    "normal_interval_s INTEGER NOT NULL DEFAULT 300",
    "CHECK (normal_interval_s BETWEEN 60 AND 3600)",
    "live_interval_s INTEGER NOT NULL DEFAULT 30",
    "CHECK (live_interval_s BETWEEN 15 AND 300)",
    "eco_interval_s INTEGER NOT NULL DEFAULT 900",
    "CHECK (eco_interval_s BETWEEN 300 AND 7200)",
    "stationary_max_interval_s INTEGER NOT NULL DEFAULT 1800",
    "CHECK (stationary_max_interval_s BETWEEN 60 AND 7200)",
    "stationary_radius_m INTEGER NOT NULL DEFAULT 25",
    "CHECK (stationary_radius_m BETWEEN 5 AND 500)",
    "gnss_timeout_warm_s INTEGER NOT NULL DEFAULT 45",
    "CHECK (gnss_timeout_warm_s BETWEEN 10 AND 300)",
    "gnss_timeout_cold_s INTEGER NOT NULL DEFAULT 90",
    "CHECK (gnss_timeout_cold_s BETWEEN 10 AND 300)",
    "max_batches_per_wake SMALLINT NOT NULL DEFAULT 8",
    "CHECK (max_batches_per_wake BETWEEN 1 AND 32)",
    "config_version INTEGER NOT NULL DEFAULT 1", "CHECK (config_version >= 0)",
    "battery_tier TEXT NOT NULL DEFAULT 'normal'",
    "CHECK (battery_tier IN ('normal', 'low', 'critical'))",
    "battery_tier_updated_at TIMESTAMPTZ",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(add_columns, fragment)
  })
  [
    "ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_intervals_order",
    "ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_stationary_max_ge_normal",
    "ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_gnss_timeouts_order",
    "ALTER TABLE alerts DROP CONSTRAINT IF EXISTS alerts_alert_type_check",
    "ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_at TIMESTAMPTZ",
  ]
  |> list.each(fn(statement) {
    assert list.contains(collar_protocol.statements, statement)
  })
  assert list.contains(
    collar_protocol.statements,
    "ALTER TABLE alerts ADD CONSTRAINT alerts_alert_type_check\n    CHECK (alert_type IN ('exited_safe_zone', 'entered_safe_zone', 'low_battery', 'critical_battery'))",
  )
  assert list.contains(
    collar_protocol.statements,
    "ALTER TABLE devices ADD CONSTRAINT devices_intervals_order\n    CHECK (live_interval_s <= normal_interval_s AND normal_interval_s <= eco_interval_s)",
  )

  // Two tables, two session indexes, one ALTER TABLE adding every devices
  // column, two devices indexes and the last-location backfill.
  assert list.length(owners.statements) == 8
  let assert [
    create_owners,
    create_sessions,
    sessions_owner_index,
    sessions_expiry_index,
    add_columns,
    devices_owner_index,
    community_index,
    backfill,
  ] = owners.statements
  assert string.starts_with(
    create_owners,
    "CREATE TABLE IF NOT EXISTS owners (",
  )
  assert string.contains(create_owners, "email         TEXT NOT NULL UNIQUE")
  assert string.starts_with(
    create_sessions,
    "CREATE TABLE IF NOT EXISTS owner_sessions (",
  )
  assert string.contains(create_sessions, "token_hash ~ '^[0-9a-f]{64}$'")
  assert sessions_owner_index
    == "CREATE INDEX IF NOT EXISTS idx_owner_sessions_owner_id ON owner_sessions (owner_id)"
  assert sessions_expiry_index
    == "CREATE INDEX IF NOT EXISTS idx_owner_sessions_expires_at ON owner_sessions (expires_at)"
  [
    "owner_id UUID REFERENCES owners (id) ON DELETE CASCADE",
    "map_visibility TEXT NOT NULL DEFAULT 'community'",
    "CHECK (map_visibility IN ('community', 'private', 'lost_only'))",
    "approximate_location BOOLEAN NOT NULL DEFAULT TRUE",
    "last_lat DOUBLE PRECISION", "last_lng DOUBLE PRECISION",
    "last_location GEOGRAPHY(POINT, 4326)", "last_recorded_at TIMESTAMPTZ",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(add_columns, fragment)
  })
  assert devices_owner_index
    == "CREATE INDEX IF NOT EXISTS idx_devices_owner_id ON devices (owner_id)"
  assert string.contains(
    community_index,
    "WHERE map_visibility <> 'private' AND last_location IS NOT NULL",
  )
  assert string.starts_with(backfill, "UPDATE devices d")
  assert string.contains(backfill, "WHERE d.last_recorded_at IS NULL")

  // The shape and boundary columns, the dropped NOT NULLs, the shape/field
  // consistency check (dropped first so the file is idempotent) and the
  // boundary index.
  let assert [
    add_shape_columns,
    drop_not_null,
    drop_shape_check,
    add_shape_check,
    boundary_index,
  ] = polygons.statements
  [
    "ADD COLUMN IF NOT EXISTS shape TEXT NOT NULL DEFAULT 'circle'",
    "CHECK (shape IN ('circle', 'polygon'))",
    "ADD COLUMN IF NOT EXISTS boundary GEOGRAPHY(POLYGON, 4326)",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(add_shape_columns, fragment)
  })
  ["center_lat", "center_lng", "radius_m", "center"]
  |> list.each(fn(column) {
    assert string.contains(
      drop_not_null,
      "ALTER COLUMN " <> column <> " DROP NOT NULL",
    )
  })
  assert drop_shape_check
    == "ALTER TABLE safe_zones DROP CONSTRAINT IF EXISTS safe_zones_shape_fields_check"
  assert string.starts_with(
    add_shape_check,
    "ALTER TABLE safe_zones ADD CONSTRAINT safe_zones_shape_fields_check",
  )
  assert string.contains(
    add_shape_check,
    "(shape = 'circle' AND center_lat IS NOT NULL",
  )
  assert string.contains(
    add_shape_check,
    "(shape = 'polygon' AND boundary IS NOT NULL",
  )
  assert boundary_index
    == "CREATE INDEX IF NOT EXISTS idx_safe_zones_boundary_gist\n    ON safe_zones USING GIST (boundary) WHERE boundary IS NOT NULL"

  // Three tables, each followed by its indexes.
  let assert [
    create_push_subscriptions,
    push_subscriptions_index,
    create_webhooks,
    webhooks_index,
    create_deliveries,
    deliveries_pending_index,
    deliveries_owner_index,
  ] = deliveries.statements
  assert string.starts_with(
    create_push_subscriptions,
    "CREATE TABLE IF NOT EXISTS push_subscriptions (",
  )
  [
    "owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
    "endpoint   TEXT NOT NULL CHECK (char_length(trim(endpoint)) > 0)",
    "p256dh     TEXT NOT NULL CHECK (char_length(trim(p256dh)) > 0)",
    "auth       TEXT NOT NULL CHECK (char_length(trim(auth)) > 0)",
    "user_agent TEXT", "UNIQUE (owner_id, endpoint)",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(create_push_subscriptions, fragment) as fragment
  })
  assert push_subscriptions_index
    == "CREATE INDEX IF NOT EXISTS idx_push_subscriptions_owner ON push_subscriptions (owner_id)"
  assert string.starts_with(
    create_webhooks,
    "CREATE TABLE IF NOT EXISTS webhooks (",
  )
  [
    "owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
    "secret     TEXT NOT NULL CHECK (char_length(secret) >= 32)",
    "active     BOOLEAN NOT NULL DEFAULT TRUE",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(create_webhooks, fragment) as fragment
  })
  assert webhooks_index
    == "CREATE INDEX IF NOT EXISTS idx_webhooks_owner ON webhooks (owner_id)"
  assert string.starts_with(
    create_deliveries,
    "CREATE TABLE IF NOT EXISTS alert_deliveries (",
  )
  [
    "alert_id         UUID NOT NULL REFERENCES alerts (id) ON DELETE CASCADE",
    "CHECK (channel IN ('web_push', 'webhook'))",
    "target_id        UUID NOT NULL",
    "CHECK (status IN ('pending', 'delivered', 'dead_letter'))",
    "attempts         INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0)",
    "max_attempts     INTEGER NOT NULL DEFAULT 5 CHECK (max_attempts >= 1)",
    "next_attempt_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()",
    "UNIQUE (alert_id, channel, target_id)",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(create_deliveries, fragment) as fragment
  })
  assert deliveries_pending_index
    == "CREATE INDEX IF NOT EXISTS idx_alert_deliveries_pending\n    ON alert_deliveries (next_attempt_at, created_at) WHERE status = 'pending'"
  assert deliveries_owner_index
    == "CREATE INDEX IF NOT EXISTS idx_alert_deliveries_owner_created\n    ON alert_deliveries (owner_id, created_at DESC)"

  // The handle column and its check, the opt-in default and downgrade, one
  // ALTER TABLE adding every devices column, the devices constraints, and
  // the swap of the real-location index for the published-location one.
  assert list.length(privacy.statements) == 8
  let assert [
    add_handle,
    handle_check,
    visibility_default,
    downgrade,
    add_device_columns,
    device_checks,
    drop_real_location_index,
    published_index,
  ] = privacy.statements
  assert add_handle
    == "ALTER TABLE owners\n    ADD COLUMN IF NOT EXISTS community_handle TEXT"
  assert string.starts_with(handle_check, "DO $$")
  assert string.contains(
    handle_check,
    "conname = 'owners_community_handle_check'",
  )
  assert string.contains(
    handle_check,
    "char_length(community_handle) BETWEEN 1 AND 40",
  )
  assert visibility_default
    == "ALTER TABLE devices\n    ALTER COLUMN map_visibility SET DEFAULT 'lost_only'"
  // The downgrade only runs before the projection columns exist: running the
  // file again must not revoke opt-ins made since.
  assert string.starts_with(downgrade, "DO $$")
  assert string.contains(downgrade, "column_name = 'community_location'")
  assert string.contains(
    downgrade,
    "UPDATE devices SET map_visibility = 'lost_only' WHERE map_visibility = 'community'",
  )
  [
    "is_lost BOOLEAN NOT NULL DEFAULT FALSE", "lost_since TIMESTAMPTZ",
    "lost_expires_at TIMESTAMPTZ", "community_lat DOUBLE PRECISION",
    "community_lng DOUBLE PRECISION",
    "community_location GEOGRAPHY(POINT, 4326)",
    "community_recorded_at TIMESTAMPTZ",
    "community_is_lost BOOLEAN NOT NULL DEFAULT FALSE",
    "community_is_approximate BOOLEAN NOT NULL DEFAULT TRUE",
    "community_radius_m INTEGER",
    "CHECK (community_radius_m IS NULL OR community_radius_m > 0)",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(add_device_columns, fragment) as fragment
  })
  [
    "conname = 'devices_lost_state'",
    "conname = 'devices_private_never_published'",
    "conname = 'devices_lost_only_guard'",
    "conname = 'devices_community_projection_consistent'",
    "map_visibility <> 'private' OR community_location IS NULL",
    "map_visibility <> 'lost_only' OR community_location IS NULL OR community_is_lost",
  ]
  |> list.each(fn(fragment) {
    assert string.contains(device_checks, fragment) as fragment
  })
  assert drop_real_location_index
    == "DROP INDEX IF EXISTS idx_devices_community_location_gist"
  assert string.starts_with(
    published_index,
    "CREATE INDEX IF NOT EXISTS idx_devices_published_location_gist",
  )
  assert string.contains(published_index, "USING GIST (community_location)")
}

pub fn load_missing_directory_test() {
  let assert Error(migrations.DirectoryUnreadable(path: "does/not/exist", ..)) =
    migrations.load("does/not/exist")
}

pub fn load_ignores_other_files_and_requires_sql_test() {
  let directory = "build/migrations_test_tmp"
  let _ = simplifile.delete(directory)
  let assert Ok(Nil) = simplifile.create_directory_all(directory)
  let assert Ok(Nil) = simplifile.write(directory <> "/README.md", "notes")

  assert migrations.load(directory)
    == Error(migrations.NoMigrations(path: directory))

  let assert Ok(Nil) =
    simplifile.write(directory <> "/002_second.sql", "SELECT 2;")
  let assert Ok(Nil) =
    simplifile.write(directory <> "/001_first.sql", "SELECT 1;")
  let loaded = migrations.load(directory)
  let assert Ok(Nil) = simplifile.delete(directory)

  let assert Ok(loaded) = loaded
  assert versions(loaded) == ["001_first", "002_second"]
}

fn versions(loaded: List(Migration)) -> List(String) {
  list.map(loaded, fn(migration) { migration.version })
}
