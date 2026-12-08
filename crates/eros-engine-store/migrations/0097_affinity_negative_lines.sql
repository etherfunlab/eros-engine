-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Affinity 5.1: the bond and chemistry lines go below zero, to their floors
-- -0.62 and -0.35, as `Affinity::bond_score` / `chemistry_score` do. The
-- generated columns are dropped and added back with the new floors;
-- `bond_tier` / `chem_tier` now hold the signed tier the engine writes.
--
-- A lock_timeout fails a blocked migration before the new image serves.

SET LOCAL lock_timeout = '3s';

ALTER TABLE engine.companion_affinity
    DROP COLUMN bond,
    DROP COLUMN chemistry;

ALTER TABLE engine.companion_affinity
    ADD COLUMN bond double precision
        GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.62, (trust + intrigue) / 2))) STORED,
    ADD COLUMN chemistry double precision
        GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.35, (intimacy + tension) / 2))) STORED;
