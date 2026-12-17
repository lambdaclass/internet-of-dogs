-- 005: community map privacy hardening (P0 of research/location-privacy.md).
--
-- - owners.community_handle: an optional public name shown next to an
--   owner's pets on the community map instead of the account's display
--   name. NULL (the default) shows only the pet's name.
-- - devices.map_visibility now defaults to 'lost_only' (opt-in sharing).
--   Existing 'community' devices are downgraded: the project is
--   pre-production and every such device was created under the old,
--   leaky default.
-- - devices.is_lost / lost_since / lost_expires_at: explicit Lost state,
--   set and cleared by POST/DELETE /api/v1/devices/:id/lost. It is no
--   longer tied to tracking_mode = 'live', which is now only the collar's
--   wake cadence.
-- - devices.community_*: the materialized public projection (what other
--   owners see). The community read path selects and filters only these
--   columns, never devices.last_*, so its spatial filters and LIMIT can only
--   reveal what the map itself shows. All community_* columns are NULL
--   (and the flags at their defaults) while the pet is not published.
-- - The GiST index on the real last_location, which only served the old
--   community prefilter, is replaced by one on community_location.
--
-- Statements are idempotent (IF NOT EXISTS, constraints added only when
-- missing, and the downgrade UPDATE only runs while the projection columns
-- do not exist yet, so running the file again never revokes an owner's
-- later opt-in, nor trips devices_lost_only_guard on a published pet).

ALTER TABLE owners
    ADD COLUMN IF NOT EXISTS community_handle TEXT;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'owners_community_handle_check') THEN
        ALTER TABLE owners ADD CONSTRAINT owners_community_handle_check CHECK (
            community_handle IS NULL
            OR (community_handle = trim(community_handle)
                AND char_length(community_handle) BETWEEN 1 AND 40));
    END IF;
END $$;

ALTER TABLE devices
    ALTER COLUMN map_visibility SET DEFAULT 'lost_only';

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = current_schema()
          AND table_name = 'devices'
          AND column_name = 'community_location'
    ) THEN
        UPDATE devices SET map_visibility = 'lost_only' WHERE map_visibility = 'community';
    END IF;
END $$;

ALTER TABLE devices
    ADD COLUMN IF NOT EXISTS is_lost BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS lost_since TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS lost_expires_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS community_lat DOUBLE PRECISION
        CHECK (community_lat IS NULL OR (community_lat >= -90 AND community_lat <= 90)),
    ADD COLUMN IF NOT EXISTS community_lng DOUBLE PRECISION
        CHECK (community_lng IS NULL OR (community_lng >= -180 AND community_lng <= 180)),
    ADD COLUMN IF NOT EXISTS community_location GEOGRAPHY(POINT, 4326),
    ADD COLUMN IF NOT EXISTS community_recorded_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS community_is_lost BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS community_is_approximate BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN IF NOT EXISTS community_radius_m INTEGER
        CHECK (community_radius_m IS NULL OR community_radius_m > 0);

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'devices_lost_state') THEN
        ALTER TABLE devices ADD CONSTRAINT devices_lost_state CHECK (
            (is_lost AND lost_since IS NOT NULL AND lost_expires_at > lost_since)
            OR (NOT is_lost AND lost_since IS NULL AND lost_expires_at IS NULL));
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'devices_private_never_published') THEN
        ALTER TABLE devices ADD CONSTRAINT devices_private_never_published CHECK (
            map_visibility <> 'private' OR community_location IS NULL);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'devices_lost_only_guard') THEN
        ALTER TABLE devices ADD CONSTRAINT devices_lost_only_guard CHECK (
            map_visibility <> 'lost_only' OR community_location IS NULL OR community_is_lost);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'devices_community_projection_consistent') THEN
        ALTER TABLE devices ADD CONSTRAINT devices_community_projection_consistent CHECK (
            (community_location IS NULL
                AND community_lat IS NULL
                AND community_lng IS NULL
                AND community_recorded_at IS NULL
                AND NOT community_is_lost
                AND community_radius_m IS NULL)
            OR (community_location IS NOT NULL
                AND community_lat IS NOT NULL
                AND community_lng IS NOT NULL
                AND community_recorded_at IS NOT NULL
                AND ((community_is_approximate AND community_radius_m IS NOT NULL)
                     OR (NOT community_is_approximate AND community_radius_m IS NULL))));
    END IF;
END $$;

DROP INDEX IF EXISTS idx_devices_community_location_gist;

CREATE INDEX IF NOT EXISTS idx_devices_published_location_gist
    ON devices USING GIST (community_location)
    WHERE community_location IS NOT NULL;
