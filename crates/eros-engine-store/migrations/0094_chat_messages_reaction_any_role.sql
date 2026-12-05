-- A reaction is the other side's: on an assistant row the user's, on a user
-- row hers (spec 2026-12-05-chat-reaction-design.md §7). Each of the two
-- writers names the role it writes, so nothing replaces the constraint.
ALTER TABLE engine.chat_messages
    DROP CONSTRAINT chat_messages_reaction_assistant_only;
