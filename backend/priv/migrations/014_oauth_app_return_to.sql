-- 014: web sign-ins return to /app, not /.
--
-- The dashboard moved from / to /app, so that the website can own / in
-- production. oauth_transactions.return_to now takes '/app' where 012 took
-- '/'; '/admin' and 'mobile' are unchanged.
--
-- - Sign-ins that are under way during the upgrade (rows live 10 minutes)
--   move to '/app', so they finish on the dashboard.
-- - The order matters: the check of 012 refuses '/app' and the new one
--   refuses '/', so the rows are updated after the old check is dropped and
--   before the new one is added.
--
-- Statements are idempotent (the return_to check is dropped if it exists
-- and added again; the update finds no '/' the second time).

ALTER TABLE oauth_transactions DROP CONSTRAINT IF EXISTS oauth_transactions_return_to_check;

UPDATE oauth_transactions SET return_to = '/app' WHERE return_to = '/';

ALTER TABLE oauth_transactions ADD CONSTRAINT oauth_transactions_return_to_check
    CHECK (return_to IN ('/app', '/admin', 'mobile'));
