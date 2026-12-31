// SPDX-License-Identifier: AGPL-3.0-only

//! Group chat sessions and their members
//! (docs/superpowers/specs/2026-10-12-group-chat-design.md §3).
//!
//! A group is a `chat_sessions` row with `channel = 'group'`. Its members are
//! the caller's own 1:1 text sessions. Every write that changes membership
//! runs under `FOR UPDATE` on the group row, which is what holds the cap.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use eros_engine_core::group::MAX_GROUP_MEMBERS;

pub struct GroupRepo<'a> {
    pub pool: &'a PgPool,
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct GroupMember {
    pub member_session_id: Uuid,
    pub instance_id: Uuid,
    pub joined_at: DateTime<Utc>,
    /// Flagged as an admin of the group.
    pub is_admin: bool,
}

/// The group's newest visible row (spec 2026-10-26-group-member-scopes-and-
/// last-message-design.md §3): a user or assistant row that is not a
/// product answer and has text or an image.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct GroupLastMessage {
    pub message_id: Uuid,
    pub role: String,
    /// The speaker's member session on an assistant row; `None` on a user row.
    pub speaker_session_id: Option<Uuid>,
    /// The content, trimmed and cut to its first 120 characters.
    pub preview: String,
    pub is_image: bool,
    pub sent_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_active_at: DateTime<Utc>,
    pub members: Vec<GroupMember>,
    pub last_message: Option<GroupLastMessage>,
    /// Rows a read call would stamp that a client shows: the group's visible
    /// assistant rows with no `read_at`.
    pub unread_count: i64,
}

/// One member's reaction on a user row of the group (spec 2026-12-07-group-
/// seven-members-and-group-chat-reaction-design.md §7).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GroupReaction {
    pub message_id: Uuid,
    /// The member's 1:1 session; `None` once that session is gone.
    pub member_session_id: Option<Uuid>,
    pub emoji: String,
    pub reacted_at: DateTime<Utc>,
}

/// A reaction in a turn's window with the row it is on: a member's on a user
/// row (spec 2026-12-07-group-seven-members-and-group-chat-reaction-design.md
/// §9), or the user's on a member's line (spec 2026-12-28-group-user-reaction-
/// and-claims-released-on-stop-design.md §1).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GroupReactedMessage {
    /// The row's text; a user row's is the effective one, `pre_filter_content`
    /// when not blank.
    pub content: String,
    /// The row carries a `metadata.action`: a user row's action.
    pub is_action: bool,
    /// The row carries a `metadata.image_url`: a picture the user sent.
    pub has_image_url: bool,
    /// The row carries a `metadata.image` marker: a member's picture.
    pub is_image: bool,
    /// The reaction is the user's and the row a member's line.
    pub by_user: bool,
    /// On a member's reaction, her 1:1 session; `None` once that session is
    /// gone, and on a reaction of the user's.
    pub member_session_id: Option<Uuid>,
    /// On a reaction of the user's, the session of the member whose line it
    /// is; `None` when the line has no speaker, and on a member's reaction.
    pub speaker_session_id: Option<Uuid>,
    pub emoji: String,
}

/// Why a session cannot join a group. `NotFound` covers "not yours" too, so a
/// caller never learns another user's session exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberRefusal {
    NotFound,
    WrongChannel,
    Archived,
    /// The session's instance is a BYOC one; a group has no card to open.
    Byoc,
    InstanceAlreadyMember,
    GroupFull,
}

#[derive(sqlx::FromRow)]
struct GroupRow {
    id: Uuid,
    user_id: Uuid,
    title: Option<String>,
    created_at: DateTime<Utc>,
    last_active_at: DateTime<Utc>,
    #[sqlx(flatten)]
    last_message: LastMessageColumns,
    unread_count: i64,
}

/// The lateral join's columns, all NULL for a group with no visible row.
#[derive(sqlx::FromRow)]
struct LastMessageColumns {
    lm_message_id: Option<Uuid>,
    lm_role: Option<String>,
    lm_speaker_session_id: Option<Uuid>,
    lm_preview: Option<String>,
    lm_is_image: Option<bool>,
    lm_sent_at: Option<DateTime<Utc>>,
}

impl LastMessageColumns {
    fn into_message(self) -> Option<GroupLastMessage> {
        Some(GroupLastMessage {
            message_id: self.lm_message_id?,
            role: self.lm_role?,
            speaker_session_id: self.lm_speaker_session_id,
            preview: self.lm_preview?,
            is_image: self.lm_is_image?,
            sent_at: self.lm_sent_at?,
        })
    }
}

/// A row a client shows, on the `chat_messages` alias `m`: a user or
/// assistant row that is not a product answer and has text or an image. The
/// one rule behind both `last_message` and `unread_count`.
macro_rules! visible_row {
    () => {
        "m.role IN ('user', 'assistant') \
         AND m.channel IS DISTINCT FROM 'product_qa' \
         AND (btrim(m.content, E' \\t\\r\\n\\f\\013') <> '' OR m.metadata ? 'image')"
    };
}

/// A group row with its newest visible message and its unread count, for
/// `get` and `list`.
const GROUP_SQL: &str = concat!(
    "SELECT s.id, s.user_id, s.title, s.created_at, s.last_active_at, \
            lm.id AS lm_message_id, lm.role AS lm_role, \
            lm.speaker_session_id AS lm_speaker_session_id, \
            left(btrim(lm.content, E' \\t\\r\\n\\f\\013'), 120) AS lm_preview, \
            COALESCE(lm.metadata ? 'image', false) AS lm_is_image, \
            lm.sent_at AS lm_sent_at, \
            (SELECT count(*) FROM engine.chat_messages m \
              WHERE m.session_id = s.id AND m.role <> 'user' AND m.read_at IS NULL AND ",
    visible_row!(),
    ") AS unread_count \
     FROM engine.chat_sessions s \
     LEFT JOIN LATERAL ( \
         SELECT m.id, m.role, m.speaker_session_id, m.content, m.metadata, m.sent_at \
           FROM engine.chat_messages m \
          WHERE m.session_id = s.id AND ",
    visible_row!(),
    " ORDER BY m.sent_at DESC, m.id DESC \
          LIMIT 1 \
     ) lm ON true"
);

const MEMBERS_SQL: &str = "SELECT gm.member_session_id, s.instance_id, gm.joined_at, gm.is_admin \
     FROM engine.chat_session_members gm \
     JOIN engine.chat_sessions s ON s.id = gm.member_session_id \
     WHERE gm.group_session_id = $1 AND NOT s.archived AND s.instance_id IS NOT NULL \
     ORDER BY gm.joined_at, gm.member_session_id";

impl<'a> GroupRepo<'a> {
    pub async fn create(
        &self,
        user_id: Uuid,
        title: Option<&str>,
        members: &[Uuid],
    ) -> Result<Result<Group, MemberRefusal>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel, title) \
             VALUES ($1, 'group', $2) RETURNING id",
        )
        .bind(user_id)
        .bind(title)
        .fetch_one(&mut *tx)
        .await?;
        for &m in members {
            if let Err(r) = admit(&mut tx, id, user_id, m).await? {
                // Dropping `tx` rolls the group row back with the refusal.
                return Ok(Err(r));
            }
        }
        tx.commit().await?;
        Ok(Ok(self
            .get(id, user_id)
            .await?
            .expect("the group just committed")))
    }

    pub async fn get(&self, group_id: Uuid, user_id: Uuid) -> Result<Option<Group>, sqlx::Error> {
        let row = sqlx::query_as::<_, GroupRow>(&format!(
            "{GROUP_SQL} WHERE s.id = $1 AND s.user_id = $2 AND s.channel = 'group' AND NOT s.archived"
        ))
        .bind(group_id)
        .bind(user_id)
        .fetch_optional(self.pool)
        .await?;
        match row {
            Some(r) => Ok(Some(self.with_members(r).await?)),
            None => Ok(None),
        }
    }

    pub async fn list(&self, user_id: Uuid) -> Result<Vec<Group>, sqlx::Error> {
        let rows = sqlx::query_as::<_, GroupRow>(&format!(
            "{GROUP_SQL} WHERE s.user_id = $1 AND s.channel = 'group' AND NOT s.archived \
             ORDER BY s.last_active_at DESC"
        ))
        .bind(user_id)
        .fetch_all(self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(self.with_members(r).await?);
        }
        Ok(out)
    }

    pub async fn rename(
        &self,
        group_id: Uuid,
        user_id: Uuid,
        title: Option<&str>,
    ) -> Result<bool, sqlx::Error> {
        Ok(sqlx::query(
            "UPDATE engine.chat_sessions SET title = $3 \
             WHERE id = $1 AND user_id = $2 AND channel = 'group' AND NOT archived",
        )
        .bind(group_id)
        .bind(user_id)
        .bind(title)
        .execute(self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    pub async fn add_member(
        &self,
        group_id: Uuid,
        user_id: Uuid,
        member: Uuid,
    ) -> Result<Result<(), MemberRefusal>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let locked: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM engine.chat_sessions \
             WHERE id = $1 AND user_id = $2 AND channel = 'group' AND NOT archived \
             FOR UPDATE",
        )
        .bind(group_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
        if locked.is_none() {
            return Ok(Err(MemberRefusal::NotFound));
        }
        let res = admit(&mut tx, group_id, user_id, member).await?;
        if res.is_ok() {
            tx.commit().await?;
        }
        Ok(res)
    }

    pub async fn remove_member(
        &self,
        group_id: Uuid,
        user_id: Uuid,
        member: Uuid,
    ) -> Result<bool, sqlx::Error> {
        Ok(sqlx::query(
            "DELETE FROM engine.chat_session_members gm USING engine.chat_sessions g \
             WHERE gm.group_session_id = $1 AND gm.member_session_id = $3 \
               AND g.id = gm.group_session_id AND g.user_id = $2",
        )
        .bind(group_id)
        .bind(user_id)
        .bind(member)
        .execute(self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    /// Set or clear a member's admin flag. `false` = nothing was written: the
    /// group is unknown, archived or not this user's, or the session is not a
    /// member of it.
    pub async fn set_admin(
        &self,
        group_id: Uuid,
        user_id: Uuid,
        member: Uuid,
        admin: bool,
    ) -> Result<bool, sqlx::Error> {
        Ok(sqlx::query(
            "UPDATE engine.chat_session_members gm SET is_admin = $4 \
               FROM engine.chat_sessions g \
              WHERE gm.group_session_id = $1 AND gm.member_session_id = $3 \
                AND g.id = gm.group_session_id AND g.user_id = $2 \
                AND g.channel = 'group' AND NOT g.archived",
        )
        .bind(group_id)
        .bind(user_id)
        .bind(member)
        .bind(admin)
        .execute(self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    pub async fn archive(&self, group_id: Uuid, user_id: Uuid) -> Result<bool, sqlx::Error> {
        Ok(sqlx::query(
            "UPDATE engine.chat_sessions SET archived = true \
             WHERE id = $1 AND user_id = $2 AND channel = 'group' AND NOT archived",
        )
        .bind(group_id)
        .bind(user_id)
        .execute(self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    /// Members whose 1:1 session is still live, in join order.
    pub async fn active_members(&self, group_id: Uuid) -> Result<Vec<GroupMember>, sqlx::Error> {
        sqlx::query_as::<_, GroupMember>(MEMBERS_SQL)
            .bind(group_id)
            .fetch_all(self.pool)
            .await
    }

    /// Persona display names for these sessions (archived or not). Missing
    /// sessions are simply absent from the map.
    pub async fn speaker_names(
        &self,
        session_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, String>, sqlx::Error> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT s.id, g.name FROM engine.chat_sessions s \
             JOIN engine.persona_instances pi ON pi.id = s.instance_id \
             JOIN engine.persona_genomes g ON g.id = pi.genome_id \
             WHERE s.id = ANY($1)",
        )
        .bind(session_ids)
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().collect())
    }

    /// Write a member's reaction on a user row of the group (spec 2026-12-07-
    /// group-seven-members-and-group-chat-reaction-design.md §7), checked and
    /// written in one transaction that holds the group session row (see
    /// `session_archive::lock_live_session`). `false` = nothing was written:
    /// the group is archived, its owner erased, or it is unknown; or the row
    /// is not a user row of the group; or the member's own session is
    /// archived or unknown; or the member already reacted on that row (the
    /// first emoji stays). `reacted_at` is the time of the write, not of the
    /// transaction's start, for the reason the 1:1 write has
    /// (`ChatRepo::set_character_reaction_if_live`).
    pub async fn add_reaction_if_live(
        &self,
        group_session_id: Uuid,
        message_id: Uuid,
        member_session_id: Uuid,
        emoji: &str,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, group_session_id).await? {
            return Ok(false);
        }
        let written = sqlx::query(
            "INSERT INTO engine.chat_message_reactions \
                 (message_id, member_session_id, emoji, reacted_at) \
             SELECT $2, $3, $4, clock_timestamp() \
              WHERE EXISTS (SELECT 1 FROM engine.chat_messages \
                             WHERE id = $2 AND session_id = $1 AND role = 'user') \
                AND EXISTS (SELECT 1 FROM engine.chat_sessions \
                             WHERE id = $3 AND NOT archived) \
             ON CONFLICT (message_id, member_session_id) DO NOTHING",
        )
        .bind(group_session_id)
        .bind(message_id)
        .bind(member_session_id)
        .bind(emoji)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(written > 0)
    }

    /// The reactions on these messages, grouped by message, oldest first
    /// within one.
    pub async fn reactions_for(
        &self,
        message_ids: &[Uuid],
    ) -> Result<Vec<GroupReaction>, sqlx::Error> {
        sqlx::query_as::<_, GroupReaction>(
            "SELECT message_id, member_session_id, emoji, reacted_at \
             FROM engine.chat_message_reactions \
             WHERE message_id = ANY($1) \
             ORDER BY message_id, reacted_at, id",
        )
        .bind(message_ids)
        .fetch_all(self.pool)
        .await
    }

    /// Reactions in the group stamped after the newest user row sent strictly
    /// before `user_message_id`'s row, and at or before that row's `sent_at` —
    /// the ones this turn has not seen and no later turn should: the members'
    /// on the user's rows (spec 2026-12-07-group-seven-members-and-group-chat-
    /// reaction-design.md §9) and the user's on the members' lines (spec
    /// 2026-12-28-group-user-reaction-and-claims-released-on-stop-design.md
    /// §1), in one list. The window of
    /// `ChatRepo::reactions_since_previous_user_row`. With no previous user row
    /// the group's start is the lower bound; a `user_message_id` outside the
    /// group yields nothing. Oldest first.
    pub async fn reactions_since_previous_user_row(
        &self,
        group_session_id: Uuid,
        user_message_id: Uuid,
    ) -> Result<Vec<GroupReactedMessage>, sqlx::Error> {
        sqlx::query_as::<_, GroupReactedMessage>(
            "WITH cur AS ( \
                 SELECT sent_at FROM engine.chat_messages WHERE id = $2 AND session_id = $1 \
             ), \
             reacted AS ( \
                 SELECT COALESCE(NULLIF(btrim(m.pre_filter_content), ''), m.content) AS content, \
                        COALESCE(m.metadata ? 'action', false) AS is_action, \
                        COALESCE(m.metadata ? 'image_url', false) AS has_image_url, \
                        false AS is_image, false AS by_user, \
                        r.member_session_id, NULL::uuid AS speaker_session_id, \
                        r.emoji, r.reacted_at, r.id AS tie \
                 FROM engine.chat_message_reactions r \
                 JOIN engine.chat_messages m ON m.id = r.message_id AND m.session_id = $1 \
                 UNION ALL \
                 SELECT m.content, false, false, \
                        COALESCE(m.metadata ? 'image', false), true, \
                        NULL::uuid, m.speaker_session_id, \
                        m.reaction, m.reacted_at, m.id \
                 FROM engine.chat_messages m \
                 WHERE m.session_id = $1 AND m.role = 'assistant' \
                   AND m.reaction IS NOT NULL \
             ) \
             SELECT x.content, x.is_action, x.has_image_url, x.is_image, x.by_user, \
                    x.member_session_id, x.speaker_session_id, x.emoji \
             FROM reacted x, cur \
             WHERE x.reacted_at <= cur.sent_at \
               AND x.reacted_at > COALESCE( \
                     (SELECT p.sent_at FROM engine.chat_messages p \
                       WHERE p.session_id = $1 AND p.role = 'user' \
                         AND p.sent_at < cur.sent_at \
                       ORDER BY p.sent_at DESC LIMIT 1), \
                     '-infinity'::timestamptz) \
             ORDER BY x.reacted_at, x.tie",
        )
        .bind(group_session_id)
        .bind(user_message_id)
        .fetch_all(self.pool)
        .await
    }

    async fn with_members(&self, r: GroupRow) -> Result<Group, sqlx::Error> {
        Ok(Group {
            members: self.active_members(r.id).await?,
            id: r.id,
            user_id: r.user_id,
            title: r.title,
            created_at: r.created_at,
            last_active_at: r.last_active_at,
            last_message: r.last_message.into_message(),
            unread_count: r.unread_count,
        })
    }
}

/// The member checks and the insert, inside the caller's transaction (which
/// holds the group row). Order: existence/ownership, channel, archived, BYOC,
/// instance already seated, cap.
async fn admit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    group_id: Uuid,
    user_id: Uuid,
    member: Uuid,
) -> Result<Result<(), MemberRefusal>, sqlx::Error> {
    // FOR SHARE cannot lock the nullable side of the join, so it names the session.
    let row: Option<(Uuid, String, bool, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT s.user_id, s.channel, s.archived, s.instance_id, pi.byoc_key IS NOT NULL \
         FROM engine.chat_sessions s \
         LEFT JOIN engine.persona_instances pi ON pi.id = s.instance_id \
         WHERE s.id = $1 FOR SHARE OF s",
    )
    .bind(member)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((owner, channel, archived, instance_id, byoc)) = row else {
        return Ok(Err(MemberRefusal::NotFound));
    };
    if owner != user_id {
        return Ok(Err(MemberRefusal::NotFound));
    }
    if channel != "text" {
        return Ok(Err(MemberRefusal::WrongChannel));
    }
    if archived {
        return Ok(Err(MemberRefusal::Archived));
    }
    if byoc {
        return Ok(Err(MemberRefusal::Byoc));
    }
    let Some(instance_id) = instance_id else {
        return Ok(Err(MemberRefusal::NotFound));
    };
    let seated: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM engine.chat_session_members gm \
                        JOIN engine.chat_sessions s ON s.id = gm.member_session_id \
                        WHERE gm.group_session_id = $1 AND s.instance_id = $2 AND NOT s.archived)",
    )
    .bind(group_id)
    .bind(instance_id)
    .fetch_one(&mut **tx)
    .await?;
    if seated {
        return Ok(Err(MemberRefusal::InstanceAlreadyMember));
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM engine.chat_session_members gm \
         JOIN engine.chat_sessions s ON s.id = gm.member_session_id \
         WHERE gm.group_session_id = $1 AND NOT s.archived",
    )
    .bind(group_id)
    .fetch_one(&mut **tx)
    .await?;
    if count >= MAX_GROUP_MEMBERS as i64 {
        return Ok(Err(MemberRefusal::GroupFull));
    }
    // clock_timestamp(), not the column's now() default: now() is the
    // transaction's start, so every member `create` adds would share one
    // joined_at and lose their argument order.
    sqlx::query(
        "INSERT INTO engine.chat_session_members (group_session_id, member_session_id, joined_at) \
         VALUES ($1, $2, clock_timestamp())",
    )
    .bind(group_id)
    .bind(member)
    .execute(&mut **tx)
    .await?;
    Ok(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatRepo;
    use crate::testutil::{seed_byoc_instance, seed_persona_instance};

    async fn text_session(pool: &PgPool, user_id: Uuid) -> Uuid {
        let instance_id = seed_persona_instance(pool, user_id).await;
        ChatRepo { pool }
            .create_session(user_id, instance_id)
            .await
            .unwrap()
            .id
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_get_list_rename_archive(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("周末爬山"), &[a, b])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(g.title.as_deref(), Some("周末爬山"));
        assert_eq!(
            g.members
                .iter()
                .map(|m| m.member_session_id)
                .collect::<Vec<_>>(),
            vec![a, b]
        );

        assert!(
            repo.get(g.id, Uuid::new_v4()).await.unwrap().is_none(),
            "not the owner"
        );
        assert!(repo.rename(g.id, user_id, None).await.unwrap());
        assert_eq!(repo.get(g.id, user_id).await.unwrap().unwrap().title, None);
        assert_eq!(repo.list(user_id).await.unwrap().len(), 1);

        assert!(repo.archive(g.id, user_id).await.unwrap());
        assert!(repo.get(g.id, user_id).await.unwrap().is_none());
        assert!(repo.list(user_id).await.unwrap().is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn add_member_refusals(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a]).await.unwrap().unwrap();

        let foreign = text_session(&pool, Uuid::new_v4()).await;
        assert_eq!(
            repo.add_member(g.id, user_id, foreign).await.unwrap(),
            Err(MemberRefusal::NotFound)
        );

        let instance_id = seed_persona_instance(&pool, user_id).await;
        let voice = ChatRepo { pool: &pool }
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap()
            .id;
        assert_eq!(
            repo.add_member(g.id, user_id, voice).await.unwrap(),
            Err(MemberRefusal::WrongChannel)
        );

        let archived = text_session(&pool, user_id).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(archived)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            repo.add_member(g.id, user_id, archived).await.unwrap(),
            Err(MemberRefusal::Archived)
        );

        // Same instance as `a`, different session (e.g. a re-created one).
        let a_instance: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(a)
                .fetch_one(&pool)
                .await
                .unwrap();
        let twin = ChatRepo { pool: &pool }
            .create_session(user_id, a_instance)
            .await
            .unwrap()
            .id;
        assert_eq!(
            repo.add_member(g.id, user_id, twin).await.unwrap(),
            Err(MemberRefusal::InstanceAlreadyMember)
        );
        assert_eq!(
            repo.add_member(g.id, user_id, a).await.unwrap(),
            Err(MemberRefusal::InstanceAlreadyMember),
            "re-adding a present member"
        );

        for _ in 1..MAX_GROUP_MEMBERS {
            let m = text_session(&pool, user_id).await;
            assert_eq!(repo.add_member(g.id, user_id, m).await.unwrap(), Ok(()));
        }
        let over = text_session(&pool, user_id).await;
        assert_eq!(
            repo.add_member(g.id, user_id, over).await.unwrap(),
            Err(MemberRefusal::GroupFull)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_byoc_session_cannot_join_a_group(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a]).await.unwrap().unwrap();

        let byoc_instance = seed_byoc_instance(&pool, user_id).await;
        let byoc = ChatRepo { pool: &pool }
            .create_session(user_id, byoc_instance)
            .await
            .unwrap()
            .id;
        assert_eq!(
            repo.add_member(g.id, user_id, byoc).await.unwrap(),
            Err(MemberRefusal::Byoc)
        );
        assert_eq!(
            repo.create(user_id, None, &[a, byoc]).await.unwrap().err(),
            Some(MemberRefusal::Byoc)
        );
        let groups: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_sessions WHERE channel = 'group'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(groups, 1, "only the first group exists");
        assert_eq!(repo.active_members(g.id).await.unwrap().len(), 1);

        // The refusals before it keep their order: an archived BYOC session
        // is still reported as archived.
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(byoc)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            repo.add_member(g.id, user_id, byoc).await.unwrap(),
            Err(MemberRefusal::Archived)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_refuses_one_past_the_cap_and_rolls_back(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let mut ids = Vec::new();
        for _ in 0..MAX_GROUP_MEMBERS + 1 {
            ids.push(text_session(&pool, user_id).await);
        }
        assert_eq!(
            repo.create(user_id, None, &ids).await.unwrap().err(),
            Some(MemberRefusal::GroupFull)
        );
        let groups: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_sessions WHERE user_id = $1 AND channel = 'group'",
        )
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(groups, 0, "the group row rolls back with the refusal");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_adds_respect_the_cap(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let mut seated = Vec::new();
        for _ in 0..MAX_GROUP_MEMBERS - 1 {
            seated.push(text_session(&pool, user_id).await);
        }
        let g = GroupRepo { pool: &pool }
            .create(user_id, None, &seated)
            .await
            .unwrap()
            .unwrap();
        let c = text_session(&pool, user_id).await;
        let d = text_session(&pool, user_id).await;
        let (p1, p2) = (pool.clone(), pool.clone());
        let (r1, r2) = tokio::join!(
            async move {
                GroupRepo { pool: &p1 }
                    .add_member(g.id, user_id, c)
                    .await
                    .unwrap()
            },
            async move {
                GroupRepo { pool: &p2 }
                    .add_member(g.id, user_id, d)
                    .await
                    .unwrap()
            },
        );
        let oks = [r1, r2].iter().filter(|r| r.is_ok()).count();
        assert_eq!(
            oks, 1,
            "exactly one of two racing adds fills the last seat: {r1:?} {r2:?}"
        );
        assert!([r1, r2].contains(&Err(MemberRefusal::GroupFull)));
    }

    async fn admin_flags(repo: &GroupRepo<'_>, group: Uuid, user_id: Uuid) -> Vec<(Uuid, bool)> {
        repo.get(group, user_id)
            .await
            .unwrap()
            .unwrap()
            .members
            .iter()
            .map(|m| (m.member_session_id, m.is_admin))
            .collect()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_member_starts_as_no_admin_and_the_flag_is_set_and_cleared(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a, b]).await.unwrap().unwrap();
        assert_eq!(
            admin_flags(&repo, g.id, user_id).await,
            vec![(a, false), (b, false)]
        );

        assert!(repo.set_admin(g.id, user_id, a, true).await.unwrap());
        assert_eq!(
            admin_flags(&repo, g.id, user_id).await,
            vec![(a, true), (b, false)]
        );

        assert!(repo.set_admin(g.id, user_id, a, false).await.unwrap());
        assert_eq!(
            admin_flags(&repo, g.id, user_id).await,
            vec![(a, false), (b, false)]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_admin_on_a_stranger_or_another_users_group_changes_nothing(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let outsider = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a]).await.unwrap().unwrap();

        assert!(!repo.set_admin(g.id, user_id, outsider, true).await.unwrap());
        assert!(!repo.set_admin(g.id, Uuid::new_v4(), a, true).await.unwrap());
        assert_eq!(admin_flags(&repo, g.id, user_id).await, vec![(a, false)]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_removed_member_comes_back_as_no_admin(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a]).await.unwrap().unwrap();
        assert!(repo.set_admin(g.id, user_id, a, true).await.unwrap());

        assert!(repo.remove_member(g.id, user_id, a).await.unwrap());
        repo.add_member(g.id, user_id, a).await.unwrap().unwrap();
        assert_eq!(admin_flags(&repo, g.id, user_id).await, vec![(a, false)]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn active_members_skips_archived_sessions(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a, b]).await.unwrap().unwrap();
        // An operator flip that leaves the membership row in place.
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        let active = repo.active_members(g.id).await.unwrap();
        assert_eq!(
            active
                .iter()
                .map(|m| m.member_session_id)
                .collect::<Vec<_>>(),
            vec![b]
        );
        assert!(repo.remove_member(g.id, user_id, b).await.unwrap());
        assert!(repo.active_members(g.id).await.unwrap().is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn speaker_names_resolve_through_the_genome(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let names = GroupRepo { pool: &pool }
            .speaker_names(&[a, Uuid::new_v4()])
            .await
            .unwrap();
        assert_eq!(names.len(), 1);
        assert!(
            names[&a].starts_with("seed-"),
            "seed_persona_instance names genomes seed-<uuid>"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn archived_seat_does_not_block_the_same_persona(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo.create(user_id, None, &[a]).await.unwrap().unwrap();
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        let a_instance: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(a)
                .fetch_one(&pool)
                .await
                .unwrap();
        let fresh = ChatRepo { pool: &pool }
            .create_session(user_id, a_instance)
            .await
            .unwrap()
            .id;
        assert_eq!(repo.add_member(g.id, user_id, fresh).await.unwrap(), Ok(()));
        let active = repo.active_members(g.id).await.unwrap();
        assert_eq!(
            active
                .iter()
                .map(|m| m.member_session_id)
                .collect::<Vec<_>>(),
            vec![fresh]
        );
    }

    #[allow(clippy::too_many_arguments)] // one column per argument
    async fn row(
        pool: &PgPool,
        group: Uuid,
        role: &str,
        content: &str,
        speaker: Option<Uuid>,
        channel: Option<&str>,
        metadata: serde_json::Value,
        mins_ago: i32,
    ) {
        sqlx::query(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, speaker_session_id, channel, metadata, sent_at) \
             VALUES ($1, $2, $3, $4, $5, $6, now() - make_interval(mins => $7))",
        )
        .bind(group)
        .bind(role)
        .bind(content)
        .bind(speaker)
        .bind(channel)
        .bind(metadata)
        .bind(mins_ago)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_and_get_carry_the_last_visible_message(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        async fn mk(pool: &PgPool, user_id: Uuid, title: &str) -> (Uuid, Uuid) {
            let a = text_session(pool, user_id).await;
            let g = GroupRepo { pool }
                .create(user_id, Some(title), &[a])
                .await
                .unwrap()
                .unwrap();
            (g.id, a)
        }
        let (empty, _) = mk(&pool, user_id, "空").await;
        let (pics, member) = mk(&pool, user_id, "图").await;
        row(
            &pool,
            pics,
            "user",
            "嗨",
            None,
            None,
            serde_json::json!({}),
            40,
        )
        .await;
        row(
            &pool,
            pics,
            "assistant",
            "山顶的风好大",
            Some(member),
            None,
            serde_json::json!({}),
            30,
        )
        .await;
        row(
            &pool,
            pics,
            "assistant",
            "",
            Some(member),
            None,
            serde_json::json!({}),
            20,
        )
        .await;
        row(
            &pool,
            pics,
            "assistant",
            "",
            Some(member),
            None,
            serde_json::json!({"image": {"caption": "x"}}),
            10,
        )
        .await;
        let (long, _) = mk(&pool, user_id, "长").await;
        let long_text: String = "字".repeat(130);
        row(
            &pool,
            long,
            "user",
            &long_text,
            None,
            None,
            serde_json::json!({}),
            20,
        )
        .await;
        row(
            &pool,
            long,
            "assistant",
            "product",
            None,
            Some("product_qa"),
            serde_json::json!({}),
            10,
        )
        .await;

        let by_id = |groups: Vec<Group>| {
            groups
                .into_iter()
                .map(|g| (g.id, g.last_message))
                .collect::<HashMap<_, _>>()
        };
        let listed = by_id(repo.list(user_id).await.unwrap());
        assert_eq!(listed[&empty], None);
        let p = listed[&pics].clone().expect("the image row");
        assert_eq!(
            (
                p.role.as_str(),
                p.speaker_session_id,
                p.preview.as_str(),
                p.is_image
            ),
            ("assistant", Some(member), "", true)
        );
        let l = listed[&long].clone().expect("the user row");
        assert_eq!(
            (l.role.as_str(), l.speaker_session_id, l.is_image),
            ("user", None, false)
        );
        assert_eq!(l.preview.chars().count(), 120);
        for id in [empty, pics, long] {
            assert_eq!(
                repo.get(id, user_id).await.unwrap().unwrap().last_message,
                listed[&id],
                "get agrees with list"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn last_message_treats_newlines_as_blank(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("空白"), &[a])
            .await
            .unwrap()
            .unwrap();
        row(
            &pool,
            g.id,
            "user",
            "\n  v嗨v  \n",
            None,
            None,
            serde_json::json!({}),
            30,
        )
        .await;
        row(
            &pool,
            g.id,
            "assistant",
            "\n\t\n",
            Some(a),
            None,
            serde_json::json!({}),
            20,
        )
        .await;
        row(
            &pool,
            g.id,
            "assistant",
            "\u{000b}",
            Some(a),
            None,
            serde_json::json!({}),
            10,
        )
        .await;
        let got = repo
            .get(g.id, user_id)
            .await
            .unwrap()
            .unwrap()
            .last_message
            .unwrap();
        assert_eq!(
            got.role, "user",
            "newline-only and vertical-tab-only rows are not visible"
        );
        assert_eq!(
            got.preview, "v嗨v",
            "a literal v is content, not whitespace"
        );
    }

    /// The unread count is the rows a read call would stamp that a client
    /// shows: visible assistant rows with no `read_at`.
    #[sqlx::test(migrations = "./migrations")]
    async fn unread_count_counts_visible_unread_assistant_rows(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("未读"), &[a, b])
            .await
            .unwrap()
            .unwrap();
        let empty = repo
            .create(user_id, Some("空"), &[a])
            .await
            .unwrap()
            .unwrap();
        let none = serde_json::json!({});
        let image = serde_json::json!({"image": {"caption": "x"}});
        row(
            &pool,
            g.id,
            "assistant",
            "嗨",
            Some(a),
            None,
            none.clone(),
            60,
        )
        .await;
        row(
            &pool,
            g.id,
            "assistant",
            "在吗",
            Some(a),
            None,
            none.clone(),
            55,
        )
        .await;
        sqlx::query(
            "UPDATE engine.chat_messages SET read_at = now() \
              WHERE session_id = $1 AND content = '在吗'",
        )
        .bind(g.id)
        .execute(&pool)
        .await
        .unwrap();
        row(&pool, g.id, "assistant", "", Some(b), None, image, 50).await;
        row(
            &pool,
            g.id,
            "assistant",
            "",
            Some(b),
            None,
            none.clone(),
            45,
        )
        .await;
        row(
            &pool,
            g.id,
            "assistant",
            "product",
            None,
            Some("product_qa"),
            none.clone(),
            40,
        )
        .await;
        row(
            &pool,
            g.id,
            "system_error",
            "boom",
            None,
            None,
            none.clone(),
            35,
        )
        .await;
        row(
            &pool,
            g.id,
            "assistant",
            "回你",
            Some(b),
            None,
            none.clone(),
            30,
        )
        .await;
        // Whitespace only: not visible. A voice-channel reply: visible.
        row(
            &pool,
            g.id,
            "assistant",
            "\n\t ",
            Some(b),
            None,
            none.clone(),
            28,
        )
        .await;
        row(
            &pool,
            g.id,
            "assistant",
            "语音回你",
            Some(b),
            Some("voice"),
            none.clone(),
            25,
        )
        .await;
        row(&pool, g.id, "user", "你好", None, None, none.clone(), 20).await;

        let count = |id: Uuid| {
            let repo = GroupRepo { pool: &pool };
            async move { repo.get(id, user_id).await.unwrap().unwrap().unread_count }
        };
        // 嗨, the image, 回你 and 语音回你; the newest visible row is the user's.
        assert_eq!(count(g.id).await, 4);
        let listed = repo.list(user_id).await.unwrap();
        let in_list = |id: Uuid| listed.iter().find(|x| x.id == id).unwrap().unread_count;
        assert_eq!((in_list(g.id), in_list(empty.id)), (4, 0));
        let last = repo.get(g.id, user_id).await.unwrap().unwrap().last_message;
        assert_eq!(last.unwrap().role, "user");
        assert_eq!(count(empty.id).await, 0);

        assert!(repo.remove_member(g.id, user_id, b).await.unwrap());
        assert_eq!(
            count(g.id).await,
            4,
            "a removed member's reply still counts"
        );

        ChatRepo { pool: &pool }
            .mark_session_read(g.id)
            .await
            .unwrap();
        assert_eq!(count(g.id).await, 0);
        row(&pool, g.id, "assistant", "又来了", Some(a), None, none, 1).await;
        assert_eq!(count(g.id).await, 1);
    }

    /// A user row of `session` sent at `sent_at` (a fixed, microsecond-aligned
    /// literal, so Postgres keeps it as written).
    async fn user_row(pool: &PgPool, session: Uuid, content: &str, sent_at: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', $2, $3::timestamptz) RETURNING id",
        )
        .bind(session)
        .bind(content)
        .bind(sent_at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn reaction_rows(pool: &PgPool, message: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_message_reactions WHERE message_id = $1",
        )
        .bind(message)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Spec 2026-12-07-group-seven-members-and-group-chat-reaction-design.md
    /// §7: one reaction per member per message, the first one stays.
    #[sqlx::test(migrations = "./migrations")]
    async fn add_reaction_writes_once_per_member(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("庆祝"), &[a, b])
            .await
            .unwrap()
            .unwrap();
        let msg = user_row(&pool, g.id, "我升职了", "2026-10-01T10:00:00Z").await;

        assert!(repo.add_reaction_if_live(g.id, msg, a, "🎉").await.unwrap());
        assert!(!repo.add_reaction_if_live(g.id, msg, a, "❤️").await.unwrap());
        assert!(repo.add_reaction_if_live(g.id, msg, b, "❤️").await.unwrap());

        let got = repo.reactions_for(&[msg]).await.unwrap();
        let seen: Vec<(Option<Uuid>, &str)> = got
            .iter()
            .map(|r| (r.member_session_id, r.emoji.as_str()))
            .collect();
        assert_eq!(seen, vec![(Some(a), "🎉"), (Some(b), "❤️")]);
        assert!(got.iter().all(|r| r.message_id == msg));
        assert!(got[0].reacted_at <= got[1].reacted_at);
        assert!(repo.reactions_for(&[]).await.unwrap().is_empty());
    }

    /// `reactions_for` reads several messages in one call, grouped by message.
    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_for_reads_many_messages(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("多条"), &[a])
            .await
            .unwrap()
            .unwrap();
        let m1 = user_row(&pool, g.id, "一", "2026-10-01T10:00:00Z").await;
        let m2 = user_row(&pool, g.id, "二", "2026-10-01T10:05:00Z").await;
        let m3 = user_row(&pool, g.id, "三", "2026-10-01T10:10:00Z").await;
        assert!(repo.add_reaction_if_live(g.id, m2, a, "🔥").await.unwrap());
        assert!(repo.add_reaction_if_live(g.id, m1, a, "🎉").await.unwrap());

        let got = repo.reactions_for(&[m1, m2, m3]).await.unwrap();
        assert_eq!(got.len(), 2);
        let mut ids = vec![m1, m2];
        ids.sort();
        assert_eq!(got.iter().map(|r| r.message_id).collect::<Vec<_>>(), ids);
        let only_m3 = repo.reactions_for(&[m3]).await.unwrap();
        assert!(only_m3.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn add_reaction_only_on_a_user_row_of_the_group(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("只能点用户"), &[a])
            .await
            .unwrap()
            .unwrap();
        row(
            &pool,
            g.id,
            "assistant",
            "她的话",
            Some(a),
            None,
            serde_json::json!({}),
            10,
        )
        .await;
        let assistant: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(g.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let elsewhere = user_row(&pool, a, "单聊里的话", "2026-10-01T10:00:00Z").await;

        assert!(!repo
            .add_reaction_if_live(g.id, assistant, a, "🎉")
            .await
            .unwrap());
        assert!(!repo
            .add_reaction_if_live(g.id, elsewhere, a, "🎉")
            .await
            .unwrap());
        assert!(!repo
            .add_reaction_if_live(g.id, Uuid::new_v4(), a, "🎉")
            .await
            .unwrap());
        // A member session that does not exist writes nothing and is no FK error.
        let live = user_row(&pool, g.id, "我升职了", "2026-10-01T10:00:00Z").await;
        assert!(!repo
            .add_reaction_if_live(g.id, live, Uuid::new_v4(), "🎉")
            .await
            .unwrap());
        assert_eq!(reaction_rows(&pool, assistant).await, 0);
        assert_eq!(reaction_rows(&pool, elsewhere).await, 0);
        assert_eq!(reaction_rows(&pool, live).await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn add_reaction_skips_an_archived_member_or_group(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let c = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("退群"), &[a, b, c])
            .await
            .unwrap()
            .unwrap();
        let msg = user_row(&pool, g.id, "我升职了", "2026-10-01T10:00:00Z").await;

        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo.add_reaction_if_live(g.id, msg, a, "🎉").await.unwrap());
        assert_eq!(reaction_rows(&pool, msg).await, 0);
        assert!(repo.add_reaction_if_live(g.id, msg, b, "🎉").await.unwrap());

        // An erased user's group is no longer live either.
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, now())")
            .bind(user_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo.add_reaction_if_live(g.id, msg, c, "🎉").await.unwrap());
        sqlx::query("DELETE FROM engine.user_erasures WHERE user_id = $1")
            .bind(user_id)
            .execute(&pool)
            .await
            .unwrap();

        assert!(repo.archive(g.id, user_id).await.unwrap());
        assert!(!repo.add_reaction_if_live(g.id, msg, c, "🎉").await.unwrap());
        assert_eq!(reaction_rows(&pool, msg).await, 1);
    }

    /// The reaction outlives its member's session, as a line does: the
    /// column goes null.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_reaction_outlives_its_member_session(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("注销"), &[a, b])
            .await
            .unwrap()
            .unwrap();
        let msg = user_row(&pool, g.id, "我升职了", "2026-10-01T10:00:00Z").await;
        assert!(repo.add_reaction_if_live(g.id, msg, a, "🎉").await.unwrap());
        assert!(repo.add_reaction_if_live(g.id, msg, b, "❤️").await.unwrap());

        sqlx::query("DELETE FROM engine.chat_sessions WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();

        let got = repo.reactions_for(&[msg]).await.unwrap();
        let seen: Vec<(Option<Uuid>, &str)> = got
            .iter()
            .map(|r| (r.member_session_id, r.emoji.as_str()))
            .collect();
        assert_eq!(seen, vec![(None, "🎉"), (Some(b), "❤️")]);
    }

    /// A reaction goes with its message.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_reaction_goes_with_its_message(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("删除"), &[a])
            .await
            .unwrap()
            .unwrap();
        let msg = user_row(&pool, g.id, "我升职了", "2026-10-01T10:00:00Z").await;
        assert!(repo.add_reaction_if_live(g.id, msg, a, "🎉").await.unwrap());
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(msg)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.reactions_for(&[msg]).await.unwrap().is_empty());
    }

    async fn react_group_at(pool: &PgPool, message: Uuid, member: Uuid, emoji: &str, at: &str) {
        sqlx::query(
            "INSERT INTO engine.chat_message_reactions \
                 (message_id, member_session_id, emoji, reacted_at) \
             VALUES ($1, $2, $3, $4::timestamptz)",
        )
        .bind(message)
        .bind(member)
        .bind(emoji)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Spec §9: the window holds the reactions stamped after the previous
    /// user row and at or before the current one, oldest first, each with the
    /// effective text of the row it is on.
    #[sqlx::test(migrations = "./migrations")]
    async fn group_reactions_since_previous_user_row_reads_the_window(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let c = text_session(&pool, user_id).await;
        let d = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("窗口"), &[a, b, c, d])
            .await
            .unwrap()
            .unwrap();
        let u1 = user_row(&pool, g.id, "原话", "2026-10-01T10:00:00Z").await;
        sqlx::query(
            "UPDATE engine.chat_messages SET pre_filter_content = '我升职了', \
             metadata = '{\"action\": {\"type\": \"hug\"}, \"image_url\": \"https://x/y.png\"}' \
             WHERE id = $1",
        )
        .bind(u1)
        .execute(&pool)
        .await
        .unwrap();
        let u2 = user_row(&pool, g.id, "这一条", "2026-10-01T11:00:00Z").await;
        let u3 = user_row(&pool, g.id, "下一条", "2026-10-01T12:00:00Z").await;

        // Stamped before u1, or exactly at it: u1's window, not u2's. After
        // u2: the next turn's.
        react_group_at(&pool, u1, c, "😂", "2026-10-01T09:59:00Z").await;
        react_group_at(&pool, u1, d, "👏", "2026-10-01T10:00:00Z").await;
        react_group_at(&pool, u1, b, "🎉", "2026-10-01T10:30:00Z").await;
        react_group_at(&pool, u1, a, "❤️", "2026-10-01T10:10:00Z").await;
        react_group_at(&pool, u2, a, "🔥", "2026-10-01T11:00:00Z").await;
        react_group_at(&pool, u2, b, "👍", "2026-10-01T11:30:00Z").await;

        let got = repo
            .reactions_since_previous_user_row(g.id, u2)
            .await
            .unwrap();
        let seen: Vec<(&str, Option<Uuid>, &str, bool, bool)> = got
            .iter()
            .map(|r| {
                (
                    r.content.as_str(),
                    r.member_session_id,
                    r.emoji.as_str(),
                    r.is_action,
                    r.has_image_url,
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                ("我升职了", Some(a), "❤️", true, true),
                ("我升职了", Some(b), "🎉", true, true),
                ("这一条", Some(a), "🔥", false, false),
            ],
            "the previous row's bound is exclusive, the current row's inclusive"
        );

        // With no previous user row the group's start is the lower bound.
        let first = repo
            .reactions_since_previous_user_row(g.id, u1)
            .await
            .unwrap();
        assert_eq!(
            first.iter().map(|r| r.emoji.as_str()).collect::<Vec<_>>(),
            vec!["😂", "👏"],
            "a reaction stamped exactly at the row's own sent_at is inside its window"
        );

        // The next turn reads what landed after u2.
        let third = repo
            .reactions_since_previous_user_row(g.id, u3)
            .await
            .unwrap();
        assert_eq!(
            third.iter().map(|r| r.emoji.as_str()).collect::<Vec<_>>(),
            vec!["👍"]
        );
    }

    /// A message id outside the group yields nothing; so does a group row
    /// whose reaction sits on another session's message.
    #[sqlx::test(migrations = "./migrations")]
    async fn group_reactions_since_previous_user_row_stays_in_the_group(pool: PgPool) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("边界"), &[a])
            .await
            .unwrap()
            .unwrap();
        let other = repo
            .create(user_id, Some("别的群"), &[a])
            .await
            .unwrap()
            .unwrap();
        let mine = user_row(&pool, g.id, "这里", "2026-10-01T10:00:00Z").await;
        let theirs = user_row(&pool, other.id, "那里", "2026-10-01T10:00:00Z").await;
        react_group_at(&pool, theirs, a, "🎉", "2026-10-01T10:30:00Z").await;

        assert!(repo
            .reactions_since_previous_user_row(g.id, mine)
            .await
            .unwrap()
            .is_empty());
        assert!(repo
            .reactions_since_previous_user_row(g.id, theirs)
            .await
            .unwrap()
            .is_empty());
        assert!(repo
            .reactions_since_previous_user_row(g.id, Uuid::new_v4())
            .await
            .unwrap()
            .is_empty());
    }

    /// An assistant row, with the user's reaction on it when one is given as
    /// `(emoji, reacted_at)`.
    async fn member_line(
        pool: &PgPool,
        session: Uuid,
        speaker: Option<Uuid>,
        content: &str,
        sent_at: &str,
        reaction: Option<(&str, &str)>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, sent_at, speaker_session_id, reaction, reacted_at) \
             VALUES ($1, 'assistant', $2, $3::timestamptz, $4, $5, $6::timestamptz) \
             RETURNING id",
        )
        .bind(session)
        .bind(content)
        .bind(sent_at)
        .bind(speaker)
        .bind(reaction.map(|r| r.0))
        .bind(reaction.map(|r| r.1))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The window also holds the user's reactions on the members' lines, in
    /// one list with the members' own, each naming whose line it is (spec
    /// 2026-12-28-group-user-reaction-and-claims-released-on-stop-design.md §1).
    #[sqlx::test(migrations = "./migrations")]
    async fn group_reactions_since_previous_user_row_reads_the_users_reactions_on_member_lines(
        pool: PgPool,
    ) {
        let repo = GroupRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let a = text_session(&pool, user_id).await;
        let b = text_session(&pool, user_id).await;
        let g = repo
            .create(user_id, Some("两边"), &[a, b])
            .await
            .unwrap()
            .unwrap();

        // Reacted before u1: an earlier turn's.
        let at = |hm: &str| format!("2026-10-01T{hm}:00Z");
        member_line(
            &pool,
            g.id,
            Some(a),
            "更早的话",
            &at("09:40"),
            Some(("😂", &at("09:50"))),
        )
        .await;
        let u1 = user_row(&pool, g.id, "我升职了", &at("10:00")).await;
        member_line(
            &pool,
            g.id,
            Some(a),
            "今晚吃什么",
            &at("10:01"),
            Some(("❤️", &at("10:20"))),
        )
        .await;
        let picture = member_line(
            &pool,
            g.id,
            Some(b),
            "",
            &at("10:02"),
            Some(("🔥", &at("10:25"))),
        )
        .await;
        sqlx::query("UPDATE engine.chat_messages SET metadata = '{\"image\": {}}' WHERE id = $1")
            .bind(picture)
            .execute(&pool)
            .await
            .unwrap();
        member_line(
            &pool,
            g.id,
            None,
            "有人说过",
            &at("10:03"),
            Some(("👍", &at("10:40"))),
        )
        .await;
        // No reaction, or one the user has cleared: no row.
        member_line(&pool, g.id, Some(a), "清掉了", &at("10:04"), None).await;
        // Reacted after u2: the next turn's.
        member_line(
            &pool,
            g.id,
            Some(a),
            "之后才按",
            &at("10:05"),
            Some(("👏", &at("11:30"))),
        )
        .await;
        react_group_at(&pool, u1, b, "🎉", &at("10:30")).await;
        // A member's own 1:1 line the user reacted to is not the group's.
        member_line(
            &pool,
            a,
            None,
            "私聊里的话",
            &at("10:10"),
            Some(("💯", &at("10:15"))),
        )
        .await;
        let u2 = user_row(&pool, g.id, "这一条", &at("11:00")).await;

        let got = repo
            .reactions_since_previous_user_row(g.id, u2)
            .await
            .unwrap();
        let seen: Vec<_> = got
            .iter()
            .map(|r| {
                (
                    r.content.as_str(),
                    r.by_user,
                    r.member_session_id,
                    r.speaker_session_id,
                    r.emoji.as_str(),
                    r.is_image,
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                ("今晚吃什么", true, None, Some(a), "❤️", false),
                ("", true, None, Some(b), "🔥", true),
                ("我升职了", false, Some(b), None, "🎉", false),
                ("有人说过", true, None, None, "👍", false),
            ],
            "both kinds, oldest first"
        );
    }
}
