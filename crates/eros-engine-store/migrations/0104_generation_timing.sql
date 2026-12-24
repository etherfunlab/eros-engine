-- SPDX-License-Identifier: AGPL-3.0-only
--
-- How long each generation took, a decision status for a judge that was not
-- asked, and why an arc rewrite was refused.

-- From sending the attempt's request: to the first frame carrying body text
-- (streamed calls only), and to the attempt's end.
ALTER TABLE engine.llm_generations
    ADD COLUMN first_token_ms integer,
    ADD COLUMN duration_ms    integer;

-- The new check accepts every value the old one did, so validating it cannot
-- fail; it holds the table's exclusive lock for one scan of the table.
ALTER TABLE engine.companion_decision_events
    DROP CONSTRAINT companion_decision_events_status_check,
    ADD CONSTRAINT companion_decision_events_status_check CHECK (status = ANY (ARRAY[
        'ok','empty','parse_error','timeout','error','upstream_error','gateway_error','not_asked']));

ALTER TABLE engine.relationship_scan_events
    ADD COLUMN reject text;
COMMENT ON COLUMN engine.relationship_scan_events.reject IS
    'Why the engine''s guard refused an arc rewrite in this run (too_long, shrunk, opening_missing, opening_too_long); null when it refused nothing.';
