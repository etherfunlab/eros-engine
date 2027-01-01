-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The comment a character's town comment answers. A user's comment answers none
-- (it has the mention), and deleting the answered comment keeps the answer
-- without its target.
ALTER TABLE engine.world_post_comments
    ADD COLUMN reply_to_comment_id uuid
        REFERENCES engine.world_post_comments(id) ON DELETE SET NULL,
    ADD CONSTRAINT world_post_comments_reply_to_on_character_comment
        CHECK (reply_to_comment_id IS NULL OR author_instance_id IS NOT NULL);

CREATE INDEX idx_world_post_comments_reply_to_comment_id
    ON engine.world_post_comments (reply_to_comment_id)
    WHERE reply_to_comment_id IS NOT NULL;
