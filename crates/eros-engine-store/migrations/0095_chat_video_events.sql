-- One row per video-prompt job (`chat_video_prompt_compose`), spec
-- 2026-12-05-video-prompt-compose-design.md §7: the job and its audit. `id`
-- is the job id. The row belongs to the picture's message and goes with it;
-- session, instance and user follow from the message. `inputs` holds the
-- sections the model was given and whether a picture was attached, never the
-- picture's URL.
CREATE TABLE engine.chat_video_events (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    message_id uuid NOT NULL REFERENCES engine.chat_messages(id) ON DELETE CASCADE,
    status text NOT NULL CHECK (status IN ('pending', 'ok', 'exhausted')),
    inputs jsonb NOT NULL,
    prompt text,
    generation_id text REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL,
    attempts smallint NOT NULL DEFAULT 0,
    last_failure text,
    llm_attempts jsonb,
    gateway_errors jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz
);

CREATE INDEX idx_chat_video_events_message ON engine.chat_video_events (message_id);
CREATE INDEX idx_chat_video_events_generation ON engine.chat_video_events (generation_id);

-- Supabase lockdown, as in 0084: REVOKEs only where the roles exist; RLS with
-- no policy leaves the table to the owner and service_role.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
        REVOKE ALL ON engine.chat_video_events FROM anon;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
        REVOKE ALL ON engine.chat_video_events FROM authenticated;
    END IF;
END
$$;

ALTER TABLE engine.chat_video_events ENABLE ROW LEVEL SECURITY;
