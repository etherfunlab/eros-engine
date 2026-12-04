-- Where a persona instance is and what she last wore: one row, two facts
-- (spec 2026-12-04-turn-facts-and-scene-state-design.md §6.1). `*_at` is the
-- write time; `*_turn_at` the `sent_at` of the user message the writing turn
-- answers, the write time for a writer that answers none.
CREATE TABLE engine.chat_scene_state (
    instance_id    uuid PRIMARY KEY
                   REFERENCES engine.persona_instances(id) ON DELETE CASCADE,
    place          text,
    place_at       timestamptz,
    place_turn_at  timestamptz,
    outfit         text,
    outfit_source  text,
    outfit_wear    text,
    outfit_at      timestamptz,
    outfit_turn_at timestamptz
);

DROP INDEX engine.idx_chat_scene_events_notes;

-- Supabase lockdown, as in 0084: REVOKEs only where the roles exist; RLS with
-- no policy leaves the table to the owner and service_role.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
        REVOKE ALL ON engine.chat_scene_state FROM anon;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
        REVOKE ALL ON engine.chat_scene_state FROM authenticated;
    END IF;
END
$$;

ALTER TABLE engine.chat_scene_state ENABLE ROW LEVEL SECURITY;
