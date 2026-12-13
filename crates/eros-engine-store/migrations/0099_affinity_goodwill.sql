-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Goodwill: what she makes of the user as a person, apart from where the
-- relationship stands. It moves a little on every judged turn and on every
-- settled date, by the judge's endpoint levels, and nothing resets or decays
-- it. Every existing row reads 0, the state in which no goodwill roll acts.
-- No backfill.
--
-- Additive: a NOT NULL column with a constant default is a catalog change,
-- no table rewrite. An older image's queries name their own columns, so it
-- ignores this one. A lock_timeout fails a blocked migration before the new
-- image serves.

SET LOCAL lock_timeout = '3s';

ALTER TABLE engine.companion_affinity
    ADD COLUMN goodwill double precision NOT NULL DEFAULT 0,
    ADD CONSTRAINT companion_affinity_goodwill_range CHECK (goodwill >= -1 AND goodwill <= 1);

COMMENT ON COLUMN engine.companion_affinity.goodwill IS
    'What she makes of the user as a person, -1..=1: up 0.01 on a judged warmth level 3, down 0.05 on a judged patience level 1.';
