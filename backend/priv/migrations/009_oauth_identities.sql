-- 009: Sign in with Google and Sign in with Apple (OpenID Connect).
--
-- - owners.password_hash: now optional. Accounts created through Google or
--   Apple never get a password, so the column becomes nullable and its
--   non-empty check goes away (a NULL never matches a password at login).
--   Existing accounts keep their hashes.
-- - owner_identities: the federated identities of each owner, keyed by the
--   provider's immutable subject (the id_token `sub`), never by email.
--   An owner has at most one identity per provider. email/email_verified
--   record what the provider last asserted, for support; the account's
--   own email stays in owners.email.
-- - oauth_transactions: the short-lived, single-use state of a sign-in
--   in progress (the SHA-256 of the `state` sent to the provider, the
--   id_token nonce, the PKCE code verifier and where to return). A callback
--   consumes its row with DELETE ... RETURNING, so a state never works
--   twice; expired rows are deleted when new sign-ins start.
--
-- Statements are idempotent (IF EXISTS / IF NOT EXISTS; dropping NOT NULL
-- twice is a no-op).

ALTER TABLE owners
    ALTER COLUMN password_hash DROP NOT NULL,
    DROP CONSTRAINT IF EXISTS owners_password_hash_check;

CREATE TABLE IF NOT EXISTS owner_identities (
    id               UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id         UUID NOT NULL REFERENCES owners (id) ON DELETE CASCADE,
    provider         TEXT NOT NULL CHECK (provider IN ('google', 'apple')),
    provider_subject TEXT NOT NULL CHECK (char_length(provider_subject) BETWEEN 1 AND 255),
    email            TEXT,
    email_verified   BOOLEAN NOT NULL DEFAULT FALSE,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (provider, provider_subject),
    UNIQUE (owner_id, provider)
);

CREATE INDEX IF NOT EXISTS idx_owner_identities_owner_id
    ON owner_identities (owner_id);

CREATE TABLE IF NOT EXISTS oauth_transactions (
    state_hash    TEXT PRIMARY KEY CHECK (state_hash ~ '^[0-9a-f]{64}$'),
    provider      TEXT NOT NULL CHECK (provider IN ('google', 'apple')),
    nonce         TEXT NOT NULL,
    code_verifier TEXT NOT NULL,
    return_to     TEXT NOT NULL CHECK (return_to IN ('/', '/admin')),
    expires_at    TIMESTAMPTZ NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_oauth_transactions_expires_at
    ON oauth_transactions (expires_at);
