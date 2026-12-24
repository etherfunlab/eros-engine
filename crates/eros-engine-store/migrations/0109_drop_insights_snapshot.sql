-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The dated history of a profile table that an earlier release dropped.
-- Nothing writes it, and it has rows only on a deployment old enough to have
-- had that table. The rows are not kept: back the table up before migrating
-- if they are wanted.
--
-- No IF EXISTS and no CASCADE: a missing table is a broken database, and an
-- object this file does not know about that depends on it stops the migration
-- rather than being dropped with it.

DROP TABLE engine.companion_insights_snapshot;
