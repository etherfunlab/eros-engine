-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Per-user facts: one row per user, one typed column per fact (spec
-- 2026-12-19-fame-design.md §3). `fame` is the first. A user with no row
-- reads as every column's default.
--
-- Additive: a new table that an older image never names. `user_id` carries no
-- foreign key, as no engine.* column that references a user does.

CREATE TABLE engine.user_metadata (
    user_id    uuid PRIMARY KEY,
    fame       double precision NOT NULL DEFAULT 0
               CONSTRAINT user_metadata_fame_range CHECK (fame >= -1 AND fame <= 1),
    updated_at timestamptz NOT NULL DEFAULT now()
);

COMMENT ON TABLE engine.user_metadata IS
    'One row per user: the home of the facts the engine keeps per user. One typed column per fact; user_id has no foreign key.';

COMMENT ON COLUMN engine.user_metadata.fame IS
    'How well the user is received across every persona, -1..=1: it moves with the answers their actions are stored with (accept up by tier, refuse down 0.01). No decay.';

-- Supabase lockdown, as in 0084: REVOKEs only where the roles exist; RLS with
-- no policy leaves the table to the owner and service_role.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
        REVOKE ALL ON engine.user_metadata FROM anon;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
        REVOKE ALL ON engine.user_metadata FROM authenticated;
    END IF;
END
$$;

ALTER TABLE engine.user_metadata ENABLE ROW LEVEL SECURITY;
