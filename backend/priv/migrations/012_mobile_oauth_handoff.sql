-- 012: hand a Google or Apple sign-in over to the mobile app.
--
-- The mobile app signs in through the same provider flow as the web
-- dashboard, in the system browser (ASWebAuthenticationSession on iOS,
-- Chrome Custom Tabs on Android). It cannot read the HttpOnly pt_session
-- cookie that a web sign-in ends with, so a mobile sign-in ends with a
-- redirect to internetofdogs://auth/callback?code=ptm_... instead, and the
-- app trades that code for a session token with
-- POST /api/v1/auth/oauth/mobile-exchange.
--
-- - oauth_transactions.return_to: now also 'mobile', the marker of a
--   mobile sign-in (not a path: the callback never redirects to it).
-- - oauth_mobile_codes: the single-use codes of finished mobile sign-ins,
--   stored as the SHA-256 of the code (like owner_sessions.token_hash), for
--   about two minutes. The exchange consumes its row with
--   DELETE ... RETURNING, so a code never works twice; expired rows are
--   deleted when new codes are issued. A deleted owner takes its codes
--   with it.
--
-- Statements are idempotent (the return_to check is dropped if it exists
-- and added again; IF NOT EXISTS).

ALTER TABLE oauth_transactions DROP CONSTRAINT IF EXISTS oauth_transactions_return_to_check;

ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_return_to_check
    CHECK (return_to IN ('/', '/admin', 'mobile'));

CREATE TABLE IF NOT EXISTS oauth_mobile_codes (
    code_hash  TEXT PRIMARY KEY CHECK (code_hash ~ '^[0-9a-f]{64}$'),
    owner_id   UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_oauth_mobile_codes_expires_at
    ON oauth_mobile_codes (expires_at);
