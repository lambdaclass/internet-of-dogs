-- 017: a mobile push token belongs to at most one owner.
--
-- A push token names one app install on one phone, but 010 made it unique
-- per owner only. A session that expires cannot delete its token, so when
-- somebody else signed in on the same phone, both owners had a row for it
-- and the phone kept getting the alerts of the previous one. The token is
-- now unique by itself, and registering it again under another owner moves
-- its row to that owner (InternetOfDogs.DB.MobilePushTokens.upsert/2).
--
-- - Of the rows that share a token, only the one registered last stays: the
--   latest updated_at, then the latest created_at, then the highest id.
-- - The order matters: dropping the old constraint locks the table until the
--   migration commits, so no duplicate can be stored between the delete and
--   the new constraint.
-- - Deliveries still pending for a deleted row are dead lettered by the
--   worker, like those of any deleted token.
--
-- Statements are idempotent (both constraints are dropped if they exist and
-- the new one is added again; the delete finds no duplicate the second
-- time).

ALTER TABLE mobile_push_tokens
    DROP CONSTRAINT IF EXISTS mobile_push_tokens_owner_id_token_key,
    DROP CONSTRAINT IF EXISTS mobile_push_tokens_token_key;

DELETE FROM mobile_push_tokens AS older
    USING mobile_push_tokens AS newer
    WHERE older.token = newer.token
      AND (older.updated_at, older.created_at, older.id)
        < (newer.updated_at, newer.created_at, newer.id);

ALTER TABLE mobile_push_tokens
    ADD CONSTRAINT mobile_push_tokens_token_key UNIQUE (token);
