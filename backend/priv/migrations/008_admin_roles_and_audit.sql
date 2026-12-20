-- 008: platform admin roles and the admin audit log.
--
-- - owners.role: 'owner' (every account so far, and every new one by
--   default) or 'admin' (platform operators, who may call
--   /api/v1/admin/*). Accounts become admins only through the ADMIN_EMAILS
--   bootstrap (at startup and at registration) or an existing admin's
--   PATCH /api/v1/admin/owners/:id/role; public registration never sets it.
--   The partial index serves the anti-lockout check, which locks every
--   admin row before demoting one.
-- - admin_audit_logs: one row per admin support action, written in the
--   same transaction as the change it records. actor_email is copied so the
--   trail stays readable if the actor's account goes away (actor_owner_id
--   then becomes NULL). target_id points at owners, devices or
--   alert_deliveries depending on target_type, so it has no foreign key.
--   metadata holds action-specific details and never a secret.
--
-- Statements are idempotent (IF NOT EXISTS; the role CHECK is only added
-- together with the column).

ALTER TABLE owners
    ADD COLUMN IF NOT EXISTS role TEXT NOT NULL DEFAULT 'owner'
        CHECK (role IN ('owner', 'admin'));

CREATE INDEX IF NOT EXISTS idx_owners_admin_role
    ON owners (id)
    WHERE role = 'admin';

CREATE TABLE IF NOT EXISTS admin_audit_logs (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    actor_owner_id UUID REFERENCES owners (id) ON DELETE SET NULL,
    actor_email    TEXT NOT NULL,
    action         TEXT NOT NULL
                       CHECK (action IN (
                           'owner_role_changed',
                           'owner_sessions_revoked',
                           'device_lost_cleared',
                           'delivery_retried'
                       )),
    target_type    TEXT NOT NULL
                       CHECK (target_type IN ('owner', 'device', 'delivery')),
    target_id      UUID NOT NULL,
    metadata       JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_admin_audit_logs_created
    ON admin_audit_logs (created_at DESC, id);

CREATE INDEX IF NOT EXISTS idx_admin_audit_logs_target
    ON admin_audit_logs (target_type, target_id, created_at DESC);
