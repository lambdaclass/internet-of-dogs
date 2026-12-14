-- 001: initial pet-tracker schema.
--
-- Applied automatically at API startup by the migration runner
-- (src/pet_tracker/db/migrations.gleam), which records this file's SHA-256
-- checksum in schema_migrations. Applied migrations are immutable: change the
-- schema by adding a new numbered file instead of editing this one.
--
-- Every statement is idempotent (IF NOT EXISTS / if_not_exists => TRUE). The
-- statements are the same as in the former first-boot script
-- db/init/001_schema.sql, so databases created by that script upgrade in place:
-- the runner re-applies this file as a no-op and records it.
--
-- PostGIS reminder: points are built as ST_MakePoint(longitude, latitude).

CREATE EXTENSION IF NOT EXISTS timescaledb;
CREATE EXTENSION IF NOT EXISTS postgis;
-- gen_random_uuid() is built into PostgreSQL 13+; pgcrypto is kept for
-- compatibility with tooling that expects it.
CREATE EXTENSION IF NOT EXISTS pgcrypto;

-- Devices --------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS devices (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name        TEXT NOT NULL CHECK (char_length(trim(name)) > 0),
    hardware_id TEXT NOT NULL UNIQUE CHECK (char_length(trim(hardware_id)) > 0),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Telemetry (TimescaleDB hypertable) ------------------------------------------

CREATE TABLE IF NOT EXISTS telemetry (
    device_id   UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    recorded_at TIMESTAMPTZ NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    location    GEOGRAPHY(POINT, 4326) NOT NULL,
    latitude    DOUBLE PRECISION NOT NULL CHECK (latitude >= -90 AND latitude <= 90),
    longitude   DOUBLE PRECISION NOT NULL CHECK (longitude >= -180 AND longitude <= 180),
    altitude_m  DOUBLE PRECISION,
    accuracy_m  DOUBLE PRECISION CHECK (accuracy_m IS NULL OR accuracy_m >= 0),
    speed_mps   DOUBLE PRECISION CHECK (speed_mps IS NULL OR speed_mps >= 0),
    battery_pct SMALLINT CHECK (battery_pct IS NULL OR (battery_pct >= 0 AND battery_pct <= 100)),
    signal_rssi SMALLINT,
    PRIMARY KEY (device_id, recorded_at)
);

SELECT create_hypertable('telemetry', by_range('recorded_at'), if_not_exists => TRUE);

CREATE INDEX IF NOT EXISTS idx_telemetry_location_gist
    ON telemetry USING GIST (location);
CREATE INDEX IF NOT EXISTS idx_telemetry_device_recorded_desc
    ON telemetry (device_id, recorded_at DESC);

-- Safe zones -------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS safe_zones (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    device_id  UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    name       TEXT NOT NULL CHECK (char_length(trim(name)) > 0),
    center_lat DOUBLE PRECISION NOT NULL CHECK (center_lat >= -90 AND center_lat <= 90),
    center_lng DOUBLE PRECISION NOT NULL CHECK (center_lng >= -180 AND center_lng <= 180),
    radius_m   DOUBLE PRECISION NOT NULL CHECK (radius_m > 0),
    center     GEOGRAPHY(POINT, 4326) NOT NULL,
    active     BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_safe_zones_device_active
    ON safe_zones (device_id) WHERE active = TRUE;
CREATE INDEX IF NOT EXISTS idx_safe_zones_center_gist
    ON safe_zones USING GIST (center);

-- Last known inside/outside state per device and safe zone, used to detect
-- boundary crossings. updated_at is the recorded_at of the newest telemetry
-- point that produced the state.
CREATE TABLE IF NOT EXISTS safe_zone_states (
    device_id    UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    safe_zone_id UUID NOT NULL REFERENCES safe_zones (id) ON DELETE CASCADE,
    is_inside    BOOLEAN NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (device_id, safe_zone_id)
);

-- Alerts -----------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS alerts (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    device_id    UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    safe_zone_id UUID REFERENCES safe_zones (id) ON DELETE SET NULL,
    alert_type   TEXT NOT NULL CHECK (alert_type IN ('exited_safe_zone', 'entered_safe_zone')),
    message      TEXT NOT NULL,
    latitude     DOUBLE PRECISION NOT NULL,
    longitude    DOUBLE PRECISION NOT NULL,
    recorded_at  TIMESTAMPTZ NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_alerts_device_recorded_desc
    ON alerts (device_id, recorded_at DESC);
