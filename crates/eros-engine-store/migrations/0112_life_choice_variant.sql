-- SPDX-License-Identifier: AGPL-3.0-only
--
-- What sets her ask to bed apart from the ordinary one, which has none:
-- `unprotected` for a closer pair, `angry` when she asks out of temper. The
-- user is never told it.
ALTER TABLE engine.life_choices
    ADD COLUMN variant text,
    ADD CONSTRAINT life_choices_variant_check
        CHECK (variant IS NULL
               OR (kind = 'sleep_together' AND variant IN ('unprotected', 'angry')));
