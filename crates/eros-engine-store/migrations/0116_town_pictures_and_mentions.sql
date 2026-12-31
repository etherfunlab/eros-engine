-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Whether a town post carries a picture, and the image request made for it.
ALTER TABLE engine.world_posts
    ADD COLUMN with_image boolean NOT NULL DEFAULT false,
    ADD COLUMN image_request jsonb;

-- The character a user's comment mentions. A comment a character wrote mentions
-- none, and removing the instance keeps the comment without the mention.
ALTER TABLE engine.world_post_comments
    ADD COLUMN mention_instance_id uuid
        REFERENCES engine.persona_instances(id) ON DELETE SET NULL,
    ADD CONSTRAINT world_post_comments_mention_on_user_comment
        CHECK (mention_instance_id IS NULL OR author_instance_id IS NULL);

CREATE INDEX idx_world_post_comments_mention_instance_id
    ON engine.world_post_comments (mention_instance_id)
    WHERE mention_instance_id IS NOT NULL;

-- `world_post` joins the sources of an image event. NOT VALID: the rows already
-- there passed the narrower list, so they are not scanned again.
ALTER TABLE engine.chat_images_events DROP CONSTRAINT chat_images_events_source_check;
ALTER TABLE engine.chat_images_events ADD CONSTRAINT chat_images_events_source_check
    CHECK (source = ANY (ARRAY['chat_reply_text_image'::text, 'chat_reply_image'::text,
        'compose_endpoint'::text, 'compose_endpoint_stream'::text, 'image_edit'::text,
        'event'::text, 'world_post'::text])) NOT VALID;
