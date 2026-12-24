-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Views: how a user regards people and things, as far as their play shows
-- it. One row per view; what it rests on hangs off it by foreign keys. How
-- far a view is trusted is computed from its evidence and never stored.

CREATE TABLE engine.user_views (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL,                 -- attribution; no foreign key
    category   text NOT NULL CHECK (category IN
               ('values','love','life','friendship','world','kink','taste')),
    statement  text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX user_views_user_idx    ON engine.user_views (user_id);
CREATE INDEX user_views_updated_idx ON engine.user_views (updated_at, id);
ALTER TABLE engine.user_views ENABLE ROW LEVEL SECURITY;

-- The lines a view rests on. No text, no persona and no date: the message
-- gives all three.
CREATE TABLE engine.user_view_evidence (
    view_id    uuid NOT NULL REFERENCES engine.user_views(id)    ON DELETE CASCADE,
    message_id uuid NOT NULL REFERENCES engine.chat_messages(id) ON DELETE CASCADE,
    stance     text NOT NULL CHECK (stance   IN ('support','oppose')),
    strength   text NOT NULL CHECK (strength IN ('weak','strong','stated')),
    PRIMARY KEY (view_id, message_id, stance)
);
CREATE INDEX user_view_evidence_message_idx ON engine.user_view_evidence (message_id);
ALTER TABLE engine.user_view_evidence ENABLE ROW LEVEL SECURITY;

-- The reader's cursor, its claim and its failure streak, one per user.
ALTER TABLE engine.user_metadata
    ADD COLUMN views_read_through timestamptz,
    ADD COLUMN views_claimed_at   timestamptz,
    ADD COLUMN views_failures     smallint NOT NULL DEFAULT 0;

-- One row per extraction call. Counts only: it is attributed through the
-- message pointers and holds nothing an erasure would have to blank.
CREATE TABLE engine.view_extraction_events (
    id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    run_id           uuid NOT NULL,
    kind             text NOT NULL CHECK (kind IN ('run','backfill')),
    status           text NOT NULL CHECK (status IN ('ok','empty','parse_error','failed')),
    first_message_id uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    last_message_id  uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    lines            integer NOT NULL,
    applied          jsonb NOT NULL,          -- counts by operation
    rejected         jsonb NOT NULL,          -- counts by reason
    evicted          integer NOT NULL DEFAULT 0,
    generation_id    text REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL,
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX view_extraction_events_first_message_idx ON engine.view_extraction_events (first_message_id);
CREATE INDEX view_extraction_events_last_message_idx  ON engine.view_extraction_events (last_message_id);
CREATE INDEX view_extraction_events_generation_idx    ON engine.view_extraction_events (generation_id);
ALTER TABLE engine.view_extraction_events ENABLE ROW LEVEL SECURITY;

-- Supabase lockdown, as on every table of the schema.
DO $lockdown$
DECLARE r text;
BEGIN
    FOREACH r IN ARRAY ARRAY['anon', 'authenticated'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
            EXECUTE format('REVOKE ALL ON engine.user_views, engine.user_view_evidence, '
                           'engine.view_extraction_events FROM %I', r);
        END IF;
    END LOOP;
END
$lockdown$;

-- A view that is removed leaves a tombstone, as a deleted memory does.
ALTER TABLE engine.row_deletions DROP CONSTRAINT row_deletions_kind_check;
ALTER TABLE engine.row_deletions
    ADD CONSTRAINT row_deletions_kind_check CHECK (kind IN ('memory', 'fact', 'view'));

-- An image-edit instruction is stored like a typed line and tells an image
-- model how to change a picture; the reader of views passes it over. New ones
-- are marked when they are written. These are the stored ones: a user row
-- that quotes a message, was sent with no client id, and is either answered by
-- a picture that revises another or, its turn having stopped before the
-- picture, not answered at all.
UPDATE engine.chat_messages u
   SET metadata = u.metadata || '{"image_edit": true}'::jsonb
 WHERE u.role = 'user'
   AND u.client_msg_id IS NULL
   AND u.metadata ? 'reply_to_message_id'
   AND (EXISTS (SELECT 1 FROM engine.chat_messages a
                 WHERE a.user_message_id = u.id
                   AND a.role = 'assistant'
                   AND a.metadata -> 'image' ? 'edit_of')
        OR NOT EXISTS (SELECT 1 FROM engine.chat_messages a
                        WHERE a.user_message_id = u.id
                          AND a.role = 'assistant'));
