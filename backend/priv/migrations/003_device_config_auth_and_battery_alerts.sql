-- 003: collar protocol support.
--
-- - devices.token_hash: SHA-256 (lowercase hex) of the per-device collar
--   token. NULL for devices registered before this migration, which keep
--   uploading without a token until one is rotated in.
-- - devices.* configuration columns: the remote DeviceConfig piggybacked on
--   telemetry responses. Bounds and cross-field rules match
--   firmware/crates/tracker-core/src/config.rs and
--   src/pet_tracker/domain/device_config.gleam.
-- - devices.battery_tier(_updated_at): battery tier with hysteresis (see
--   src/pet_tracker/domain/battery.gleam). battery_tier_updated_at is the
--   recorded_at of the newest point that set the tier, so late, out-of-order
--   points cannot overwrite it.
-- - alerts: low_battery / critical_battery types and acknowledged_at.
--
-- Existing devices get the default configuration. Statements are idempotent
-- (IF NOT EXISTS, or DROP ... IF EXISTS before ADD).

ALTER TABLE devices
    ADD COLUMN IF NOT EXISTS token_hash TEXT
        CHECK (token_hash IS NULL OR token_hash ~ '^[0-9a-f]{64}$'),
    ADD COLUMN IF NOT EXISTS tracking_mode TEXT NOT NULL DEFAULT 'normal'
        CHECK (tracking_mode IN ('normal', 'live', 'eco')),
    ADD COLUMN IF NOT EXISTS normal_interval_s INTEGER NOT NULL DEFAULT 300
        CHECK (normal_interval_s BETWEEN 60 AND 3600),
    ADD COLUMN IF NOT EXISTS live_interval_s INTEGER NOT NULL DEFAULT 30
        CHECK (live_interval_s BETWEEN 15 AND 300),
    ADD COLUMN IF NOT EXISTS eco_interval_s INTEGER NOT NULL DEFAULT 900
        CHECK (eco_interval_s BETWEEN 300 AND 7200),
    ADD COLUMN IF NOT EXISTS stationary_max_interval_s INTEGER NOT NULL DEFAULT 1800
        CHECK (stationary_max_interval_s BETWEEN 60 AND 7200),
    ADD COLUMN IF NOT EXISTS stationary_radius_m INTEGER NOT NULL DEFAULT 25
        CHECK (stationary_radius_m BETWEEN 5 AND 500),
    ADD COLUMN IF NOT EXISTS gnss_timeout_warm_s INTEGER NOT NULL DEFAULT 45
        CHECK (gnss_timeout_warm_s BETWEEN 10 AND 300),
    ADD COLUMN IF NOT EXISTS gnss_timeout_cold_s INTEGER NOT NULL DEFAULT 90
        CHECK (gnss_timeout_cold_s BETWEEN 10 AND 300),
    ADD COLUMN IF NOT EXISTS max_batches_per_wake SMALLINT NOT NULL DEFAULT 8
        CHECK (max_batches_per_wake BETWEEN 1 AND 32),
    ADD COLUMN IF NOT EXISTS config_version INTEGER NOT NULL DEFAULT 1
        CHECK (config_version >= 0),
    ADD COLUMN IF NOT EXISTS battery_tier TEXT NOT NULL DEFAULT 'normal'
        CHECK (battery_tier IN ('normal', 'low', 'critical')),
    ADD COLUMN IF NOT EXISTS battery_tier_updated_at TIMESTAMPTZ;

-- Cross-field rules of tracker-core's DeviceConfig::validate.
ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_intervals_order;
ALTER TABLE devices ADD CONSTRAINT devices_intervals_order
    CHECK (live_interval_s <= normal_interval_s AND normal_interval_s <= eco_interval_s);

ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_stationary_max_ge_normal;
ALTER TABLE devices ADD CONSTRAINT devices_stationary_max_ge_normal
    CHECK (normal_interval_s <= stationary_max_interval_s);

ALTER TABLE devices DROP CONSTRAINT IF EXISTS devices_gnss_timeouts_order;
ALTER TABLE devices ADD CONSTRAINT devices_gnss_timeouts_order
    CHECK (gnss_timeout_warm_s <= gnss_timeout_cold_s);

-- Alerts -----------------------------------------------------------------------

-- 001 declared the type check inline, so PostgreSQL named it
-- alerts_alert_type_check.
ALTER TABLE alerts DROP CONSTRAINT IF EXISTS alerts_alert_type_check;
ALTER TABLE alerts ADD CONSTRAINT alerts_alert_type_check
    CHECK (alert_type IN ('exited_safe_zone', 'entered_safe_zone', 'low_battery', 'critical_battery'));

ALTER TABLE alerts ADD COLUMN IF NOT EXISTS acknowledged_at TIMESTAMPTZ;
