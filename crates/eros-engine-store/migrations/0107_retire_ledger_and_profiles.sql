-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The fact ledger, the profile rebuilt from it, the per-relationship profile
-- of the user and the persona's character_insights are retired. Views (0106)
-- and memory hold what the engine keeps about a user from here on. The rows
-- are not kept: back these tables up before migrating if they are wanted.
--
-- No IF EXISTS and no CASCADE: a missing table is a broken database, and an
-- object this file does not know about that depends on one of them stops the
-- migration rather than being dropped with it.

-- The ledger and the profile.
DROP TABLE engine.human_insights_events;
DROP TABLE engine.human_insights_snapshot;
DROP TABLE engine.human_insights;
DROP TABLE engine.human_profile_state;
DROP TABLE engine.human_facts;
-- Its one caller was human_facts.content_hash.
DROP FUNCTION engine.fact_norm(text);

-- The per-relationship profile of the user.
DROP TABLE engine.user_insights_events;
DROP TABLE engine.user_insights_snapshot;
DROP TABLE engine.user_insights;

-- The persona's side of the same.
DROP TABLE engine.character_insights_events;
DROP TABLE engine.character_insights_snapshot;
DROP TABLE engine.character_insights;

-- A fact tombstone names a row no stream serves any more.
DELETE FROM engine.row_deletions WHERE kind = 'fact';
ALTER TABLE engine.row_deletions DROP CONSTRAINT row_deletions_kind_check;
ALTER TABLE engine.row_deletions
    ADD CONSTRAINT row_deletions_kind_check CHECK (kind IN ('memory', 'view'));
