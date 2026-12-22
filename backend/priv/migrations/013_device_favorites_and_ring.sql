-- 013: favorite pets and ring requests.
--
-- - devices.is_favorite: whether the owner marked the pet as a favorite
--   (PATCH /api/v1/devices/:id/favorite). Favorites come first in
--   GET /api/v1/devices.
-- - devices.ring_requested_at: when the owner last asked the collar to ring
--   (POST /api/v1/devices/:id/ring), NULL if never. The API enforces the
--   cooldown between two requests from it.
-- - idx_devices_owner_favorite_created serves the owner's device list in its
--   order.
--
-- Other owners never see either column (neither is part of the community map
-- projection), and changing them does not change config_version.
--
-- Statements are idempotent (IF NOT EXISTS).

ALTER TABLE devices
    ADD COLUMN IF NOT EXISTS is_favorite BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS ring_requested_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_devices_owner_favorite_created
    ON devices (owner_id, is_favorite DESC, created_at DESC, id);
