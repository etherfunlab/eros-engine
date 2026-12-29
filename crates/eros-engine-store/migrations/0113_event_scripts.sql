-- SPDX-License-Identifier: AGPL-3.0-only
--
-- An event's script, written once, and the beats of it already spoken (spec
-- 2026-12-29-event-scriptwriter-design.md §7). Neither table carries a user,
-- an instance or a session: the event says all three.

CREATE TABLE engine.persona_event_scripts (
    event_id       uuid PRIMARY KEY REFERENCES engine.persona_events(id) ON DELETE CASCADE,
    status         text NOT NULL CHECK (status IN ('ok', 'exhausted')),
    group_name     text NOT NULL,
    premise        text,
    beats          jsonb,
    generation_id  text,
    llm_attempts   jsonb,
    gateway_errors jsonb,
    created_at     timestamptz NOT NULL DEFAULT now(),
    CHECK ((status = 'ok' AND premise IS NOT NULL AND beats IS NOT NULL)
        OR (status = 'exhausted' AND premise IS NULL AND beats IS NULL))
);

CREATE TABLE engine.persona_event_beats (
    event_id   uuid NOT NULL REFERENCES engine.persona_event_scripts(event_id) ON DELETE CASCADE,
    beat       smallint NOT NULL,
    message_id uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    PRIMARY KEY (event_id, beat)
);
CREATE UNIQUE INDEX persona_event_beats_message_uidx
    ON engine.persona_event_beats (message_id) WHERE message_id IS NOT NULL;

ALTER TABLE engine.persona_event_scripts ENABLE ROW LEVEL SECURITY;
ALTER TABLE engine.persona_event_beats ENABLE ROW LEVEL SECURITY;
