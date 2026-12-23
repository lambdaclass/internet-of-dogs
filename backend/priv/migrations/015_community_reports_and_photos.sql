-- 015: community Lost & Found reports, their photos and their updates.
--
-- - community_reports: a "I found a lost dog" or "my dog is lost" report,
--   shown on the public map. Anyone can file one: owner_id is NULL for a
--   visitor without an account, who manages the report with a secret crt_
--   token instead (management_token_hash is its SHA-256). lat/lng/location
--   are the pin the reporter dropped: never a collar position, and nothing
--   here is copied from devices.last_*. linked_device_id only says which
--   collar a signed-in owner's lost report is about. Reports leave the map
--   at expires_at (the API reads status 'active' past it as 'expired').
-- - community_report_photos: up to three photos per report, already stripped
--   of EXIF, GPS and other metadata by the API.
-- - community_report_updates: comments, sighting pins, and links between a
--   found and a lost report.
-- - admin_audit_logs: now also 'community_report_removed' on a
--   'community_report'.
--
-- The checks that depend on who filed a report never look at owner_id or
-- linked_device_id: both become NULL when the account or the device is
-- deleted, and a check that failed then would block that deletion. Guest
-- reports are the ones with a management token, and a linked lost report
-- stores its pet's name.
--
-- Statements are idempotent (IF NOT EXISTS; the audit checks are dropped if
-- they exist and added again).

CREATE TABLE IF NOT EXISTS community_reports (
    id                    UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    kind                  TEXT NOT NULL CHECK (kind IN ('lost', 'found')),
    status                TEXT NOT NULL DEFAULT 'active'
                          CHECK (status IN ('active', 'reunited', 'expired', 'removed')),
    owner_id              UUID REFERENCES owners (id) ON DELETE SET NULL,
    linked_device_id      UUID REFERENCES devices (id) ON DELETE SET NULL,
    management_token_hash BYTEA CHECK (octet_length(management_token_hash) = 32),
    pet_name              TEXT CHECK (char_length(pet_name) BETWEEN 1 AND 80),
    size                  TEXT NOT NULL CHECK (size IN ('small', 'medium', 'large', 'unknown')),
    colors                TEXT NOT NULL CHECK (char_length(colors) BETWEEN 1 AND 120),
    breed                 TEXT CHECK (char_length(breed) BETWEEN 1 AND 80),
    has_collar            TEXT NOT NULL DEFAULT 'unknown'
                          CHECK (has_collar IN ('yes', 'no', 'unknown')),
    custody_state         TEXT CHECK (custody_state IS NULL
                                      OR custody_state IN ('with_finder', 'roaming')),
    description           TEXT NOT NULL CHECK (char_length(description) BETWEEN 1 AND 1000),
    lat                   DOUBLE PRECISION NOT NULL CHECK (lat BETWEEN -90 AND 90),
    lng                   DOUBLE PRECISION NOT NULL CHECK (lng BETWEEN -180 AND 180),
    location              GEOGRAPHY(POINT, 4326) NOT NULL,
    location_note         TEXT CHECK (char_length(location_note) BETWEEN 1 AND 200),
    observed_at           TIMESTAMPTZ NOT NULL,
    expires_at            TIMESTAMPTZ NOT NULL,
    contact_name          TEXT CHECK (char_length(contact_name) BETWEEN 1 AND 80),
    contact_info          TEXT CHECK (char_length(contact_info) BETWEEN 3 AND 160),
    flag_count            INTEGER NOT NULL DEFAULT 0 CHECK (flag_count >= 0),
    created_at            TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT community_reports_lost_has_name CHECK (kind <> 'lost' OR pet_name IS NOT NULL),
    CONSTRAINT community_reports_custody_is_found
        CHECK (custody_state IS NULL OR kind = 'found'),
    CONSTRAINT community_reports_guest_has_contact
        CHECK (management_token_hash IS NULL OR contact_info IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS idx_community_reports_active_location_gist
    ON community_reports USING GIST (location) WHERE status = 'active';

CREATE INDEX IF NOT EXISTS idx_community_reports_status_created
    ON community_reports (status, created_at DESC, id);

CREATE INDEX IF NOT EXISTS idx_community_reports_linked_device
    ON community_reports (linked_device_id) WHERE linked_device_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS community_report_photos (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    report_id    UUID NOT NULL REFERENCES community_reports (id) ON DELETE CASCADE,
    position     SMALLINT NOT NULL CHECK (position BETWEEN 0 AND 2),
    content_type TEXT NOT NULL
                 CHECK (content_type IN ('image/jpeg', 'image/png', 'image/webp')),
    byte_size    INTEGER NOT NULL CHECK (byte_size > 0 AND byte_size <= 2097152),
    data         BYTEA NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (report_id, position),
    CONSTRAINT community_report_photos_size_matches CHECK (octet_length(data) = byte_size)
);

CREATE TABLE IF NOT EXISTS community_report_updates (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    report_id        UUID NOT NULL REFERENCES community_reports (id) ON DELETE CASCADE,
    owner_id         UUID REFERENCES owners (id) ON DELETE SET NULL,
    author_name      TEXT NOT NULL CHECK (char_length(author_name) BETWEEN 1 AND 60),
    kind             TEXT NOT NULL CHECK (kind IN ('comment', 'sighting', 'match_link')),
    body             TEXT NOT NULL CHECK (char_length(body) BETWEEN 1 AND 600),
    lat              DOUBLE PRECISION CHECK (lat BETWEEN -90 AND 90),
    lng              DOUBLE PRECISION CHECK (lng BETWEEN -180 AND 180),
    location         GEOGRAPHY(POINT, 4326),
    linked_report_id UUID REFERENCES community_reports (id) ON DELETE SET NULL,
    observed_at      TIMESTAMPTZ,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT community_report_updates_sighting_has_pin
        CHECK ((kind = 'sighting') = (lat IS NOT NULL AND lng IS NOT NULL AND location IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS idx_community_report_updates_report
    ON community_report_updates (report_id, created_at, id);

CREATE INDEX IF NOT EXISTS idx_community_report_updates_linked_report
    ON community_report_updates (linked_report_id) WHERE linked_report_id IS NOT NULL;

ALTER TABLE admin_audit_logs DROP CONSTRAINT IF EXISTS admin_audit_logs_action_check;

ALTER TABLE admin_audit_logs ADD CONSTRAINT admin_audit_logs_action_check
    CHECK (action IN ('owner_role_changed', 'owner_sessions_revoked', 'device_lost_cleared',
                      'delivery_retried', 'community_report_removed'));

ALTER TABLE admin_audit_logs DROP CONSTRAINT IF EXISTS admin_audit_logs_target_type_check;

ALTER TABLE admin_audit_logs ADD CONSTRAINT admin_audit_logs_target_type_check
    CHECK (target_type IN ('owner', 'device', 'delivery', 'community_report'));
