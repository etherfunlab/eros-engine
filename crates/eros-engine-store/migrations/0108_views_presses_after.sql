-- SPDX-License-Identifier: AGPL-3.0-only
--
-- When the owner deletes a view, action presses made before that moment are
-- not counted into a button habit again: the reader recounts presses on
-- every run, so without a floor a deleted view would come back from the same
-- presses. NULL means no view was ever deleted by its owner.
ALTER TABLE engine.user_metadata ADD COLUMN views_presses_after timestamptz;
