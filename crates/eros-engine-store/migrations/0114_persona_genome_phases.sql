-- SPDX-License-Identifier: AGPL-3.0-only
--
-- A card's `data.phases`: what its author adds to her reply prompt while the
-- relationship stands somewhere, as validated when the card was written.
-- NULL is a card without phases.
ALTER TABLE engine.persona_genomes ADD COLUMN phases jsonb;
