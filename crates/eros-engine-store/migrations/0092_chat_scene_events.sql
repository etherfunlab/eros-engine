-- One row per call of the scene director (`pde_scene`) or the scene
-- secretary (`scene_extraction`), spec 2026-12-03-scene-director-and-
-- secretary-design.md §7.1. The newest secretary row of an instance with a
-- scene is where she is. `instance_id` attributes the row and has no
-- foreign key, as `character_insights_events.instance_id` has none.
CREATE TABLE engine.chat_scene_events (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    instance_id uuid NOT NULL,
    session_id uuid REFERENCES engine.chat_sessions(id) ON DELETE SET NULL,
    message_id uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    role text NOT NULL CHECK (role IN ('director', 'secretary')),
    status text NOT NULL CHECK (status IN ('ok', 'exhausted')),
    scene text,
    payload jsonb,
    generation_id text REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL,
    llm_attempts jsonb,
    gateway_errors jsonb,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_chat_scene_events_instance_time
    ON engine.chat_scene_events (instance_id, created_at DESC);
-- The rows that are notes (spec §7.2), so the note read does not walk the
-- instance's other rows. The read repeats this predicate.
CREATE INDEX idx_chat_scene_events_notes
    ON engine.chat_scene_events (instance_id, created_at DESC)
    WHERE role = 'secretary' AND status = 'ok' AND scene IS NOT NULL AND scene <> '';
CREATE INDEX idx_chat_scene_events_session ON engine.chat_scene_events (session_id);
CREATE INDEX idx_chat_scene_events_message ON engine.chat_scene_events (message_id);
CREATE INDEX idx_chat_scene_events_generation ON engine.chat_scene_events (generation_id);

-- Supabase lockdown, as in 0084: REVOKEs only where the roles exist; RLS with
-- no policy leaves the table to the owner and service_role.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
        REVOKE ALL ON engine.chat_scene_events FROM anon;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
        REVOKE ALL ON engine.chat_scene_events FROM authenticated;
    END IF;
END
$$;

ALTER TABLE engine.chat_scene_events ENABLE ROW LEVEL SECURITY;
