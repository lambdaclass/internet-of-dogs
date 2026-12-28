defmodule InternetOfDogs.DB.MigrationsTest do
  @moduledoc "Tests for `InternetOfDogs.DB.Migrations`, including the bundled migration files."

  use ExUnit.Case, async: true

  alias InternetOfDogs.DB.Migrations

  defp split(sql), do: Migrations.split_statements(sql)
  defp versions(loaded), do: Enum.map(loaded, & &1.version)

  # split_statements/1 -----------------------------------------------------------

  test "a single statement" do
    assert split("SELECT 1") == ["SELECT 1"]
  end

  test "a trailing semicolon" do
    assert split("SELECT 1;") == ["SELECT 1"]
    assert split("  SELECT 1 ;  \n") == ["SELECT 1"]
  end

  test "multiple statements" do
    assert split("SELECT 1; SELECT 2;\nSELECT 3") == ["SELECT 1", "SELECT 2", "SELECT 3"]
  end

  test "a multiline statement stays intact" do
    sql = "CREATE TABLE t (\n    id INT,\n    name TEXT\n);\n"
    assert split(sql) == ["CREATE TABLE t (\n    id INT,\n    name TEXT\n)"]
  end

  test "empty statements are dropped" do
    assert split("") == []
    assert split(" \n\t ") == []
    assert split(";;\n ; SELECT 1;; ;") == ["SELECT 1"]
  end

  test "CRLF line endings" do
    assert split("SELECT 1;\r\nSELECT 2;\r\n") == ["SELECT 1", "SELECT 2"]
  end

  test "comment-only input" do
    assert split("-- only a comment; nothing else\n") == []
    assert split("/* block; comment */") == []
    assert split("-- a;\n/* b; */\n-- c") == []
  end

  test "a line comment with a semicolon" do
    assert split("SELECT 1 -- not; a split\n+ 1; SELECT 2") ==
             ["SELECT 1 -- not; a split\n+ 1", "SELECT 2"]
  end

  test "leading and trailing comments are dropped" do
    assert split("-- header;\n/* block; */\nSELECT 1; -- trailing; comment") == ["SELECT 1"]
  end

  test "a block comment with a semicolon" do
    assert split("SELECT /* a; b */ 1; SELECT 2") == ["SELECT /* a; b */ 1", "SELECT 2"]
  end

  test "nested block comments" do
    sql = "SELECT /* outer /* inner; */ still a comment; */ 1; SELECT 2"
    assert split(sql) == ["SELECT /* outer /* inner; */ still a comment; */ 1", "SELECT 2"]
  end

  test "single-quoted strings" do
    assert split("SELECT 'a;b'; SELECT 'it''s; fine'") == ["SELECT 'a;b'", "SELECT 'it''s; fine'"]
  end

  test "comment markers inside a string" do
    assert split("SELECT '-- no; /* comment'; SELECT 2") ==
             ["SELECT '-- no; /* comment'", "SELECT 2"]
  end

  test "a backslash is literal in a standard string" do
    # With standard_conforming_strings (the default), '\' is a complete string.
    assert split("SELECT 'C:\\'; SELECT 2") == ["SELECT 'C:\\'", "SELECT 2"]
  end

  test "escape strings with a backslash quote" do
    assert split("SELECT E'it\\'s; fine'; SELECT 2") == ["SELECT E'it\\'s; fine'", "SELECT 2"]
    assert split("SELECT e'a\\\\'; SELECT 2") == ["SELECT e'a\\\\'", "SELECT 2"]
  end

  test "double-quoted identifiers" do
    sql = "CREATE TABLE \"odd;\"\"name\" (id INT); SELECT 1"
    assert split(sql) == ["CREATE TABLE \"odd;\"\"name\" (id INT)", "SELECT 1"]
  end

  test "a dollar-quoted body" do
    function = "CREATE FUNCTION one() RETURNS INT AS $$ SELECT 1; $$ LANGUAGE sql"
    assert split(function <> "; SELECT 2") == [function, "SELECT 2"]
  end

  test "a tagged dollar-quoted body" do
    # The tagged body contains `$$`, quotes and comments that must not end it.
    block = "DO $body$\nBEGIN\n  PERFORM 1; -- it's fine\n  RAISE NOTICE '$$;';\nEND\n$body$"
    assert split(block <> ";\nSELECT 2;") == [block, "SELECT 2"]
  end

  test "a dollar quote with another tag inside" do
    sql = "SELECT $fn$ a $x$ ; $x$ b $fn$; SELECT 2"
    assert split(sql) == ["SELECT $fn$ a $x$ ; $x$ b $fn$", "SELECT 2"]
  end

  test "dollars outside quotes" do
    # `$1` is a parameter and `$` inside an identifier opens no quote.
    assert split("SELECT $1; SELECT 2") == ["SELECT $1", "SELECT 2"]
    assert split("SELECT price$usd$ FROM t; SELECT 2") == ["SELECT price$usd$ FROM t", "SELECT 2"]
  end

  test "UTF-8 is preserved" do
    assert split("SELECT 'ñandú; 🐕'; SELECT \"café\"") == ["SELECT 'ñandú; 🐕'", "SELECT \"café\""]
  end

  test "unterminated constructs are kept" do
    # They run to the end of the script and are sent to PostgreSQL, which
    # rejects them, instead of being silently dropped.
    assert split("SELECT 1; SELECT 'oops; SELECT 2") == ["SELECT 1", "SELECT 'oops; SELECT 2"]
    assert split("SELECT 1; /* oops; SELECT 2") == ["SELECT 1", "/* oops; SELECT 2"]
    assert split("SELECT 1; SELECT $$ oops; SELECT 2") == ["SELECT 1", "SELECT $$ oops; SELECT 2"]
  end

  # File names, ordering and validation -----------------------------------------

  test "parse_file_name/1" do
    assert Migrations.parse_file_name("001_initial_schema.sql") ==
             {:ok, {"001", "001_initial_schema"}}

    assert Migrations.parse_file_name("042_add_index_2.sql") == {:ok, {"042", "042_add_index_2"}}
  end

  test "parse_file_name/1 rejects malformed names" do
    for name <- [
          "",
          ".sql",
          "001.sql",
          "001_.sql",
          "1_short.sql",
          "0001_long.sql",
          "abc_letters.sql",
          "001-dash.sql",
          "001_Upper.sql",
          "001_with space.sql",
          "001_with-dash.sql",
          "001_x.SQL",
          "001_x.sql.bak",
          "001_x"
        ] do
      assert Migrations.parse_file_name(name) == {:error, {:invalid_file_name, name}}, name
    end
  end

  test "from_files/1 sorts by file name" do
    {:ok, loaded} =
      Migrations.from_files([
        {"010_c.sql", "SELECT 10"},
        {"002_b.sql", "SELECT 2"},
        {"001_a.sql", "SELECT 1"}
      ])

    assert versions(loaded) == ["001_a", "002_b", "010_c"]
    assert Enum.map(loaded, & &1.number) == ["001", "002", "010"]
  end

  test "from_files/1 splits statements" do
    {:ok, [migration]} = Migrations.from_files([{"001_a.sql", "-- note\nSELECT 1;\nSELECT 2;\n"}])
    assert migration.statements == ["SELECT 1", "SELECT 2"]
    assert migration.checksum == Migrations.checksum("-- note\nSELECT 1;\nSELECT 2;\n")
  end

  test "from_files/1 rejects duplicate numbers" do
    assert Migrations.from_files([
             {"002_b.sql", "SELECT 2"},
             {"001_x.sql", "SELECT 1"},
             {"001_a.sql", "SELECT 1"}
           ]) == {:error, {:duplicate_number, "001", "001_a", "001_x"}}
  end

  test "from_files/1 rejects an invalid file name" do
    assert Migrations.from_files([{"001_a.sql", "SELECT 1"}, {"2_b.sql", "SELECT 2"}]) ==
             {:error, {:invalid_file_name, "2_b.sql"}}
  end

  test "from_files/1 rejects an empty migration" do
    assert Migrations.from_files([{"001_a.sql", "-- nothing yet;\n"}]) ==
             {:error, {:empty_migration, "001_a"}}
  end

  test "from_files/1 rejects transaction control" do
    assert Migrations.from_files([{"001_a.sql", "BEGIN;\nCREATE TABLE t (id INT);\nCOMMIT;"}]) ==
             {:error, {:transaction_control, "001_a", "BEGIN"}}

    assert Migrations.from_files([{"001_a.sql", "CREATE TABLE t (id INT);\ncommit work;"}]) ==
             {:error, {:transaction_control, "001_a", "commit work"}}
  end

  test "from_files/1 allows transaction words inside bodies" do
    sql = "DO $$ BEGIN PERFORM 1; END $$;\nCREATE TABLE begin_log (id INT);"
    {:ok, [migration]} = Migrations.from_files([{"001_a.sql", sql}])
    assert length(migration.statements) == 2
  end

  # Checksums -------------------------------------------------------------------

  test "checksums are lowercase SHA-256 hex" do
    assert Migrations.checksum("") ==
             "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"

    assert Migrations.checksum("abc") ==
             "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
  end

  test "checksums are deterministic and sensitive" do
    sql = "CREATE TABLE t (id INT);\n"
    assert Migrations.checksum(sql) == Migrations.checksum(sql)
    # Any edit, even whitespace, changes the checksum.
    assert Migrations.checksum(sql) != Migrations.checksum(sql <> "\n")
  end

  # Planning --------------------------------------------------------------------

  defp fixture do
    {:ok, loaded} =
      Migrations.from_files([
        {"001_a.sql", "SELECT 1"},
        {"002_b.sql", "SELECT 2"},
        {"003_c.sql", "SELECT 3"}
      ])

    loaded
  end

  defp recorded(loaded), do: Map.new(loaded, &{&1.version, &1.checksum})

  test "pending on an empty database" do
    {:ok, to_apply} = Migrations.pending(fixture(), %{})
    assert versions(to_apply) == ["001_a", "002_b", "003_c"]
  end

  test "pending when all are applied" do
    loaded = fixture()
    assert Migrations.pending(loaded, recorded(loaded)) == {:ok, []}
  end

  test "pending after a partial apply" do
    loaded = fixture()
    {:ok, to_apply} = Migrations.pending(loaded, recorded(Enum.take(loaded, 1)))
    assert versions(to_apply) == ["002_b", "003_c"]
  end

  test "pending ignores unknown applied versions" do
    # A newer build may have applied migrations this build does not have.
    loaded = fixture()
    applied = Map.put(recorded(loaded), "004_newer", "abc")
    assert Migrations.pending(loaded, applied) == {:ok, []}
  end

  test "pending detects a modified applied migration" do
    loaded = fixture()
    tampered = Map.put(recorded(loaded), "002_b", Migrations.checksum("SELECT 2 -- original"))

    assert Migrations.pending(loaded, tampered) ==
             {:error,
              {:checksum_mismatch, "002_b", Migrations.checksum("SELECT 2 -- original"),
               Migrations.checksum("SELECT 2")}}
  end

  test "pending detects a renamed applied migration" do
    applied = %{
      "001_a" => Migrations.checksum("SELECT 1"),
      "002_old_name" => Migrations.checksum("SELECT 2")
    }

    assert Migrations.pending(fixture(), applied) ==
             {:error, {:number_already_applied, "002_b", "002_old_name"}}
  end

  test "describe_error/1 for a checksum mismatch" do
    message = Migrations.describe_error({:checksum_mismatch, "001_a", "aaa", "bbb"})
    assert message =~ "001_a"
    assert message =~ "aaa"
    assert message =~ "bbb"
  end

  # Loading from disk -----------------------------------------------------------

  test "the bundled migrations in priv/migrations" do
    directory = Migrations.default_directory()
    {:ok, loaded} = Migrations.load(directory)

    assert versions(loaded) == [
             "001_initial_schema",
             "002_drop_redundant_telemetry_index",
             "003_device_config_auth_and_battery_alerts",
             "004_owners_sessions_and_community_map",
             "005_polygon_safe_zones",
             "006_alert_deliveries_push_and_webhooks",
             "007_community_privacy_hardening",
             "008_admin_roles_and_audit",
             "009_oauth_identities",
             "010_mobile_push_tokens",
             "011_raise_gnss_timeout_warm_default",
             "012_mobile_oauth_handoff",
             "013_device_favorites_and_ring",
             "014_oauth_app_return_to",
             "015_community_reports_and_photos",
             "016_cell_tower_observations",
             "017_unique_mobile_push_token",
             "018_mobile_oauth_pkce"
           ]

    for migration <- loaded do
      contents = File.read!(Path.join(directory, migration.version <> ".sql"))
      assert migration.checksum == Migrations.checksum(contents)
      assert String.length(migration.checksum) == 64
      assert migration.statements != []

      for statement <- migration.statements do
        assert String.trim(statement) == statement
        assert statement != ""
      end
    end

    [
      initial,
      drop_index,
      collar_protocol,
      owners,
      polygons,
      deliveries,
      privacy,
      admin,
      oauth,
      mobile_push,
      warm_timeout,
      mobile_oauth,
      favorites_and_ring,
      app_return_to,
      community_reports,
      cell_observations,
      unique_push_token,
      mobile_pkce
    ] = loaded

    # 3 extensions, 5 tables, the hypertable and 5 indexes.
    assert length(initial.statements) == 14
    assert hd(initial.statements) == "CREATE EXTENSION IF NOT EXISTS timescaledb"

    assert "SELECT create_hypertable('telemetry', by_range('recorded_at'), if_not_exists => TRUE)" in initial.statements

    assert drop_index.statements == ["DROP INDEX IF EXISTS idx_telemetry_device_recorded_desc"]

    # One ALTER TABLE adding every devices column, three cross-field
    # constraints (each dropped first so the file is idempotent), the alert
    # type check swap, and acknowledged_at.
    assert length(collar_protocol.statements) == 10
    [add_columns | _] = collar_protocol.statements
    assert String.starts_with?(add_columns, "ALTER TABLE devices\n")

    for fragment <- [
          "token_hash TEXT",
          "tracking_mode TEXT NOT NULL DEFAULT 'normal'",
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
          "config_version INTEGER NOT NULL DEFAULT 1",
          "CHECK (config_version >= 0)",
          "battery_tier TEXT NOT NULL DEFAULT 'normal'",
          "CHECK (battery_tier IN ('normal', 'low', 'critical'))",
          "battery_tier_updated_at TIMESTAMPTZ"
        ] do
      assert add_columns =~ fragment, fragment
    end

    for statement <- [
          "ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_intervals_order",
          "ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_stationary_max_ge_normal",
          "ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_gnss_timeouts_order",
          "ALTER TABLE alerts DROP CONSTRAINT IF EXISTS alerts_alert_type_check",
          "ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_at TIMESTAMPTZ",
          "ALTER TABLE alerts ADD CONSTRAINT alerts_alert_type_check\n    CHECK (alert_type IN ('exited_safe_zone', 'entered_safe_zone', 'low_battery', 'critical_battery'))",
          "ALTER TABLE devices ADD CONSTRAINT devices_intervals_order\n    CHECK (live_interval_s <= normal_interval_s AND normal_interval_s <= eco_interval_s)"
        ] do
      assert statement in collar_protocol.statements, statement
    end

    # Two tables, two session indexes, one ALTER TABLE adding every devices
    # column, two devices indexes and the last-location backfill.
    assert [
             create_owners,
             create_sessions,
             sessions_owner_index,
             sessions_expiry_index,
             add_columns,
             devices_owner_index,
             community_index,
             backfill
           ] = owners.statements

    assert String.starts_with?(create_owners, "CREATE TABLE IF NOT EXISTS owners (")
    assert create_owners =~ "email         TEXT NOT NULL UNIQUE"
    assert String.starts_with?(create_sessions, "CREATE TABLE IF NOT EXISTS owner_sessions (")
    assert create_sessions =~ "token_hash ~ '^[0-9a-f]{64}$'"

    assert sessions_owner_index ==
             "CREATE INDEX IF NOT EXISTS idx_owner_sessions_owner_id ON owner_sessions (owner_id)"

    assert sessions_expiry_index ==
             "CREATE INDEX IF NOT EXISTS idx_owner_sessions_expires_at ON owner_sessions (expires_at)"

    for fragment <- [
          "owner_id UUID REFERENCES owners (id) ON DELETE CASCADE",
          "map_visibility TEXT NOT NULL DEFAULT 'community'",
          "CHECK (map_visibility IN ('community', 'private', 'lost_only'))",
          "approximate_location BOOLEAN NOT NULL DEFAULT TRUE",
          "last_lat DOUBLE PRECISION",
          "last_lng DOUBLE PRECISION",
          "last_location GEOGRAPHY(POINT, 4326)",
          "last_recorded_at TIMESTAMPTZ"
        ] do
      assert add_columns =~ fragment, fragment
    end

    assert devices_owner_index ==
             "CREATE INDEX IF NOT EXISTS idx_devices_owner_id ON devices (owner_id)"

    assert community_index =~ "WHERE map_visibility <> 'private' AND last_location IS NOT NULL"
    assert String.starts_with?(backfill, "UPDATE devices d")
    assert backfill =~ "WHERE d.last_recorded_at IS NULL"

    # The shape and boundary columns, the dropped NOT NULLs, the shape/field
    # consistency check (dropped first so the file is idempotent) and the
    # boundary index.
    assert [add_shape_columns, drop_not_null, drop_shape_check, add_shape_check, boundary_index] =
             polygons.statements

    for fragment <- [
          "ADD COLUMN IF NOT EXISTS shape TEXT NOT NULL DEFAULT 'circle'",
          "CHECK (shape IN ('circle', 'polygon'))",
          "ADD COLUMN IF NOT EXISTS boundary GEOGRAPHY(POLYGON, 4326)"
        ] do
      assert add_shape_columns =~ fragment, fragment
    end

    for column <- ["center_lat", "center_lng", "radius_m", "center"] do
      assert drop_not_null =~ "ALTER COLUMN " <> column <> " DROP NOT NULL", column
    end

    assert drop_shape_check ==
             "ALTER TABLE safe_zones DROP CONSTRAINT IF EXISTS safe_zones_shape_fields_check"

    assert String.starts_with?(
             add_shape_check,
             "ALTER TABLE safe_zones ADD CONSTRAINT safe_zones_shape_fields_check"
           )

    assert add_shape_check =~ "(shape = 'circle' AND center_lat IS NOT NULL"
    assert add_shape_check =~ "(shape = 'polygon' AND boundary IS NOT NULL"

    assert boundary_index ==
             "CREATE INDEX IF NOT EXISTS idx_safe_zones_boundary_gist\n    ON safe_zones USING GIST (boundary) WHERE boundary IS NOT NULL"

    # Three tables, each followed by its indexes.
    assert [
             create_push_subscriptions,
             push_subscriptions_index,
             create_webhooks,
             webhooks_index,
             create_deliveries,
             deliveries_pending_index,
             deliveries_owner_index
           ] = deliveries.statements

    assert String.starts_with?(
             create_push_subscriptions,
             "CREATE TABLE IF NOT EXISTS push_subscriptions ("
           )

    for fragment <- [
          "owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
          "endpoint   TEXT NOT NULL CHECK (char_length(trim(endpoint)) > 0)",
          "p256dh     TEXT NOT NULL CHECK (char_length(trim(p256dh)) > 0)",
          "auth       TEXT NOT NULL CHECK (char_length(trim(auth)) > 0)",
          "user_agent TEXT",
          "UNIQUE (owner_id, endpoint)"
        ] do
      assert create_push_subscriptions =~ fragment, fragment
    end

    assert push_subscriptions_index ==
             "CREATE INDEX IF NOT EXISTS idx_push_subscriptions_owner ON push_subscriptions (owner_id)"

    assert String.starts_with?(create_webhooks, "CREATE TABLE IF NOT EXISTS webhooks (")

    for fragment <- [
          "owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
          "secret     TEXT NOT NULL CHECK (char_length(secret) >= 32)",
          "active     BOOLEAN NOT NULL DEFAULT TRUE"
        ] do
      assert create_webhooks =~ fragment, fragment
    end

    assert webhooks_index ==
             "CREATE INDEX IF NOT EXISTS idx_webhooks_owner ON webhooks (owner_id)"

    assert String.starts_with?(create_deliveries, "CREATE TABLE IF NOT EXISTS alert_deliveries (")

    for fragment <- [
          "alert_id         UUID NOT NULL REFERENCES alerts (id) ON DELETE CASCADE",
          "CHECK (channel IN ('web_push', 'webhook'))",
          "target_id        UUID NOT NULL",
          "CHECK (status IN ('pending', 'delivered', 'dead_letter'))",
          "attempts         INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0)",
          "max_attempts     INTEGER NOT NULL DEFAULT 5 CHECK (max_attempts >= 1)",
          "next_attempt_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()",
          "UNIQUE (alert_id, channel, target_id)"
        ] do
      assert create_deliveries =~ fragment, fragment
    end

    assert deliveries_pending_index ==
             "CREATE INDEX IF NOT EXISTS idx_alert_deliveries_pending\n    ON alert_deliveries (next_attempt_at, created_at) WHERE status = 'pending'"

    assert deliveries_owner_index ==
             "CREATE INDEX IF NOT EXISTS idx_alert_deliveries_owner_created\n    ON alert_deliveries (owner_id, created_at DESC)"

    # The handle column and its check, the opt-in default and downgrade, one
    # ALTER TABLE adding every devices column, the devices constraints, and
    # the swap of the real-location index for the published-location one.
    assert [
             add_handle,
             handle_check,
             visibility_default,
             downgrade,
             add_device_columns,
             device_checks,
             drop_real_location_index,
             published_index
           ] = privacy.statements

    assert add_handle == "ALTER TABLE owners\n    ADD COLUMN IF NOT EXISTS community_handle TEXT"
    assert String.starts_with?(handle_check, "DO $$")
    assert handle_check =~ "conname = 'owners_community_handle_check'"
    assert handle_check =~ "char_length(community_handle) BETWEEN 1 AND 40"

    assert visibility_default ==
             "ALTER TABLE devices\n    ALTER COLUMN map_visibility SET DEFAULT 'lost_only'"

    # The downgrade only runs before the projection columns exist: running
    # the file again must not revoke opt-ins made since.
    assert String.starts_with?(downgrade, "DO $$")
    assert downgrade =~ "column_name = 'community_location'"

    assert downgrade =~
             "UPDATE devices SET map_visibility = 'lost_only' WHERE map_visibility = 'community'"

    for fragment <- [
          "is_lost BOOLEAN NOT NULL DEFAULT FALSE",
          "lost_since TIMESTAMPTZ",
          "lost_expires_at TIMESTAMPTZ",
          "community_lat DOUBLE PRECISION",
          "community_lng DOUBLE PRECISION",
          "community_location GEOGRAPHY(POINT, 4326)",
          "community_recorded_at TIMESTAMPTZ",
          "community_is_lost BOOLEAN NOT NULL DEFAULT FALSE",
          "community_is_approximate BOOLEAN NOT NULL DEFAULT TRUE",
          "community_radius_m INTEGER",
          "CHECK (community_radius_m IS NULL OR community_radius_m > 0)"
        ] do
      assert add_device_columns =~ fragment, fragment
    end

    for fragment <- [
          "conname = 'devices_lost_state'",
          "conname = 'devices_private_never_published'",
          "conname = 'devices_lost_only_guard'",
          "conname = 'devices_community_projection_consistent'",
          "map_visibility <> 'private' OR community_location IS NULL",
          "map_visibility <> 'lost_only' OR community_location IS NULL OR community_is_lost"
        ] do
      assert device_checks =~ fragment, fragment
    end

    assert drop_real_location_index == "DROP INDEX IF EXISTS idx_devices_community_location_gist"

    assert String.starts_with?(
             published_index,
             "CREATE INDEX IF NOT EXISTS idx_devices_published_location_gist"
           )

    assert published_index =~ "USING GIST (community_location)"

    # The role column (its CHECK only added with it), the partial admin
    # index, the audit log table and its two indexes.
    assert [add_role, admin_index, create_audit, audit_created_index, audit_target_index] =
             admin.statements

    assert add_role ==
             "ALTER TABLE owners\n    ADD COLUMN IF NOT EXISTS role TEXT NOT NULL DEFAULT 'owner'\n" <>
               "        CHECK (role IN ('owner', 'admin'))"

    assert admin_index ==
             "CREATE INDEX IF NOT EXISTS idx_owners_admin_role\n    ON owners (id)\n    WHERE role = 'admin'"

    assert String.starts_with?(create_audit, "CREATE TABLE IF NOT EXISTS admin_audit_logs (")

    for fragment <- [
          "id             UUID PRIMARY KEY DEFAULT gen_random_uuid()",
          "actor_owner_id UUID REFERENCES owners (id) ON DELETE SET NULL",
          "actor_email    TEXT NOT NULL",
          "'owner_role_changed',",
          "'owner_sessions_revoked',",
          "'device_lost_cleared',",
          "'delivery_retried'",
          "CHECK (target_type IN ('owner', 'device', 'delivery'))",
          "target_id      UUID NOT NULL",
          "metadata       JSONB NOT NULL DEFAULT '{}'::jsonb",
          "created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()"
        ] do
      assert create_audit =~ fragment, fragment
    end

    # The audit actions the API writes; 015 (below) adds removed reports.
    for action <- InternetOfDogs.Domain.Admin.audit_actions() -- [:community_report_removed] do
      assert create_audit =~ "'" <> InternetOfDogs.Domain.Admin.action_to_string(action) <> "'"
    end

    assert audit_created_index ==
             "CREATE INDEX IF NOT EXISTS idx_admin_audit_logs_created\n    ON admin_audit_logs (created_at DESC, id)"

    assert audit_target_index ==
             "CREATE INDEX IF NOT EXISTS idx_admin_audit_logs_target\n    ON admin_audit_logs (target_type, target_id, created_at DESC)"

    # The optional password, the identities table and its owner index, the
    # sign-in transactions table and its expiry index.
    assert [relax_password, create_identities, identities_index, create_tx, tx_index] =
             oauth.statements

    assert relax_password ==
             "ALTER TABLE owners\n    ALTER COLUMN password_hash DROP NOT NULL,\n" <>
               "    DROP CONSTRAINT IF EXISTS owners_password_hash_check"

    assert String.starts_with?(create_identities, "CREATE TABLE IF NOT EXISTS owner_identities (")

    for fragment <- [
          "id               UUID PRIMARY KEY DEFAULT gen_random_uuid()",
          "owner_id         UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
          "provider         TEXT NOT NULL CHECK (provider IN ('google', 'apple'))",
          "provider_subject TEXT NOT NULL CHECK (char_length(provider_subject) BETWEEN 1 AND 255)",
          "email            TEXT,",
          "email_verified   BOOLEAN NOT NULL DEFAULT FALSE",
          "created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW()",
          "UNIQUE (provider, provider_subject)",
          "UNIQUE (owner_id, provider)"
        ] do
      assert create_identities =~ fragment, fragment
    end

    assert identities_index ==
             "CREATE INDEX IF NOT EXISTS idx_owner_identities_owner_id\n    ON owner_identities (owner_id)"

    assert String.starts_with?(create_tx, "CREATE TABLE IF NOT EXISTS oauth_transactions (")

    for fragment <- [
          "state_hash    TEXT PRIMARY KEY CHECK (state_hash ~ '^[0-9a-f]{64}$')",
          "provider      TEXT NOT NULL CHECK (provider IN ('google', 'apple'))",
          "nonce         TEXT NOT NULL",
          "code_verifier TEXT NOT NULL",
          "return_to     TEXT NOT NULL CHECK (return_to IN ('/', '/admin'))",
          "expires_at    TIMESTAMPTZ NOT NULL",
          "created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()"
        ] do
      assert create_tx =~ fragment, fragment
    end

    # 009 allowed the web pages only; 012 (below) adds the mobile handoff, and
    # 014 moves the dashboard from / to /app.
    assert create_tx =~ "CHECK (return_to IN ('/', '/admin'))"

    assert tx_index ==
             "CREATE INDEX IF NOT EXISTS idx_oauth_transactions_expires_at\n    ON oauth_transactions (expires_at)"

    # The mobile push tokens table and its owner index, then the delivery
    # channel check swapped for one that also allows mobile_push.
    assert [create_tokens, tokens_index, drop_channel_check, add_channel_check] =
             mobile_push.statements

    assert String.starts_with?(create_tokens, "CREATE TABLE IF NOT EXISTS mobile_push_tokens (")

    for fragment <- [
          "id           UUID PRIMARY KEY DEFAULT gen_random_uuid()",
          "owner_id     UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
          "platform     TEXT NOT NULL CHECK (platform IN ('ios', 'android'))",
          "provider     TEXT NOT NULL DEFAULT 'expo' CHECK (provider IN ('expo'))",
          "token        TEXT NOT NULL CHECK (char_length(trim(token)) > 0)",
          "device_label TEXT,",
          "created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()",
          "updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()",
          "UNIQUE (owner_id, token)"
        ] do
      assert create_tokens =~ fragment, fragment
    end

    # The platforms and providers the API accepts are exactly the ones the
    # table allows.
    for platform <- [:ios, :android] do
      assert create_tokens =~
               "'" <> InternetOfDogs.Domain.MobilePushToken.platform_to_string(platform) <> "'"
    end

    assert create_tokens =~
             "'" <> InternetOfDogs.Domain.MobilePushToken.provider_to_string(:expo) <> "'"

    assert tokens_index ==
             "CREATE INDEX IF NOT EXISTS idx_mobile_push_tokens_owner ON mobile_push_tokens (owner_id)"

    assert drop_channel_check ==
             "ALTER TABLE alert_deliveries DROP CONSTRAINT IF EXISTS alert_deliveries_channel_check"

    assert add_channel_check ==
             "ALTER TABLE alert_deliveries ADD CONSTRAINT alert_deliveries_channel_check\n" <>
               "    CHECK (channel IN ('web_push', 'webhook', 'mobile_push'))"

    # Every channel the outbox uses is allowed by the new check, and the old
    # check (006) is the one it replaces.
    for channel <- [:web_push, :webhook, :mobile_push] do
      assert add_channel_check =~
               "'" <> InternetOfDogs.Domain.Delivery.channel_to_string(channel) <> "'"
    end

    assert Enum.any?(
             deliveries.statements,
             &(&1 =~ "channel          TEXT NOT NULL CHECK (channel IN ('web_push', 'webhook'))")
           )

    # 011 only moves the column default of gnss_timeout_warm_s from 45 (003,
    # asserted above and left untouched) to 75, the default the API hands
    # out; it neither rewrites existing rows nor touches the bounds.
    assert warm_timeout.statements == [
             "ALTER TABLE devices\n    ALTER COLUMN gnss_timeout_warm_s SET DEFAULT 75"
           ]

    device_id = "00000000-0000-0000-0000-000000000000"
    defaults = InternetOfDogs.Domain.DeviceConfig.default(device_id)
    [set_default] = warm_timeout.statements
    assert set_default =~ "SET DEFAULT #{defaults.gnss_timeout_warm_s}"
    assert defaults.gnss_timeout_warm_s <= defaults.gnss_timeout_cold_s

    # 012 swaps the return_to check of 009 for one that also allows the
    # mobile handoff, then adds the mobile sign-in codes and their expiry
    # index.
    assert [drop_return_to, add_return_to, create_codes, codes_index] =
             mobile_oauth.statements

    assert drop_return_to ==
             "ALTER TABLE oauth_transactions DROP CONSTRAINT IF EXISTS oauth_transactions_return_to_check"

    assert add_return_to ==
             "ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_return_to_check\n" <>
               "    CHECK (return_to IN ('/', '/admin', 'mobile'))"

    assert String.starts_with?(create_codes, "CREATE TABLE IF NOT EXISTS oauth_mobile_codes (")

    for fragment <- [
          "code_hash  TEXT PRIMARY KEY CHECK (code_hash ~ '^[0-9a-f]{64}$')",
          "owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE",
          "expires_at TIMESTAMPTZ NOT NULL",
          "created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()"
        ] do
      assert create_codes =~ fragment, fragment
    end

    # The stored digest of a code satisfies the table's check.
    code_hash = InternetOfDogs.OAuth.MobileCode.hash(InternetOfDogs.OAuth.MobileCode.generate())
    assert Regex.match?(~r/\A[0-9a-f]{64}\z/, code_hash)

    assert codes_index ==
             "CREATE INDEX IF NOT EXISTS idx_oauth_mobile_codes_expires_at\n    ON oauth_mobile_codes (expires_at)"

    # 013 adds the favorite flag and the time of the last ring request, then
    # the index that serves an owner's device list, favorites first.
    assert favorites_and_ring.statements == [
             "ALTER TABLE devices\n" <>
               "    ADD COLUMN IF NOT EXISTS is_favorite BOOLEAN NOT NULL DEFAULT FALSE,\n" <>
               "    ADD COLUMN IF NOT EXISTS ring_requested_at TIMESTAMPTZ",
             "CREATE INDEX IF NOT EXISTS idx_devices_owner_favorite_created\n" <>
               "    ON devices (owner_id, is_favorite DESC, created_at DESC, id)"
           ]

    # 014 moves the dashboard from / to /app. The order matters: the check of
    # 012 refuses '/app' and the new one refuses '/', so the sign-ins under
    # way are updated between dropping the one and adding the other.
    assert [drop_old_return_to, move_to_app, add_app_return_to] = app_return_to.statements

    assert drop_old_return_to == drop_return_to

    assert move_to_app ==
             "UPDATE oauth_transactions SET return_to = '/app' WHERE return_to = '/'"

    assert add_app_return_to ==
             "ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_return_to_check\n" <>
               "    CHECK (return_to IN ('/app', '/admin', 'mobile'))"

    # The return_to values the API accepts are exactly the ones the table allows.
    allowed = Regex.scan(~r/'([^']*)'/, add_app_return_to, capture: :all_but_first)
    assert List.flatten(allowed) == InternetOfDogs.OAuth.Pkce.return_to_values()

    assert InternetOfDogs.OAuth.MobileCode.return_to() in InternetOfDogs.OAuth.Pkce.return_to_values()

    # 015 adds the Lost & Found tables and their indexes, and lets the audit
    # log record removed reports.
    assert [
             create_reports,
             reports_location,
             _reports_created,
             _reports_device,
             create_photos,
             create_updates,
             _updates_report,
             _updates_linked,
             _drop_action,
             add_action,
             _drop_target,
             add_target
           ] = community_reports.statements

    assert create_reports =~
             "owner_id              UUID REFERENCES owners (id) ON DELETE SET NULL"

    assert create_photos =~ "byte_size > 0 AND byte_size <= 2097152"
    assert create_updates =~ "REFERENCES community_reports (id) ON DELETE CASCADE"

    assert reports_location ==
             "CREATE INDEX IF NOT EXISTS idx_community_reports_active_location_gist\n" <>
               "    ON community_reports USING GIST (location) WHERE status = 'active'"

    # Deleting an account or a device sets these columns to NULL: a check on
    # them could then fail, and block the deletion.
    for check <- Regex.scan(~r/CONSTRAINT \w+\s+CHECK.*/, create_reports),
        column <- ["owner_id", "linked_device_id"],
        do: refute(hd(check) =~ column)

    # The audit log takes exactly the actions and targets the API writes.
    quoted = fn sql ->
      ~r/'([^']*)'/ |> Regex.scan(sql, capture: :all_but_first) |> List.flatten()
    end

    alias InternetOfDogs.Domain.Admin
    assert quoted.(add_action) == Enum.map(Admin.audit_actions(), &Admin.action_to_string/1)
    assert quoted.(add_target) == ["owner", "device", "delivery", "community_report"]

    # 016 adds the private cell observations, a hypertable like telemetry.
    assert [create_cells, create_cells_hypertable] = cell_observations.statements

    assert String.starts_with?(create_cells, "CREATE TABLE IF NOT EXISTS cell_observations (")

    assert create_cells_hypertable ==
             "SELECT create_hypertable('cell_observations', by_range('observed_at'), if_not_exists => TRUE)"

    for fragment <- [
          "id          UUID NOT NULL DEFAULT gen_random_uuid()",
          "device_id   UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE",
          "observed_at TIMESTAMPTZ NOT NULL",
          "received_at TIMESTAMPTZ NOT NULL DEFAULT NOW()",
          "neighbors   JSONB NOT NULL DEFAULT '[]'::jsonb",
          "jsonb_typeof(neighbors) = 'array'",
          # A hypertable's unique keys must include the partitioning column.
          "PRIMARY KEY (device_id, observed_at, id)"
        ] do
      assert create_cells =~ fragment, fragment
    end

    # The table allows exactly what the API validates.
    alias InternetOfDogs.Domain.CellObservation
    [rat_check] = Regex.run(~r/CHECK \(rat IN \(.*\)\)/, create_cells)
    assert quoted.(rat_check) == CellObservation.rats()

    for {field, {min, max}} <- CellObservation.bounds() do
      assert create_cells =~ "#{field} >= #{min} AND #{field} <= #{max}", Atom.to_string(field)
    end

    assert create_cells =~ "jsonb_array_length(neighbors) <= #{CellObservation.max_neighbors()}"

    # 017 makes a push token unique by itself instead of per owner (010). The
    # order matters: the duplicates go once the old constraint is dropped,
    # which locks the table, and before the new one is added.
    assert [drop_push_keys, delete_duplicates, add_push_key] = unique_push_token.statements

    assert drop_push_keys ==
             "ALTER TABLE mobile_push_tokens\n" <>
               "    DROP CONSTRAINT IF EXISTS mobile_push_tokens_owner_id_token_key,\n" <>
               "    DROP CONSTRAINT IF EXISTS mobile_push_tokens_token_key"

    # The row registered last stays: every other one is older than some row.
    assert delete_duplicates ==
             "DELETE FROM mobile_push_tokens AS older\n" <>
               "    USING mobile_push_tokens AS newer\n" <>
               "    WHERE older.token = newer.token\n" <>
               "      AND (older.updated_at, older.created_at, older.id)\n" <>
               "        < (newer.updated_at, newer.created_at, newer.id)"

    assert add_push_key ==
             "ALTER TABLE mobile_push_tokens\n" <>
               "    ADD CONSTRAINT mobile_push_tokens_token_key UNIQUE (token)"

    # 018 adds the app's PKCE challenge to a mobile sign-in and to its code.
    assert mobile_pkce.statements ==
             for(
               table <- ["oauth_transactions", "oauth_mobile_codes"],
               do:
                 "ALTER TABLE #{table}\n" <>
                   "    ADD COLUMN IF NOT EXISTS mobile_code_challenge TEXT\n" <>
                   "        CHECK (mobile_code_challenge IS NULL OR mobile_code_challenge ~ '^[A-Za-z0-9_-]{43}$')"
             )

    # The tables take every challenge the API accepts.
    alias InternetOfDogs.OAuth.Pkce
    challenge = Pkce.challenge_s256(Pkce.generate_verifier())
    assert Pkce.validate_code_challenge(challenge, "S256") == {:ok, challenge}
    assert Regex.match?(~r/^[A-Za-z0-9_-]{43}$/, challenge)
  end

  test "statement counts of every bundled migration" do
    {:ok, loaded} = Migrations.load(Migrations.default_directory())
    counts = Enum.map(loaded, &length(&1.statements))
    assert counts == [14, 1, 10, 8, 5, 7, 8, 5, 5, 4, 1, 4, 2, 3, 12, 2, 3, 2]
  end

  test "load/1 of a missing directory" do
    assert {:error, {:directory_unreadable, "does/not/exist", _reason}} =
             Migrations.load("does/not/exist")
  end

  @tag :tmp_dir
  test "load/1 ignores other files and requires .sql files", %{tmp_dir: directory} do
    File.write!(Path.join(directory, "README.md"), "notes")
    assert Migrations.load(directory) == {:error, {:no_migrations, directory}}

    File.write!(Path.join(directory, "002_second.sql"), "SELECT 2;")
    File.write!(Path.join(directory, "001_first.sql"), "SELECT 1;")
    assert {:ok, loaded} = Migrations.load(directory)
    assert versions(loaded) == ["001_first", "002_second"]
  end
end
