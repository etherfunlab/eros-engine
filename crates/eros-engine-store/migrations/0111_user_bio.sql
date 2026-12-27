-- SPDX-License-Identifier: AGPL-3.0-only
--
-- One short paragraph about the user, written whole from their shared
-- memories and views. `bio_sources` is the digest of what it was written
-- from; `bio_changed_at` moves when it is written or cleared and orders the
-- export; `bio_tried_at` is the last look at the user, and a run's claim.
ALTER TABLE engine.user_metadata
    ADD COLUMN bio            text,
    ADD COLUMN bio_sources    text,
    ADD COLUMN bio_changed_at timestamptz,
    ADD COLUMN bio_tried_at   timestamptz;

CREATE INDEX user_metadata_bio_changed_idx
    ON engine.user_metadata (bio_changed_at, user_id) WHERE bio_changed_at IS NOT NULL;
