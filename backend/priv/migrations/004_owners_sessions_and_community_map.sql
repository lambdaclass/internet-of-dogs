-- 004: owner accounts, owner sessions and the community pet map.
--
-- - owners: dashboard accounts. email is stored trimmed and lowercased;
--   password_hash is a PHC string ($pbkdf2-sha256$i=...$salt$hash, see
--   src/pet_tracker/domain/password.gleam).
-- - owner_sessions: SHA-256 (lowercase hex) of each `pts_` session token,
--   never the token itself. Rows expire after 7 days.
-- - devices.owner_id: the owning account. NULL only for devices registered
--   before this migration; every device created through the API has one, and
--   ownerless devices are invisible to every owner (their collars can still
--   upload telemetry).
-- - devices.map_visibility / approximate_location: community map sharing
--   settings (see src/pet_tracker/domain/community.gleam).
-- - devices.last_*: the newest stored fix, maintained by telemetry ingestion
--   so the community map never scans the telemetry hypertable.
--
-- Statements are idempotent (IF NOT EXISTS, and the backfill only touches
-- devices whose last_recorded_at is still NULL).

CREATE TABLE IF NOT EXISTS owners (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email         TEXT NOT NULL UNIQUE
                      CHECK (email = lower(trim(email)) AND position('@' IN email) > 1),
    display_name  TEXT NOT NULL
                      CHECK (char_length(trim(display_name)) BETWEEN 1 AND 60),
    password_hash TEXT NOT NULL CHECK (char_length(password_hash) > 0),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS owner_sessions (
    token_hash TEXT PRIMARY KEY CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_owner_sessions_owner_id ON owner_sessions (owner_id);
CREATE INDEX IF NOT EXISTS idx_owner_sessions_expires_at ON owner_sessions (expires_at);

-- Devices ----------------------------------------------------------------------

ALTER TABLE devices
    ADD COLUMN IF NOT EXISTS owner_id UUID REFERENCES owners (id) ON DELETE CASCADE,
    ADD COLUMN IF NOT EXISTS map_visibility TEXT NOT NULL DEFAULT 'community'
        CHECK (map_visibility IN ('community', 'private', 'lost_only')),
    ADD COLUMN IF NOT EXISTS approximate_location BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN IF NOT EXISTS last_lat DOUBLE PRECISION
        CHECK (last_lat IS NULL OR (last_lat >= -90 AND last_lat <= 90)),
    ADD COLUMN IF NOT EXISTS last_lng DOUBLE PRECISION
        CHECK (last_lng IS NULL OR (last_lng >= -180 AND last_lng <= 180)),
    ADD COLUMN IF NOT EXISTS last_location GEOGRAPHY(POINT, 4326),
    ADD COLUMN IF NOT EXISTS last_recorded_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_devices_owner_id ON devices (owner_id);
CREATE INDEX IF NOT EXISTS idx_devices_community_location_gist
    ON devices USING GIST (last_location)
    WHERE map_visibility <> 'private' AND last_location IS NOT NULL;

-- Backfill the newest fix of devices that already have telemetry. The
-- correlated subquery walks the telemetry primary key backwards, one device
-- at a time.
UPDATE devices d
SET (last_lat, last_lng, last_location, last_recorded_at) = (
    SELECT t.latitude, t.longitude, t.location, t.recorded_at
    FROM telemetry t
    WHERE t.device_id = d.id
    ORDER BY t.recorded_at DESC
    LIMIT 1
)
WHERE d.last_recorded_at IS NULL
  AND EXISTS (SELECT 1 FROM telemetry t WHERE t.device_id = d.id);
