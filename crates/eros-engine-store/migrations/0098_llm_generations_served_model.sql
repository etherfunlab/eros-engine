-- SPDX-License-Identifier: AGPL-3.0-only
--
-- The model that answered a generation, as the provider's response named it.
-- `model` keeps what each path already writes there; on the streamed chat
-- reply that is the configured chain entry, which cannot show a provider
-- serving one model id with another model. NULL on every row written before
-- this migration and wherever the response named none. No backfill.
--
-- A nullable column with no default: a catalog change, no table rewrite.
-- A lock_timeout fails a blocked migration before the new image serves.

SET LOCAL lock_timeout = '3s';

ALTER TABLE engine.llm_generations ADD COLUMN served_model text;

COMMENT ON COLUMN engine.llm_generations.served_model IS
    'The model of the response as the provider named it; NULL when it named none.';
