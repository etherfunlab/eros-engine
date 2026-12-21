-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The event kind `asleep` is a nap from now on: her night's sleep is read
-- from her card's timezone and never stored, so the stored kind takes the
-- name of what it is. `asleep_together` is a different kind and stays.

UPDATE engine.persona_events SET kind = 'napping' WHERE kind = 'asleep';
