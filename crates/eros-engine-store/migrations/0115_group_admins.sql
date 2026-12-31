-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Whether a group member is flagged as an admin of that group. The flag is on
-- the membership row, so a member who is removed and added again starts as none.
ALTER TABLE engine.chat_session_members ADD COLUMN is_admin boolean NOT NULL DEFAULT false;
