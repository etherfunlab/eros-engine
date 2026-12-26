-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A burst of plain messages is answered as one turn: the queue row that is
-- claimed drives it, and the older rows folded into it are `merged`, each
-- pointing at the driving row. A merged row has no outcome of its own.
ALTER TABLE engine.chat_turn_queue
    DROP CONSTRAINT chat_turn_queue_status_check,
    ADD CONSTRAINT chat_turn_queue_status_check
        CHECK (status IN ('pending', 'claimed', 'done', 'failed', 'merged')),
    ADD COLUMN merged_into uuid
        REFERENCES engine.chat_turn_queue(id) ON DELETE SET NULL;

CREATE INDEX chat_turn_queue_merged_into_idx
    ON engine.chat_turn_queue (merged_into) WHERE merged_into IS NOT NULL;
