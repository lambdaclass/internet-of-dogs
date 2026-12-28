-- 018: PKCE between the mobile app and the API (RFC 7636).
--
-- A mobile sign-in ends with a redirect to
-- internetofdogs://auth/callback?code=ptm_... (012). On Android any app can
-- declare that scheme, receive the redirect and exchange the code. The app
-- now starts its sign-in with the S256 challenge of a verifier only it
-- knows, and must present that verifier to exchange the code.
--
-- - oauth_transactions.mobile_code_challenge: the challenge of a sign-in in
--   progress, as GET /api/v1/auth/oauth/:provider/start received it. Not to
--   be confused with code_verifier, the API's own PKCE with the provider.
-- - oauth_mobile_codes.mobile_code_challenge: the same challenge, carried
--   over to the code the sign-in ended with.
--
-- NULL means the sign-in was started without a challenge (web sign-ins, and
-- apps from before this migration), so its code needs no verifier.
--
-- Statements are idempotent (IF NOT EXISTS, which skips the column's check
-- too).

ALTER TABLE oauth_transactions
    ADD COLUMN IF NOT EXISTS mobile_code_challenge TEXT
        CHECK (mobile_code_challenge IS NULL OR mobile_code_challenge ~ '^[A-Za-z0-9_-]{43}$');

ALTER TABLE oauth_mobile_codes
    ADD COLUMN IF NOT EXISTS mobile_code_challenge TEXT
        CHECK (mobile_code_challenge IS NULL OR mobile_code_challenge ~ '^[A-Za-z0-9_-]{43}$');
