-- 010: native mobile push notifications (iOS and Android) through Expo.
--
-- - mobile_push_tokens: the push tokens of an owner's mobile app installs.
--   provider is the push service that issued token ('expo' only for now:
--   tokens look like ExponentPushToken[...] and are sent through the Expo
--   Push API, which forwards to APNs or FCM); platform is the device's OS.
--   device_label is an optional, owner-facing name for the install.
--   Registering the same token again updates its row and bumps updated_at
--   (UNIQUE (owner_id, token)).
-- - alert_deliveries.channel: now also 'mobile_push', whose target_id
--   points at mobile_push_tokens (still no foreign key; the worker dead
--   letters deliveries whose target is gone, and deletes a token Expo
--   reports as DeviceNotRegistered).
--
-- Statements are idempotent (IF NOT EXISTS; the channel check is dropped
-- if it exists and added again).

CREATE TABLE IF NOT EXISTS mobile_push_tokens (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id     UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    platform     TEXT NOT NULL CHECK (platform IN ('ios', 'android')),
    provider     TEXT NOT NULL DEFAULT 'expo' CHECK (provider IN ('expo')),
    token        TEXT NOT NULL CHECK (char_length(trim(token)) > 0),
    device_label TEXT,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (owner_id, token)
);

CREATE INDEX IF NOT EXISTS idx_mobile_push_tokens_owner ON mobile_push_tokens (owner_id);

ALTER TABLE alert_deliveries DROP CONSTRAINT IF EXISTS alert_deliveries_channel_check;

ALTER TABLE alert_deliveries ADD CONSTRAINT alert_deliveries_channel_check
    CHECK (channel IN ('web_push', 'webhook', 'mobile_push'));
