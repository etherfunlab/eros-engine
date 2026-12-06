-- One row per group member's reaction on a message of the user's group chat,
-- spec 2026-12-07-group-seven-members-and-group-chat-reaction-design.md §7.
-- The row belongs to the message and goes with it. `member_session_id` is the
-- member's 1:1 session, the id a group line carries as `speaker_session_id`;
-- a reaction outlives that session, as a line does. A 1:1 row's reaction stays
-- in `chat_messages.reaction` and `reacted_at`.
CREATE TABLE engine.chat_message_reactions (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    message_id uuid NOT NULL REFERENCES engine.chat_messages(id) ON DELETE CASCADE,
    member_session_id uuid REFERENCES engine.chat_sessions(id) ON DELETE SET NULL,
    emoji text NOT NULL,
    reacted_at timestamptz NOT NULL
);

-- One reaction per member per message; the key also covers the FK on message_id.
CREATE UNIQUE INDEX chat_message_reactions_message_member_key
    ON engine.chat_message_reactions (message_id, member_session_id);

-- Covers the FK on member_session_id, so deleting a session does not scan the table.
CREATE INDEX chat_message_reactions_member_idx
    ON engine.chat_message_reactions (member_session_id)
    WHERE member_session_id IS NOT NULL;

-- Supabase lockdown, as in 0084: REVOKEs only where the roles exist; RLS with
-- no policy leaves the table to the owner and service_role.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
        REVOKE ALL ON engine.chat_message_reactions FROM anon;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
        REVOKE ALL ON engine.chat_message_reactions FROM authenticated;
    END IF;
END
$$;

ALTER TABLE engine.chat_message_reactions ENABLE ROW LEVEL SECURITY;
