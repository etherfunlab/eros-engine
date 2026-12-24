-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Memory has a shared layer (instance_id IS NULL), read by every persona of
-- the user, and a private one. From this release the shared layer holds
-- extracted rows only, and what the user told one persona about their
-- situation or health belongs to that persona.

-- 1. The shared copy of each user line. The relationship's copy stays.
DELETE FROM engine.companion_memories
 WHERE instance_id IS NULL AND category IS NULL;

-- 2. Stored situation and health rows go to the persona who heard them: the
--    instance of the row's session. A row whose session has no instance stays
--    shared. A row whose session is archived is deleted, as the archive would
--    have deleted it.
-- 3. Every row moved or deleted was served by the memories export while it
--    was shared, so each leaves a `memory` tombstone. The lines of step 1
--    were never exported and leave none.
WITH situation AS (
    SELECT m.id, s.instance_id, s.archived
      FROM engine.companion_memories m
      JOIN engine.chat_sessions s ON s.id = m.session_id
     WHERE m.instance_id IS NULL
       AND m.category IS NOT NULL
       AND s.instance_id IS NOT NULL
       AND lower(btrim(m.metadata ->> 'domain', E' \t\n\x0B\f\r')) IN (
               'basic_profile', 'location_culture', 'career', 'education',
               'finance', 'family', 'health', 'mental_health')
), moved AS (
    UPDATE engine.companion_memories m
       SET instance_id = t.instance_id
      FROM situation t
     WHERE m.id = t.id AND NOT t.archived
 RETURNING m.id
), gone AS (
    DELETE FROM engine.companion_memories m
     USING situation t
     WHERE m.id = t.id AND t.archived
 RETURNING m.id
)
INSERT INTO engine.row_deletions (kind, id)
SELECT 'memory', id FROM moved
UNION ALL
SELECT 'memory', id FROM gone;

-- A user's extracted rows, newest first: what the engine reads whole each
-- turn (the situation rows of one relationship, the limits) and what the
-- owner lists. No existing index serves the private half of that list.
CREATE INDEX companion_memories_extracted_owner_idx
    ON engine.companion_memories (user_id, created_at DESC, id DESC)
    WHERE category IS NOT NULL;
