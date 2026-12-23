-- 015: community reports of lost and found dogs that wear no collar.
--
-- - community_reports: a dog somebody lost or found, at the place its
--   reporter picked on the community map (GET and POST
--   /api/v1/community/reports). It is about a dog that is no device here, so
--   it references none.
-- - reporter_id never leaves the API: other owners see only the reporter's
--   optional owners.community_handle.
-- - A report is on the map while status = 'open' and expires_at is ahead. An
--   expired one keeps status 'open'; the API leaves it out.
-- - idx_community_reports_open_location holds only open reports, the ones the
--   map reads.
--
-- Statements are idempotent (IF NOT EXISTS).

CREATE TABLE IF NOT EXISTS community_reports (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    reporter_id  UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    kind         TEXT NOT NULL CHECK (kind IN ('lost', 'found')),
    pet_name     TEXT,
    description  TEXT NOT NULL CHECK (char_length(trim(description)) BETWEEN 1 AND 500),
    contact_note TEXT,
    latitude     DOUBLE PRECISION NOT NULL CHECK (latitude BETWEEN -90 AND 90),
    longitude    DOUBLE PRECISION NOT NULL CHECK (longitude BETWEEN -180 AND 180),
    location     GEOGRAPHY(POINT, 4326) NOT NULL,
    status       TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved')),
    expires_at   TIMESTAMPTZ NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    resolved_at  TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_community_reports_open_location
    ON community_reports USING GIST (location)
    WHERE status = 'open';

CREATE INDEX IF NOT EXISTS idx_community_reports_reporter
    ON community_reports (reporter_id, created_at DESC);
