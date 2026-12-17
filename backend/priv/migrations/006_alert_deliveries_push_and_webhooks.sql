-- 006: external alert delivery through Web Push and signed webhooks.
--
-- - push_subscriptions: browser Push API subscriptions of an owner. endpoint
--   is the push service URL; p256dh (65-byte P-256 public key) and auth
--   (16-byte secret) are canonical unpadded base64url and key the RFC 8291
--   encryption of every message. Re-subscribing the same endpoint updates
--   the row (UNIQUE (owner_id, endpoint)).
-- - webhooks: owner HTTPS endpoints that receive alerts as JSON signed with
--   HMAC-SHA256. secret is "whsec_" + 64 hex digits; the API returns it only
--   when the webhook is created or its secret rotated.
-- - alert_deliveries: the transactional outbox. Telemetry ingestion inserts
--   one 'pending' row per push subscription and active webhook in the same
--   transaction as the alert, so an alert is never stored without its
--   deliveries. The delivery worker claims due rows (FOR UPDATE SKIP LOCKED,
--   leasing them by moving next_attempt_at forward), sends them, and records
--   the outcome: 'delivered', a retry with exponential backoff, or
--   'dead_letter' after a permanent failure or max_attempts attempts.
--   idempotency_key is the alert id, sent with every attempt so receivers
--   process each alert once. target_id points at push_subscriptions or
--   webhooks depending on channel, so it has no foreign key; the worker dead
--   letters deliveries whose target is gone.
--
-- Statements are idempotent (IF NOT EXISTS).

CREATE TABLE IF NOT EXISTS push_subscriptions (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    endpoint   TEXT NOT NULL CHECK (char_length(trim(endpoint)) > 0),
    p256dh     TEXT NOT NULL CHECK (char_length(trim(p256dh)) > 0),
    auth       TEXT NOT NULL CHECK (char_length(trim(auth)) > 0),
    user_agent TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (owner_id, endpoint)
);

CREATE INDEX IF NOT EXISTS idx_push_subscriptions_owner ON push_subscriptions (owner_id);

CREATE TABLE IF NOT EXISTS webhooks (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    name       TEXT NOT NULL CHECK (char_length(trim(name)) > 0),
    url        TEXT NOT NULL CHECK (char_length(trim(url)) > 0),
    secret     TEXT NOT NULL CHECK (char_length(secret) >= 32),
    active     BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_webhooks_owner ON webhooks (owner_id);

CREATE TABLE IF NOT EXISTS alert_deliveries (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id         UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    alert_id         UUID NOT NULL REFERENCES alerts (id) ON DELETE CASCADE,
    channel          TEXT NOT NULL CHECK (channel IN ('web_push', 'webhook')),
    target_id        UUID NOT NULL,
    idempotency_key  TEXT NOT NULL CHECK (char_length(trim(idempotency_key)) > 0),
    status           TEXT NOT NULL DEFAULT 'pending'
                         CHECK (status IN ('pending', 'delivered', 'dead_letter')),
    attempts         INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts     INTEGER NOT NULL DEFAULT 5 CHECK (max_attempts >= 1),
    next_attempt_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_status_code INTEGER,
    last_error       TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    delivered_at     TIMESTAMPTZ,
    dead_lettered_at TIMESTAMPTZ,
    UNIQUE (alert_id, channel, target_id)
);

CREATE INDEX IF NOT EXISTS idx_alert_deliveries_pending
    ON alert_deliveries (next_attempt_at, created_at) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS idx_alert_deliveries_owner_created
    ON alert_deliveries (owner_id, created_at DESC);
