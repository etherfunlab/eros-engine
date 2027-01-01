// SPDX-License-Identifier: AGPL-3.0-only
//! World Town persistence: post publishing, feed reads, comment threads,
//! and the comment-round / reply-responder scheduling primitives.
//!
//! All feed-visible reads and user writes JOIN `world_enrollments` on
//! `town_enabled` — flipping the flag off makes the feed empty immediately
//! while keeping rows (spec town §6).

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use uuid::Uuid;

use crate::world::PostInsert;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedPost {
    pub post_id: Uuid,
    pub instance_id: Uuid,
    pub author_name: String,
    pub content: String,
    pub published_at: DateTime<Utc>,
    /// The post wants a picture.
    pub image: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeedComment {
    pub comment_id: Uuid,
    pub post_id: Uuid,
    pub author_instance_id: Option<Uuid>,
    pub author_name: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
    /// The character a user's comment mentions.
    pub mention_instance_id: Option<Uuid>,
    pub mention_name: Option<String>,
    /// 'round' or 'reply' on a character's comment, `None` on the user's.
    pub source: Option<String>,
    /// The comment a character's comment answers, and who wrote that one: a
    /// character, or the user with the last two `None`.
    pub reply_to_comment_id: Option<Uuid>,
    pub reply_to_instance_id: Option<Uuid>,
    pub reply_to_name: Option<String>,
}

/// What became of a user comment.
#[derive(Debug, Clone)]
pub enum CommentInsert {
    Created(Box<FeedComment>),
    /// The post is not one the owner's feed shows.
    PostNotFound,
    /// The mentioned character is not active or has not appeared under the
    /// post.
    MentionNotInThread,
}

/// A post's comments as a reader is given them.
#[derive(Debug, Clone, Default)]
pub struct Thread {
    /// The newest of them, oldest first.
    pub comments: Vec<FeedComment>,
    /// How many the post has.
    pub total: i64,
}

impl Thread {
    /// How many comments are older than those carried.
    pub fn earlier(&self) -> i64 {
        self.total - self.comments.len() as i64
    }
}

/// The new comment's id and time, and the mentioned character's name.
type InsertRow = (Option<Uuid>, Option<DateTime<Utc>>, Option<String>);

#[derive(sqlx::FromRow)]
struct ThreadRow {
    #[sqlx(flatten)]
    comment: FeedComment,
    total: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ReplyCandidate {
    pub post_id: Uuid,
    pub owner_uid: Uuid,
    pub author_instance_id: Uuid,
}

/// What the picture of a post is composed from, and the prompt kept for it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PostPicture {
    pub instance_id: Uuid,
    pub content: String,
    pub published_at: DateTime<Utc>,
    pub with_image: bool,
    pub image_request: Option<serde_json::Value>,
}

pub struct WorldTownRepo<'a> {
    pub pool: &'a PgPool,
}

impl<'a> WorldTownRepo<'a> {
    /// Flip every due post of a town-enabled owner to published (spec §3.1).
    /// Pure SQL, zero LLM. Returns rows published.
    pub async fn publish_due(&self) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE engine.world_posts p SET published_at = now() \
             FROM engine.world_enrollments we \
             WHERE we.owner_uid = p.owner_uid AND we.town_enabled \
               AND p.published_at IS NULL AND p.scheduled_at <= now()",
        )
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// One keyset page of the owner's published feed, newest first
    /// (spec §4). The town_enabled JOIN makes disabled/unenrolled owners an
    /// empty feed, not an error.
    pub async fn feed_page(
        &self,
        owner_uid: Uuid,
        limit: i64,
        cursor: Option<(DateTime<Utc>, Uuid)>,
    ) -> Result<Vec<FeedPost>, sqlx::Error> {
        let (cur_ts, cur_id) = match cursor {
            Some((ts, id)) => (Some(ts), Some(id)),
            None => (None, None),
        };
        sqlx::query_as(
            "SELECT p.id AS post_id, p.instance_id, pg.name AS author_name, \
                    p.content, p.published_at, p.with_image AS image \
             FROM engine.world_posts p \
             JOIN engine.world_enrollments we \
               ON we.owner_uid = p.owner_uid AND we.town_enabled \
             JOIN engine.persona_instances pi ON pi.id = p.instance_id \
             JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             WHERE p.owner_uid = $1 AND p.published_at IS NOT NULL \
               AND ($2::timestamptz IS NULL OR (p.published_at, p.id) < ($2, $3)) \
             ORDER BY p.published_at DESC, p.id DESC \
             LIMIT $4",
        )
        .bind(owner_uid)
        .bind(cur_ts)
        .bind(cur_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Posts fed to a comment round: same shape as `feed_page` but
    /// restricted to the current worldview era (posts published at/after
    /// `world_states.worldview_set_at`). Old-era posts stay user-visible
    /// history but receive no new AI activity (spec §5). A NULL era (no
    /// worldview round yet) yields no posts — AI activity waits for the
    /// first reset round.
    pub async fn round_posts(
        &self,
        owner_uid: Uuid,
        limit: i64,
    ) -> Result<Vec<FeedPost>, sqlx::Error> {
        sqlx::query_as(
            "SELECT p.id AS post_id, p.instance_id, pg.name AS author_name, \
                    p.content, p.published_at, p.with_image AS image \
             FROM engine.world_posts p \
             JOIN engine.world_enrollments we \
               ON we.owner_uid = p.owner_uid AND we.town_enabled \
             JOIN engine.world_states ws ON ws.owner_uid = p.owner_uid \
             JOIN engine.persona_instances pi ON pi.id = p.instance_id \
             JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             WHERE p.owner_uid = $1 AND p.published_at IS NOT NULL \
               AND ws.worldview_set_at IS NOT NULL \
               AND p.published_at >= ws.worldview_set_at \
             ORDER BY p.published_at DESC, p.id DESC \
             LIMIT $2",
        )
        .bind(owner_uid)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The threads of `post_ids`, each with its `newest` newest comments. A
    /// post with no comments is not in the map.
    pub async fn threads(
        &self,
        post_ids: &[Uuid],
        newest: i64,
    ) -> Result<HashMap<Uuid, Thread>, sqlx::Error> {
        let rows: Vec<ThreadRow> = sqlx::query_as(
            "SELECT c.id AS comment_id, c.post_id, c.author_instance_id, \
                    pg.name AS author_name, c.content, c.created_at, \
                    c.mention_instance_id, mg.name AS mention_name, c.source, \
                    c.reply_to_comment_id, rc.author_instance_id AS reply_to_instance_id, \
                    rg.name AS reply_to_name, n.total \
             FROM unnest($1::uuid[]) AS p(id) \
             CROSS JOIN LATERAL ( \
                 SELECT count(*) AS total FROM engine.world_post_comments \
                 WHERE post_id = p.id) n \
             CROSS JOIN LATERAL ( \
                 SELECT * FROM engine.world_post_comments \
                 WHERE post_id = p.id ORDER BY created_at DESC, id DESC LIMIT $2) c \
             LEFT JOIN engine.persona_instances pi ON pi.id = c.author_instance_id \
             LEFT JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             LEFT JOIN engine.persona_instances mi ON mi.id = c.mention_instance_id \
             LEFT JOIN engine.persona_genomes mg ON mg.id = mi.genome_id \
             LEFT JOIN engine.world_post_comments rc ON rc.id = c.reply_to_comment_id \
             LEFT JOIN engine.persona_instances ri ON ri.id = rc.author_instance_id \
             LEFT JOIN engine.persona_genomes rg ON rg.id = ri.genome_id \
             ORDER BY c.post_id, c.created_at, c.id",
        )
        .bind(post_ids)
        .bind(newest)
        .fetch_all(self.pool)
        .await?;
        let mut threads: HashMap<Uuid, Thread> = HashMap::new();
        for row in rows {
            let thread = threads.entry(row.comment.post_id).or_default();
            thread.total = row.total;
            thread.comments.push(row.comment);
        }
        Ok(threads)
    }

    /// One keyset page of a post's comments, newest first. `None`: the post is
    /// not one the owner's feed shows.
    pub async fn thread_page(
        &self,
        owner_uid: Uuid,
        post_id: Uuid,
        limit: i64,
        cursor: Option<(DateTime<Utc>, Uuid)>,
    ) -> Result<Option<Vec<FeedComment>>, sqlx::Error> {
        let visible: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.world_posts p \
             JOIN engine.world_enrollments we \
               ON we.owner_uid = p.owner_uid AND we.town_enabled \
             WHERE p.id = $1 AND p.owner_uid = $2 AND p.published_at IS NOT NULL)",
        )
        .bind(post_id)
        .bind(owner_uid)
        .fetch_one(self.pool)
        .await?;
        if !visible {
            return Ok(None);
        }
        let (cur_ts, cur_id) = cursor.unzip();
        sqlx::query_as(
            "SELECT c.id AS comment_id, c.post_id, c.author_instance_id, \
                    pg.name AS author_name, c.content, c.created_at, \
                    c.mention_instance_id, mg.name AS mention_name, c.source, \
                    c.reply_to_comment_id, rc.author_instance_id AS reply_to_instance_id, \
                    rg.name AS reply_to_name \
             FROM engine.world_post_comments c \
             LEFT JOIN engine.persona_instances pi ON pi.id = c.author_instance_id \
             LEFT JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             LEFT JOIN engine.persona_instances mi ON mi.id = c.mention_instance_id \
             LEFT JOIN engine.persona_genomes mg ON mg.id = mi.genome_id \
             LEFT JOIN engine.world_post_comments rc ON rc.id = c.reply_to_comment_id \
             LEFT JOIN engine.persona_instances ri ON ri.id = rc.author_instance_id \
             LEFT JOIN engine.persona_genomes rg ON rg.id = ri.genome_id \
             WHERE c.post_id = $1 \
               AND ($2::timestamptz IS NULL OR (c.created_at, c.id) < ($2, $3)) \
             ORDER BY c.created_at DESC, c.id DESC \
             LIMIT $4",
        )
        .bind(post_id)
        .bind(cur_ts)
        .bind(cur_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
        .map(Some)
    }

    /// Insert a user comment (author NULL, source NULL) after validating the
    /// post belongs to this owner's town-enabled world and is published. A
    /// `mention` is kept only for an active instance that wrote the post or a
    /// comment under it. One statement: nothing is written unless both hold.
    pub async fn insert_user_comment(
        &self,
        owner_uid: Uuid,
        post_id: Uuid,
        content: &str,
        mention: Option<Uuid>,
    ) -> Result<CommentInsert, sqlx::Error> {
        // No row: the post is not visible. A row without an id: the post is,
        // and the mention is refused.
        let row: Option<InsertRow> = sqlx::query_as(
            "WITH post AS ( \
                 SELECT p.id, p.instance_id \
                 FROM engine.world_posts p \
                 JOIN engine.world_enrollments we \
                   ON we.owner_uid = p.owner_uid AND we.town_enabled \
                 WHERE p.id = $1 AND p.owner_uid = $2 AND p.published_at IS NOT NULL \
             ), mentioned AS ( \
                 SELECT pg.name \
                 FROM post \
                 JOIN engine.persona_instances pi \
                   ON pi.id = $4 AND pi.status = 'active' AND pi.owner_uid = $2 \
                 JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
                 WHERE pi.id = post.instance_id OR EXISTS ( \
                     SELECT 1 FROM engine.world_post_comments c \
                     WHERE c.post_id = post.id AND c.author_instance_id = pi.id) \
             ), ins AS ( \
                 INSERT INTO engine.world_post_comments \
                     (post_id, author_instance_id, source, content, mention_instance_id) \
                 SELECT post.id, NULL, NULL, $3, $4 FROM post \
                 WHERE $4::uuid IS NULL OR EXISTS (SELECT 1 FROM mentioned) \
                 RETURNING id, post_id, created_at \
             ), upd AS ( \
                 UPDATE engine.world_posts \
                 SET last_user_comment_at = GREATEST(last_user_comment_at, now()) \
                 WHERE id = (SELECT post_id FROM ins) \
             ) \
             SELECT ins.id, ins.created_at, (SELECT name FROM mentioned) \
             FROM post LEFT JOIN ins ON true",
        )
        .bind(post_id)
        .bind(owner_uid)
        .bind(content)
        .bind(mention)
        .fetch_optional(self.pool)
        .await?;
        Ok(match row {
            None => CommentInsert::PostNotFound,
            Some((Some(comment_id), Some(created_at), mention_name)) => {
                CommentInsert::Created(Box::new(FeedComment {
                    comment_id,
                    post_id,
                    author_instance_id: None,
                    author_name: None,
                    content: content.to_owned(),
                    created_at,
                    mention_instance_id: mention,
                    mention_name,
                    source: None,
                    reply_to_comment_id: None,
                    reply_to_instance_id: None,
                    reply_to_name: None,
                }))
            }
            Some(_) => CommentInsert::MentionNotInThread,
        })
    }

    /// Owners due for a comment round: town-enabled AND stamp NULL/older than
    /// the round cadence. The owner needs no worldview row (spec 2026-12-10-
    /// card-v1-7-composite-worlds-world-system-follows-the-card-and-four-
    /// keys-design.md §3.3). The per-owner CAS (`claim_comment_round`) is the
    /// authoritative claim; this list is just the scan.
    pub async fn list_round_candidates(&self, round: Duration) -> Result<Vec<Uuid>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT ws.owner_uid FROM engine.world_states ws \
             JOIN engine.world_enrollments we USING (owner_uid) \
             WHERE we.town_enabled \
               AND (ws.last_comment_round_at IS NULL \
                    OR ws.last_comment_round_at < now() - make_interval(secs => $1))",
        )
        .bind(round.as_secs_f64())
        .fetch_all(self.pool)
        .await
    }

    /// CAS-claim one owner's comment round (spec §3.2): stamp
    /// last_comment_round_at = now() iff still due, returning the PREVIOUS
    /// stamp (the activity-window floor). Outer `None` ⇒ another instance
    /// took it or it is no longer due.
    pub async fn claim_comment_round(
        &self,
        owner_uid: Uuid,
        round: Duration,
    ) -> Result<Option<Option<DateTime<Utc>>>, sqlx::Error> {
        sqlx::query_scalar(
            "UPDATE engine.world_states ws SET last_comment_round_at = now() \
             FROM (SELECT owner_uid, last_comment_round_at AS prev \
                   FROM engine.world_states WHERE owner_uid = $1 FOR UPDATE) old \
             WHERE ws.owner_uid = old.owner_uid \
               AND (old.prev IS NULL OR old.prev < now() - make_interval(secs => $2)) \
             RETURNING old.prev",
        )
        .bind(owner_uid)
        .bind(round.as_secs_f64())
        .fetch_optional(self.pool)
        .await
    }

    /// Anything worth a comment round since `since`? Published posts or user
    /// comments (spec §3.2). `since = None` ⇒ everything counts.
    pub async fn has_town_activity_since(
        &self,
        owner_uid: Uuid,
        since: Option<DateTime<Utc>>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS( \
                 SELECT 1 FROM engine.world_posts \
                 WHERE owner_uid = $1 AND published_at IS NOT NULL \
                   AND ($2::timestamptz IS NULL OR published_at > $2)) \
             OR EXISTS( \
                 SELECT 1 FROM engine.world_post_comments c \
                 JOIN engine.world_posts p ON p.id = c.post_id \
                 WHERE p.owner_uid = $1 AND c.author_instance_id IS NULL \
                   AND ($2::timestamptz IS NULL OR c.created_at > $2))",
        )
        .bind(owner_uid)
        .bind(since)
        .fetch_one(self.pool)
        .await
    }

    /// Insert one hourly-round persona comment with validation folded into
    /// the INSERT (spec §3.2): post belongs to the owner and is published,
    /// author is one of the owner's ACTIVE instances, the post's own author
    /// only answers another character, and (P2 fix) the post's era is
    /// revalidated at insert
    /// time — `p.published_at >= ws.worldview_set_at` — so a worldview reset
    /// that commits while this round's LLM call was in flight can't land
    /// fresh AI content on a now-pre-era post; `round_posts` already fed the
    /// round from the era current at fetch time, but the era can move
    /// between that fetch and this INSERT. `reply_to` is kept when it is a
    /// comment under the same post that she did not write, else the comment
    /// has no target (spec 2027-01-02-town-reply-target-design.md §6).
    /// `false` = rejected (caller warns + drops).
    pub async fn insert_round_comment(
        &self,
        owner_uid: Uuid,
        post_id: Uuid,
        author_instance_id: Uuid,
        content: &str,
        reply_to: Option<Uuid>,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, reply_to_comment_id) \
             SELECT p.id, pi.id, 'round', $4, t.id \
             FROM engine.world_posts p \
             JOIN engine.persona_instances pi \
               ON pi.id = $3 AND pi.owner_uid = p.owner_uid AND pi.status = 'active' \
             JOIN engine.world_states ws ON ws.owner_uid = p.owner_uid \
             LEFT JOIN engine.world_post_comments t \
               ON t.id = $5 AND t.post_id = p.id AND t.author_instance_id IS DISTINCT FROM $3 \
             WHERE p.id = $1 AND p.owner_uid = $2 \
               AND p.published_at IS NOT NULL \
               AND (p.instance_id <> $3 OR t.author_instance_id IS NOT NULL) \
               AND ws.worldview_set_at IS NOT NULL \
               AND p.published_at >= ws.worldview_set_at",
        )
        .bind(post_id)
        .bind(owner_uid)
        .bind(author_instance_id)
        .bind(content)
        .bind(reply_to)
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Posts whose `last_user_comment_at` stamp has settled past the
    /// debounce, within the activity window, with at least one unanswered
    /// user comment among their `thread_comments` newest (spec §3.3, issue
    /// #176; spec 2027-01-01-group-join-turn-group-admins-town-pictures-and-
    /// town-mentions-design.md §7.4). A comment that mentions a character is
    /// unanswered while she is active and has not commented after it; one
    /// that mentions nobody, while the post's author is active and has not
    /// commented after it, nor anybody in a round. A comment that answers a
    /// character answers neither (spec 2027-01-02-town-reply-target-design.md
    /// §7). The pass reads the same rule off the loaded thread. The stamp IS the latest-user-comment time
    /// (kept current by `insert_user_comment`), so the time gates need no
    /// LATERAL probe; `window` bounds the scan to recently active threads —
    /// index-driven via `idx_world_posts_reply` — instead of walking every
    /// published post ever. Cooldown is filtered here (excludes posts still
    /// inside `last_reply_at`'s cooldown window) and the scan returns AT MOST
    /// ONE candidate per owner via `DISTINCT ON`, oldest-first across owners
    /// — fairness under cap pressure, so a capped owner with many pending
    /// threads occupies at most one batch slot per tick instead of starving
    /// every other owner. The daily cap itself stays in the pipeline (single
    /// source of truth in `count_replies_today`).
    pub async fn list_reply_candidates(
        &self,
        window: Duration,
        debounce: Duration,
        cooldown: Duration,
        thread_comments: i64,
        limit: i64,
    ) -> Result<Vec<ReplyCandidate>, sqlx::Error> {
        sqlx::query_as(
            "SELECT post_id, owner_uid, author_instance_id FROM ( \
                 SELECT DISTINCT ON (p.owner_uid) \
                        p.id AS post_id, p.owner_uid, p.instance_id AS author_instance_id, \
                        p.last_user_comment_at \
                 FROM engine.world_posts p \
                 JOIN engine.world_enrollments we \
                   ON we.owner_uid = p.owner_uid AND we.town_enabled \
                 LEFT JOIN engine.persona_instances pi ON pi.id = p.instance_id \
                 JOIN engine.world_states ws ON ws.owner_uid = p.owner_uid \
                 WHERE p.last_user_comment_at > now() - make_interval(secs => $1) \
                   AND p.last_user_comment_at <= now() - make_interval(secs => $2) \
                   AND (p.last_reply_at IS NULL \
                        OR p.last_reply_at < now() - make_interval(secs => $3)) \
                   AND ws.worldview_set_at IS NOT NULL \
                   AND p.published_at >= ws.worldview_set_at \
                   AND EXISTS ( \
                       SELECT 1 FROM ( \
                           SELECT c.id, c.created_at, c.author_instance_id, c.mention_instance_id \
                           FROM engine.world_post_comments c \
                           WHERE c.post_id = p.id \
                           ORDER BY c.created_at DESC, c.id DESC LIMIT $5) u \
                       LEFT JOIN engine.persona_instances mi ON mi.id = u.mention_instance_id \
                       WHERE u.author_instance_id IS NULL \
                         AND CASE WHEN u.mention_instance_id IS NOT NULL THEN \
                               mi.status = 'active' AND NOT EXISTS ( \
                                 SELECT 1 FROM engine.world_post_comments a \
                                 WHERE a.post_id = p.id \
                                   AND a.author_instance_id = u.mention_instance_id \
                                   AND NOT EXISTS ( \
                                     SELECT 1 FROM engine.world_post_comments t \
                                     WHERE t.id = a.reply_to_comment_id \
                                       AND t.author_instance_id IS NOT NULL) \
                                   AND (a.created_at, a.id) > (u.created_at, u.id)) \
                             ELSE \
                               pi.status = 'active' AND NOT EXISTS ( \
                                 SELECT 1 FROM engine.world_post_comments a \
                                 WHERE a.post_id = p.id AND a.author_instance_id IS NOT NULL \
                                   AND (a.source = 'round' OR a.author_instance_id = p.instance_id) \
                                   AND NOT EXISTS ( \
                                     SELECT 1 FROM engine.world_post_comments t \
                                     WHERE t.id = a.reply_to_comment_id \
                                       AND t.author_instance_id IS NOT NULL) \
                                   AND (a.created_at, a.id) > (u.created_at, u.id)) \
                             END) \
                 ORDER BY p.owner_uid, p.last_user_comment_at ASC \
             ) sub \
             ORDER BY last_user_comment_at ASC \
             LIMIT $4",
        )
        .bind(window.as_secs_f64())
        .bind(debounce.as_secs_f64())
        .bind(cooldown.as_secs_f64())
        .bind(limit)
        .bind(thread_comments)
        .fetch_all(self.pool)
        .await
    }

    /// The instances among `ids` whose status is 'active'.
    pub async fn active_instances(&self, ids: &[Uuid]) -> Result<HashSet<Uuid>, sqlx::Error> {
        let active: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM engine.persona_instances WHERE id = ANY($1) AND status = 'active'",
        )
        .bind(ids)
        .fetch_all(self.pool)
        .await?;
        Ok(active.into_iter().collect())
    }

    /// Reply-responder comments spent today (UTC day) for this owner —
    /// counts ONLY source = 'reply' rows (spec §3.3 gate 3).
    pub async fn count_replies_today(&self, owner_uid: Uuid) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments c \
             JOIN engine.world_posts p ON p.id = c.post_id \
             WHERE p.owner_uid = $1 AND c.source = 'reply' \
               AND c.created_at >= (date_trunc('day', now() AT TIME ZONE 'utc') AT TIME ZONE 'utc')",
        )
        .bind(owner_uid)
        .fetch_one(self.pool)
        .await
    }

    /// Thread-cooldown CAS doubling as the multi-instance claim (spec §3.3
    /// gate 4). `true` = this instance owns the response.
    pub async fn claim_reply_cooldown(
        &self,
        post_id: Uuid,
        cooldown: Duration,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE engine.world_posts SET last_reply_at = now() \
             WHERE id = $1 AND (last_reply_at IS NULL OR last_reply_at < now() - make_interval(secs => $2))",
        )
        .bind(post_id)
        .bind(cooldown.as_secs_f64())
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Insert the responder's comment (source = 'reply'), the answer to the
    /// user comment `reply_to`. Most validation
    /// already happened in `list_reply_candidates` + the cooldown CAS, but
    /// (P2 fix) the era is revalidated here too — `p.published_at >=
    /// ws.worldview_set_at` — because the candidate scan and this insert
    /// bracket an LLM call: a worldview reset can commit while that call is
    /// in flight, and without this guard the reply would land on a post
    /// that is now pre-era. `false` = rejected (caller warns + drops).
    pub async fn insert_reply_comment(
        &self,
        post_id: Uuid,
        author_instance_id: Uuid,
        content: &str,
        reply_to: Uuid,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, reply_to_comment_id) \
             SELECT p.id, $2, 'reply', $3, t.id \
             FROM engine.world_posts p \
             JOIN engine.world_states ws ON ws.owner_uid = p.owner_uid \
             LEFT JOIN engine.world_post_comments t ON t.id = $4 AND t.post_id = p.id \
             WHERE p.id = $1 AND p.published_at IS NOT NULL \
               AND ws.worldview_set_at IS NOT NULL \
               AND p.published_at >= ws.worldview_set_at",
        )
        .bind(post_id)
        .bind(author_instance_id)
        .bind(content)
        .bind(reply_to)
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// The contents of each author's `each` newest posts of the current
    /// worldview era, by the time they are scheduled for, those not yet out
    /// included. An author with none is not in the map.
    pub async fn recent_posts(
        &self,
        instance_ids: &[Uuid],
        each: i64,
    ) -> Result<HashMap<Uuid, Vec<String>>, sqlx::Error> {
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT a.id, p.content FROM unnest($1::uuid[]) AS a(id) \
             CROSS JOIN LATERAL ( \
                 SELECT wp.content, wp.scheduled_at, wp.id FROM engine.world_posts wp \
                 JOIN engine.world_states ws ON ws.owner_uid = wp.owner_uid \
                 WHERE wp.instance_id = a.id AND wp.created_at >= ws.worldview_set_at \
                 ORDER BY wp.scheduled_at DESC, wp.id DESC LIMIT $2 \
             ) p \
             ORDER BY a.id, p.scheduled_at DESC, p.id DESC",
        )
        .bind(instance_ids)
        .bind(each)
        .fetch_all(self.pool)
        .await?;
        let mut posts: HashMap<Uuid, Vec<String>> = HashMap::new();
        for (author, content) in rows {
            posts.entry(author).or_default().push(content);
        }
        Ok(posts)
    }

    /// Schedule `posts` for a round that is already stored: only while the
    /// owner's town is on and their world still runs under `worldview_hash`,
    /// the one that round stamped. `false`: nothing was written. The state row
    /// is locked against a round that would reset the world meanwhile, whose
    /// purge then takes these posts with it.
    pub async fn insert_posts(
        &self,
        owner_uid: Uuid,
        posts: &[PostInsert],
        worldview_hash: &str,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let current: Option<Uuid> = sqlx::query_scalar(
            "SELECT ws.owner_uid FROM engine.world_states ws \
             JOIN engine.world_enrollments we ON we.owner_uid = ws.owner_uid AND we.town_enabled \
             WHERE ws.owner_uid = $1 AND ws.worldview_hash = $2 \
             FOR SHARE OF ws",
        )
        .bind(owner_uid)
        .bind(worldview_hash)
        .fetch_optional(&mut *tx)
        .await?;
        if current.is_none() {
            return Ok(false);
        }
        write_posts(&mut tx, owner_uid, posts).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// One post with author name, for the reply-responder payload.
    pub async fn get_post(&self, post_id: Uuid) -> Result<Option<FeedPost>, sqlx::Error> {
        sqlx::query_as(
            "SELECT p.id AS post_id, p.instance_id, pg.name AS author_name, \
                    p.content, p.published_at, p.with_image AS image \
             FROM engine.world_posts p \
             JOIN engine.persona_instances pi ON pi.id = p.instance_id \
             JOIN engine.persona_genomes pg ON pg.id = pi.genome_id \
             WHERE p.id = $1 AND p.published_at IS NOT NULL",
        )
        .bind(post_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The post as the owner's feed shows it (owner, published, town on),
    /// else `None`.
    pub async fn post_picture(
        &self,
        owner_uid: Uuid,
        post_id: Uuid,
    ) -> Result<Option<PostPicture>, sqlx::Error> {
        sqlx::query_as(
            "SELECT p.instance_id, p.content, p.published_at, p.with_image, p.image_request \
             FROM engine.world_posts p \
             JOIN engine.world_enrollments we \
               ON we.owner_uid = p.owner_uid AND we.town_enabled \
             WHERE p.id = $1 AND p.owner_uid = $2 AND p.published_at IS NOT NULL",
        )
        .bind(post_id)
        .bind(owner_uid)
        .fetch_optional(self.pool)
        .await
    }

    /// Stores `request` if none is stored; returns what is stored afterwards,
    /// `None` when the post is gone.
    pub async fn keep_image_request(
        &self,
        post_id: Uuid,
        request: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, sqlx::Error> {
        sqlx::query_scalar(
            "UPDATE engine.world_posts SET image_request = COALESCE(image_request, $2) \
             WHERE id = $1 RETURNING image_request",
        )
        .bind(post_id)
        .bind(request)
        .fetch_optional(self.pool)
        .await
    }
}

/// Schedule posts, unpublished, in the caller's transaction.
pub(crate) async fn write_posts(
    conn: &mut sqlx::PgConnection,
    owner_uid: Uuid,
    posts: &[PostInsert],
) -> Result<(), sqlx::Error> {
    for post in posts {
        sqlx::query(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, with_image) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(owner_uid)
        .bind(post.instance_id)
        .bind(&post.content)
        .bind(post.scheduled_at)
        .bind(post.with_image)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_posts_caps_each_author_and_starts_with_the_era(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let (other_owner, rin) = seed_town_owner(&pool).await;
        let old = seed_post(&pool, owner, aria, "old era", true).await;
        sqlx::query(
            "UPDATE engine.world_posts SET created_at = now() - interval '3 days' WHERE id = $1",
        )
        .bind(old)
        .execute(&pool)
        .await
        .unwrap();
        let now = Utc::now();
        let mut posts = Vec::new();
        for i in 0..4 {
            posts.push(PostInsert {
                instance_id: aria,
                content: format!("a{i}"),
                scheduled_at: now + chrono::Duration::hours(i),
                with_image: false,
            });
        }
        let mut tx = pool.begin().await.unwrap();
        write_posts(&mut tx, owner, &posts).await.unwrap();
        tx.commit().await.unwrap();
        seed_post(&pool, other_owner, rin, "r", false).await;

        let repo = WorldTownRepo { pool: &pool };
        let got = repo
            .recent_posts(&[aria, rin, Uuid::new_v4()], 3)
            .await
            .unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[&aria], ["a3", "a2", "a1"]);
        assert_eq!(got[&rin], ["r"]);
        assert_eq!(
            repo.recent_posts(&[aria], 9).await.unwrap()[&aria].len(),
            4,
            "the old era's post is left out"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_posts_needs_the_town_and_the_same_worldview(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        sqlx::query("UPDATE engine.world_states SET worldview_hash = 'h' WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        let posts = [PostInsert {
            instance_id: aria,
            content: "hi".into(),
            scheduled_at: Utc::now() + chrono::Duration::hours(1),
            with_image: false,
        }];
        let repo = WorldTownRepo { pool: &pool };
        let count = || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM engine.world_posts")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        assert!(!repo.insert_posts(owner, &posts, "other").await.unwrap());
        assert_eq!(count().await, 0);
        assert!(repo.insert_posts(owner, &posts, "h").await.unwrap());
        assert_eq!(count().await, 1);
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = false")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo.insert_posts(owner, &posts, "h").await.unwrap());
        assert_eq!(count().await, 1);
    }

    const T_WINDOW: Duration = Duration::from_secs(3600);
    const T_DEBOUNCE: Duration = Duration::from_secs(60);
    const T_COOLDOWN: Duration = Duration::from_secs(600);

    /// genome + instance + world enrollment (town on) + world_states backfill
    /// + worldview with an era that started yesterday.
    pub(super) async fn seed_town_owner(pool: &PgPool) -> (Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let genome: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Aria','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let inst: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, town_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests, worldview_set_at) \
             VALUES ($1, '{}'::jsonb, '{}'::jsonb, now() - interval '1 day')",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        (owner, inst)
    }

    pub(super) async fn seed_post(
        pool: &PgPool,
        owner: Uuid,
        inst: Uuid,
        content: &str,
        published: bool,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1, $2, $3, now() - interval '1 hour', \
                     CASE WHEN $4 THEN now() ELSE NULL END) \
             RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .bind(content)
        .bind(published)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn post_picture_is_the_owners_published_post_only(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let (other_owner, _) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, aria, "sunset", true).await;
        let unpublished = seed_post(&pool, owner, aria, "later", false).await;
        let repo = WorldTownRepo { pool: &pool };

        let got = repo.post_picture(owner, post).await.unwrap().unwrap();
        assert_eq!(got.instance_id, aria);
        assert_eq!(got.content, "sunset");
        assert!(!got.with_image);
        assert!(got.image_request.is_none());

        assert!(repo
            .post_picture(other_owner, post)
            .await
            .unwrap()
            .is_none());
        assert!(repo
            .post_picture(owner, unpublished)
            .await
            .unwrap()
            .is_none());
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = false")
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.post_picture(owner, post).await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn keep_image_request_keeps_the_first(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, aria, "sunset", true).await;
        let repo = WorldTownRepo { pool: &pool };
        let first = serde_json::json!({"composed_prompt": "a", "style": "anime"});
        let second = serde_json::json!({"composed_prompt": "b", "style": "realistic"});
        assert_eq!(
            repo.keep_image_request(post, &first).await.unwrap(),
            Some(first.clone())
        );
        assert_eq!(
            repo.keep_image_request(post, &second).await.unwrap(),
            Some(first.clone())
        );
        let stored = repo.post_picture(owner, post).await.unwrap().unwrap();
        assert_eq!(stored.image_request, Some(first));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn keep_image_request_of_an_unknown_post_is_none(pool: PgPool) {
        let kept = WorldTownRepo { pool: &pool }
            .keep_image_request(Uuid::new_v4(), &serde_json::json!({"composed_prompt": "a"}))
            .await
            .unwrap();
        assert_eq!(kept, None);
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: the comment and reply scans need no
    /// worldview row; they wait for the owner's first round, which stamps
    /// the era.
    #[sqlx::test]
    async fn town_scans_need_no_worldview(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "p", true).await;
        // Settled user comment: inside the window, past the debounce.
        seed_row(&pool, post, None, None, 2).await;
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '2 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        let repo = WorldTownRepo { pool: &pool };
        let round = Duration::from_secs(3600);
        assert!(repo
            .list_round_candidates(round)
            .await
            .unwrap()
            .contains(&owner));
        assert_eq!(
            repo.list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, 20, 10)
                .await
                .unwrap()
                .len(),
            1
        );

        for content in [None, Some(" \n")] {
            sqlx::query("DELETE FROM engine.world_worldviews WHERE owner_uid = $1")
                .bind(owner)
                .execute(&pool)
                .await
                .unwrap();
            if let Some(blank) = content {
                sqlx::query(
                    "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, $2)",
                )
                .bind(owner)
                .bind(blank)
                .execute(&pool)
                .await
                .unwrap();
            }
            assert!(
                repo.list_round_candidates(round)
                    .await
                    .unwrap()
                    .contains(&owner),
                "{content:?}: comment rounds run without a worldview"
            );
            assert_eq!(
                repo.list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, 20, 10)
                    .await
                    .unwrap()
                    .len(),
                1,
                "{content:?}: replies run without a worldview"
            );
        }

        // Before the owner's first round there is no era: the reply scan
        // waits for it.
        sqlx::query("UPDATE engine.world_states SET worldview_set_at = NULL WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo
            .list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, 20, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(repo.round_posts(owner, 10).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn reply_candidates_and_round_posts_stay_inside_the_era(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await; // era started 1 day ago
                                                          // Pre-era post: published 3 days ago, and its user comment is OLDER
                                                          // than the new post's — without the era filter, DISTINCT ON
                                                          // (oldest-first) would pick THIS one, so the assertion below proves
                                                          // the filter, not tie-breaking luck.
        let old = seed_post(&pool, owner, inst, "旧纪元贴文", true).await;
        seed_row(&pool, old, None, None, 3).await;
        sqlx::query(
            "UPDATE engine.world_posts \
             SET published_at = now() - interval '3 days', \
                 last_user_comment_at = now() - interval '3 minutes' \
             WHERE id = $1",
        )
        .bind(old)
        .execute(&pool)
        .await
        .unwrap();
        let fresh = seed_post(&pool, owner, inst, "新纪元贴文", true).await;
        seed_row(&pool, fresh, None, None, 2).await;
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '2 minutes' \
             WHERE id = $1",
        )
        .bind(fresh)
        .execute(&pool)
        .await
        .unwrap();

        let repo = WorldTownRepo { pool: &pool };
        let cands = repo
            .list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].post_id, fresh, "pre-era post gets no AI reply");

        let round_view: Vec<String> = repo
            .round_posts(owner, 10)
            .await
            .unwrap()
            .iter()
            .map(|p| p.content.clone())
            .collect();
        assert_eq!(round_view, vec!["新纪元贴文".to_string()]);
        assert_eq!(
            repo.feed_page(owner, 10, None).await.unwrap().len(),
            2,
            "user-facing feed keeps full history"
        );

        // NULL era (worldview present but no reset round yet) ⇒ AI activity
        // waits for the first worldview round.
        sqlx::query("UPDATE engine.world_states SET worldview_set_at = NULL WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo.round_posts(owner, 10).await.unwrap().is_empty());
        assert!(repo
            .list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, 20, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test]
    async fn publish_due_flips_only_town_enabled_due_posts(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let due = seed_post(&pool, owner, inst, "due", false).await;
        // Future post: not due.
        let future: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts (owner_uid, instance_id, content, scheduled_at) \
             VALUES ($1, $2, 'future', now() + interval '1 hour') RETURNING id",
        )
        .bind(owner)
        .bind(inst)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Town-disabled owner: due but must not publish.
        let (owner2, inst2) = seed_town_owner(&pool).await;
        sqlx::query(
            "UPDATE engine.world_enrollments SET town_enabled = false WHERE owner_uid = $1",
        )
        .bind(owner2)
        .execute(&pool)
        .await
        .unwrap();
        let frozen = seed_post(&pool, owner2, inst2, "frozen", false).await;

        let repo = WorldTownRepo { pool: &pool };
        let n = repo.publish_due().await.unwrap();
        assert_eq!(n, 1);
        for (id, expect_published) in [(due, true), (future, false), (frozen, false)] {
            let published: Option<DateTime<Utc>> =
                sqlx::query_scalar("SELECT published_at FROM engine.world_posts WHERE id = $1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(published.is_some(), expect_published, "post {id}");
        }
    }

    #[sqlx::test]
    async fn feed_page_keyset_paginates_and_hides_disabled(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        for i in 0..5 {
            let id = seed_post(&pool, owner, inst, &format!("post {i}"), false).await;
            // Distinct published_at per row for a deterministic keyset order.
            sqlx::query(
                "UPDATE engine.world_posts SET published_at = now() - ($2 || ' minutes')::interval \
                 WHERE id = $1",
            )
            .bind(id)
            .bind((5 - i).to_string())
            .execute(&pool)
            .await
            .unwrap();
        }
        let repo = WorldTownRepo { pool: &pool };
        let page1 = repo.feed_page(owner, 2, None).await.unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].content, "post 4", "newest first");
        assert_eq!(page1[0].author_name, "Aria");
        let cursor = Some((page1[1].published_at, page1[1].post_id));
        let page2 = repo.feed_page(owner, 2, cursor).await.unwrap();
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].content, "post 2", "no overlap, no gap");

        // Unpublished posts are invisible.
        seed_post(&pool, owner, inst, "draft", false).await;
        let all = repo.feed_page(owner, 50, None).await.unwrap();
        assert_eq!(all.len(), 5);

        // Flipping town_enabled off empties the feed but keeps rows.
        sqlx::query(
            "UPDATE engine.world_enrollments SET town_enabled = false WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert!(repo.feed_page(owner, 50, None).await.unwrap().is_empty());
    }

    #[sqlx::test]
    async fn user_comment_validates_visibility_and_round_trips(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };

        let c = repo
            .insert_user_comment(owner, post, "第一次评论", None)
            .await
            .unwrap()
            .created();
        assert_eq!(c.post_id, post);
        assert!(c.author_instance_id.is_none());
        assert!(c.author_name.is_none());

        // Wrong owner ⇒ not found.
        assert!(matches!(
            repo.insert_user_comment(Uuid::new_v4(), post, "x", None)
                .await
                .unwrap(),
            CommentInsert::PostNotFound
        ));
        // Unpublished ⇒ not found.
        let draft = seed_post(&pool, owner, inst, "draft", false).await;
        assert!(matches!(
            repo.insert_user_comment(owner, draft, "x", None)
                .await
                .unwrap(),
            CommentInsert::PostNotFound
        ));

        // Thread read joins the author name for persona rows, NULL for user.
        sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, author_instance_id, source, content) \
             VALUES ($1, $2, 'round', '路过点赞')",
        )
        .bind(post)
        .bind(inst)
        .execute(&pool)
        .await
        .unwrap();
        let thread = repo
            .threads(&[post], 20)
            .await
            .unwrap()
            .remove(&post)
            .unwrap();
        assert_eq!((thread.total, thread.earlier()), (2, 0));
        assert_eq!(thread.comments[0].content, "第一次评论");
        assert_eq!(thread.comments[1].author_name.as_deref(), Some("Aria"));
    }

    /// `n` user comments on `post`, a minute apart, the last one newest.
    async fn seed_comments(pool: &PgPool, post: Uuid, n: i32) {
        sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, content, created_at) \
             SELECT $1, 'c' || i, now() - make_interval(mins => $2 - i) \
             FROM generate_series(1, $2) i",
        )
        .bind(post)
        .bind(n)
        .execute(pool)
        .await
        .unwrap();
    }

    fn contents(comments: &[FeedComment]) -> Vec<&str> {
        comments.iter().map(|c| c.content.as_str()).collect()
    }

    #[sqlx::test]
    async fn threads_carry_the_newest_comments_and_the_total(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let long = seed_post(&pool, owner, inst, "long", true).await;
        let short = seed_post(&pool, owner, inst, "short", true).await;
        let silent = seed_post(&pool, owner, inst, "silent", true).await;
        seed_comments(&pool, long, 5).await;
        seed_comments(&pool, short, 1).await;
        let threads = WorldTownRepo { pool: &pool }
            .threads(&[long, short, silent], 3)
            .await
            .unwrap();
        assert_eq!(contents(&threads[&long].comments), ["c3", "c4", "c5"]);
        assert_eq!((threads[&long].total, threads[&long].earlier()), (5, 2));
        assert_eq!(contents(&threads[&short].comments), ["c1"]);
        assert_eq!(threads[&short].earlier(), 0);
        assert!(!threads.contains_key(&silent));
    }

    #[sqlx::test]
    async fn thread_pages_run_newest_first_through_equal_times(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let draft = seed_post(&pool, owner, inst, "draft", false).await;
        seed_comments(&pool, post, 5).await;
        // Three of them at one time: the id alone tells them apart.
        sqlx::query(
            "UPDATE engine.world_post_comments SET created_at = now() - interval '1 hour' \
             WHERE content IN ('c1', 'c2', 'c3')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let repo = WorldTownRepo { pool: &pool };
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = repo
                .thread_page(owner, post, 2, cursor)
                .await
                .unwrap()
                .unwrap();
            let Some(last) = page.last() else { break };
            cursor = Some((last.created_at, last.comment_id));
            seen.extend(page.into_iter().map(|c| c.content));
        }
        assert_eq!(seen[..2], ["c5", "c4"]);
        seen.sort();
        assert_eq!(
            seen,
            ["c1", "c2", "c3", "c4", "c5"],
            "none twice, none lost"
        );

        // Not the caller's, and not published yet.
        for (user, post) in [(Uuid::new_v4(), post), (owner, draft)] {
            assert!(repo
                .thread_page(user, post, 2, None)
                .await
                .unwrap()
                .is_none());
        }
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = false")
            .execute(&pool)
            .await
            .unwrap();
        assert!(repo
            .thread_page(owner, post, 2, None)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test]
    async fn claim_comment_round_cas_due_not_due_contended(pool: PgPool) {
        let (owner, _inst) = seed_town_owner(&pool).await;
        let repo = WorldTownRepo { pool: &pool };
        let round = std::time::Duration::from_secs(3600);

        // First claim: NULL prev, claimed.
        let prev = repo.claim_comment_round(owner, round).await.unwrap();
        assert_eq!(prev, Some(None), "first round claims with NULL prev");

        // Immediately after: not due.
        assert_eq!(repo.claim_comment_round(owner, round).await.unwrap(), None);

        // Backdate the stamp past the round: due again, prev returned.
        sqlx::query(
            "UPDATE engine.world_states \
             SET last_comment_round_at = now() - interval '2 hours' WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        let prev = repo.claim_comment_round(owner, round).await.unwrap();
        assert!(matches!(prev, Some(Some(_))), "prev stamp returned");
    }

    #[sqlx::test]
    async fn round_candidates_and_activity_window(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let repo = WorldTownRepo { pool: &pool };
        let round = std::time::Duration::from_secs(3600);

        // Never-run owner is a candidate.
        let due = repo.list_round_candidates(round).await.unwrap();
        assert!(due.contains(&owner));

        // NULL since ⇒ any published post counts.
        assert!(!repo.has_town_activity_since(owner, None).await.unwrap());
        let post = seed_post(&pool, owner, inst, "p", true).await;
        assert!(repo.has_town_activity_since(owner, None).await.unwrap());

        // Activity strictly after `since`.
        let future = Utc::now() + chrono::Duration::hours(1);
        assert!(!repo
            .has_town_activity_since(owner, Some(future))
            .await
            .unwrap());
        // A fresh user comment moves the window.
        repo.insert_user_comment(owner, post, "hi", None)
            .await
            .unwrap()
            .created();
        let past = Utc::now() - chrono::Duration::seconds(30);
        assert!(repo
            .has_town_activity_since(owner, Some(past))
            .await
            .unwrap());
    }

    #[sqlx::test]
    async fn round_comment_insert_validates_author_and_post(pool: PgPool) {
        let (owner, author) = seed_town_owner(&pool).await;
        let (other_owner, foreign_author) = seed_town_owner(&pool).await;
        // Second active persona in owner's world to author valid comments.
        let genome: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Rin','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let rin: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let post = seed_post(&pool, owner, author, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };

        assert!(repo
            .insert_round_comment(owner, post, rin, "不错", None)
            .await
            .unwrap());
        // Self-reply via round path rejected.
        assert!(!repo
            .insert_round_comment(owner, post, author, "自评", None)
            .await
            .unwrap());
        // Foreign author rejected.
        assert!(!repo
            .insert_round_comment(owner, post, foreign_author, "串门", None)
            .await
            .unwrap());
        // Inactive author rejected.
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(rin)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!repo
            .insert_round_comment(owner, post, rin, "再来", None)
            .await
            .unwrap());
        // Unpublished post rejected.
        let draft = seed_post(&pool, owner, author, "draft", false).await;
        assert!(!repo
            .insert_round_comment(owner, draft, rin, "x", None)
            .await
            .unwrap());
        let _ = other_owner;
    }

    #[sqlx::test]
    async fn reply_scan_debounce_and_persona_after_user_exclusion(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };
        let window = std::time::Duration::from_secs(604_800);
        let debounce = std::time::Duration::from_secs(90);
        let cooldown = std::time::Duration::from_secs(600);

        // No user comment yet ⇒ no candidate.
        assert!(repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap()
            .is_empty());

        // Fresh user comment (stamp = now(), inside debounce) ⇒ still no candidate.
        repo.insert_user_comment(owner, post, "在吗", None)
            .await
            .unwrap()
            .created();
        assert!(repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap()
            .is_empty());

        // Age the STAMP past the debounce ⇒ candidate appears.
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '3 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        let cands = repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].post_id, post);
        assert_eq!(cands[0].author_instance_id, inst);

        // Persona reply after the user comment clears the candidate.
        assert!(repo
            .insert_reply_comment(post, inst, "在的", Uuid::new_v4())
            .await
            .unwrap());
        assert!(repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap()
            .is_empty());

        // A NEWER user comment re-stamps to now() ⇒ back inside debounce ⇒
        // no candidate until it ages again.
        repo.insert_user_comment(owner, post, "又来", None)
            .await
            .unwrap()
            .created();
        assert!(repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test]
    async fn user_comment_stamps_last_user_comment_at(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };

        let stamp0: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT last_user_comment_at FROM engine.world_posts WHERE id = $1")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(stamp0.is_none(), "no user comment ⇒ NULL stamp");

        repo.insert_user_comment(owner, post, "在吗", None)
            .await
            .unwrap()
            .created();
        let stamp1: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT last_user_comment_at FROM engine.world_posts WHERE id = $1")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(stamp1.is_some(), "user comment sets the stamp");

        // Persona comments (round + reply) must NOT move the stamp.
        repo.insert_round_comment_unchecked_for_test(post, inst, "round", "r")
            .await;
        assert!(repo
            .insert_reply_comment(post, inst, "reply", Uuid::new_v4())
            .await
            .unwrap());
        let stamp2: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT last_user_comment_at FROM engine.world_posts WHERE id = $1")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stamp2, stamp1, "persona comments leave the stamp untouched");

        // Not-visible (unpublished) post ⇒ None and no stamp side effect.
        let unpub = seed_post(&pool, owner, inst, "unpub", false).await;
        assert!(matches!(
            repo.insert_user_comment(owner, unpub, "x", None)
                .await
                .unwrap(),
            CommentInsert::PostNotFound
        ));
        let stamp3: Option<DateTime<Utc>> =
            sqlx::query_scalar("SELECT last_user_comment_at FROM engine.world_posts WHERE id = $1")
                .bind(unpub)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(stamp3.is_none(), "unpublished post never gets a stamp");
    }

    #[sqlx::test]
    async fn user_comment_stamp_never_moves_backwards(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };

        repo.insert_user_comment(owner, post, "first", None)
            .await
            .unwrap()
            .created();
        // Simulate a later comment having already stamped a NEWER time before
        // an earlier-started statement's UPDATE runs: force the stamp forward.
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() + interval '1 hour' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        let ahead: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_user_comment_at FROM engine.world_posts WHERE id = $1")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();

        // A new user comment whose now() is BEHIND the current stamp must not
        // move it backwards (GREATEST keeps the newer value).
        repo.insert_user_comment(owner, post, "second", None)
            .await
            .unwrap()
            .created();
        let after: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_user_comment_at FROM engine.world_posts WHERE id = $1")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            after, ahead,
            "stamp is monotonic — a user comment never regresses it"
        );
    }

    #[sqlx::test]
    async fn reply_cap_counts_only_reply_source_and_cooldown_cas(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };

        assert_eq!(repo.count_replies_today(owner).await.unwrap(), 0);
        repo.insert_round_comment_unchecked_for_test(post, inst, "round", "round row")
            .await;
        assert!(repo
            .insert_reply_comment(post, inst, "reply row", Uuid::new_v4())
            .await
            .unwrap());
        // User rows never count either.
        repo.insert_user_comment(owner, post, "user row", None)
            .await
            .unwrap()
            .created();
        assert_eq!(
            repo.count_replies_today(owner).await.unwrap(),
            1,
            "only source='reply'"
        );

        // Cooldown CAS: first claim wins, immediate second claim loses,
        // backdated stamp reopens.
        let cooldown = std::time::Duration::from_secs(600);
        assert!(repo.claim_reply_cooldown(post, cooldown).await.unwrap());
        assert!(!repo.claim_reply_cooldown(post, cooldown).await.unwrap());
        sqlx::query(
            "UPDATE engine.world_posts SET last_reply_at = now() - interval '11 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        assert!(repo.claim_reply_cooldown(post, cooldown).await.unwrap());
    }

    #[sqlx::test]
    async fn reply_scan_filters_cooldown_and_dedupes_per_owner(pool: PgPool) {
        let (owner_a, inst_a) = seed_town_owner(&pool).await;
        let post1 = seed_post(&pool, owner_a, inst_a, "post1", true).await;
        let post2 = seed_post(&pool, owner_a, inst_a, "post2", true).await;
        let repo = WorldTownRepo { pool: &pool };
        let window = std::time::Duration::from_secs(604_800);
        let debounce = std::time::Duration::from_secs(90);
        let cooldown = std::time::Duration::from_secs(600);

        // Two eligible threads for owner A; post1's user comment is older.
        repo.insert_user_comment(owner_a, post1, "post1 user", None)
            .await
            .unwrap()
            .created();
        // post1 (owner A) — oldest.
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '10 minutes' \
             WHERE id = $1",
        )
        .bind(post1)
        .execute(&pool)
        .await
        .unwrap();
        repo.insert_user_comment(owner_a, post2, "post2 user", None)
            .await
            .unwrap()
            .created();
        // post2 (owner A).
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '3 minutes' \
             WHERE id = $1",
        )
        .bind(post2)
        .execute(&pool)
        .await
        .unwrap();

        // Only ONE candidate surfaces for owner A: the older thread (post1).
        let cands = repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1, "one candidate per owner");
        assert_eq!(cands[0].post_id, post1, "oldest thread wins for owner A");

        // Claiming the cooldown on post1 excludes it from the scan; owner A's
        // other pending thread (post2) surfaces instead — never both.
        assert!(repo.claim_reply_cooldown(post1, cooldown).await.unwrap());
        let cands = repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].post_id, post2, "cooldown-excluded post1 skipped");

        // Owner B has one eligible thread, older than owner A's remaining one.
        let (owner_b, inst_b) = seed_town_owner(&pool).await;
        let post_b = seed_post(&pool, owner_b, inst_b, "postB", true).await;
        repo.insert_user_comment(owner_b, post_b, "B user", None)
            .await
            .unwrap()
            .created();
        // post_b (owner B) — between the two.
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '5 minutes' \
             WHERE id = $1",
        )
        .bind(post_b)
        .execute(&pool)
        .await
        .unwrap();

        // Both owners get exactly one slot each, oldest thread first overall.
        let cands = repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 2, "one candidate per owner, both eligible");
        assert_eq!(cands[0].post_id, post_b, "owner B's older thread first");
        assert_eq!(cands[0].owner_uid, owner_b);
        assert_eq!(cands[1].post_id, post2);
        assert_eq!(cands[1].owner_uid, owner_a);
    }

    #[sqlx::test]
    async fn reply_scan_excludes_posts_outside_window(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, inst, "old", true).await;
        let repo = WorldTownRepo { pool: &pool };
        let window = std::time::Duration::from_secs(604_800); // 7d
        let debounce = std::time::Duration::from_secs(90);
        let cooldown = std::time::Duration::from_secs(600);

        repo.insert_user_comment(owner, post, "old comment", None)
            .await
            .unwrap()
            .created();
        // Stamp older than the window ⇒ dropped (the new bound).
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '8 days' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            repo.list_reply_candidates(window, debounce, cooldown, 20, 10)
                .await
                .unwrap()
                .is_empty(),
            "user comment older than the window drops out of the scan"
        );

        // A fresh user comment re-stamps to now() (re-enters the window); aged
        // past debounce ⇒ candidate again. Proves the window keys off recent
        // user activity, not post age.
        repo.insert_user_comment(owner, post, "fresh comment", None)
            .await
            .unwrap()
            .created();
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '3 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        let cands = repo
            .list_reply_candidates(window, debounce, cooldown, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].post_id, post);
    }

    #[sqlx::test]
    async fn reply_scan_suppressed_by_round_comment_after_user(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await;
        // A second active instance to author the round comment.
        let g2: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Rin','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let commenter: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2) RETURNING id",
        )
        .bind(g2)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();

        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };
        let window = std::time::Duration::from_secs(604_800);
        let debounce = std::time::Duration::from_secs(90);
        let cooldown = std::time::Duration::from_secs(600);

        repo.insert_user_comment(owner, post, "在吗", None)
            .await
            .unwrap()
            .created();
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '3 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        // A ROUND comment (source='round', NOT tracked by last_reply_at) lands
        // after the user comment. It must suppress the reply — enforced by the
        // NOT EXISTS check, NOT by last_reply_at.
        repo.insert_round_comment_unchecked_for_test(post, commenter, "round", "round after user")
            .await;
        assert!(
            repo.list_reply_candidates(window, debounce, cooldown, 20, 10)
                .await
                .unwrap()
                .is_empty(),
            "a round comment after the user comment suppresses the reply"
        );
    }

    /// The P2 fix: both town insert paths revalidate the era at write time,
    /// not just at candidate-scan time. Simulates a worldview reset landing
    /// mid-flight (between the scan that picked this post and the insert
    /// that follows an LLM call) by moving `worldview_set_at` forward past
    /// the post's `published_at` in between two otherwise-identical calls.
    #[sqlx::test]
    async fn town_inserts_reject_pre_era_posts(pool: PgPool) {
        let (owner, inst) = seed_town_owner(&pool).await; // era started 1 day ago
                                                          // A second active persona to author the round comment (the round
                                                          // path rejects self-replies, so it can't reuse `inst`).
        let genome: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Rin','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let commenter: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2) RETURNING id",
        )
        .bind(genome)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let post = seed_post(&pool, owner, inst, "hello", true).await;
        let repo = WorldTownRepo { pool: &pool };

        // Published "now", era started 1 day ago ⇒ inside the era: both
        // insert paths succeed.
        assert!(
            repo.insert_round_comment(owner, post, commenter, "不错", None)
                .await
                .unwrap(),
            "post inside the era accepts a round comment"
        );
        assert!(
            repo.insert_reply_comment(post, inst, "谢谢", Uuid::new_v4())
                .await
                .unwrap(),
            "post inside the era accepts a reply"
        );
        let before: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments WHERE post_id = $1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(before, 2);

        // The era rolls forward past the post's published_at — in
        // production terms, a worldview reset committed while a
        // comment/reply LLM call for this post was in flight.
        sqlx::query("UPDATE engine.world_states SET worldview_set_at = now() WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();

        assert!(
            !repo
                .insert_round_comment(owner, post, commenter, "迟到的评论", None)
                .await
                .unwrap(),
            "pre-era post must reject a round comment"
        );
        assert!(
            !repo
                .insert_reply_comment(post, inst, "迟到的回复", Uuid::new_v4())
                .await
                .unwrap(),
            "pre-era post must reject a reply"
        );
        let after: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments WHERE post_id = $1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            after, before,
            "rejected inserts must not grow the comment count"
        );
    }

    // Test-only impl block for helper methods used in tests.
    impl<'a> WorldTownRepo<'a> {
        /// Test-only: raw insert bypassing round validation, for cap counting.
        async fn insert_round_comment_unchecked_for_test(
            &self,
            post_id: Uuid,
            author: Uuid,
            source: &str,
            content: &str,
        ) {
            sqlx::query(
                "INSERT INTO engine.world_post_comments \
                     (post_id, author_instance_id, source, content) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(post_id)
            .bind(author)
            .bind(source)
            .bind(content)
            .execute(self.pool)
            .await
            .unwrap();
        }
    }

    impl CommentInsert {
        /// The comment that was written.
        fn created(self) -> FeedComment {
            match self {
                Self::Created(c) => *c,
                other => panic!("no comment written: {other:?}"),
            }
        }
    }

    /// An active instance of a new character in `owner`'s world.
    async fn seed_character(pool: &PgPool, owner: Uuid, name: &str) -> Uuid {
        sqlx::query_scalar(
            "WITH g AS ( \
                 INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
                 VALUES ($2, 'p', '{}'::jsonb) RETURNING id \
             ) \
             INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             SELECT id, $1 FROM g RETURNING id",
        )
        .bind(owner)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A character's comment, which is what makes her appear under the post.
    async fn seed_appearance(pool: &PgPool, post: Uuid, inst: Uuid, source: &str) {
        sqlx::query(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, created_at) \
             VALUES ($1, $2, $3, 'hi', now() - interval '1 minute')",
        )
        .bind(post)
        .bind(inst)
        .bind(source)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn created(repo: &WorldTownRepo<'_>, owner: Uuid, post: Uuid, who: Uuid) -> FeedComment {
        repo.insert_user_comment(owner, post, "@", Some(who))
            .await
            .unwrap()
            .created()
    }

    #[sqlx::test]
    async fn a_mention_of_the_author_or_a_commenter_is_kept(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let rin = seed_character(&pool, owner, "Rin").await;
        let post = seed_post(&pool, owner, aria, "hello", true).await;
        seed_appearance(&pool, post, rin, "round").await;
        let repo = WorldTownRepo { pool: &pool };
        for (who, name) in [(aria, "Aria"), (rin, "Rin")] {
            let c = created(&repo, owner, post, who).await;
            assert_eq!(c.mention_instance_id, Some(who));
            assert_eq!(c.mention_name.as_deref(), Some(name));
            assert_eq!(c.source, None);
            let kept: Option<Uuid> = sqlx::query_scalar(
                "SELECT mention_instance_id FROM engine.world_post_comments WHERE id = $1",
            )
            .bind(c.comment_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(kept, Some(who));
        }
    }

    #[sqlx::test]
    async fn a_mention_of_somebody_who_never_appeared_or_is_not_active_is_refused_and_writes_nothing(
        pool: PgPool,
    ) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let silent = seed_character(&pool, owner, "Rin").await;
        let gone = seed_character(&pool, owner, "Mo").await;
        let post = seed_post(&pool, owner, aria, "hello", true).await;
        let other = seed_post(&pool, owner, aria, "other", true).await;
        // Appearing under another post does not count.
        seed_appearance(&pool, other, silent, "round").await;
        seed_appearance(&pool, post, gone, "round").await;
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
        let repo = WorldTownRepo { pool: &pool };
        for who in [silent, gone, Uuid::new_v4()] {
            assert!(matches!(
                repo.insert_user_comment(owner, post, "@", Some(who))
                    .await
                    .unwrap(),
                CommentInsert::MentionNotInThread
            ));
        }
        let (users, stamped): (i64, bool) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM engine.world_post_comments \
                     WHERE author_instance_id IS NULL), \
                    last_user_comment_at IS NOT NULL \
             FROM engine.world_posts WHERE id = $1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((users, stamped), (0, false));
    }

    #[sqlx::test]
    async fn a_comment_on_an_invisible_post_is_not_found_even_with_a_mention(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let post = seed_post(&pool, owner, aria, "hello", true).await;
        let draft = seed_post(&pool, owner, aria, "draft", false).await;
        let repo = WorldTownRepo { pool: &pool };
        for (user, post, who) in [
            (Uuid::new_v4(), post, aria),
            (owner, draft, aria),
            (owner, draft, Uuid::new_v4()),
            (owner, Uuid::new_v4(), aria),
        ] {
            assert!(matches!(
                repo.insert_user_comment(user, post, "@", Some(who))
                    .await
                    .unwrap(),
                CommentInsert::PostNotFound
            ));
        }
    }

    #[sqlx::test]
    async fn threads_and_pages_carry_the_mention_and_the_source(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let rin = seed_character(&pool, owner, "Rin").await;
        let post = seed_post(&pool, owner, aria, "hello", true).await;
        seed_appearance(&pool, post, rin, "round").await;
        seed_appearance(&pool, post, aria, "reply").await;
        let repo = WorldTownRepo { pool: &pool };
        created(&repo, owner, post, rin).await;

        let thread = repo.threads(&[post], 20).await.unwrap().remove(&post);
        let mut thread = thread.unwrap().comments;
        let mut page = repo
            .thread_page(owner, post, 20, None)
            .await
            .unwrap()
            .unwrap();
        for comments in [&mut thread, &mut page] {
            comments.sort_by_key(|c| c.source.clone());
            let seen: Vec<_> = comments
                .iter()
                .map(|c| {
                    (
                        c.source.as_deref(),
                        c.mention_instance_id,
                        c.mention_name.as_deref(),
                    )
                })
                .collect();
            assert_eq!(
                seen,
                [
                    (None, Some(rin), Some("Rin")),
                    (Some("reply"), None, None),
                    (Some("round"), None, None),
                ]
            );
        }
    }

    #[sqlx::test]
    async fn a_deleted_mentioned_character_leaves_a_plain_comment(pool: PgPool) {
        let (owner, aria) = seed_town_owner(&pool).await;
        let rin = seed_character(&pool, owner, "Rin").await;
        let post = seed_post(&pool, owner, aria, "hello", true).await;
        seed_appearance(&pool, post, rin, "round").await;
        let repo = WorldTownRepo { pool: &pool };
        let c = created(&repo, owner, post, rin).await;
        sqlx::query("DELETE FROM engine.persona_instances WHERE id = $1")
            .bind(rin)
            .execute(&pool)
            .await
            .unwrap();
        let page = repo
            .thread_page(owner, post, 20, None)
            .await
            .unwrap()
            .unwrap();
        let left = page.iter().find(|p| p.comment_id == c.comment_id).unwrap();
        assert_eq!(left.content, "@");
        assert_eq!(left.mention_instance_id, None);
        assert_eq!(left.mention_name, None);
    }

    /// A comment written `mins_ago`: `by` a character with a source, else the
    /// user's, mentioning `to`.
    async fn seed_row(
        pool: &PgPool,
        post: Uuid,
        by: Option<(Uuid, &str)>,
        to: Option<Uuid>,
        mins_ago: i32,
    ) {
        sqlx::query(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, mention_instance_id, created_at) \
             VALUES ($1, $2, $3, 'hi', $4, now() - make_interval(mins => $5))",
        )
        .bind(post)
        .bind(by.map(|(id, _)| id))
        .bind(by.map(|(_, source)| source))
        .bind(to)
        .bind(mins_ago)
        .execute(pool)
        .await
        .unwrap();
    }

    /// A post of Aria's that the three time gates let through, with Rin and Mo
    /// of the same town: `(post, aria, rin, mo)`.
    async fn seed_waiting_post(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
        let (owner, aria) = seed_town_owner(pool).await;
        let rin = seed_character(pool, owner, "Rin").await;
        let mo = seed_character(pool, owner, "Mo").await;
        let post = seed_post(pool, owner, aria, "hello", true).await;
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '5 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(pool)
        .await
        .unwrap();
        (post, aria, rin, mo)
    }

    async fn archive(pool: &PgPool, inst: Uuid) {
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(inst)
            .execute(pool)
            .await
            .unwrap();
    }

    /// Whether the scan finds a post, reading `thread_comments` of a thread.
    async fn waits(pool: &PgPool, thread_comments: i64) -> bool {
        !WorldTownRepo { pool }
            .list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, thread_comments, 10)
            .await
            .unwrap()
            .is_empty()
    }

    #[sqlx::test]
    async fn a_mention_makes_the_post_a_candidate_until_she_comments(pool: PgPool) {
        let (post, aria, rin, mo) = seed_waiting_post(&pool).await;
        seed_row(&pool, post, Some((rin, "round")), None, 10).await;
        assert!(!waits(&pool, 20).await);
        seed_row(&pool, post, None, Some(rin), 5).await;
        let cands = WorldTownRepo { pool: &pool }
            .list_reply_candidates(T_WINDOW, T_DEBOUNCE, T_COOLDOWN, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].post_id, post);
        assert_eq!(cands[0].author_instance_id, aria);
        // Nobody else answers for her, the author included.
        seed_row(&pool, post, Some((mo, "round")), None, 4).await;
        seed_row(&pool, post, Some((aria, "reply")), None, 3).await;
        assert!(waits(&pool, 20).await);
        seed_row(&pool, post, Some((rin, "round")), None, 2).await;
        assert!(!waits(&pool, 20).await);
    }

    #[sqlx::test]
    async fn a_mention_of_an_inactive_character_is_no_candidate(pool: PgPool) {
        let (post, _, rin, _) = seed_waiting_post(&pool).await;
        seed_row(&pool, post, None, Some(rin), 5).await;
        assert!(waits(&pool, 20).await);
        archive(&pool, rin).await;
        assert!(!waits(&pool, 20).await);
    }

    #[sqlx::test]
    async fn a_plain_comment_is_answered_by_a_round_comment_but_not_by_a_mention_reply(
        pool: PgPool,
    ) {
        let (post, _, rin, _) = seed_waiting_post(&pool).await;
        seed_row(&pool, post, None, None, 5).await;
        seed_row(&pool, post, Some((rin, "reply")), None, 4).await;
        assert!(waits(&pool, 20).await);
        seed_row(&pool, post, Some((rin, "round")), None, 3).await;
        assert!(!waits(&pool, 20).await);
    }

    #[sqlx::test]
    async fn a_mention_keeps_a_post_with_an_inactive_author_a_candidate(pool: PgPool) {
        let (post, aria, rin, _) = seed_waiting_post(&pool).await;
        archive(&pool, aria).await;
        seed_row(&pool, post, None, None, 6).await;
        assert!(!waits(&pool, 20).await);
        seed_row(&pool, post, None, Some(rin), 5).await;
        assert!(waits(&pool, 20).await);
    }

    #[sqlx::test]
    async fn a_mention_outside_the_slice_is_no_candidate(pool: PgPool) {
        let (post, _, rin, mo) = seed_waiting_post(&pool).await;
        seed_row(&pool, post, None, Some(rin), 5).await;
        seed_row(&pool, post, Some((mo, "round")), None, 4).await;
        assert!(waits(&pool, 2).await);
        seed_row(&pool, post, Some((mo, "round")), None, 3).await;
        assert!(!waits(&pool, 2).await);
        assert!(waits(&pool, 3).await);
    }

    #[sqlx::test]
    async fn active_instances_leaves_out_the_archived_and_the_unknown(pool: PgPool) {
        let (_, aria, rin, _) = seed_waiting_post(&pool).await;
        archive(&pool, rin).await;
        let active = WorldTownRepo { pool: &pool }
            .active_instances(&[aria, rin, Uuid::new_v4()])
            .await
            .unwrap();
        assert_eq!(active, HashSet::from([aria]));
    }

    /// A comment under `post` by `by`, the user for `None`, answering `to`.
    async fn seed_answer(
        pool: &PgPool,
        post: Uuid,
        by: Option<(Uuid, &str)>,
        to: Option<Uuid>,
        mins_ago: i32,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.world_post_comments \
                 (post_id, author_instance_id, source, content, reply_to_comment_id, created_at) \
             VALUES ($1, $2, $3, 'hi', $4, now() - make_interval(mins => $5)) RETURNING id",
        )
        .bind(post)
        .bind(by.map(|(id, _)| id))
        .bind(by.map(|(_, source)| source))
        .bind(to)
        .bind(mins_ago)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn owner_of(pool: &PgPool, post: Uuid) -> Uuid {
        sqlx::query_scalar("SELECT owner_uid FROM engine.world_posts WHERE id = $1")
            .bind(post)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// The target of the comment that reads `content`.
    async fn target_of(pool: &PgPool, content: &str) -> Option<Uuid> {
        sqlx::query_scalar(
            "SELECT reply_to_comment_id FROM engine.world_post_comments WHERE content = $1",
        )
        .bind(content)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn a_round_comment_keeps_only_a_target_under_its_post_by_somebody_else(pool: PgPool) {
        let (post, aria, rin, mo) = seed_waiting_post(&pool).await;
        let owner = owner_of(&pool, post).await;
        let other = seed_post(&pool, owner, aria, "other", true).await;
        let mos = seed_answer(&pool, post, Some((mo, "round")), None, 9).await;
        let users = seed_answer(&pool, post, None, None, 8).await;
        let own = seed_answer(&pool, post, Some((rin, "round")), None, 7).await;
        let elsewhere = seed_answer(&pool, other, Some((mo, "round")), None, 6).await;
        let repo = WorldTownRepo { pool: &pool };
        for (content, to, kept) in [
            ("to mo", Some(mos), Some(mos)),
            ("to the user", Some(users), Some(users)),
            ("to herself", Some(own), None),
            ("to another post", Some(elsewhere), None),
            ("to nothing", Some(Uuid::new_v4()), None),
            ("plain", None, None),
        ] {
            assert!(
                repo.insert_round_comment(owner, post, rin, content, to)
                    .await
                    .unwrap(),
                "{content}"
            );
            assert_eq!(target_of(&pool, content).await, kept, "{content}");
        }
    }

    #[sqlx::test]
    async fn the_author_comments_in_a_round_only_to_another_character(pool: PgPool) {
        let (post, aria, rin, _) = seed_waiting_post(&pool).await;
        let owner = owner_of(&pool, post).await;
        let rins = seed_answer(&pool, post, Some((rin, "round")), None, 9).await;
        let users = seed_answer(&pool, post, None, None, 8).await;
        let own = seed_answer(&pool, post, Some((aria, "reply")), None, 7).await;
        let repo = WorldTownRepo { pool: &pool };
        for (to, written) in [
            (None, false),
            (Some(users), false),
            (Some(own), false),
            (Some(Uuid::new_v4()), false),
            (Some(rins), true),
        ] {
            assert_eq!(
                repo.insert_round_comment(owner, post, aria, "hers", to)
                    .await
                    .unwrap(),
                written
            );
        }
        assert_eq!(target_of(&pool, "hers").await, Some(rins));
    }

    #[sqlx::test]
    async fn threads_and_pages_carry_the_reply_target(pool: PgPool) {
        let (post, aria, rin, _) = seed_waiting_post(&pool).await;
        let owner = owner_of(&pool, post).await;
        let rins = seed_answer(&pool, post, Some((rin, "round")), None, 9).await;
        let users = seed_answer(&pool, post, None, None, 8).await;
        seed_answer(&pool, post, Some((aria, "round")), Some(rins), 7).await;
        seed_answer(&pool, post, Some((aria, "reply")), Some(users), 6).await;
        let repo = WorldTownRepo { pool: &pool };
        // The two answers alone: what they answer is outside both readings.
        let thread = repo.threads(&[post], 2).await.unwrap().remove(&post);
        let thread = thread.unwrap().comments;
        let mut page = repo
            .thread_page(owner, post, 2, None)
            .await
            .unwrap()
            .unwrap();
        page.reverse();
        for comments in [thread, page] {
            let seen: Vec<_> = comments
                .iter()
                .map(|c| {
                    (
                        c.reply_to_comment_id,
                        c.reply_to_instance_id,
                        c.reply_to_name.as_deref(),
                    )
                })
                .collect();
            assert_eq!(
                seen,
                [
                    (Some(rins), Some(rin), Some("Rin")),
                    (Some(users), None, None)
                ]
            );
        }
    }

    #[sqlx::test]
    async fn a_deleted_answered_character_leaves_a_plain_comment(pool: PgPool) {
        let (post, aria, rin, _) = seed_waiting_post(&pool).await;
        let rins = seed_answer(&pool, post, Some((rin, "round")), None, 9).await;
        let hers = seed_answer(&pool, post, Some((aria, "round")), Some(rins), 8).await;
        sqlx::query("DELETE FROM engine.persona_instances WHERE id = $1")
            .bind(rin)
            .execute(&pool)
            .await
            .unwrap();
        let repo = WorldTownRepo { pool: &pool };
        let thread = repo.threads(&[post], 20).await.unwrap().remove(&post);
        let left = thread.unwrap().comments;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].comment_id, hers);
        assert_eq!(left[0].reply_to_comment_id, None);
        assert_eq!(left[0].reply_to_instance_id, None);
        assert_eq!(left[0].reply_to_name, None);
    }

    #[sqlx::test]
    async fn a_comment_to_a_character_leaves_the_user_waiting(pool: PgPool) {
        let (post, aria, rin, mo) = seed_waiting_post(&pool).await;
        let rins = seed_answer(&pool, post, Some((rin, "round")), None, 9).await;
        let users = seed_answer(&pool, post, None, None, 8).await;
        seed_answer(&pool, post, Some((aria, "round")), Some(rins), 7).await;
        seed_answer(&pool, post, Some((mo, "round")), Some(rins), 6).await;
        assert!(waits(&pool, 20).await);
        seed_answer(&pool, post, Some((mo, "round")), Some(users), 5).await;
        assert!(!waits(&pool, 20).await);
        // The same for a mention and the character it mentions.
        seed_row(&pool, post, None, Some(mo), 4).await;
        seed_answer(&pool, post, Some((mo, "round")), Some(rins), 3).await;
        assert!(waits(&pool, 20).await);
        seed_answer(&pool, post, Some((mo, "reply")), Some(users), 2).await;
        assert!(!waits(&pool, 20).await);
    }

    #[sqlx::test]
    async fn a_user_comment_takes_no_reply_target(pool: PgPool) {
        let (post, _, rin, _) = seed_waiting_post(&pool).await;
        let rins = seed_answer(&pool, post, Some((rin, "round")), None, 9).await;
        let refused = sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, content, reply_to_comment_id) \
             VALUES ($1, 'hi', $2)",
        )
        .bind(post)
        .bind(rins)
        .execute(&pool)
        .await
        .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("world_post_comments_reply_to_on_character_comment"),
            "{refused}"
        );
    }
}
