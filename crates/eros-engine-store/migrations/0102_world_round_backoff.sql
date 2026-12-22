-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A director round that fails waits before its row can be claimed again, and
-- waits longer each time in a row it fails. A round that succeeds sets both
-- back.

ALTER TABLE engine.world_states
    ADD COLUMN failed_rounds integer NOT NULL DEFAULT 0,
    ADD COLUMN retry_after timestamptz;

ALTER TABLE engine.persona_story_insights
    ADD COLUMN failed_rounds integer NOT NULL DEFAULT 0,
    ADD COLUMN retry_after timestamptz;
