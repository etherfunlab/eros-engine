// SPDX-License-Identifier: AGPL-3.0-only
//! Chat session + message persistence.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

/// What a user row stored of her state and when (spec
/// 2026-12-20-need-system-2-0-design.md §8.1); with an anchor, also the
/// anchor's `sent_at`, the moment a turn folds the state to.
#[derive(Debug, Clone, PartialEq)]
pub struct NeedsRating {
    pub stored: eros_engine_core::needs::Stored,
    pub rated_at: DateTime<Utc>,
    pub anchor_at: Option<DateTime<Utc>>,
}

/// What a turn reads of its own row and the rows before it (spec §7.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnTiming {
    /// When the turn's user message was sent.
    pub sent_at: DateTime<Utc>,
    /// When her newest message before it in the session was sent, if that
    /// was within the minute before; `None` otherwise.
    pub previous_reply_at: Option<DateTime<Utc>>,
    /// The session's user messages in the ten minutes ending at the turn's,
    /// itself included.
    pub recent_user_messages: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChatSession {
    pub id: Uuid,
    pub user_id: Uuid,
    pub instance_id: Option<Uuid>,
    pub is_converted: bool,
    pub last_active_at: DateTime<Utc>,
    pub metadata: serde_json::Value,
    /// Conversation channel ('text', 'voice' or 'group'); start/resume is channel-scoped.
    pub channel: String,
    /// The group's name, on `channel = 'group'` rows only.
    #[sqlx(default)]
    #[serde(default)]
    pub title: Option<String>,
    /// Stamped by the per-session sweeper of memory (legacy) after it
    /// classified the session; no longer written. `backfill-dreaming` reads it
    /// to skip profile extraction for history the sweeper already covered.
    pub classified_at: Option<DateTime<Utc>>,
    /// The legacy sweeper's per-session claim sentinel; no longer written or
    /// read.
    pub classification_claimed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChatMessage {
    pub id: Uuid,
    pub session_id: Uuid,
    pub role: String,
    pub content: String,
    pub sent_at: DateTime<Utc>,

    // Streaming + idempotency metadata (added in migration 0012).
    #[serde(default)]
    pub client_msg_id: Option<String>,
    #[serde(default)]
    pub ghost_decision: bool,
    #[serde(default)]
    pub user_message_id: Option<Uuid>,
    #[serde(default)]
    pub continues_from_message_id: Option<Uuid>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub generation_id: Option<String>,
    #[serde(default)]
    pub assistant_action_type: Option<String>,
    /// Conversation-flavor marker (migrations 0030/0034): NULL = normal text
    /// turn; 'voice' = voice channel; 'product_qa' = out-of-character product
    /// answer (excluded from companion context; nothing writes it any more).
    #[serde(default)]
    pub channel: Option<String>,
    /// Input-filter rewrite of a `role='user'` row: the model-facing effective
    /// text when the user's original was rewritten (NULL otherwise). On
    /// assistant rows this column holds the OPPOSITE direction (the
    /// pre-OUTPUT-filter original) — see chat_input_filter design.
    #[serde(default)]
    pub pre_filter_content: Option<String>,
    /// Freeform per-row metadata (JSONB). Carries tip amount + raw scopes and,
    /// for image turns, `image_url` plus the `chat_vision` describe result under
    /// `vision`. Nullable in the table ⇒ `Option`. Exposed so the pipeline can
    /// read `metadata.vision` when rendering model-facing user text.
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    /// Read receipt (migration 0053): when this message reached the party it
    /// was addressed to. On a companion-authored row, set by the read endpoint
    /// — the human read it. On a text `role='user'` row, set by the engine when
    /// it hands the message to the PDE judge: "delivered to a model", not the
    /// model's acknowledgement. NULL means no receipt, which is permanent for
    /// tips and for `user` rows on the voice channel.
    #[serde(default)]
    pub read_at: Option<DateTime<Utc>>,
    /// The member session that spoke this group line; `None` everywhere else.
    #[sqlx(default)]
    #[serde(default)]
    pub speaker_session_id: Option<Uuid>,
    /// The emoji the user reacted to this assistant row with (migration
    /// 0065), fully qualified; `None` when there is none.
    #[serde(default)]
    #[sqlx(default)]
    pub reaction: Option<String>,
    /// When the current reaction was set; `None` exactly when `reaction` is.
    #[serde(default)]
    #[sqlx(default)]
    pub reacted_at: Option<DateTime<Utc>>,
}

/// A persisted assistant row plus the generation facts an idempotent replay
/// must echo on the wire. `model` and `usage` are authoritative in
/// `engine.llm_generations` — B1 stopped writing the child copies and 0061
/// (B2) drops them — and replay is the one read path that needs them
/// row-by-row: the live stream emitted them in its `meta` / `done` frames,
/// and a retry must be wire-identical. So the chain query joins them in.
///
/// The `g_` aliases are what make this struct valid on BOTH sides of 0061:
/// hydrating a bare `model` from `SELECT m.*, g.model` would be ambiguous
/// while `chat_messages.model` still exists, and this build must serve
/// against the pre-drop schema during its own rollout and as 0061's rollback
/// floor. Reading the parent's side is also the faithful one — the live
/// frames carried the response's values, which for B1-era rows the child
/// column never held.
///
/// A row whose `generation_id` is NULL (degraded parent write, or the
/// canned-phrase fallback that clears the trio on purpose) joins to NULL,
/// which is what its live stream emitted since B1. Pre-B1 fallback rows may
/// once have streamed a model their replay now lacks; a replay is a
/// seconds-later retry contract, not an archive, so that historical edge is
/// accepted.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ReplayMessage {
    #[sqlx(flatten)]
    pub msg: ChatMessage,
    #[sqlx(rename = "g_model")]
    pub model: Option<String>,
    #[sqlx(rename = "g_usage")]
    pub usage: Option<serde_json::Value>,
}

/// Projection-narrowed `ChatMessage` for BFF / UI-rendering paths that
/// don't need `extracted_facts`, idempotency keys, or SSE metadata.
/// Carries only the columns a chat-history viewer renders.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ChatMessageSlim {
    pub id: Uuid,
    pub role: String,
    pub content: String,
    pub sent_at: DateTime<Utc>,
    /// Client-supplied message id forwarded during streaming (idempotency
    /// key). NULL for rows that never carried one (e.g. assistant turns).
    pub client_msg_id: Option<String>,
    /// Conversation-flavor marker: `"product_qa"` = out-of-character product
    /// answer (excluded from companion context; nothing writes it any more).
    /// NULL for normal turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// Read receipt (migration 0053). See `ChatMessage::read_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_at: Option<DateTime<Utc>>,
    /// See `ChatMessage::reaction`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaction: Option<String>,
    /// See `ChatMessage::reacted_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reacted_at: Option<DateTime<Utc>>,
    /// `true` iff the row's `metadata.image` marker is present — the turn
    /// delegated an image to the consumer. Projected as
    /// `(metadata->'image' IS NOT NULL)` so the slim query stays slim.
    /// Spec: docs/superpowers/specs/2026-08-21-image-turn-discovery-design.md.
    pub image: bool,
    /// The row's `metadata.image_withheld`: its turn was ruled a picture and
    /// the request carried no `image` block. `false` on every other row.
    pub image_withheld: bool,
    /// Reply anchor this `user` row quoted, from
    /// `metadata->>'reply_to_message_id'` — the `chat_messages` id the caller
    /// passed as `reply_to_message_id` on send, already validated to live in
    /// this session. NULL on ordinary turns and on turns whose anchor failed to
    /// resolve (those carry `metadata.reply_to_error` instead, which stays an
    /// audit-only key). Lets a history viewer re-render the quoted bubble after
    /// a cold mount.
    ///
    /// Carried as raw text, not `::uuid`: `metadata` is unconstrained JSONB, and
    /// a cast that meets one malformed value fails the whole page rather than
    /// the one row. The caller parses and drops what does not parse — the same
    /// thing the canonical history route does with its own extract.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    /// The user row's `metadata.action` as stored, `response` included (spec
    /// 2026-10-05 §3.5). Raw JSON for the same reason as the text extract
    /// above: the caller parses it and drops what does not parse.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<serde_json::Value>,
    /// The row's `metadata.proactive` — why the persona spoke on her own — as
    /// stored; the caller maps the name it knows and drops the rest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proactive: Option<String>,
    /// The row's `metadata.sources` as stored: the pages the reply's web
    /// search returned. Raw JSON, parsed by the caller like `action`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<serde_json::Value>,
    /// The row's `metadata.joined` as stored: the member sessions the user
    /// added with a group send. Raw JSON, parsed by the caller like `action`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joined: Option<serde_json::Value>,
    /// The `role='user'` row that drove the turn this row belongs to. Set on
    /// assistant rows, and on the `system_error` notices the queue worker and
    /// the stale-claim reaper write (#295) — those are written after the client
    /// has disconnected, so history is the only place it can read them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_message_id: Option<Uuid>,
    /// The member session that spoke this group line; `None` everywhere else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_session_id: Option<Uuid>,
}

/// The `ChatMessageSlim` projection, shared by every query that decodes one.
/// The assistant rows answering one user message, oldest first.
const REPLAY_CHAIN_SQL: &str = "SELECT m.*, g.model AS g_model, g.usage AS g_usage \
     FROM engine.chat_messages m \
     LEFT JOIN engine.llm_generations g ON g.generation_id = m.generation_id \
     WHERE m.user_message_id = $1 AND m.role = 'assistant' \
     ORDER BY m.sent_at ASC";

const SLIM_COLUMNS: &str = "id, role, content, sent_at, client_msg_id, \
     channel, read_at, reaction, reacted_at, \
     (metadata->'image' IS NOT NULL) AS image, \
     COALESCE(metadata->'image_withheld' = 'true'::jsonb, false) AS image_withheld, \
     metadata->>'reply_to_message_id' AS reply_to_message_id, \
     metadata->'action' AS action, \
     metadata->>'proactive' AS proactive, \
     metadata->'sources' AS sources, \
     metadata->'joined' AS joined, \
     user_message_id, speaker_session_id";

/// A user message that carries an action, as the count of presses reads it
/// (spec 2026-12-23-action-press-counts-design.md §4). `metadata` holds the
/// `action`, with its `response` once decided.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StoredPress {
    pub id: Uuid,
    pub session_id: Uuid,
    /// The session's instance, or the session itself for a group.
    pub persona: Uuid,
    /// The session's.
    pub archived: bool,
    pub sent_at: DateTime<Utc>,
    pub metadata: serde_json::Value,
}

/// A row's reaction as the next reply turn renders it: the user's on an
/// assistant row (spec 2026-10-05-message-reactions-design.md §6), hers on a
/// user row (spec 2026-12-05-chat-reaction-design.md §9).
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ReactedMessage {
    /// `assistant` for a reaction of the user's, `user` for one of hers.
    pub role: String,
    /// The row's text; a user row's is the effective one, the input filter's
    /// rewrite when it has one.
    pub content: String,
    /// The row carries a `metadata.image` marker.
    pub is_image: bool,
    /// The row carries a `metadata.action`: a user row's action.
    pub is_action: bool,
    /// The row carries a `metadata.image_url`: a picture the user sent.
    pub has_image_url: bool,
    pub reaction: String,
}

/// The sessions a parent session's reads span: itself (`$1`) and the
/// sub-sessions of its dates. A parenthesized relation: read each session
/// through its own `LATERAL ... ORDER BY ... LIMIT` so the early-stopping index
/// scan is kept, never as `session_id IN (...)`, which reads the whole session.
const WITH_SUB_SESSIONS: &str = "(SELECT $1::uuid UNION ALL \
     SELECT d.sub_session_id FROM engine.activities d WHERE d.session_id = $1)";

/// What [`ChatRepo::set_action_response`] did beside storing the answer.
#[derive(Debug, Clone)]
pub struct StoredResponse {
    /// An accepted `break_up` carried the felt chemistry tier down (spec
    /// 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2).
    pub chem_fell: bool,
    /// The event row this write placed; `None` when it placed none, as when
    /// the row of its key was already there.
    pub placed: Option<crate::events::EventRecord>,
}

/// One message of a user's, for a reader of how they write.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserLine {
    pub content: String,
    pub metadata: Option<serde_json::Value>,
}

pub struct ChatRepo<'a> {
    pub pool: &'a PgPool,
}

/// [`ChatRepo::label_needs`]'s write: `$2` replaces `metadata.needs` on the
/// user row `$1` while that value is still `$3` and no later user row of the
/// session exists.
const LABEL_NEEDS_UPDATE: &str = "UPDATE engine.chat_messages m \
        SET metadata = jsonb_set(m.metadata, '{needs}', $2) \
      WHERE m.id = $1 AND m.role = 'user' \
        AND m.metadata -> 'needs' = $3::jsonb \
        AND NOT EXISTS (SELECT 1 FROM engine.chat_messages u \
                         WHERE u.session_id = m.session_id AND u.role = 'user' \
                           AND (u.sent_at, u.id) > (m.sent_at, m.id))";

impl<'a> ChatRepo<'a> {
    /// Create a new (text-channel) chat session for `user_id` × `instance_id`.
    pub async fn create_session(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> Result<ChatSession, sqlx::Error> {
        self.create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "text")
            .await
    }

    /// Create a session and seed `metadata` as the JSONB column. Used by
    /// callers that need session-scoped flags (e.g. `is_demo`) the
    /// pipeline reads later. `channel` scopes the session ('text'/'voice');
    /// resume is channel-scoped so the two never cross (see
    /// `resume_latest_session`).
    pub async fn create_session_with_metadata(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
        metadata: serde_json::Value,
        channel: &str,
    ) -> Result<ChatSession, sqlx::Error> {
        sqlx::query_as::<_, ChatSession>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, metadata, channel) \
             VALUES ($1, $2, $3, $4) \
             RETURNING *",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(metadata)
        .bind(channel)
        .fetch_one(self.pool)
        .await
    }

    /// The assistant rows answering `user_message_id`, oldest first; the same
    /// chain `upsert_user_message_idempotent` returns on a replay.
    pub async fn replay_chain(
        &self,
        user_message_id: Uuid,
    ) -> Result<Vec<ReplayMessage>, sqlx::Error> {
        sqlx::query_as::<_, ReplayMessage>(REPLAY_CHAIN_SQL)
            .bind(user_message_id)
            .fetch_all(self.pool)
            .await
    }

    /// Look up a session by id. Archived sessions do not resolve — soft-delete
    /// makes a session non-existent to the API, and every entry-point guard
    /// reaches its session through here.
    pub async fn get_session(&self, session_id: Uuid) -> Result<Option<ChatSession>, sqlx::Error> {
        sqlx::query_as::<_, ChatSession>(
            "SELECT * FROM engine.chat_sessions WHERE id = $1 AND NOT archived",
        )
        .bind(session_id)
        .fetch_optional(self.pool)
        .await
    }

    /// Resume the most recent session for a user×instance pair, or create a new one.
    ///
    /// WARNING: channel-unaware — resumes the latest session on ANY channel.
    /// Test-only convenience; production paths use `resume_latest_session`
    /// with an explicit channel.
    pub async fn create_or_resume(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> Result<ChatSession, sqlx::Error> {
        if let Some(existing) = sqlx::query_as::<_, ChatSession>(
            "SELECT * FROM engine.chat_sessions \
             WHERE user_id = $1 AND instance_id = $2 AND NOT archived \
             ORDER BY last_active_at DESC LIMIT 1",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_optional(self.pool)
        .await?
        {
            sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
                .bind(existing.id)
                .execute(self.pool)
                .await?;
            return Ok(existing);
        }
        self.create_session(user_id, instance_id).await
    }

    /// Resume the most-recent session for `(user_id, instance_id)`, bumping
    /// `last_active_at` in the same statement. Returns `None` when none
    /// exists (caller then creates). Folds the former SELECT-latest +
    /// separate UPDATE into one round-trip. Callers consume only `id`
    /// (immutable), so returning the post-bump row is immaterial.
    /// Channel-scoped: only sessions on `channel` are candidates.
    pub async fn resume_latest_session(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
        channel: &str,
    ) -> Result<Option<ChatSession>, sqlx::Error> {
        sqlx::query_as::<_, ChatSession>(
            "UPDATE engine.chat_sessions SET last_active_at = now() \
             WHERE id = ( \
                 SELECT id FROM engine.chat_sessions \
                 WHERE user_id = $1 AND instance_id = $2 AND channel = $3 AND NOT archived \
                 ORDER BY last_active_at DESC \
                 LIMIT 1 \
             ) \
             RETURNING *",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(channel)
        .fetch_optional(self.pool)
        .await
    }

    /// Append a message to a session and bump `last_active_at`.
    pub async fn append_message(
        &self,
        session_id: Uuid,
        role: &str,
        content: &str,
    ) -> Result<Uuid, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(id)
    }

    /// Fetch chat history in chronological (ascending) order.
    pub async fn history(
        &self,
        session_id: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ChatMessage>, sqlx::Error> {
        // We pull DESC + LIMIT/OFFSET (most recent N messages, paged
        // backwards), then reverse to ASC for the caller. This matches the
        // gateway's `get_history` semantics.
        let mut rows = sqlx::query_as::<_, ChatMessage>(
            "SELECT * FROM engine.chat_messages \
             WHERE session_id = $1 \
             ORDER BY sent_at DESC \
             LIMIT $2 OFFSET $3",
        )
        .bind(session_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    /// The user's messages that carry an action, sent at `since` or later,
    /// oldest first: every session of theirs, a date's and an archived one's
    /// included.
    pub async fn action_presses(
        &self,
        user_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<Vec<StoredPress>, sqlx::Error> {
        sqlx::query_as::<_, StoredPress>(
            "SELECT m.id, m.session_id, COALESCE(s.instance_id, s.id) AS persona, \
                    s.archived, m.sent_at, m.metadata \
               FROM engine.chat_messages m \
               JOIN engine.chat_sessions s ON s.id = m.session_id \
              WHERE s.user_id = $1 AND m.sent_at >= $2 \
                AND m.role = 'user' AND m.metadata ? 'action' \
              ORDER BY m.sent_at, m.id",
        )
        .bind(user_id)
        .bind(since)
        .fetch_all(self.pool)
        .await
    }

    /// The conversation a model reads, ascending and ending at the anchor
    /// message: the newest `limit` messages at-or-before it, so the anchor is
    /// always the LAST element of a non-empty result. On the async worker
    /// path the driving row can be older than newer burst traffic (strict
    /// per-session LIFO answers the newest message first), and a window
    /// anchored at "now" would end on a message the reply is not for.
    ///
    /// A burst answered as one turn is one message here (spec
    /// 2026-12-27-async-burst-merge-design.md §5.1): the driving row carries
    /// every line and the merged rows are left out, before `limit` applies. A
    /// row merged into a message newer than the anchor stands on its own.
    ///
    /// A reply stands right after the message it answers (§5.2). For a user
    /// anchor that takes in the replies to the window's messages stored after
    /// the anchor, never those to the anchor itself.
    ///
    /// `sent_at` ties break by `id` in both the filter and the sort, so the
    /// anchor's last position survives same-timestamp siblings. An anchor
    /// not in this session yields an empty result — the caller decides how
    /// to degrade.
    pub async fn history_up_to(
        &self,
        session_id: Uuid,
        anchor_id: Uuid,
        limit: i64,
    ) -> Result<Vec<ChatMessage>, sqlx::Error> {
        #[derive(sqlx::FromRow)]
        struct Row {
            #[sqlx(flatten)]
            message: ChatMessage,
            burst: Option<String>,
        }
        // The anchor subquery is session-scoped so a foreign anchor cannot
        // leak another session's clock into this one.
        let rows = sqlx::query_as::<_, Row>(
            "WITH a AS (SELECT sent_at, id, role FROM engine.chat_messages \
                         WHERE id = $2 AND session_id = $1), \
                  w AS ( \
                    SELECT m.* FROM engine.chat_messages m, a \
                     WHERE m.session_id = $1 \
                       AND (m.sent_at, m.id) <= (a.sent_at, a.id) \
                       AND NOT EXISTS ( \
                         SELECT 1 FROM engine.chat_turn_queue q \
                           JOIN engine.chat_turn_queue d ON d.id = q.merged_into \
                           JOIN engine.chat_messages dm ON dm.id = d.user_message_id \
                          WHERE q.user_message_id = m.id \
                            AND (dm.sent_at, dm.id) <= (a.sent_at, a.id)) \
                     ORDER BY m.sent_at DESC, m.id DESC \
                     LIMIT $3), \
                  t AS ( \
                    SELECT * FROM w \
                    UNION ALL \
                    SELECT m.* FROM engine.chat_messages m, a \
                     WHERE m.session_id = $1 AND m.role = 'assistant' AND a.role = 'user' \
                       AND (m.sent_at, m.id) > (a.sent_at, a.id) \
                       AND m.user_message_id IN \
                           (SELECT id FROM w WHERE role = 'user' AND id <> $2)) \
             SELECT t.*, \
                    (SELECT string_agg(bm.content, E'\\n' ORDER BY b.created_at, b.id) \
                       FROM engine.chat_turn_queue d \
                       JOIN engine.chat_turn_queue b ON b.merged_into = d.id \
                       JOIN engine.chat_messages bm ON bm.id = b.user_message_id \
                      WHERE d.user_message_id = t.id) AS burst \
               FROM t \
               LEFT JOIN w u ON u.id = t.user_message_id AND u.role = 'user' \
              ORDER BY (t.id = $2), \
                       COALESCE(u.sent_at, t.sent_at), COALESCE(u.id, t.id), \
                       (u.id IS NOT NULL), t.sent_at, t.id",
        )
        .bind(session_id)
        .bind(anchor_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        let over = rows.len().saturating_sub(limit.max(0) as usize);
        Ok(rows
            .into_iter()
            .skip(over)
            .map(|r| {
                let mut message = r.message;
                if let Some(earlier) = r.burst {
                    message.content = format!("{earlier}\n{}", message.content);
                }
                message
            })
            .collect())
    }

    /// The newest `limit` rows stamped at or before `at`, chronological: what
    /// the session held at that instant. Ties on `sent_at` break by `id`.
    pub async fn history_through(
        &self,
        session_id: Uuid,
        at: DateTime<Utc>,
        limit: i64,
    ) -> Result<Vec<ChatMessage>, sqlx::Error> {
        let mut rows = sqlx::query_as::<_, ChatMessage>(
            "SELECT * FROM engine.chat_messages \
             WHERE session_id = $1 AND sent_at <= $2 \
             ORDER BY sent_at DESC, id DESC \
             LIMIT $3",
        )
        .bind(session_id)
        .bind(at)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    /// A group turn's transcript for one speaker, chronological: the newest
    /// `limit` rows at or before the turn's user row, then the assistant rows
    /// earlier speakers of THIS turn already persisted. A newer user row that
    /// arrived mid-turn, and anything answering it, is not included — the
    /// window ends at this turn.
    pub async fn group_history_for_turn(
        &self,
        group_session_id: Uuid,
        anchor_id: Uuid,
        limit: i64,
    ) -> Result<Vec<ChatMessage>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessage>(
            "WITH a AS (SELECT sent_at, id FROM engine.chat_messages \
                        WHERE id = $2 AND session_id = $1) \
             SELECT * FROM ( \
               (SELECT m.* FROM engine.chat_messages m, a \
                WHERE m.session_id = $1 AND (m.sent_at, m.id) <= (a.sent_at, a.id) \
                ORDER BY m.sent_at DESC, m.id DESC \
                LIMIT $3) \
               UNION ALL \
               (SELECT m.* FROM engine.chat_messages m, a \
                WHERE m.session_id = $1 AND m.user_message_id = $2 AND m.role = 'assistant' \
                  AND (m.sent_at, m.id) > (a.sent_at, a.id)) \
             ) t \
             ORDER BY t.sent_at, t.id",
        )
        .bind(group_session_id)
        .bind(anchor_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The stretch before the user message `before`: the turns whose user row
    /// was sent strictly after `since` (`None` = from the session's start) and
    /// strictly before it, each with its answers, and her unprompted messages
    /// of that range. Refused actions and accepted date invitations are left
    /// out with their answers, `product_qa` and voice rows on either side.
    /// The rows merged into the turn of `before` are left out too: they are
    /// lines of that turn, not turns before it. Returns the newest `limit`
    /// rows, chronological by turn, and how many older ones were cut.
    pub async fn window_rows(
        &self,
        session_id: Uuid,
        since: Option<DateTime<Utc>>,
        before: Uuid,
        limit: i64,
    ) -> Result<(Vec<ChatMessage>, i64), sqlx::Error> {
        #[derive(sqlx::FromRow)]
        struct Row {
            #[sqlx(flatten)]
            message: ChatMessage,
            total: i64,
        }
        // The bound on `m` drops nothing the turn's own filter keeps: an answer
        // is never sent before its user row.
        let rows = sqlx::query_as::<_, Row>(
            "WITH b AS (SELECT sent_at FROM engine.chat_messages \
                         WHERE id = $3 AND session_id = $1), \
                  turns AS ( \
                    SELECT u.id, u.sent_at FROM engine.chat_messages u, b \
                     WHERE u.session_id = $1 AND u.role = 'user' AND u.channel IS NULL \
                       AND ($2::timestamptz IS NULL OR u.sent_at > $2) \
                       AND u.sent_at < b.sent_at \
                       AND (u.metadata->'action'->>'response') IS DISTINCT FROM 'refuse' \
                       AND NOT COALESCE(u.metadata->'action'->>'type' = 'date' \
                                    AND u.metadata->'action'->>'response' = 'accept', false) \
                       AND NOT EXISTS ( \
                         SELECT 1 FROM engine.chat_turn_queue q \
                           JOIN engine.chat_turn_queue d ON d.id = q.merged_into \
                          WHERE q.user_message_id = u.id AND d.user_message_id = $3) \
                  ) \
             SELECT m.*, count(*) OVER () AS total \
               FROM engine.chat_messages m \
               CROSS JOIN b \
               LEFT JOIN turns t \
                 ON t.id = CASE m.role WHEN 'user' THEN m.id \
                                       WHEN 'assistant' THEN m.user_message_id END \
              WHERE m.session_id = $1 AND m.channel IS NULL \
                AND ($2::timestamptz IS NULL OR m.sent_at > $2) \
                AND (t.id IS NOT NULL \
                     OR (m.role = 'assistant' AND m.user_message_id IS NULL \
                         AND ($2::timestamptz IS NULL OR m.sent_at > $2) \
                         AND m.sent_at < b.sent_at)) \
              ORDER BY COALESCE(t.sent_at, m.sent_at) DESC, (m.role = 'user'), \
                       m.sent_at DESC, m.id DESC \
              LIMIT $4",
        )
        .bind(session_id)
        .bind(since)
        .bind(before)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        let cut = rows.first().map_or(0, |r| r.total - rows.len() as i64);
        Ok((rows.into_iter().rev().map(|r| r.message).collect(), cut))
    }

    /// Full row for message `id` within `session_id`; `None` if the id is not
    /// in this session (or does not exist). Used to resolve a caller's
    /// `reply_to_message_id` into the quote the prompt renders.
    pub async fn message_by_id_in_session(
        &self,
        session_id: Uuid,
        id: Uuid,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessage>(
            "SELECT * FROM engine.chat_messages WHERE id = $1 AND session_id = $2",
        )
        .bind(id)
        .bind(session_id)
        .fetch_optional(self.pool)
        .await
    }

    /// Set the user's reaction on an assistant row (spec 2026-10-05-message-
    /// reactions-design.md §5.1). Re-sending the current emoji keeps its
    /// `reacted_at`, so it is not surfaced to the persona again; a different
    /// emoji restamps it. `None` when the row is not an assistant row.
    pub async fn set_reaction(
        &self,
        message_id: Uuid,
        emoji: &str,
    ) -> Result<Option<(String, DateTime<Utc>)>, sqlx::Error> {
        sqlx::query_as(
            "UPDATE engine.chat_messages \
             SET reaction = $2, \
                 reacted_at = CASE WHEN reaction IS NOT DISTINCT FROM $2 \
                                   THEN reacted_at ELSE now() END \
             WHERE id = $1 AND role = 'assistant' \
             RETURNING reaction, reacted_at",
        )
        .bind(message_id)
        .bind(emoji)
        .fetch_optional(self.pool)
        .await
    }

    /// Set her reaction on a user row that has none (spec 2026-12-05-chat-
    /// reaction-design.md §7), checked and written in one transaction that
    /// holds the session row (see `session_archive::lock_live_session`).
    /// `false` = nothing was written: the session is archived, its owner
    /// erased, or it is unknown; or the row is not a user row of that
    /// session, or already carries a reaction. `reacted_at` is the time of
    /// the write, not of the transaction's start: a wait on the lock must not
    /// date the reaction before a message the user sent meanwhile, whose turn
    /// could not see it and whose successors' windows would start after it.
    pub async fn set_character_reaction_if_live(
        &self,
        session_id: Uuid,
        message_id: Uuid,
        emoji: &str,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if !crate::session_archive::lock_live_session(&mut tx, session_id).await? {
            return Ok(false);
        }
        let written = sqlx::query(
            "UPDATE engine.chat_messages SET reaction = $3, reacted_at = clock_timestamp() \
             WHERE id = $2 AND session_id = $1 AND role = 'user' AND reaction IS NULL",
        )
        .bind(session_id)
        .bind(message_id)
        .bind(emoji)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(written > 0)
    }

    /// Clear the reaction on an assistant row. Idempotent.
    pub async fn clear_reaction(&self, message_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages SET reaction = NULL, reacted_at = NULL \
             WHERE id = $1 AND role = 'assistant'",
        )
        .bind(message_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Reactions set in `session_id`, the user's and hers, after the newest user row sent
    /// strictly before `user_message_id`'s row, and at or before that row's
    /// `sent_at` — the ones this turn has not seen and no later turn should
    /// (spec §6.1). Session-wide, not bounded by the history window. With no
    /// previous user row the session's start is the lower bound; a
    /// `user_message_id` outside the session yields nothing. Oldest first;
    /// `product_qa` rows never count.
    pub async fn reactions_since_previous_user_row(
        &self,
        session_id: Uuid,
        user_message_id: Uuid,
    ) -> Result<Vec<ReactedMessage>, sqlx::Error> {
        sqlx::query_as::<_, ReactedMessage>(
            "WITH cur AS ( \
                 SELECT sent_at FROM engine.chat_messages WHERE id = $2 AND session_id = $1 \
             ) \
             SELECT m.role, \
                    CASE WHEN m.role = 'user' \
                         THEN COALESCE(NULLIF(btrim(m.pre_filter_content), ''), m.content) \
                         ELSE m.content END AS content, \
                    COALESCE(m.metadata ? 'image', false) AS is_image, \
                    COALESCE(m.metadata ? 'action', false) AS is_action, \
                    COALESCE(m.metadata ? 'image_url', false) AS has_image_url, \
                    m.reaction \
             FROM engine.chat_messages m, cur \
             WHERE m.session_id = $1 \
               AND m.reaction IS NOT NULL \
               AND m.channel IS DISTINCT FROM 'product_qa' \
               AND m.reacted_at <= cur.sent_at \
               AND m.reacted_at > COALESCE( \
                     (SELECT p.sent_at FROM engine.chat_messages p \
                       WHERE p.session_id = $1 AND p.role = 'user' \
                         AND p.sent_at < cur.sent_at \
                       ORDER BY p.sent_at DESC LIMIT 1), \
                     '-infinity'::timestamptz) \
             ORDER BY m.reacted_at",
        )
        .bind(session_id)
        .bind(user_message_id)
        .fetch_all(self.pool)
        .await
    }

    /// `metadata` of the newest `limit` text-channel user rows of the session
    /// and of its dates' sub-sessions (a date's turns count where the parent's
    /// do), newest first: the turns a given item's lingering effect counts
    /// (spec 2026-10-12-given-item-lingering-effects-design.md §3, §5). `before`
    /// keeps only rows strictly before that row, in `history_up_to`'s
    /// `(sent_at, id)` order; the anchor may sit in any of those sessions, and
    /// one outside them yields nothing. `None` reads the newest rows.
    pub async fn user_action_metadata(
        &self,
        session_id: Uuid,
        before: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Option<serde_json::Value>>, sqlx::Error> {
        sqlx::query_scalar::<_, Option<serde_json::Value>>(&format!(
            "SELECT x.metadata FROM {WITH_SUB_SESSIONS} s(id) \
             CROSS JOIN LATERAL ( \
                 SELECT m.metadata, m.sent_at, m.id FROM engine.chat_messages m \
                  WHERE m.session_id = s.id AND m.role = 'user' AND m.channel IS NULL \
                    AND ($2::uuid IS NULL OR (m.sent_at, m.id) < \
                         (SELECT a.sent_at, a.id FROM engine.chat_messages a \
                           WHERE a.id = $2 AND a.session_id IN {WITH_SUB_SESSIONS})) \
                  ORDER BY m.sent_at DESC, m.id DESC \
                  LIMIT $3) x \
             ORDER BY x.sent_at DESC, x.id DESC \
             LIMIT $3"
        ))
        .bind(session_id)
        .bind(before)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// Store the turn's snapshot of her state on its user row as
    /// `metadata.needs`, keeping every other key (spec
    /// 2026-12-20-need-system-2-0-design.md §8.1). `snapshot` is
    /// `needs::snapshot_json`'s.
    pub async fn set_needs(
        &self,
        user_message_id: Uuid,
        snapshot: &serde_json::Value,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages \
                SET metadata = jsonb_set(COALESCE(metadata, '{}'::jsonb), '{needs}', $2) \
              WHERE id = $1 AND role = 'user'",
        )
        .bind(user_message_id)
        .bind(snapshot)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Apply `label` to the state stored on the user row `user_message_id`,
    /// as of that row's `sent_at`, keeping its marks. Writes only while no
    /// later user row of the session exists, over the `metadata.needs` it
    /// read. `false` when nothing was written: such a row exists, the state
    /// already holds a label made at `sent_at`, the value changed under two
    /// attempts, or the row is unknown, not a user's or holds no state.
    pub async fn label_needs(
        &self,
        user_message_id: Uuid,
        label: eros_engine_core::drives::Label,
    ) -> Result<bool, sqlx::Error> {
        use eros_engine_core::needs::{snapshot_json, stored, Stored};

        // A second attempt reads the row again: its value may have changed.
        for _ in 0..2 {
            // The text is what the write compares: a `Value` read back does
            // not always serialize to the number stored.
            type Row = (Option<serde_json::Value>, Option<String>, DateTime<Utc>);
            let row: Option<Row> = sqlx::query_as(
                "SELECT metadata -> 'needs', (metadata -> 'needs')::text, sent_at \
                   FROM engine.chat_messages WHERE id = $1 AND role = 'user'",
            )
            .bind(user_message_id)
            .fetch_optional(self.pool)
            .await?;
            let Some((Some(needs), Some(read), sent_at)) = row else {
                return Ok(false);
            };
            let Some(Stored::State(state, marks)) = stored(&needs) else {
                return Ok(false);
            };
            if state.labels.iter().any(|l| l.at == sent_at) {
                return Ok(false);
            }
            let labelled = eros_engine_core::drives::apply_label(&state, label, sent_at);
            // No transaction around the read: a message stored in between has
            // already read the state, and later turns read the newest row's.
            let done = sqlx::query(LABEL_NEEDS_UPDATE)
                .bind(user_message_id)
                .bind(snapshot_json(&labelled, &marks))
                .bind(read)
                .execute(self.pool)
                .await?;
            if done.rows_affected() > 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The newest snapshot of `instance_id`, across its sessions: strictly
    /// before `before`'s `(sent_at, id)` when given, else the newest at all.
    /// A row written by a later version (its `v` is not this version's) is
    /// passed over, so that her state is not reset after a rollback. A
    /// stored value of this version that reads as neither a state nor an
    /// older rating (`needs::stored`) reads as none.
    /// One partial-index probe per session (spec §5.3), then the newest of
    /// those per-session heads.
    pub async fn latest_needs(
        &self,
        instance_id: Uuid,
        before: Option<Uuid>,
    ) -> Result<Option<NeedsRating>, sqlx::Error> {
        self.latest_needs_bounded(instance_id, before, "<").await
    }

    /// [`Self::latest_needs`] at or before `through`'s `(sent_at, id)`: the
    /// row's own snapshot when it carries one. `through` bounds the read and
    /// is no moment to fold to, so `anchor_at` is `None`. `None` for an
    /// unknown row.
    pub async fn latest_needs_through(
        &self,
        instance_id: Uuid,
        through: Uuid,
    ) -> Result<Option<NeedsRating>, sqlx::Error> {
        Ok(self
            .latest_needs_bounded(instance_id, Some(through), "<=")
            .await?
            .map(|r| NeedsRating {
                anchor_at: None,
                ..r
            }))
    }

    /// The query of [`Self::latest_needs`], `bound` comparing each row's
    /// `(sent_at, id)` with `bounding`'s.
    async fn latest_needs_bounded(
        &self,
        instance_id: Uuid,
        bounding: Option<Uuid>,
        bound: &'static str,
    ) -> Result<Option<NeedsRating>, sqlx::Error> {
        let sql = format!(
            "SELECT m.needs, m.sent_at, \
                    (SELECT a.sent_at FROM engine.chat_messages a WHERE a.id = $2) \
               FROM engine.chat_sessions s \
               CROSS JOIN LATERAL ( \
                   SELECT c.metadata -> 'needs' AS needs, c.sent_at, c.id \
                     FROM engine.chat_messages c \
                    WHERE c.session_id = s.id AND c.role = 'user' AND c.metadata ? 'needs' \
                      AND COALESCE(c.metadata -> 'needs' ->> 'v', '2') = '2' \
                      AND ($2::uuid IS NULL OR (c.sent_at, c.id) {bound} \
                           (SELECT a.sent_at, a.id FROM engine.chat_messages a WHERE a.id = $2)) \
                    ORDER BY c.sent_at DESC, c.id DESC \
                    LIMIT 1 \
               ) m \
              WHERE s.instance_id = $1 \
              ORDER BY m.sent_at DESC, m.id DESC \
              LIMIT 1"
        );
        let row: Option<(serde_json::Value, DateTime<Utc>, Option<DateTime<Utc>>)> =
            sqlx::query_as(&sql)
                .bind(instance_id)
                .bind(bounding)
                .fetch_optional(self.pool)
                .await?;
        Ok(row.and_then(|(v, rated_at, anchor_at)| {
            eros_engine_core::needs::stored(&v).map(|stored| NeedsRating {
                stored,
                rated_at,
                anchor_at,
            })
        }))
    }

    /// The timing of the turn whose user row is `user_message_id`; `None`
    /// for an unknown row. Rows of one instant are ordered by `(sent_at,
    /// id)`, as `latest_needs` orders them, so a turn driven again reads the
    /// same.
    pub async fn turn_timing(
        &self,
        user_message_id: Uuid,
    ) -> Result<Option<TurnTiming>, sqlx::Error> {
        let row: Option<(DateTime<Utc>, Option<DateTime<Utc>>, i64)> = sqlx::query_as(
            "SELECT m.sent_at, \
                    (SELECT a.sent_at FROM engine.chat_messages a \
                      WHERE a.session_id = m.session_id AND a.role = 'assistant' \
                        AND a.sent_at >= m.sent_at - interval '1 minute' \
                        AND (a.sent_at, a.id) < (m.sent_at, m.id) \
                      ORDER BY a.sent_at DESC, a.id DESC LIMIT 1), \
                    (SELECT count(*) FROM engine.chat_messages u \
                      WHERE u.session_id = m.session_id AND u.role = 'user' \
                        AND u.sent_at > m.sent_at - interval '10 minutes' \
                        AND (u.sent_at, u.id) <= (m.sent_at, m.id)) \
               FROM engine.chat_messages m \
              WHERE m.id = $1 AND m.role = 'user'",
        )
        .bind(user_message_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.map(
            |(sent_at, previous_reply_at, recent_user_messages)| TurnTiming {
                sent_at,
                previous_reply_at,
                recent_user_messages,
            },
        ))
    }

    /// When the user's messages to this row's persona before it were sent,
    /// in any session of hers, from `since` on, newest first: what tells
    /// whether the turn woke her or carries on a run of messages (spec
    /// 2026-12-20-need-system-2-0-design.md §11.3). "Before" is
    /// `(sent_at, id)` order, as in [`Self::turn_timing`]. Empty for an id
    /// that is not a user row.
    pub async fn user_message_times(
        &self,
        user_message_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<Vec<DateTime<Utc>>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT u.sent_at \
               FROM engine.chat_messages m \
               JOIN engine.chat_sessions own ON own.id = m.session_id \
               JOIN engine.chat_sessions s ON s.instance_id = own.instance_id \
               JOIN engine.chat_messages u \
                 ON u.session_id = s.id AND u.role = 'user' \
                AND u.sent_at >= $2 \
                AND (u.sent_at, u.id) < (m.sent_at, m.id) \
              WHERE m.id = $1 AND m.role = 'user' \
              ORDER BY u.sent_at DESC, u.id DESC",
        )
        .bind(user_message_id)
        .bind(since)
        .fetch_all(self.pool)
        .await
    }

    /// [`Self::user_message_times`] with each row's id: the user's messages to
    /// this row's persona before it, in any session of hers, from `since` on,
    /// newest first.
    pub async fn user_messages_before(
        &self,
        user_message_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<Vec<(Uuid, DateTime<Utc>)>, sqlx::Error> {
        sqlx::query_as(
            "SELECT u.id, u.sent_at \
               FROM engine.chat_messages m \
               JOIN engine.chat_sessions own ON own.id = m.session_id \
               JOIN engine.chat_sessions s ON s.instance_id = own.instance_id \
               JOIN engine.chat_messages u \
                 ON u.session_id = s.id AND u.role = 'user' \
                AND u.sent_at >= $2 \
                AND (u.sent_at, u.id) < (m.sent_at, m.id) \
              WHERE m.id = $1 AND m.role = 'user' \
              ORDER BY u.sent_at DESC, u.id DESC",
        )
        .bind(user_message_id)
        .bind(since)
        .fetch_all(self.pool)
        .await
    }

    /// How many messages the user and the instance's persona have sent each
    /// other, over her 1:1 text sessions with the user (spec
    /// 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-design.md
    /// §5.3). The rows of the user's that one turn answered count as one
    /// message, and so do the rows she answered it with; product-help rows do
    /// not count.
    pub async fn messages_with_user(
        &self,
        instance_id: Uuid,
        user_id: Uuid,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT count(DISTINCT (m.role, COALESCE(d.user_message_id, m.user_message_id, m.id))) \
               FROM engine.chat_sessions s \
               JOIN engine.chat_messages m ON m.session_id = s.id \
               LEFT JOIN engine.chat_turn_queue q ON q.user_message_id = m.id \
               LEFT JOIN engine.chat_turn_queue d ON d.id = q.merged_into \
              WHERE s.instance_id = $1 AND s.user_id = $2 AND s.channel = 'text' \
                AND m.role IN ('user', 'assistant') AND m.channel IS NULL",
        )
        .bind(instance_id)
        .bind(user_id)
        .fetch_one(self.pool)
        .await
    }

    /// When the newest user message to the instance's persona was sent, in
    /// any session of hers.
    pub async fn last_user_message_at(
        &self,
        instance_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT max(m.sent_at) \
               FROM engine.chat_sessions s \
               CROSS JOIN LATERAL ( \
                     SELECT c.sent_at FROM engine.chat_messages c \
                      WHERE c.session_id = s.id AND c.role = 'user' \
                      ORDER BY c.sent_at DESC LIMIT 1) m \
              WHERE s.instance_id = $1",
        )
        .bind(instance_id)
        .fetch_one(self.pool)
        .await
    }

    /// Projection-narrowed read used by BFF endpoints (and any caller that
    /// doesn't need `extracted_facts` / idempotency / SSE metadata). Same
    /// DESC+reverse trick as `history()` so the result is chronological.
    /// Uses the existing `(session_id, sent_at DESC)` index — no migration.
    /// `sent_at` ties break by `id`, the order `history_slim_before` pages in.
    pub async fn history_slim(
        &self,
        session_id: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ChatMessageSlim>, sqlx::Error> {
        let mut rows = sqlx::query_as::<_, ChatMessageSlim>(&format!(
            "SELECT {SLIM_COLUMNS} \
             FROM engine.chat_messages \
             WHERE session_id = $1 \
             ORDER BY sent_at DESC, id DESC \
             LIMIT $2 OFFSET $3"
        ))
        .bind(session_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    /// `history_slim`'s keyset page: the newest `limit` rows strictly older
    /// than `before` by `(sent_at, id)`, chronological. `None` when `before`
    /// is not a row of this session.
    pub async fn history_slim_before(
        &self,
        session_id: Uuid,
        before: Uuid,
        limit: i64,
    ) -> Result<Option<Vec<ChatMessageSlim>>, sqlx::Error> {
        let Some(anchor) = self.slim_row_in_session(session_id, before).await? else {
            return Ok(None);
        };
        Ok(Some(
            self.slim_older_than(session_id, &anchor, limit).await?,
        ))
    }

    /// `history_slim_before`'s mirror: the oldest `limit` rows strictly newer
    /// than `after`, chronological. `None` when `after` is not a row of this
    /// session.
    pub async fn history_slim_after(
        &self,
        session_id: Uuid,
        after: Uuid,
        limit: i64,
    ) -> Result<Option<Vec<ChatMessageSlim>>, sqlx::Error> {
        let Some(anchor) = self.slim_row_in_session(session_id, after).await? else {
            return Ok(None);
        };
        Ok(Some(
            self.slim_newer_than(session_id, &anchor, limit).await?,
        ))
    }

    /// A `limit`-row window (`limit >= 1`) on `around`, chronological: up to
    /// `(limit - 1) / 2` rows older than it, the row itself, up to the rest
    /// newer. A short side is not made up from the other. `None` when `around`
    /// is not a row of this session.
    pub async fn history_slim_around(
        &self,
        session_id: Uuid,
        around: Uuid,
        limit: i64,
    ) -> Result<Option<Vec<ChatMessageSlim>>, sqlx::Error> {
        let Some(anchor) = self.slim_row_in_session(session_id, around).await? else {
            return Ok(None);
        };
        let older = (limit - 1) / 2;
        let mut rows = self.slim_older_than(session_id, &anchor, older).await?;
        let newer = self
            .slim_newer_than(session_id, &anchor, limit - 1 - older)
            .await?;
        rows.push(anchor);
        rows.extend(newer);
        Ok(Some(rows))
    }

    async fn slim_row_in_session(
        &self,
        session_id: Uuid,
        id: Uuid,
    ) -> Result<Option<ChatMessageSlim>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessageSlim>(&format!(
            "SELECT {SLIM_COLUMNS} FROM engine.chat_messages WHERE id = $1 AND session_id = $2"
        ))
        .bind(id)
        .bind(session_id)
        .fetch_optional(self.pool)
        .await
    }

    /// Up to `limit` rows strictly older than `anchor` by `(sent_at, id)`,
    /// chronological. The redundant `sent_at <=` bound starts the
    /// `(session_id, sent_at DESC)` index scan at the anchor.
    async fn slim_older_than(
        &self,
        session_id: Uuid,
        anchor: &ChatMessageSlim,
        limit: i64,
    ) -> Result<Vec<ChatMessageSlim>, sqlx::Error> {
        let mut rows = sqlx::query_as::<_, ChatMessageSlim>(&format!(
            "SELECT {SLIM_COLUMNS} \
             FROM engine.chat_messages \
             WHERE session_id = $1 \
               AND sent_at <= $2 \
               AND (sent_at, id) < ($2, $3) \
             ORDER BY sent_at DESC, id DESC \
             LIMIT $4"
        ))
        .bind(session_id)
        .bind(anchor.sent_at)
        .bind(anchor.id)
        .bind(limit)
        .fetch_all(self.pool)
        .await?;
        rows.reverse();
        Ok(rows)
    }

    /// Up to `limit` rows strictly newer than `anchor` by `(sent_at, id)`,
    /// chronological. `sent_at >=` bounds the index scan as above.
    async fn slim_newer_than(
        &self,
        session_id: Uuid,
        anchor: &ChatMessageSlim,
        limit: i64,
    ) -> Result<Vec<ChatMessageSlim>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessageSlim>(&format!(
            "SELECT {SLIM_COLUMNS} \
             FROM engine.chat_messages \
             WHERE session_id = $1 \
               AND sent_at >= $2 \
               AND (sent_at, id) > ($2, $3) \
             ORDER BY sent_at, id \
             LIMIT $4"
        ))
        .bind(session_id)
        .bind(anchor.sent_at)
        .bind(anchor.id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// A user's 1:1 sessions (text and voice), most-recently-active first. Groups are listed by GroupRepo;
    /// a date's sub-session (`activity`) is reached through its parent and never listed.
    pub async fn list_sessions(&self, user_id: Uuid) -> Result<Vec<ChatSession>, sqlx::Error> {
        sqlx::query_as::<_, ChatSession>(
            "SELECT * FROM engine.chat_sessions \
             WHERE user_id = $1 AND NOT archived AND channel NOT IN ('group', 'activity') \
             ORDER BY last_active_at DESC",
        )
        .bind(user_id)
        .fetch_all(self.pool)
        .await
    }

    /// One page of the user's messages that match `search`, newest first by
    /// `(sent_at, id)`. Archived sessions and `system_error` rows are left out
    /// (spec 2026-12-27-message-search-design.md §4).
    pub async fn search_messages(
        &self,
        user_id: Uuid,
        search: MessageSearch<'_>,
        limit: i64,
    ) -> Result<Vec<MessageHit>, sqlx::Error> {
        let patterns: Vec<String> = search.words.iter().map(|w| contains_pattern(w)).collect();
        let (at, id) = search.before.unzip();
        sqlx::query_as::<_, MessageHit>(
            "SELECT m.id, m.session_id, s.channel, \
                    COALESCE(s.instance_id, sp.instance_id) AS instance_id, \
                    m.speaker_session_id, m.role, m.content, m.sent_at \
             FROM engine.chat_sessions s \
             JOIN engine.chat_messages m ON m.session_id = s.id \
             LEFT JOIN engine.chat_sessions sp ON sp.id = m.speaker_session_id \
             WHERE s.user_id = $1 AND NOT s.archived \
               AND m.role IN ('user', 'assistant') \
               AND m.content ILIKE ALL($2) \
               AND ($3::uuid IS NULL OR s.id = $3) \
               AND ($4::text[] IS NULL OR s.channel = ANY($4)) \
               AND ($5::timestamptz IS NULL OR (m.sent_at, m.id) < ($5, $6)) \
             ORDER BY m.sent_at DESC, m.id DESC \
             LIMIT $7",
        )
        .bind(user_id)
        .bind(patterns)
        .bind(search.session_id)
        .bind(search.channels)
        .bind(at)
        .bind(id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }
}

/// What [`ChatRepo::search_messages`] looks for.
#[derive(Debug, Clone, Copy, Default)]
pub struct MessageSearch<'a> {
    /// A message matches when it contains all of them, ignoring case.
    pub words: &'a [String],
    pub session_id: Option<Uuid>,
    /// `chat_sessions.channel` values; `None` is every channel.
    pub channels: Option<&'a [String]>,
    /// The `(sent_at, id)` of the previous page's last hit.
    pub before: Option<(DateTime<Utc>, Uuid)>,
}

/// One message a search found.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct MessageHit {
    pub id: Uuid,
    pub session_id: Uuid,
    /// The session's channel.
    pub channel: String,
    /// The session's persona; in a group, the one who spoke, and `None` on
    /// the user's own message.
    pub instance_id: Option<Uuid>,
    pub speaker_session_id: Option<Uuid>,
    pub role: String,
    pub content: String,
    pub sent_at: DateTime<Utc>,
}

/// The `LIKE` pattern for "contains `word`", its wildcards taken literally.
fn contains_pattern(word: &str) -> String {
    let escaped = word
        .replace('\\', r"\\")
        .replace('%', r"\%")
        .replace('_', r"\_");
    format!("%{escaped}%")
}

/// Audit metadata for a filtered-success assistant row. Threaded through
/// `AssistantInsert::filter_audit` and bound into the five `chat_messages`
/// audit columns. `None` ⇒ all five columns are NULL. See
/// docs/superpowers/specs/2026-05-26-tip-role-and-filter-audit-design.md §4.
#[derive(Debug, Clone)]
pub struct FilterAudit {
    pub pre_filter_content: String,
    pub filter_model: String,
    pub filter_triggers: serde_json::Value,
    pub f_client_msg_id: String,
    pub f_generation_id: Option<String>,
}

/// One assistant row to insert in a burst.
#[derive(Debug, Clone)]
pub struct AssistantInsert {
    pub id: Uuid,
    pub content: String,
    pub assistant_action_type: String, // "reply"
    pub continues_from_message_id: Option<Uuid>,
    pub truncated: bool,
    /// `record_generation`'s return value — never `resp.generation_id`. The
    /// model and usage for this reply's generation live in
    /// `engine.llm_generations`, reached by joining on this column (spec §7.4).
    pub generation_id: Option<String>,
    pub filter_audit: Option<FilterAudit>,
    /// Open marker bag for assistant rows. Today carries `{"prompt_traits": [...]}`
    /// — the kept (post-tier-gated) prompt-trait tags injected this turn,
    /// mirroring the final frame's `prompt_injected`. Always written when
    /// trait info is known (potentially `{"prompt_traits": []}`). NULL on
    /// legacy rows from before this column existed.
    pub metadata: Option<serde_json::Value>,
    /// Provider-layer failures for the chains that produced this row, as a JSON
    /// array. `None` when nothing failed; an empty array is never written.
    pub llm_attempts: Option<serde_json::Value>,
    /// Gateway-layer failures for the same chains.
    pub gateway_errors: Option<serde_json::Value>,
    /// The member session speaking this line in a group; `None` for 1:1.
    pub speaker_session_id: Option<Uuid>,
}

/// One persona-initiated assistant row: `assistant_action_type = 'proactive'`,
/// `user_message_id` NULL. A holiday greeting's `metadata` carries
/// `local_date`, an opener's carries `open_key`: each insert's partial unique
/// index keys on its own (migrations 0063, 0064).
#[derive(Debug, Clone)]
pub struct ProactiveInsert {
    pub id: Uuid,
    pub content: String,
    /// `record_generation`'s return value, as on `AssistantInsert`.
    pub generation_id: Option<String>,
    pub metadata: serde_json::Value,
    pub llm_attempts: Option<serde_json::Value>,
    pub gateway_errors: Option<serde_json::Value>,
}

/// Outcome of `upsert_user_message_idempotent`. The application uses this
/// to decide between normal processing, replay, and 409.
#[derive(Debug)]
pub enum UpsertUserOutcome {
    /// First time seeing `(session_id, client_msg_id)`.
    Inserted { message_id: Uuid },
    /// Original request completed. Caller should synthesise SSE frames from
    /// the persisted rows (assistant_chain may be empty for a ghost outcome).
    Replay {
        user_message_id: Uuid,
        ghost: bool,
        assistant_chain: Vec<ReplayMessage>,
    },
    /// Same key seen, but no assistant row and no ghost flag — the original
    /// request is still in flight. Caller should return HTTP 409.
    DuplicateInProgress { user_message_id: Uuid },
}

/// Outcome of `insert_voice_user_message`. The route uses this to distinguish
/// a fresh user turn (proceed to generation) from a replayed `client_msg_id`
/// (return 409, never regenerate a second assistant reply).
#[derive(Debug, Clone, Copy)]
pub enum VoiceUserInsert {
    Inserted(Uuid),
    Duplicate(Uuid),
}

/// Shared body of the proactive inserts, inside the caller's transaction.
/// `conflict_key` names the partial unique index this row is deduplicated on;
/// one `ON CONFLICT` takes one arbiter. Bumps `last_active_at` only when a row
/// landed.
async fn insert_proactive_row_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: Uuid,
    since: DateTime<Utc>,
    row: &ProactiveInsert,
    conflict_key: &str,
) -> Result<Option<ChatMessage>, sqlx::Error> {
    let sql = format!(
        "INSERT INTO engine.chat_messages \
           (id, session_id, role, content, generation_id, assistant_action_type, \
            metadata, llm_attempts, gateway_errors) \
         SELECT $1, $2, 'assistant', $3, $4, 'proactive', $5, $6, $7 \
         WHERE NOT EXISTS ( \
             SELECT 1 FROM engine.chat_messages \
             WHERE session_id = $2 AND sent_at >= $8 \
               AND (assistant_action_type IS DISTINCT FROM 'proactive' \
                    OR COALESCE(metadata->>'proactive', '') NOT IN ('holiday', 'birthday')) \
         ) \
         ON CONFLICT {conflict_key} \
           WHERE assistant_action_type = 'proactive' DO NOTHING \
         RETURNING *"
    );
    let inserted = sqlx::query_as::<_, ChatMessage>(&sql)
        .bind(row.id)
        .bind(session_id)
        .bind(&row.content)
        .bind(&row.generation_id)
        .bind(&row.metadata)
        .bind(&row.llm_attempts)
        .bind(&row.gateway_errors)
        .bind(since)
        .fetch_optional(&mut **tx)
        .await?;
    if inserted.is_some() {
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(inserted)
}

/// Core of `upsert_user_message_idempotent`, callable inside a caller-owned
/// transaction so the async enqueue path can add a queue row atomically.
/// Does NOT begin or commit — the caller owns the transaction boundary.
/// One assistant row, inside the caller's transaction. The single INSERT both
/// `insert_assistant_batch` and `insert_instruction_turn` go through.
async fn insert_assistant_row_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: Uuid,
    user_message_id: Uuid,
    row: &AssistantInsert,
) -> Result<(), sqlx::Error> {
    let (pre_filter, filter_model, filter_triggers, f_client_msg_id, f_generation_id) =
        match &row.filter_audit {
            Some(a) => (
                Some(a.pre_filter_content.as_str()),
                Some(a.filter_model.as_str()),
                // JSON null and SQL NULL are equivalent "no predicate data"
                // for this audit column; normalize JSON null to SQL NULL so
                // `filter_triggers IS NULL` is a clean "no predicates fired"
                // probe. (Binding Value::Null would otherwise write JSONB 'null'.)
                (!a.filter_triggers.is_null()).then_some(&a.filter_triggers),
                Some(a.f_client_msg_id.as_str()),
                a.f_generation_id.as_deref(),
            ),
            None => (None, None, None, None, None),
        };
    sqlx::query(
        "INSERT INTO engine.chat_messages \
           (id, session_id, role, content, user_message_id, \
            continues_from_message_id, truncated, generation_id, \
            assistant_action_type, \
            pre_filter_content, filter_model, filter_triggers, \
            f_client_msg_id, f_generation_id, metadata, \
            llm_attempts, gateway_errors, speaker_session_id) \
         VALUES ($1, $2, 'assistant', $3, $4, $5, $6, $7, $8, \
                 $9, $10, $11, $12, $13, $14, $15, $16, $17)",
    )
    .bind(row.id)
    .bind(session_id)
    .bind(&row.content)
    .bind(user_message_id)
    .bind(row.continues_from_message_id)
    .bind(row.truncated)
    .bind(&row.generation_id)
    .bind(&row.assistant_action_type)
    .bind(pre_filter)
    .bind(filter_model)
    .bind(filter_triggers)
    .bind(f_client_msg_id)
    .bind(f_generation_id)
    .bind(&row.metadata)
    .bind(&row.llm_attempts)
    .bind(&row.gateway_errors)
    .bind(row.speaker_session_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The user row stored under `(session_id, client_msg_id)`: what makes a send
/// a retry of an earlier one rather than a new message.
async fn user_row_by_client_msg_id<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    session_id: Uuid,
    client_msg_id: &str,
) -> Result<Option<ChatMessage>, sqlx::Error> {
    sqlx::query_as::<_, ChatMessage>(
        "SELECT * FROM engine.chat_messages \
         WHERE session_id = $1 AND client_msg_id = $2 \
           AND role = 'user' \
         LIMIT 1",
    )
    .bind(session_id)
    .bind(client_msg_id)
    .fetch_optional(ex)
    .await
}

pub(crate) async fn upsert_user_message_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: Uuid,
    content: &str,
    client_msg_id: &str,
    role: &str,
    metadata: Option<&serde_json::Value>,
) -> Result<UpsertUserOutcome, sqlx::Error> {
    let existing = user_row_by_client_msg_id(&mut **tx, session_id, client_msg_id).await?;

    if let Some(row) = existing {
        // A message merged into a later one's turn answers as that turn: the
        // driving message's id and ghost decision. With the driving message
        // deleted the turn is over and has nothing left to replay.
        let merged: Option<(Option<Uuid>, bool)> = sqlx::query_as(
            "SELECT m.id, COALESCE(m.ghost_decision, true) \
             FROM engine.chat_turn_queue q \
             LEFT JOIN engine.chat_turn_queue d ON d.id = q.merged_into \
             LEFT JOIN engine.chat_messages m ON m.id = d.user_message_id \
             WHERE q.user_message_id = $1 AND q.status = 'merged'",
        )
        .bind(row.id)
        .fetch_optional(&mut **tx)
        .await?;
        let (turn_id, ghosted) = match merged {
            Some((driving, ghosted)) => (driving.unwrap_or(row.id), ghosted),
            None => (row.id, row.ghost_decision),
        };
        let assistant_chain: Vec<ReplayMessage> =
            sqlx::query_as::<_, ReplayMessage>(REPLAY_CHAIN_SQL)
                .bind(turn_id)
                .fetch_all(&mut **tx)
                .await?;

        return Ok(if !assistant_chain.is_empty() {
            UpsertUserOutcome::Replay {
                user_message_id: row.id,
                ghost: false,
                assistant_chain,
            }
        } else if ghosted {
            UpsertUserOutcome::Replay {
                user_message_id: row.id,
                ghost: true,
                assistant_chain: vec![],
            }
        } else {
            UpsertUserOutcome::DuplicateInProgress {
                user_message_id: row.id,
            }
        });
    }

    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO engine.chat_messages \
             (session_id, role, content, client_msg_id, metadata) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(session_id)
    .bind(role)
    .bind(content)
    .bind(client_msg_id)
    .bind(metadata)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
        .bind(session_id)
        .execute(&mut **tx)
        .await?;
    Ok(UpsertUserOutcome::Inserted { message_id: id })
}

impl<'a> ChatRepo<'a> {
    /// Whether `session_id` already holds a user row sent under
    /// `client_msg_id`: the test `upsert_user_message_idempotent` and the
    /// enqueues apply, so a send that passes it is answered from what is
    /// stored and writes nothing.
    pub async fn has_user_message(
        &self,
        session_id: Uuid,
        client_msg_id: &str,
    ) -> Result<bool, sqlx::Error> {
        Ok(
            user_row_by_client_msg_id(self.pool, session_id, client_msg_id)
                .await?
                .is_some(),
        )
    }

    /// Insert a user message keyed by `client_msg_id` with permanent
    /// idempotency. The partial unique index on `(session_id, client_msg_id)`
    /// has no time component, so deduplication is permanent: any prior row
    /// with the same key is a replay candidate. A future janitor can GC old
    /// rows, but the application treats any prior `(session_id, client_msg_id)`
    /// row as authoritative. Resolves the outcome under one short-lived
    /// transaction so the dedup decision and write happen against a consistent
    /// snapshot.
    pub async fn upsert_user_message_idempotent(
        &self,
        session_id: Uuid,
        content: &str,
        client_msg_id: &str,
        role: &str,
        metadata: Option<&serde_json::Value>,
    ) -> Result<UpsertUserOutcome, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let outcome =
            upsert_user_message_in_tx(&mut tx, session_id, content, client_msg_id, role, metadata)
                .await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Write the decided response into the row's `metadata.action` (spec
    /// 2026-10-05-chat-user-actions-design.md §3.3), with who decided it as
    /// `decided_by` beside it. A row without `metadata.action` is left alone.
    /// Last write wins: a re-driven turn re-decides.
    ///
    /// On a `gift` the same single statement keeps the persona's items in step
    /// (spec 2026-10-12-persona-items-and-gift-design.md §4.4): accepted, it
    /// adds one item, idempotent on the message; refused, it removes the item
    /// an earlier decision added. A stored gift whose kind or name is
    /// malformed adds nothing and does not fail the write.
    ///
    /// An accepted `give`, `gift`, `tip`, `kiss` or `french_kiss` also leaves a moment in the
    /// relationship journal of `instance_id`, in the same transaction, dated in
    /// `journal_tz` (UTC when absent); a repeat of the same message adds none.
    ///
    /// `place` is the event an accepted together action puts her in (spec
    /// 2026-11-20-together-actions-state-in-picture-and-genome-routes-
    /// design.md §5), written in the same transaction by
    /// [`crate::events::EventRepo::place_together_in_tx`]: once per
    /// `event_key`, and never while a date of the instance is on. A refusal
    /// places nothing. A row of a kind
    /// [`crate::events::points_at_the_user`] names points at `user_message_id`.
    ///
    /// `relationship` is the affinity session and the status ask the action
    /// puts (spec 2026-11-23-affinity-50-design.md §8), with the tuning its
    /// write reads: the answer settles that session's relationship under its
    /// row lock, in the same transaction, and the `relationship` event
    /// records this message. An ask the status is no longer put from, or a
    /// session without an affinity row, writes nothing.
    ///
    /// `fame_accept` is what an accept of this action adds to the user's fame
    /// (spec 2026-12-19-fame-design.md §4); `None` for an action that moves
    /// none. The move is the stored answer's value less the value of the
    /// answer the row held, so the same answer stored again moves nothing, and
    /// it lands in this transaction, after the relationship block and before
    /// the write that replaces the answer.
    ///
    /// Returns what the write did beside storing the answer
    /// ([`StoredResponse`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn set_action_response(
        &self,
        user_message_id: Uuid,
        response: eros_engine_core::types::ActionResponse,
        decided_by: eros_engine_core::types::DecidedBy,
        instance_id: Uuid,
        journal_tz: Option<chrono_tz::Tz>,
        place: Option<&crate::events::NewEvent<'_>>,
        relationship: Option<(
            Uuid,
            eros_engine_core::relationship::StatusAsk,
            &eros_engine_core::affinity::AffinityTuning,
        )>,
        fame_accept: Option<f64>,
    ) -> Result<StoredResponse, sqlx::Error> {
        use crate::affinity::{AffinityRepo, RelationshipCause};
        use eros_engine_core::types::ActionResponse;
        let mut tx = self.pool.begin().await?;
        // First, as it takes the instance's lock.
        let placed = match (response, place) {
            (ActionResponse::Accept, Some(e)) => {
                crate::events::EventRepo::place_together_in_tx(&mut tx, e, user_message_id).await?
            }
            _ => None,
        };
        // After the instance's lock, as everywhere: then the affinity row's.
        let mut chem_fell = false;
        if let Some((session_id, ask, tuning)) = relationship {
            if let Some(from) =
                AffinityRepo::relationship_for_update_in_tx(&mut tx, session_id).await?
            {
                let accepted = response == ActionResponse::Accept;
                if let Some(to) =
                    eros_engine_core::relationship::settle(ask, from, accepted, Utc::now())
                {
                    chem_fell = AffinityRepo::write_relationship_in_tx(
                        &mut tx,
                        session_id,
                        from,
                        to,
                        RelationshipCause::UserMessage(user_message_id),
                        tuning,
                    )
                    .await?
                    .chem_fell;
                }
            }
        }
        // After the affinity row's lock, before the write that replaces the
        // answer: it locks the message row and reads the answer held.
        if let Some(accept_value) = fame_accept {
            crate::user_metadata::move_fame_in_tx(&mut tx, user_message_id, response, accept_value)
                .await?;
        }
        sqlx::query(
            "WITH upd AS ( \
                 UPDATE engine.chat_messages \
                    SET metadata = jsonb_set(jsonb_set(metadata, '{action,response}', to_jsonb($2::text)), \
                                             '{action,decided_by}', to_jsonb($3::text)) \
                  WHERE id = $1 AND metadata ? 'action' \
                 RETURNING id, session_id, metadata -> 'action' AS a \
             ), ins AS ( \
                 INSERT INTO engine.persona_instance_items \
                     (instance_id, kind, name, source, user_message_id) \
                 SELECT s.instance_id, upd.a ->> 'kind', upd.a ->> 'name', 'gift', upd.id \
                   FROM upd JOIN engine.chat_sessions s ON s.id = upd.session_id \
                  WHERE $2::text = 'accept' \
                    AND upd.a ->> 'type' = 'gift' \
                    AND s.instance_id IS NOT NULL \
                    AND upd.a ->> 'kind' IN ('item', 'clothing') \
                    AND COALESCE(upd.a ->> 'name', '') <> '' \
                 ON CONFLICT (user_message_id) WHERE user_message_id IS NOT NULL DO NOTHING \
             ) \
             DELETE FROM engine.persona_instance_items i \
              USING upd \
              WHERE $2::text = 'refuse' \
                AND upd.a ->> 'type' = 'gift' \
                AND i.user_message_id = upd.id",
        )
        .bind(user_message_id)
        .bind(response.as_str())
        .bind(decided_by.as_str())
        .execute(&mut *tx)
        .await?;
        if response == ActionResponse::Accept {
            let action: Option<serde_json::Value> = sqlx::query_scalar(
                "SELECT metadata -> 'action' FROM engine.chat_messages WHERE id = $1",
            )
            .bind(user_message_id)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
            let on = crate::journal::local_date(Utc::now(), journal_tz);
            if let Some(moment) = action
                .and_then(|a| crate::journal::accepted_moment(a, instance_id, user_message_id, on))
            {
                crate::journal::insert_journal(&mut *tx, &moment).await?;
            }
        }
        tx.commit().await?;
        Ok(StoredResponse { chem_fell, placed })
    }

    /// Whether she accepted an `ask_strip` or a `strip` on a user's message
    /// of any session of `instance_id` sent from `since` to `by`, both
    /// included: what takes her coat off for the rest of a naked event (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §8.2). Any rung of an `ask_strip` counts. One statement.
    pub async fn strip_accepted_between(
        &self,
        instance_id: Uuid,
        since: DateTime<Utc>,
        by: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.chat_messages m \
                             WHERE m.session_id IN (SELECT s.id FROM engine.chat_sessions s \
                                                     WHERE s.instance_id = $1) \
                               AND m.role = 'user' \
                               AND m.sent_at >= $2 AND m.sent_at <= $3 \
                               AND m.metadata -> 'action' ->> 'type' IN ('ask_strip', 'strip') \
                               AND m.metadata -> 'action' ->> 'response' = 'accept')",
        )
        .bind(instance_id)
        .bind(since)
        .bind(by)
        .fetch_one(self.pool)
        .await
    }

    /// Mark a user message as having received a `ghost` decision from the
    /// pipeline. Idempotent — re-marking is a no-op.
    pub async fn mark_user_message_ghosted(
        &self,
        user_message_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages SET ghost_decision = true \
             WHERE id = $1 AND role = 'user' AND ghost_decision = false",
        )
        .bind(user_message_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Stamp every message in the session that the user did not author as read
    /// (migration 0053). Returns the number of rows this call actually changed,
    /// so a caller can tell a real transition from a repeat.
    ///
    /// The role predicate is negative on purpose: written as `role =
    /// 'assistant'` it would skip `system_error` today and any companion role
    /// added later. The role it excludes is the one a user authors — `user`
    /// belongs to `mark_user_message_consumed`.
    ///
    /// `read_at IS NULL` is the idempotency guard: an existing stamp is never
    /// pushed forward, so a client calling this on every mount reports the
    /// first read rather than the latest one.
    pub async fn mark_session_read(&self, session_id: Uuid) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE engine.chat_messages SET read_at = now() \
             WHERE session_id = $1 AND read_at IS NULL \
               AND role <> 'user'",
        )
        .bind(session_id)
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    /// Stamp the turn's `role='user'` row, and every row merged into its turn,
    /// as read (migration 0053). The text pipeline stamps it once the offline
    /// rule has let the turn through, with or without a model call, and a
    /// goodwill ghost stamps it too. Voice never stamps its user rows.
    ///
    /// Dispatch, not confirmed receipt. A model call that fails on transport
    /// afterwards leaves the stamp standing: what is recorded is that the
    /// engine took the message up, which is the half of the exchange it can
    /// witness.
    ///
    /// `read_at IS NULL` makes a replayed turn a no-op.
    pub async fn mark_user_message_consumed(
        &self,
        user_message_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages SET read_at = now() \
             WHERE (id = $1 OR id IN (SELECT q.user_message_id FROM engine.chat_turn_queue q \
                                       JOIN engine.chat_turn_queue d ON d.id = q.merged_into \
                                      WHERE d.user_message_id = $1)) \
               AND role = 'user' AND read_at IS NULL",
        )
        .bind(user_message_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Stamp an input-filter rewrite onto an existing `role='user'` row. The
    /// original text in `content` is left untouched (the client always sees the
    /// original); the rewrite lands in `pre_filter_content` (model-facing).
    /// `reason`, when non-blank, is stored as `filter_triggers = {"reason": …}`.
    /// `f_client_msg_id` stays NULL — the user row is updated in place rather
    /// than inserting a separate filter row.
    pub async fn set_user_input_rewrite(
        &self,
        user_message_id: Uuid,
        pre_filter_content: &str,
        filter_model: &str,
        reason: Option<&str>,
        f_generation_id: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let filter_triggers: Option<serde_json::Value> = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|r| serde_json::json!({ "reason": r }));
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET pre_filter_content = $2, filter_model = $3, \
                 filter_triggers = $4, f_generation_id = $5 \
             WHERE id = $1 AND role = 'user'",
        )
        .bind(user_message_id)
        .bind(pre_filter_content)
        .bind(filter_model)
        .bind(filter_triggers)
        .bind(f_generation_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Stamp a `role='user'` row with the input filter's per-attempt failures.
    ///
    /// Separate from `set_user_input_rewrite`, which fires only when a rewrite
    /// succeeded — this one fires whenever the chain had at least one failure,
    /// rewrite or not. Leaves `content` and every other column untouched.
    pub async fn set_user_llm_failures(
        &self,
        user_message_id: Uuid,
        llm_attempts: Option<serde_json::Value>,
        gateway_errors: Option<serde_json::Value>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET llm_attempts = $2, gateway_errors = $3 \
             WHERE id = $1 AND role = 'user'",
        )
        .bind(user_message_id)
        .bind(llm_attempts)
        .bind(gateway_errors)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Merge a `chat_vision` describe result into a `role='user'` row's
    /// metadata. Top-level JSONB merge; `COALESCE` handles a NULL metadata
    /// column. Leaves `content`, `pre_filter_content`, and existing keys (e.g.
    /// `image_url`) intact.
    pub async fn set_user_image_vision(
        &self,
        user_message_id: Uuid,
        vision: &serde_json::Value,
        vision_model: &str,
        generation_id: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        let patch = serde_json::json!({
            "vision": vision,
            "vision_model": vision_model,
            "vision_generation_id": generation_id,
        });
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET metadata = COALESCE(metadata, '{}'::jsonb) || $2 \
             WHERE id = $1 AND role = 'user'",
        )
        .bind(user_message_id)
        .bind(patch)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Mark a `role='user'` row's picture as handed to the reply model
    /// itself: `metadata.image_seen = true`. Top-level JSONB merge, as
    /// [`Self::set_user_image_vision`].
    pub async fn set_user_image_seen(&self, user_message_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET metadata = COALESCE(metadata, '{}'::jsonb) || '{\"image_seen\": true}'::jsonb \
             WHERE id = $1 AND role = 'user'",
        )
        .bind(user_message_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Merge the generated-image metadata onto an assistant row at gen time.
    /// Top-level JSONB merge; leaves content + existing keys intact. Scoped by
    /// `session_id` as well as `id` for defense-in-depth — callers always pass a
    /// same-session id, so behavior is unchanged, but the predicate prevents a
    /// foreign-session row from ever being touched.
    pub async fn merge_assistant_image_meta(
        &self,
        session_id: Uuid,
        message_id: Uuid,
        image: &serde_json::Value,
    ) -> Result<(), sqlx::Error> {
        let patch = serde_json::json!({ "image": image });
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET metadata = COALESCE(metadata, '{}'::jsonb) || $3 \
             WHERE id = $1 AND session_id = $2 AND role = 'assistant'",
        )
        .bind(message_id)
        .bind(session_id)
        .bind(patch)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Shallow-merge `{ key: value }` into an assistant row's `metadata`
    /// (`metadata = COALESCE(metadata,'{}') || {key:value}`). Generic sibling of
    /// `merge_assistant_image_meta` (which hardcodes the `"image"` key). Scoped
    /// by `session_id` and `role = 'assistant'` (IDOR guard). No-op if no row
    /// matches.
    pub async fn merge_assistant_metadata_key(
        &self,
        session_id: Uuid,
        message_id: Uuid,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<(), sqlx::Error> {
        let patch = serde_json::json!({ key: value });
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET metadata = COALESCE(metadata, '{}'::jsonb) || $3 \
             WHERE id = $1 AND session_id = $2 AND role = 'assistant'",
        )
        .bind(message_id)
        .bind(session_id)
        .bind(patch)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Persist a burst of assistant messages keyed back to the driving user
    /// message. Caller picks the ULID-shaped `id` so the streamed `meta.message_id`
    /// matches the DB row. Bumps `last_active_at` once at the end.
    pub async fn insert_assistant_batch(
        &self,
        session_id: Uuid,
        user_message_id: Uuid,
        rows: &[AssistantInsert],
    ) -> Result<(), sqlx::Error> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for row in rows {
            insert_assistant_row_in_tx(&mut tx, session_id, user_message_id, row).await?;
        }
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Persist a dated greeting (holiday or birthday). `None` when a greeting
    /// for the same local date already exists OR a message other than a dated
    /// greeting landed in the session at or after `since` — the atomic counterpart of the
    /// route's own `has_message_since` pre-check, closing the race where a
    /// user message lands while the greeting is still generating. Bumps
    /// `last_active_at` only when a row landed.
    pub async fn insert_proactive_message(
        &self,
        session_id: Uuid,
        since: DateTime<Utc>,
        row: &ProactiveInsert,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        self.insert_proactive_row(
            session_id,
            since,
            row,
            "(session_id, (metadata->>'local_date'))",
        )
        .await
    }

    /// Persist a caller-named opener. `None` when this session already holds
    /// an opener under the row's `metadata.open_key`, OR a message other than
    /// a dated greeting (holiday or birthday) landed in the session at or
    /// after `since` — the
    /// request's start, so a user who spoke while the opener was generating
    /// wins. Bumps `last_active_at` only when a row landed.
    pub async fn insert_open_message(
        &self,
        session_id: Uuid,
        since: DateTime<Utc>,
        row: &ProactiveInsert,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        self.insert_proactive_row(
            session_id,
            since,
            row,
            "(session_id, (metadata->>'open_key'))",
        )
        .await
    }

    /// `insert_open_message`'s rule, and in the same transaction the beat's
    /// row (spec 2026-12-29-event-scriptwriter-design.md §9). `None` when the
    /// opener yields (the key already holds one, or a message landed at or after
    /// `since`), when `(event_id, beat)` already has a row, or when the event
    /// has no script row, as after an archive or an erase that committed while
    /// she was speaking; then nothing is written.
    pub async fn insert_beat_message(
        &self,
        session_id: Uuid,
        since: DateTime<Utc>,
        row: &ProactiveInsert,
        event_id: Uuid,
        beat: i16,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let Some(message) = insert_proactive_row_in_tx(
            &mut tx,
            session_id,
            since,
            row,
            "(session_id, (metadata->>'open_key'))",
        )
        .await?
        else {
            return Ok(None);
        };
        let spoken = sqlx::query(
            "INSERT INTO engine.persona_event_beats (event_id, beat, message_id) \
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(event_id)
        .bind(beat)
        .bind(message.id)
        .execute(&mut *tx)
        .await;
        let spoken = match spoken {
            Ok(done) => done.rows_affected() > 0,
            Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => false,
            Err(e) => return Err(e),
        };
        if !spoken {
            tx.rollback().await?;
            return Ok(None);
        }
        tx.commit().await?;
        Ok(Some(message))
    }

    /// `insert_proactive_row_in_tx` in a transaction of its own.
    async fn insert_proactive_row(
        &self,
        session_id: Uuid,
        since: DateTime<Utc>,
        row: &ProactiveInsert,
        conflict_key: &str,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let inserted =
            insert_proactive_row_in_tx(&mut tx, session_id, since, row, conflict_key).await?;
        tx.commit().await?;
        Ok(inserted)
    }

    /// The greeting already written for this session and user-local date.
    pub async fn proactive_greeting_on(
        &self,
        session_id: Uuid,
        local_date: &str,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessage>(
            "SELECT * FROM engine.chat_messages \
             WHERE session_id = $1 AND assistant_action_type = 'proactive' \
               AND metadata->>'local_date' = $2",
        )
        .bind(session_id)
        .bind(local_date)
        .fetch_optional(self.pool)
        .await
    }

    /// The opener written in this session under `open_key`.
    pub async fn open_message(
        &self,
        session_id: Uuid,
        open_key: &str,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessage>(
            "SELECT * FROM engine.chat_messages \
             WHERE session_id = $1 AND assistant_action_type = 'proactive' \
               AND metadata->>'open_key' = $2",
        )
        .bind(session_id)
        .bind(open_key)
        .fetch_optional(self.pool)
        .await
    }

    /// The user's `limit` newest messages over all their sessions, newest
    /// first.
    pub async fn recent_user_lines(
        &self,
        user_id: Uuid,
        limit: i64,
    ) -> Result<Vec<UserLine>, sqlx::Error> {
        sqlx::query_as(
            "SELECT m.content, m.metadata FROM engine.chat_sessions s \
             CROSS JOIN LATERAL ( \
                 SELECT id, content, metadata, sent_at FROM engine.chat_messages \
                 WHERE session_id = s.id AND role = 'user' \
                 ORDER BY sent_at DESC, id DESC LIMIT $2 \
             ) m \
             WHERE s.user_id = $1 \
             ORDER BY m.sent_at DESC, m.id DESC LIMIT $2",
        )
        .bind(user_id)
        .bind(limit)
        .fetch_all(self.pool)
        .await
    }

    /// The session's newest `role = 'user'` row.
    pub async fn latest_user_message(
        &self,
        session_id: Uuid,
    ) -> Result<Option<ChatMessage>, sqlx::Error> {
        sqlx::query_as::<_, ChatMessage>(
            "SELECT * FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'user' \
             ORDER BY sent_at DESC, id DESC LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(self.pool)
        .await
    }

    /// The resolved scopes recorded on the newest assistant row, of the session
    /// or of its dates' sub-sessions, that carries both (`metadata.memory_scope`,
    /// `metadata.affinity_scope`); `None` when there is none or either fails to
    /// parse. The persona's own life-choice rows (`metadata.proactive =
    /// 'life_choice'`) are skipped: they are not a turn of the caller's, so they
    /// say nothing about the caller's scopes (spec 2026-10-30 §4.1). Other
    /// proactive rows carry the caller's request scopes and stay eligible.
    pub async fn latest_scopes(
        &self,
        session_id: Uuid,
    ) -> Result<
        Option<(
            eros_engine_core::scope::MemoryScope,
            eros_engine_core::scope::AffinityScope,
        )>,
        sqlx::Error,
    > {
        let row: Option<(serde_json::Value, serde_json::Value)> = sqlx::query_as(&format!(
            "SELECT x.memory_scope, x.affinity_scope FROM {WITH_SUB_SESSIONS} s(id) \
             CROSS JOIN LATERAL ( \
                 SELECT m.metadata->'memory_scope' AS memory_scope, \
                        m.metadata->'affinity_scope' AS affinity_scope, m.sent_at, m.id \
                   FROM engine.chat_messages m \
                  WHERE m.session_id = s.id AND m.role = 'assistant' \
                    AND m.metadata ? 'memory_scope' AND m.metadata ? 'affinity_scope' \
                    AND m.metadata->>'proactive' IS DISTINCT FROM 'life_choice' \
                  ORDER BY m.sent_at DESC, m.id DESC LIMIT 1) x \
             ORDER BY x.sent_at DESC, x.id DESC LIMIT 1"
        ))
        .bind(session_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(row.and_then(|(memory, affinity)| {
            Some((
                serde_json::from_value(memory).ok()?,
                serde_json::from_value(affinity).ok()?,
            ))
        }))
    }

    /// Whether any row other than a dated greeting (holiday or birthday)
    /// landed in this session at or after `since`. Dated greetings are
    /// excluded so one written for a different local date (e.g. the user's
    /// timezone changed between opens) never blocks today's. An opener
    /// counts: the persona already spoke.
    pub async fn has_message_since(
        &self,
        session_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engine.chat_messages \
                            WHERE session_id = $1 AND sent_at >= $2 \
                              AND (assistant_action_type IS DISTINCT FROM 'proactive' \
                                   OR COALESCE(metadata->>'proactive', '') NOT IN ('holiday', 'birthday')))",
        )
        .bind(session_id)
        .bind(since)
        .fetch_one(self.pool)
        .await
    }

    /// Persist an image-edit instruction as a `role='user'` row quoting the
    /// source image turn, plus the assistant image row hanging off it — one
    /// transaction, so an instruction with no picture never exists. The quote
    /// key is the same `metadata.reply_to_message_id` the chat stream path
    /// writes, so history hands it back unchanged. Returns the user row's id.
    /// Bumps `last_active_at` once.
    /// The instruction half of `insert_instruction_turn`, alone — for the
    /// full-turn edit path, where a chat-model call runs between the
    /// instruction row and the assistant row. The assistant row follows via
    /// `insert_assistant_batch` (which bumps `last_active_at`); its own
    /// `now()` lands after the LLM call, so the two rows' `sent_at` ordering
    /// needs no manual nudge here. The row's `metadata.image_edit` marks it as
    /// an instruction to the image model, which the reader of views passes
    /// over.
    pub async fn insert_instruction_row(
        &self,
        session_id: Uuid,
        instruction: &str,
        source_message_id: Uuid,
    ) -> Result<Uuid, sqlx::Error> {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(instruction)
        .bind(serde_json::json!({ "reply_to_message_id": source_message_id, "image_edit": true }))
        .fetch_one(self.pool)
        .await
    }

    /// Pin `row_id`'s `sent_at` at least 1µs after `after_id`'s — the split
    /// (rolled-text) edit path's counterpart of `insert_instruction_turn`'s
    /// in-transaction nudge, since history orders by `sent_at` alone.
    /// Usually a no-op GREATEST: the LLM call between the two inserts keeps
    /// the stamps naturally apart.
    pub async fn nudge_sent_at_after(
        &self,
        row_id: Uuid,
        after_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET sent_at = GREATEST(sent_at, \
                 (SELECT sent_at + interval '1 microsecond' \
                    FROM engine.chat_messages WHERE id = $2)) \
             WHERE id = $1",
        )
        .bind(row_id)
        .bind(after_id)
        .execute(self.pool)
        .await?;
        Ok(())
    }

    pub async fn insert_instruction_turn(
        &self,
        session_id: Uuid,
        instruction: &str,
        source_message_id: Uuid,
        row: &AssistantInsert,
    ) -> Result<Uuid, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let user_message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', $2, $3) RETURNING id",
        )
        .bind(session_id)
        .bind(instruction)
        .bind(serde_json::json!({ "reply_to_message_id": source_message_id, "image_edit": true }))
        .fetch_one(&mut *tx)
        .await?;
        insert_assistant_row_in_tx(&mut tx, session_id, user_message_id, row).await?;
        // One transaction has one `now()`, so both rows' `sent_at` would tie —
        // and history orders by `sent_at` alone. Stamp the picture with real
        // statement time, floored one microsecond (the column's precision)
        // above the instruction row's `now()`: `clock_timestamp()` alone could
        // land on the same microsecond or, on a clock step, before it.
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET sent_at = GREATEST(clock_timestamp(), now() + interval '1 microsecond') \
             WHERE id = $1",
        )
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(user_message_id)
    }

    /// Idempotently persist a user turn on the voice channel. Mirrors the
    /// `(session_id, client_msg_id)` uniqueness of the text path but writes
    /// `channel = 'voice'` and skips all replay/ghost machinery. Returns
    /// which case occurred — `Duplicate` when `client_msg_id` was already
    /// seen (existing row's id), `Inserted` (fresh row's id) otherwise — so
    /// callers can refuse to regenerate a reply for a duplicate. Bumps
    /// `last_active_at` only on the `Inserted` branch — a `Duplicate` replay
    /// must not bump, or it would reorder sibling-session selection for a
    /// later feature.
    pub async fn insert_voice_user_message(
        &self,
        session_id: Uuid,
        content: &str,
        client_msg_id: &str,
        metadata: Option<&serde_json::Value>,
    ) -> Result<VoiceUserInsert, sqlx::Error> {
        // Atomic: on a (session_id, client_msg_id) conflict — the partial unique
        // index chat_messages_client_msg_id_uidx (WHERE client_msg_id IS NOT NULL,
        // migration 0012) — DO NOTHING and fall through to reading the existing id,
        // so concurrent duplicates are classified reliably (the loser gets
        // Duplicate, never a unique-violation 500).
        let mut tx = self.pool.begin().await?;
        let inserted: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, client_msg_id, channel, metadata) \
             VALUES ($1, 'user', $2, $3, 'voice', $4) \
             ON CONFLICT (session_id, client_msg_id) WHERE client_msg_id IS NOT NULL DO NOTHING \
             RETURNING id",
        )
        .bind(session_id)
        .bind(content)
        .bind(client_msg_id)
        .bind(metadata)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = inserted {
            // Bump only on a fresh insert. A `Duplicate` replay must NOT bump —
            // it would reorder sibling-session selection for a later feature.
            sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
                .bind(session_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(VoiceUserInsert::Inserted(id));
        }
        // Conflict → a row with this (session_id, client_msg_id) already exists.
        // The unique index is channel-agnostic, so the conflicting row may be a
        // text-channel `user` row (a tip included) — do NOT filter, or such a
        // collision would miss and surface a 500 instead of the 409 duplicate.
        let existing: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages \
             WHERE session_id = $1 AND client_msg_id = $2 LIMIT 1",
        )
        .bind(session_id)
        .bind(client_msg_id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(VoiceUserInsert::Duplicate(existing))
    }

    /// Persist an assistant turn on the voice channel: `role='assistant'`,
    /// `assistant_action_type='reply'`, `channel='voice'`. No filter audit, no
    /// continues_from — voice replies are single, whole messages. Bumps
    /// `last_active_at` in the same transaction as the insert.
    ///
    /// Idempotent on `user_message_id` (migration 0041): a second writer for the
    /// same turn hits `ON CONFLICT`, whose behaviour depends on whether the
    /// EXISTING row already carries the interrupt marker
    /// (`metadata ? 'voice_interrupt'`):
    /// - **marked** (an interrupt inserted or touched this row first): `content`
    ///   and `truncated` are left as they are — the interrupt's report is
    ///   authoritative — while `model`/`usage`/`generation_id` still refill from
    ///   the conflicting write, so a still-live generator's billing audit is
    ///   not lost. This is what lets the interrupt endpoint and a still-live
    ///   generator race safely — content belongs to the interrupt, billing
    ///   audit to the generator.
    /// - **unmarked** (both writers are ordinary generators — e.g. an orphaned
    ///   generator from a dead connection racing a client's retry of the same
    ///   turn): last-writer-wins on every column this clause SETs — `content`
    ///   and `truncated` included, alongside the audit trio. This keeps
    ///   `content` and `generation_id` consistent with each other — the
    ///   previous unconditional "refill audit columns only" rule could leave
    ///   one generation's `content` paired with a DIFFERENT generation's
    ///   `generation_id`, which OpenRouter reconciliation would silently
    ///   mis-attribute.
    ///
    /// `metadata` is in NEITHER branch's SET list, so it is never refreshed on
    /// conflict in either case: the first writer's metadata stands. That is
    /// deliberate — it is what preserves an interrupt's `voice_interrupt`
    /// marker (and the generator's `affinity_scope`) against a later
    /// conflicting write, and the marker is the very key this CASE reads.
    ///
    /// `usage` additionally falls back to the existing row's value when the
    /// conflicting write's own `usage` is NULL (e.g. upstream never sent a
    /// usage payload), so a race never downgrades known usage to unknown.
    ///
    /// `llm_attempts` / `gateway_errors` follow `model` and `generation_id`:
    /// they describe the same call, so whichever generator wrote last owns all
    /// five together. The interrupt endpoint never lists these columns at all,
    /// so an interrupt landing second cannot blank a generator's audit.
    ///
    /// The insert is additionally **skipped entirely** when the user row is
    /// already marked `voice_interrupt` and no assistant reply exists yet —
    /// that combination means the client reported nothing was heard, and the
    /// "absent + empty" contract cell requires no assistant row at all. Without
    /// this guard a still-live generator could win a race against an
    /// empty-text interrupt and leave a full, untruncated reply with no
    /// interrupt marker: indistinguishable from a normal completion. The first
    /// statement below takes `FOR UPDATE` on the user row — the SAME row
    /// `upsert_voice_interrupt` locks first — so the two writers cannot
    /// interleave their check and their write; whichever commits first is the
    /// one the other observes. This lock is load-bearing, not incidental.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_voice_assistant_message(
        &self,
        session_id: Uuid,
        user_message_id: Uuid,
        id: Uuid,
        content: &str,
        generation_id: Option<&str>,
        truncated: bool,
        metadata: Option<&serde_json::Value>,
        llm_attempts: Option<&serde_json::Value>,
        gateway_errors: Option<&serde_json::Value>,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        // Same row `upsert_voice_interrupt` locks first (via its user-row
        // UPDATE) — serializes the two writers so the marker check below can't
        // race a concurrent empty-text interrupt.
        sqlx::query("SELECT 1 FROM engine.chat_messages WHERE id = $1 FOR UPDATE")
            .bind(user_message_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO engine.chat_messages AS m \
             (id, session_id, role, content, user_message_id, truncated, \
              generation_id, assistant_action_type, channel, metadata, \
              llm_attempts, gateway_errors) \
             SELECT $1, $2, 'assistant', $3, $4, $5, $6, 'reply', 'voice', $7, \
                    $8, $9 \
             WHERE NOT ( \
                 COALESCE((SELECT u.metadata->>'voice_interrupt' \
                             FROM engine.chat_messages u WHERE u.id = $4), 'false')::bool \
                 AND NOT EXISTS ( \
                     SELECT 1 FROM engine.chat_messages a \
                      WHERE a.user_message_id = $4 AND a.role = 'assistant' AND a.channel = 'voice' \
                 ) \
             ) \
             ON CONFLICT (user_message_id) WHERE role = 'assistant' AND channel = 'voice' \
             DO UPDATE SET content   = CASE WHEN m.metadata ? 'voice_interrupt' \
                                             THEN m.content ELSE EXCLUDED.content END, \
                           truncated = CASE WHEN m.metadata ? 'voice_interrupt' \
                                             THEN m.truncated ELSE EXCLUDED.truncated END, \
                           generation_id = EXCLUDED.generation_id, \
                           llm_attempts = EXCLUDED.llm_attempts, \
                           gateway_errors = EXCLUDED.gateway_errors",
        )
        .bind(id)
        .bind(session_id)
        .bind(content)
        .bind(user_message_id)
        .bind(truncated)
        .bind(generation_id)
        .bind(metadata)
        .bind(llm_attempts)
        .bind(gateway_errors)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The user's most-recently-active OTHER voice session for this persona
    /// instance — used to quote its tail into a new voice session's bootstrap
    /// snapshot on that session's first turn. Same `(user_id, instance_id)`
    /// pair, `channel = 'voice'`, and excludes `exclude_session_id` (the
    /// session being bootstrapped) so a session never becomes its own
    /// sibling. Read-only — unlike `resume_latest_session`, does NOT bump
    /// `last_active_at`; this is a side lookup for a different session, not a
    /// resume. Rides `idx_chat_sessions_user_instance_channel` (migration
    /// 0031).
    pub async fn latest_sibling_voice_session(
        &self,
        user_id: Uuid,
        instance_id: Uuid,
        exclude_session_id: Uuid,
    ) -> Result<Option<ChatSession>, sqlx::Error> {
        sqlx::query_as::<_, ChatSession>(
            "SELECT * FROM engine.chat_sessions \
             WHERE user_id = $1 AND instance_id = $2 AND channel = 'voice' AND id <> $3 \
               AND NOT archived \
             ORDER BY last_active_at DESC LIMIT 1",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(exclude_session_id)
        .fetch_optional(self.pool)
        .await
    }

    /// Write-once snapshot of a voice session's bootstrap context into
    /// `metadata.voice_bootstrap`. Guarded by `NOT (metadata ? 'voice_bootstrap')`
    /// so a retried pipeline step, or two concurrent first-turn requests
    /// racing each other, can never clobber the original snapshot — the
    /// loser's write is a no-op, not a silent overwrite. No `COALESCE` needed:
    /// `chat_sessions.metadata` is `NOT NULL DEFAULT '{}'` (migration 0001).
    /// Returns `rows_affected`: 1 = this call wrote the snapshot; 0 = the key
    /// was already present (another turn stored a bootstrap first), or the
    /// session's user is erased (`engine.user_erasures`): the snapshot copies
    /// derived text. Callers treat 0 as a normal no-op, not an error.
    pub async fn set_voice_bootstrap(
        &self,
        session_id: Uuid,
        snapshot: &serde_json::Value,
    ) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE engine.chat_sessions \
             SET metadata = metadata || jsonb_build_object('voice_bootstrap', $2::jsonb) \
             WHERE id = $1 AND NOT (metadata ? 'voice_bootstrap') \
               AND NOT EXISTS (SELECT 1 FROM engine.user_erasures e \
                                WHERE e.user_id = chat_sessions.user_id)",
        )
        .bind(session_id)
        .bind(snapshot)
        .execute(self.pool)
        .await?;
        Ok(res.rows_affected())
    }
}

/// What the repair gate needs to know about one voice turn, in a single query.
#[derive(Debug, Clone)]
pub struct VoiceTurnRepair {
    /// An assistant reply already exists — retrying would double-bill.
    pub has_reply: bool,
    /// The turn was deliberately interrupted — there is nothing to repair.
    pub interrupted: bool,
    /// The PERSISTED utterance. The repair path regenerates from this, never
    /// from the retry body, so the turn's vector recall cannot drift between
    /// attempts.
    pub content: String,
}

/// Outcome of resolving a `client_msg_id` for the interrupt endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatestTurnLookup {
    /// No user row with this `client_msg_id` in this session.
    NotFound,
    /// Found, but a newer user turn exists — you can only barge in on what is
    /// currently being spoken.
    Stale,
    Latest(Uuid),
}

impl<'a> ChatRepo<'a> {
    /// Read the two facts the `turn/stream` duplicate gate needs, plus the
    /// persisted utterance, in one round trip. Scoped to `role = 'user' AND
    /// channel = 'voice'` — `insert_voice_user_message`'s conflict lookup
    /// that supplies `user_message_id` is deliberately role-agnostic (the
    /// colliding row can be a text-channel `user` row, a tip included, reached
    /// via `message/stream` against the same session id,
    /// since that route has no channel guard). Returns `None` when the row
    /// is not an actual voice user turn, so the caller can fall back to the
    /// ordinary unconditional 409 instead of treating a text row as a
    /// repairable voice turn — regenerating against it would embed the
    /// wrong text as the recall query and write a `channel='voice'`
    /// assistant row pointing at a non-voice user row.
    pub async fn voice_turn_repair_state(
        &self,
        user_message_id: Uuid,
    ) -> Result<Option<VoiceTurnRepair>, sqlx::Error> {
        let row: Option<(String, bool, bool)> = sqlx::query_as(
            "SELECT u.content, \
                    COALESCE(u.metadata->>'voice_interrupt', 'false')::bool, \
                    EXISTS ( \
                        SELECT 1 FROM engine.chat_messages a \
                         WHERE a.user_message_id = u.id \
                           AND a.role = 'assistant' AND a.channel = 'voice' \
                    ) \
               FROM engine.chat_messages u \
              WHERE u.id = $1 AND u.role = 'user' AND u.channel = 'voice'",
        )
        .bind(user_message_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(
            row.map(|(content, interrupted, has_reply)| VoiceTurnRepair {
                has_reply,
                interrupted,
                content,
            }),
        )
    }

    /// Resolve a `client_msg_id` to its **voice** user row and report whether it
    /// is the session's most recent voice user turn. Separating `NotFound` from
    /// `Stale` lets the route return 404 vs. 409 without a second round trip.
    ///
    /// Both the target row and the "latest" subquery filter `channel = 'voice'`,
    /// and that is load-bearing on both sides. A voice session can contain
    /// non-voice user rows — `routes/companion_stream.rs` has no session-channel
    /// gate, so a text turn can land in one — and without the filter on `m` such
    /// a row is interruptible, letting a caller mark it and hang a
    /// `channel='voice'` assistant reply off a text turn. Without the filter on
    /// `l`, a newer text row would make a genuine voice turn look `Stale` and
    /// block a legitimate barge-in. The comparison belongs entirely within the
    /// voice channel.
    pub async fn resolve_latest_voice_user_turn(
        &self,
        session_id: Uuid,
        client_msg_id: &str,
    ) -> Result<LatestTurnLookup, sqlx::Error> {
        let row: Option<(Uuid, bool)> = sqlx::query_as(
            "SELECT m.id, \
                    m.id = ( \
                        SELECT l.id FROM engine.chat_messages l \
                         WHERE l.session_id = $1 AND l.role = 'user' \
                           AND l.channel = 'voice' \
                         ORDER BY l.sent_at DESC, l.id DESC LIMIT 1 \
                    ) \
               FROM engine.chat_messages m \
              WHERE m.session_id = $1 AND m.client_msg_id = $2 AND m.role = 'user' \
                AND m.channel = 'voice'",
        )
        .bind(session_id)
        .bind(client_msg_id)
        .fetch_optional(self.pool)
        .await?;
        Ok(match row {
            None => LatestTurnLookup::NotFound,
            Some((_, false)) => LatestTurnLookup::Stale,
            Some((id, true)) => LatestTurnLookup::Latest(id),
        })
    }

    /// Record a deliberate barge-in: mark the user row, and make the assistant
    /// reply say what TTS actually played.
    ///
    /// `spoken_text` empty ⇒ NO assistant content is ever written (neither
    /// inserted nor overwritten); the user-row marker alone records the
    /// interrupt. That keeps the "never persist empty assistant content"
    /// invariant `run_voice_turn` holds.
    ///
    /// Two different mechanisms protect the two branches against a still-live
    /// generator, because a plain "check then write" is unsafe in general:
    /// - **non-empty `spoken_text`**: the insert carries its own `ON CONFLICT`
    ///   (rather than branching on a prior `SELECT`), so a concurrent
    ///   `insert_voice_assistant_message` cannot slip between the check and
    ///   the write — whichever arrives second just refills its own half
    ///   (content here, audit columns there).
    /// - **empty `spoken_text`**: there is no row to `ON CONFLICT` against
    ///   when none exists yet, so the race is closed differently — this
    ///   function's first statement (the marker `UPDATE ... WHERE id =
    ///   user_message_id`) takes a row lock on the user row, and
    ///   `insert_voice_assistant_message` takes the SAME lock as ITS first
    ///   statement before checking the marker. The two transactions therefore
    ///   serialize on that lock: whichever commits first is what the other
    ///   observes, so the generator's marker check can never read a stale
    ///   "not yet interrupted" state.
    pub async fn upsert_voice_interrupt(
        &self,
        session_id: Uuid,
        user_message_id: Uuid,
        candidate_assistant_id: Uuid,
        spoken_text: &str,
    ) -> Result<Option<Uuid>, sqlx::Error> {
        const MARKER: &str = r#"{"voice_interrupt": true}"#;
        let mut tx = self.pool.begin().await?;

        // This UPDATE is also the lock acquisition: it takes a row lock on
        // the user row that `insert_voice_assistant_message` takes too
        // (there, via an explicit `FOR UPDATE`) before consulting this same
        // marker. That serializes the two writers on the empty-text branch,
        // where there is no row to `ON CONFLICT` against yet. Load-bearing,
        // not incidental — do not reorder this below the branch that follows.
        sqlx::query(
            "UPDATE engine.chat_messages \
                SET metadata = COALESCE(metadata, '{}'::jsonb) || $2::jsonb \
              WHERE id = $1",
        )
        .bind(user_message_id)
        .bind(MARKER)
        .execute(&mut *tx)
        .await?;

        let assistant_id: Option<Uuid> = if spoken_text.is_empty() {
            sqlx::query_scalar(
                "UPDATE engine.chat_messages \
                    SET metadata = COALESCE(metadata, '{}'::jsonb) || $2::jsonb \
                  WHERE user_message_id = $1 AND role = 'assistant' AND channel = 'voice' \
                  RETURNING id",
            )
            .bind(user_message_id)
            .bind(MARKER)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            Some(
                sqlx::query_scalar(
                    "INSERT INTO engine.chat_messages AS m \
                     (id, session_id, role, content, user_message_id, truncated, \
                      assistant_action_type, channel, metadata) \
                     VALUES ($1, $2, 'assistant', $3, $4, true, 'reply', 'voice', $5::jsonb) \
                     ON CONFLICT (user_message_id) WHERE role = 'assistant' AND channel = 'voice' \
                     DO UPDATE SET content = EXCLUDED.content, \
                                   truncated = true, \
                                   metadata = COALESCE(m.metadata, '{}'::jsonb) || EXCLUDED.metadata \
                     RETURNING m.id",
                )
                .bind(candidate_assistant_id)
                .bind(session_id)
                .bind(spoken_text)
                .bind(user_message_id)
                .bind(MARKER)
                .fetch_one(&mut *tx)
                .await?,
            )
        };

        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(assistant_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_script::{NewScript, ScriptRepo};
    use crate::testutil::seed_persona_instance;

    /// A session on a freshly seeded persona instance, for the many tests that
    /// just need "some session" and never look at the ids. Since 0040 the FK on
    /// `chat_sessions.instance_id` rejects a fabricated `Uuid::new_v4()`.
    async fn throwaway_session(pool: &PgPool) -> ChatSession {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, owner).await;
        ChatRepo { pool }
            .create_session(owner, instance_id)
            .await
            .unwrap()
    }

    async fn seed_group(pool: &PgPool, user_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn seed_row(
        pool: &PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        secs: i64,
        user_message_id: Option<Uuid>,
        speaker: Option<Uuid>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
               (session_id, role, content, sent_at, user_message_id, speaker_session_id) \
             VALUES ($1, $2, $3, '2026-10-12T00:00:00Z'::timestamptz + make_interval(secs => $4), $5, $6) \
             RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(secs as f64)
        .bind(user_message_id)
        .bind(speaker)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn action_presses_reads_every_session_of_one_user(pool: PgPool) {
        let (user, other) = (Uuid::new_v4(), Uuid::new_v4());
        let since: DateTime<Utc> = "2026-12-01T00:00:00Z".parse().unwrap();
        let put = |owner: Uuid,
                   channel: Option<&'static str>,
                   archived: bool,
                   role: &'static str,
                   metadata: serde_json::Value,
                   at: DateTime<Utc>| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "WITH s AS (INSERT INTO engine.chat_sessions (user_id, channel, archived) \
                                VALUES ($1, COALESCE($2, 'text'), $3) RETURNING id) \
                     INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
                     SELECT id, $4, 'x', $5, $6 FROM s",
                )
                .bind(owner)
                .bind(channel)
                .bind(archived)
                .bind(role)
                .bind(metadata)
                .bind(at)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let hour = chrono::Duration::hours(1);
        let action = |k: &str| serde_json::json!({ "action": { "type": k } });
        put(user, None, true, "user", action("archived"), since + hour).await;
        put(
            user,
            Some("activity"),
            false,
            "user",
            action("at_the_edge"),
            since,
        )
        .await;
        put(user, None, false, "user", action("too_old"), since - hour).await;
        put(
            user,
            None,
            false,
            "user",
            serde_json::json!({}),
            since + hour,
        )
        .await;
        put(user, None, false, "assistant", action("hers"), since + hour).await;
        put(
            other,
            None,
            false,
            "user",
            action("not_theirs"),
            since + hour,
        )
        .await;

        let presses = ChatRepo { pool: &pool }
            .action_presses(user, since)
            .await
            .unwrap();
        let kinds: Vec<&str> = presses
            .iter()
            .map(|p| p.metadata["action"]["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["at_the_edge", "archived"]);
        for press in &presses {
            assert!(!press.id.is_nil());
            assert_eq!(press.persona, press.session_id);
        }
        assert_eq!(
            presses.iter().map(|p| p.archived).collect::<Vec<_>>(),
            [false, true]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn group_constraints_hold(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let with_instance = sqlx::query(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) VALUES ($1, $2, 'group')",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&pool)
        .await;
        assert!(with_instance.is_err(), "a group carries no instance");

        let text_titled = sqlx::query(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, title) VALUES ($1, $2, '名字')",
        )
        .bind(user_id)
        .bind(instance_id)
        .execute(&pool)
        .await;
        assert!(text_titled.is_err(), "title is group-only");

        let blank = sqlx::query(
            "INSERT INTO engine.chat_sessions (user_id, channel, title) VALUES ($1, 'group', '  ')",
        )
        .bind(user_id)
        .execute(&pool)
        .await;
        assert!(blank.is_err(), "a blank title is refused");

        let group = seed_group(&pool, user_id).await;
        let speaker_on_user = sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, speaker_session_id) \
             VALUES ($1, 'user', 'x', $1)",
        )
        .bind(group)
        .execute(&pool)
        .await;
        assert!(
            speaker_on_user.is_err(),
            "only assistant rows carry a speaker"
        );

        let rls: bool = sqlx::query_scalar(
            "SELECT relrowsecurity FROM pg_class WHERE oid = 'engine.chat_session_members'::regclass",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(rls);
    }

    /// Spec 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §8.2: an accepted `ask_strip` or `strip` on a user's message of any
    /// session of the instance, from `since` to `by` inclusive.
    #[sqlx::test(migrations = "./migrations")]
    async fn strip_accepted_between_reads_the_instances_accepted_strips(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let since: DateTime<Utc> = "2026-12-08T12:00:00Z".parse().unwrap();
        let by = since + chrono::Duration::minutes(30);
        let at = |mins: i64| since + chrono::Duration::minutes(mins);
        // One message of `role` with `action` as its `metadata.action`, sent
        // at `sent_at` in a second session of a fresh instance; the read of
        // that instance, or of another one with `elsewhere`.
        let read = |role: &'static str,
                    action: serde_json::Value,
                    sent_at: DateTime<Utc>,
                    elsewhere: bool| {
            let pool = pool.clone();
            async move {
                let owner = Uuid::new_v4();
                let instance_id = seed_persona_instance(&pool, owner).await;
                ChatRepo { pool: &pool }
                    .create_session(owner, instance_id)
                    .await
                    .unwrap();
                let second: Uuid = sqlx::query_scalar(
                    "INSERT INTO engine.chat_sessions (user_id, instance_id) \
                     VALUES ($1, $2) RETURNING id",
                )
                .bind(owner)
                .bind(instance_id)
                .fetch_one(&pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
                     VALUES ($1, $2, '', $3, $4)",
                )
                .bind(second)
                .bind(role)
                .bind(serde_json::json!({ "action": action }))
                .bind(sent_at)
                .execute(&pool)
                .await
                .unwrap();
                let read_for = if elsewhere {
                    seed_persona_instance(&pool, owner).await
                } else {
                    instance_id
                };
                ChatRepo { pool: &pool }
                    .strip_accepted_between(read_for, since, by)
                    .await
                    .unwrap()
            }
        };
        let accepted = |kind: &str| serde_json::json!({"type": kind, "response": "accept"});
        assert!(read("user", accepted("ask_strip"), at(10), false).await);
        assert!(read("user", accepted("strip"), at(10), false).await);
        assert!(read("user", accepted("ask_strip"), since, false).await);
        assert!(read("user", accepted("strip"), by, false).await);
        assert!(
            !read(
                "user",
                serde_json::json!({"type": "ask_strip", "response": "refuse"}),
                at(10),
                false
            )
            .await
        );
        assert!(
            !read(
                "user",
                serde_json::json!({"type": "ask_strip"}),
                at(10),
                false
            )
            .await
        );
        assert!(!read("user", accepted("ask_strip"), at(-1), false).await);
        assert!(!read("user", accepted("strip"), at(31), false).await);
        assert!(!read("user", accepted("ask_strip"), at(10), true).await);
        assert!(!read("user", accepted("kiss"), at(10), false).await);
        assert!(!read("assistant", accepted("strip"), at(10), false).await);
        // Nothing in the instance at all.
        let empty = seed_persona_instance(&pool, Uuid::new_v4()).await;
        assert!(!repo.strip_accepted_between(empty, since, by).await.unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_sessions_leaves_groups_out(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let text = repo.create_session(user_id, instance_id).await.unwrap();
        seed_group(&pool, user_id).await;
        let listed = repo.list_sessions(user_id).await.unwrap();
        assert_eq!(
            listed.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![text.id]
        );
    }

    /// A date's sub-session of `parent`, linked by an `engine.activities` row.
    async fn seed_sub_session(pool: &PgPool, parent: &ChatSession) -> Uuid {
        let sub: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'activity') RETURNING id",
        )
        .bind(parent.user_id)
        .bind(parent.instance_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.activities (session_id, sub_session_id, duration, place, content) \
             VALUES ($1, $2, 'mid', '海边', '散步')",
        )
        .bind(parent.id)
        .bind(sub)
        .execute(pool)
        .await
        .unwrap();
        sub
    }

    /// A text session of `user` with a persona of its own.
    async fn seed_session(pool: &PgPool, user: Uuid) -> ChatSession {
        let instance_id = seed_persona_instance(pool, user).await;
        ChatRepo { pool }
            .create_session(user, instance_id)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recent_user_lines_reads_every_session_of_one_user(pool: PgPool) {
        let user = Uuid::new_v4();
        let one = seed_session(&pool, user).await;
        let group = seed_group(&pool, user).await;
        let stranger = throwaway_session(&pool).await;
        for (session, role, content, secs) in [
            (one.id, "user", "first", 1),
            (group, "user", "second", 2),
            (one.id, "assistant", "hers", 3),
            (stranger.id, "user", "someone else", 4),
            (one.id, "user", "third", 5),
        ] {
            seed_row(&pool, session, role, content, secs, None, None).await;
        }
        let read = |limit| {
            let pool = pool.clone();
            async move {
                ChatRepo { pool: &pool }
                    .recent_user_lines(user, limit)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|l| l.content)
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(read(20).await, ["third", "second", "first"]);
        assert_eq!(read(2).await, ["third", "second"]);
    }

    fn words(ws: &[&str]) -> Vec<String> {
        ws.iter().map(|w| w.to_string()).collect()
    }

    /// The ids `search` finds for `user`, in order.
    async fn found(pool: &PgPool, user: Uuid, search: MessageSearch<'_>) -> Vec<Uuid> {
        ChatRepo { pool }
            .search_messages(user, search, 50)
            .await
            .unwrap()
            .iter()
            .map(|h| h.id)
            .collect()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_messages_matches_every_word_anywhere(pool: PgPool) {
        let user = Uuid::new_v4();
        let s = seed_session(&pool, user).await.id;
        let film = seed_row(&pool, s, "user", "我们周末去看电影吧", 0, None, None).await;
        let hello = seed_row(&pool, s, "assistant", "Hello there", 1, None, None).await;
        for (ws, expected) in [
            (&["电影"][..], vec![film]),
            (&["周末", "电影"], vec![film]),
            (&["电影", "周末"], vec![film]),
            (&["电影", "早上"], vec![]),
            (&["早上", "电影"], vec![]),
            (&["hello"], vec![hello]),
        ] {
            let ws = words(ws);
            let search = MessageSearch {
                words: &ws,
                ..Default::default()
            };
            assert_eq!(found(&pool, user, search).await, expected, "{ws:?}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_messages_takes_wildcards_literally(pool: PgPool) {
        let user = Uuid::new_v4();
        let s = seed_session(&pool, user).await.id;
        let percent = seed_row(&pool, s, "user", "100%", 0, None, None).await;
        seed_row(&pool, s, "user", "100 x", 1, None, None).await;
        let underscore = seed_row(&pool, s, "user", "a_b", 2, None, None).await;
        seed_row(&pool, s, "user", "axb", 3, None, None).await;
        let backslash = seed_row(&pool, s, "user", r"c:\", 4, None, None).await;
        for (word, expected) in [("100%", percent), ("a_b", underscore), (r"c:\", backslash)] {
            let ws = words(&[word]);
            let search = MessageSearch {
                words: &ws,
                ..Default::default()
            };
            assert_eq!(found(&pool, user, search).await, [expected], "{word}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_messages_stays_in_the_users_live_sessions(pool: PgPool) {
        let user = Uuid::new_v4();
        let live = seed_session(&pool, user).await.id;
        let deleted = seed_session(&pool, user).await.id;
        let others = seed_session(&pool, Uuid::new_v4()).await.id;
        let mine = seed_row(&pool, live, "user", "电影", 0, None, None).await;
        seed_row(&pool, live, "system_error", "电影", 1, None, None).await;
        seed_row(&pool, deleted, "user", "电影", 2, None, None).await;
        seed_row(&pool, others, "user", "电影", 3, None, None).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(deleted)
            .execute(&pool)
            .await
            .unwrap();
        let ws = words(&["电影"]);
        let search = MessageSearch {
            words: &ws,
            ..Default::default()
        };
        assert_eq!(found(&pool, user, search).await, [mine]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_messages_filters_by_channel_and_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let text = seed_session(&pool, user).await;
        let voice: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user)
        .bind(text.instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let group = seed_group(&pool, user).await;
        let date = seed_sub_session(&pool, &text).await;
        let mut ids = Vec::new();
        for (secs, session) in [text.id, voice, group, date].into_iter().enumerate() {
            ids.push(seed_row(&pool, session, "user", "电影", secs as i64, None, None).await);
        }
        let [t, v, g, d] = ids[..] else {
            unreachable!()
        };
        let ws = words(&["电影"]);
        let (only_voice, text_group) = (words(&["voice"]), words(&["text", "group"]));
        for (session_id, channels, expected) in [
            (None, None, vec![d, g, v, t]),
            (None, Some(&only_voice), vec![v]),
            (None, Some(&text_group), vec![g, t]),
            (Some(text.id), None, vec![t]),
            (Some(text.id), Some(&only_voice), vec![]),
        ] {
            let search = MessageSearch {
                words: &ws,
                session_id,
                channels: channels.map(Vec::as_slice),
                before: None,
            };
            assert_eq!(
                found(&pool, user, search).await,
                expected,
                "{session_id:?} {channels:?}"
            );
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_messages_names_the_persona_who_spoke(pool: PgPool) {
        let user = Uuid::new_v4();
        let own = seed_session(&pool, user).await;
        let group = seed_group(&pool, user).await;
        seed_row(&pool, own.id, "user", "电影", 0, None, None).await;
        seed_row(&pool, group, "assistant", "电影", 1, None, Some(own.id)).await;
        seed_row(&pool, group, "user", "电影", 2, None, None).await;
        let ws = words(&["电影"]);
        let search = MessageSearch {
            words: &ws,
            ..Default::default()
        };
        let repo = ChatRepo { pool: &pool };
        let who = |hits: Vec<MessageHit>| {
            hits.into_iter()
                .map(|h| (h.channel, h.role, h.instance_id, h.speaker_session_id))
                .collect::<Vec<_>>()
        };
        let row = |channel: &str, role: &str, instance, speaker| {
            (channel.to_string(), role.to_string(), instance, speaker)
        };
        let in_group = [
            row("group", "user", None, None),
            row("group", "assistant", own.instance_id, Some(own.id)),
        ];
        let hits = who(repo.search_messages(user, search, 50).await.unwrap());
        assert_eq!(hits[..2], in_group);
        assert_eq!(hits[2..], [row("text", "user", own.instance_id, None)]);

        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(own.id)
            .execute(&pool)
            .await
            .unwrap();
        let hits = who(repo.search_messages(user, search, 50).await.unwrap());
        assert_eq!(hits, in_group, "her own conversation is deleted");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn search_messages_pages_through_equal_times(pool: PgPool) {
        let user = Uuid::new_v4();
        let s = seed_session(&pool, user).await.id;
        let mut expected = Vec::new();
        for _ in 0..5 {
            expected.push(seed_row(&pool, s, "user", "电影", 0, None, None).await);
        }
        expected.sort_by(|a, b| b.cmp(a));
        let ws = words(&["电影"]);
        let (mut got, mut before) = (Vec::new(), None);
        for len in [2, 2, 1] {
            let search = MessageSearch {
                words: &ws,
                before,
                ..Default::default()
            };
            let page = ChatRepo { pool: &pool }
                .search_messages(user, search, 2)
                .await
                .unwrap();
            assert_eq!(page.len(), len);
            before = page.last().map(|h| (h.sent_at, h.id));
            got.extend(page.iter().map(|h| h.id));
        }
        assert_eq!(got, expected);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_sessions_omits_activity_sessions(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let text = repo.create_session(user_id, instance_id).await.unwrap();
        seed_sub_session(&pool, &text).await;
        let listed = repo.list_sessions(user_id).await.unwrap();
        assert_eq!(
            listed.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![text.id]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn group_history_for_turn_bounds_to_this_turn(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let g = seed_group(&pool, user_id).await;
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let member = repo.create_session(user_id, instance_id).await.unwrap().id;
        let u1 = seed_row(&pool, g, "user", "上一句", 0, None, None).await;
        let a1 = seed_row(
            &pool,
            g,
            "assistant",
            "上一句的回复",
            1,
            Some(u1),
            Some(member),
        )
        .await;
        let u2 = seed_row(&pool, g, "user", "这一句", 2, None, None).await;
        // A newer user row lands mid-turn (its reply too) …
        let u3 = seed_row(&pool, g, "user", "更新的一句", 3, None, None).await;
        let _c = seed_row(
            &pool,
            g,
            "assistant",
            "更新的回复",
            4,
            Some(u3),
            Some(member),
        )
        .await;
        // … and the earlier speaker of THIS turn is persisted after it.
        let b1 = seed_row(
            &pool,
            g,
            "assistant",
            "这一轮第一个人",
            5,
            Some(u2),
            Some(member),
        )
        .await;

        let rows = repo.group_history_for_turn(g, u2, 20).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![u1, a1, u2, b1]
        );
        assert_eq!(rows[3].speaker_session_id, Some(member));

        let window = repo.group_history_for_turn(g, u2, 2).await.unwrap();
        assert_eq!(
            window.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![a1, u2, b1]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_assistant_batch_writes_the_speaker(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let member = repo.create_session(user_id, instance_id).await.unwrap().id;
        let g = seed_group(&pool, user_id).await;
        let u = seed_row(&pool, g, "user", "嗨", 0, None, None).await;
        let id = Uuid::new_v4();
        repo.insert_assistant_batch(
            g,
            u,
            &[AssistantInsert {
                id,
                content: "嗨嗨".into(),
                assistant_action_type: "reply".into(),
                continues_from_message_id: None,
                truncated: false,
                generation_id: None,
                filter_audit: None,
                metadata: None,
                llm_attempts: None,
                gateway_errors: None,
                speaker_session_id: Some(member),
            }],
        )
        .await
        .unwrap();
        let got: Option<Uuid> =
            sqlx::query_scalar("SELECT speaker_session_id FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(got, Some(member));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_then_retrieve_session(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();
        let loaded = repo.get_session(s.id).await.unwrap().unwrap();
        assert_eq!(loaded.user_id, user_id);
        assert_eq!(loaded.instance_id, Some(instance_id));
        assert!(!loaded.is_converted);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn append_message_and_history_roundtrip(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        repo.append_message(s.id, "user", "hello").await.unwrap();
        repo.append_message(s.id, "assistant", "hi there")
            .await
            .unwrap();
        repo.append_message(s.id, "user", "how are you?")
            .await
            .unwrap();

        let history = repo.history(s.id, 50, 0).await.unwrap();
        assert_eq!(history.len(), 3);
        // Chronological: first appended first.
        assert_eq!(history[0].role, "user");
        assert_eq!(history[0].content, "hello");
        assert_eq!(history[1].role, "assistant");
        assert_eq!(history[2].content, "how are you?");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_up_to_returns_the_window_ending_at_the_anchor(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        // Explicit sent_at offsets: ordering is the behavior under test, so
        // it must not ride on now() monotonicity across transactions.
        let mut ids = Vec::with_capacity(5);
        for i in 0..5i64 {
            let id = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() + make_interval(secs => $3::float8)) \
                 RETURNING id",
            )
            .bind(s.id)
            .bind(format!("m{i}"))
            .bind(i as f64)
            .fetch_one(&pool)
            .await
            .unwrap();
            ids.push(id);
        }

        // Anchor mid-history: rows newer than the anchor are excluded and
        // the anchor comes last.
        let rows = repo.history_up_to(s.id, ids[2], 50).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m0", "m1", "m2"]
        );

        // The limit counts backwards from the anchor, not from "now".
        let rows = repo.history_up_to(s.id, ids[2], 2).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_up_to_breaks_sent_at_ties_by_id_keeping_the_anchor_last(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        // Fixed microsecond-aligned timestamp: PG truncates to micros, so a
        // sub-microsecond component would make the tie itself flaky.
        let tie = "2026-01-01T00:00:00.123456Z";
        let lo = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
        let hi = Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (id, session_id, role, content, sent_at) VALUES \
             (gen_random_uuid(), $1, 'user', 'older', $2::timestamptz - interval '1 second'), \
             ($3, $1, 'user', 'tie_lo', $2::timestamptz), \
             ($4, $1, 'user', 'tie_hi', $2::timestamptz)",
        )
        .bind(s.id)
        .bind(tie)
        .bind(lo)
        .bind(hi)
        .execute(&pool)
        .await
        .unwrap();

        // Anchoring on the lower id excludes its same-timestamp sibling —
        // otherwise the sibling could sort after the anchor and the model
        // would answer it instead.
        let rows = repo.history_up_to(s.id, lo, 50).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["older", "tie_lo"]
        );

        // Anchoring on the higher id keeps both, sibling before anchor.
        let rows = repo.history_up_to(s.id, hi, 50).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["older", "tie_lo", "tie_hi"]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_up_to_with_a_foreign_anchor_returns_empty(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        repo.append_message(s.id, "user", "hello").await.unwrap();
        let other = throwaway_session(&pool).await;
        let foreign = repo
            .append_message(other.id, "user", "elsewhere")
            .await
            .unwrap();

        assert!(repo
            .history_up_to(s.id, foreign, 50)
            .await
            .unwrap()
            .is_empty());
        assert!(repo
            .history_up_to(s.id, Uuid::new_v4(), 50)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_returns_role_content_sent_at_in_order(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        repo.append_message(s.id, "user", "alpha").await.unwrap();
        repo.append_message(s.id, "assistant", "beta")
            .await
            .unwrap();
        repo.append_message(s.id, "user", "gamma").await.unwrap();

        let slim = repo.history_slim(s.id, 50, 0).await.unwrap();
        assert_eq!(slim.len(), 3);
        // Chronological order: oldest first (matches history()).
        assert_eq!(slim[0].role, "user");
        assert_eq!(slim[0].content, "alpha");
        assert_eq!(slim[1].role, "assistant");
        assert_eq!(slim[1].content, "beta");
        assert_eq!(slim[2].role, "user");
        assert_eq!(slim[2].content, "gamma");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_respects_limit_and_offset(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();
        for n in 0..5 {
            repo.append_message(s.id, "user", &format!("m{n}"))
                .await
                .unwrap();
        }

        // Most-recent 2, reversed to ASC — should be ["m3", "m4"].
        let page = repo.history_slim(s.id, 2, 0).await.unwrap();
        assert_eq!(
            page.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m3", "m4"]
        );

        // offset=2 → next-most-recent 2, reversed — should be ["m1", "m2"].
        let page = repo.history_slim(s.id, 2, 2).await.unwrap();
        assert_eq!(
            page.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );
    }

    /// `n` rows `m0..` one second apart, oldest first; their ids in that order.
    async fn seed_spaced_rows(pool: &PgPool, session_id: Uuid, n: i64) -> Vec<Uuid> {
        let mut ids = Vec::with_capacity(n as usize);
        for i in 0..n {
            let id = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() + make_interval(secs => $3::float8)) \
                 RETURNING id",
            )
            .bind(session_id)
            .bind(format!("m{i}"))
            .bind(i as f64)
            .fetch_one(pool)
            .await
            .unwrap();
            ids.push(id);
        }
        ids
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_before_pages_strictly_older_than_the_anchor(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let ids = seed_spaced_rows(&pool, s.id, 5).await;

        // The newest `limit` rows older than the anchor, oldest-first; the
        // anchor itself is not repeated.
        let page = repo
            .history_slim_before(s.id, ids[3], 2)
            .await
            .unwrap()
            .expect("anchor is in the session");
        assert_eq!(
            page.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );

        // Nothing older than the first row: an empty page, not a missing anchor.
        let page = repo
            .history_slim_before(s.id, ids[0], 2)
            .await
            .unwrap()
            .expect("anchor is in the session");
        assert!(page.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_pages_walk_a_sent_at_tie_once_each(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        // Microsecond-aligned: PG truncates to micros, so a finer timestamp
        // would make the tie itself flaky.
        let tie = "2026-01-01T00:00:00.123456Z";
        let lo = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
        let mid = Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap();
        let hi = Uuid::parse_str("00000000-0000-4000-8000-000000000003").unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (id, session_id, role, content, sent_at) VALUES \
             (gen_random_uuid(), $1, 'user', 'older', $2::timestamptz - interval '1 second'), \
             ($3, $1, 'assistant', 'tie_lo', $2::timestamptz), \
             ($4, $1, 'assistant', 'tie_mid', $2::timestamptz), \
             ($5, $1, 'assistant', 'tie_hi', $2::timestamptz), \
             (gen_random_uuid(), $1, 'user', 'newer', $2::timestamptz + interval '1 second')",
        )
        .bind(s.id)
        .bind(tie)
        .bind(lo)
        .bind(mid)
        .bind(hi)
        .execute(&pool)
        .await
        .unwrap();
        let contents = |page: &[ChatMessageSlim]| {
            page.iter()
                .map(|m| m.content.clone())
                .collect::<Vec<String>>()
        };

        // The offset page and the cursor order a tie the same way, so a page
        // boundary inside the tie neither skips nor repeats a row.
        let first = repo.history_slim(s.id, 2, 0).await.unwrap();
        assert_eq!(contents(&first), vec!["tie_hi", "newer"]);
        let second = repo
            .history_slim_before(s.id, first[0].id, 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(contents(&second), vec!["tie_lo", "tie_mid"]);
        let third = repo
            .history_slim_before(s.id, second[0].id, 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(contents(&third), vec!["older"]);

        // Back down from the oldest row, the same tie order.
        let down = repo
            .history_slim_after(s.id, third[0].id, 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(contents(&down), vec!["tie_lo", "tie_mid"]);
        let down = repo
            .history_slim_after(s.id, down[1].id, 2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(contents(&down), vec!["tie_hi", "newer"]);

        // A window centred inside the tie.
        let around = repo
            .history_slim_around(s.id, mid, 3)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(contents(&around), vec!["tie_lo", "tie_mid", "tie_hi"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_after_pages_strictly_newer_than_the_anchor(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let ids = seed_spaced_rows(&pool, s.id, 5).await;

        // The oldest `limit` rows newer than the anchor, oldest-first.
        let page = repo
            .history_slim_after(s.id, ids[1], 2)
            .await
            .unwrap()
            .expect("anchor is in the session");
        assert_eq!(
            page.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m2", "m3"]
        );

        // Nothing newer than the newest row.
        let page = repo
            .history_slim_after(s.id, ids[4], 2)
            .await
            .unwrap()
            .expect("anchor is in the session");
        assert!(page.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_around_centres_on_the_anchor(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let ids = seed_spaced_rows(&pool, s.id, 7).await;
        let around = |anchor: Uuid, limit: i64| {
            let repo = &repo;
            async move {
                repo.history_slim_around(s.id, anchor, limit)
                    .await
                    .unwrap()
                    .expect("anchor is in the session")
                    .into_iter()
                    .map(|m| m.content)
                    .collect::<Vec<_>>()
            }
        };

        // (limit - 1) / 2 older rows, the anchor, the rest newer.
        assert_eq!(around(ids[3], 5).await, vec!["m1", "m2", "m3", "m4", "m5"]);
        assert_eq!(around(ids[3], 4).await, vec!["m2", "m3", "m4", "m5"]);
        assert_eq!(around(ids[3], 1).await, vec!["m3"]);
        // A short side is not made up from the other one.
        assert_eq!(around(ids[0], 5).await, vec!["m0", "m1", "m2"]);
        assert_eq!(around(ids[6], 5).await, vec!["m4", "m5", "m6"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_cursors_on_a_foreign_anchor_are_none(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        repo.append_message(s.id, "user", "hello").await.unwrap();
        let other = throwaway_session(&pool).await;
        let foreign = repo
            .append_message(other.id, "user", "elsewhere")
            .await
            .unwrap();

        for anchor in [foreign, Uuid::new_v4()] {
            assert!(repo
                .history_slim_before(s.id, anchor, 50)
                .await
                .unwrap()
                .is_none());
            assert!(repo
                .history_slim_after(s.id, anchor, 50)
                .await
                .unwrap()
                .is_none());
            assert!(repo
                .history_slim_around(s.id, anchor, 50)
                .await
                .unwrap()
                .is_none());
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_exposes_channel(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        repo.append_message(s.id, "user", "normal turn")
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel) \
             VALUES ($1, 'assistant', 'answer', 'product_qa')",
        )
        .bind(s.id)
        .execute(&pool)
        .await
        .unwrap();

        let slim = repo.history_slim(s.id, 50, 0).await.unwrap();
        assert_eq!(slim.len(), 2);
        assert_eq!(slim[0].channel, None, "normal turn has no channel marker");
        assert_eq!(
            slim[1].channel.as_deref(),
            Some("product_qa"),
            "product_qa projection must surface the channel column"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_sessions_for_user(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let other_user = Uuid::new_v4();

        let i1 = seed_persona_instance(&pool, user_id).await;
        let i2 = seed_persona_instance(&pool, user_id).await;
        let i3 = seed_persona_instance(&pool, other_user).await;

        repo.create_session(user_id, i1).await.unwrap();
        repo.create_session_with_metadata(user_id, i2, serde_json::json!({}), "voice")
            .await
            .unwrap();
        repo.create_session(other_user, i3).await.unwrap();

        let sessions = repo.list_sessions(user_id).await.unwrap();
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().all(|s| s.user_id == user_id));
        // channel is exposed on the projection and distinguishes the two
        // sessions (the text default vs. the explicit voice session above).
        let channels: std::collections::HashSet<&str> =
            sessions.iter().map(|s| s.channel.as_str()).collect();
        assert_eq!(
            channels,
            ["text", "voice"]
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_or_resume_returns_existing(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let first = repo.create_session(user_id, instance_id).await.unwrap();
        let resumed = repo.create_or_resume(user_id, instance_id).await.unwrap();
        assert_eq!(first.id, resumed.id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_user_message_idempotent_first_insert(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        let outcome = repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap();
        match outcome {
            UpsertUserOutcome::Inserted { message_id } => {
                assert_ne!(message_id, Uuid::nil());
            }
            other => panic!("expected Inserted, got {other:?}"),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn has_user_message_is_the_enqueues_own_test_for_a_retry(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();
        let other = repo.create_session(user_id, instance_id).await.unwrap();
        let id = "01J0000000000000000000000A";
        assert!(!repo.has_user_message(s.id, id).await.unwrap());

        repo.upsert_user_message_idempotent(s.id, "hello", id, "user", None)
            .await
            .unwrap();
        assert!(repo.has_user_message(s.id, id).await.unwrap());
        assert!(
            !repo.has_user_message(other.id, id).await.unwrap(),
            "the key is per session"
        );
        assert!(!repo
            .has_user_message(s.id, "01J0000000000000000000000B")
            .await
            .unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn replay_chain_lists_the_assistant_rows_in_order(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();
        let um = match repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000B",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            o => panic!("expected Inserted, got {o:?}"),
        };
        assert!(repo.replay_chain(um).await.unwrap().is_empty());
        for text in ["one", "two"] {
            repo.insert_assistant_batch(
                s.id,
                um,
                &[AssistantInsert {
                    llm_attempts: None,
                    gateway_errors: None,
                    id: Uuid::new_v4(),
                    content: text.into(),
                    assistant_action_type: "reply".into(),
                    continues_from_message_id: None,
                    truncated: false,
                    generation_id: None,
                    filter_audit: None,
                    metadata: None,
                    speaker_session_id: None,
                }],
            )
            .await
            .unwrap();
        }
        let chain = repo.replay_chain(um).await.unwrap();
        let texts: Vec<&str> = chain.iter().map(|r| r.msg.content.as_str()).collect();
        assert_eq!(texts, ["one", "two"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_user_message_idempotent_replay_after_done(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen-1").await;
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        let first = match repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            o => panic!("expected Inserted, got {o:?}"),
        };

        repo.insert_assistant_batch(
            s.id,
            first,
            &[AssistantInsert {
                llm_attempts: None,
                gateway_errors: None,
                id: Uuid::new_v4(),
                content: "hi back".into(),
                assistant_action_type: "reply".into(),
                continues_from_message_id: None,
                truncated: false,
                generation_id: Some("gen-1".into()),
                filter_audit: None,
                metadata: None,
                speaker_session_id: None,
            }],
        )
        .await
        .unwrap();

        let outcome = repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap();
        match outcome {
            UpsertUserOutcome::Replay {
                user_message_id,
                ghost,
                assistant_chain,
            } => {
                assert_eq!(user_message_id, first);
                assert!(!ghost);
                assert_eq!(assistant_chain.len(), 1);
                assert_eq!(assistant_chain[0].msg.content, "hi back");
            }
            other => panic!("expected Replay, got {other:?}"),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_user_message_idempotent_409_when_no_assistant_and_not_ghost(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        let first = match repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            o => panic!("expected Inserted, got {o:?}"),
        };

        match repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::DuplicateInProgress { user_message_id } => {
                assert_eq!(user_message_id, first);
            }
            other => panic!("expected DuplicateInProgress, got {other:?}"),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_user_message_idempotent_replay_when_ghost(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        let first = match repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            o => panic!("expected Inserted, got {o:?}"),
        };
        repo.mark_user_message_ghosted(first).await.unwrap();

        match repo
            .upsert_user_message_idempotent(
                s.id,
                "hello",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Replay {
                ghost,
                assistant_chain,
                ..
            } => {
                assert!(ghost);
                assert!(assistant_chain.is_empty());
            }
            other => panic!("expected Replay, got {other:?}"),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn resume_latest_session_returns_latest_and_bumps(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;

        // no session yet → None
        assert!(repo
            .resume_latest_session(user_id, instance_id, "text")
            .await
            .unwrap()
            .is_none());

        // two sessions with explicit last_active_at so "latest" is deterministic
        let _older = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
             VALUES ($1, $2, now() - interval '1 hour') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let newer = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
             VALUES ($1, $2, now() - interval '1 minute') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let before: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(newer)
                .fetch_one(&pool)
                .await
                .unwrap();

        let resumed = repo
            .resume_latest_session(user_id, instance_id, "text")
            .await
            .unwrap()
            .expect("resume the most-recent session");
        assert_eq!(resumed.id, newer, "must resume the most-recent session");
        assert!(
            resumed.last_active_at >= before,
            "last_active_at must be bumped"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn upsert_user_message_writes_role_user_and_no_metadata(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let outcome = repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000000A", "user", None)
            .await
            .unwrap();
        match outcome {
            UpsertUserOutcome::Inserted { .. } => {}
            other => panic!("expected Inserted, got {other:?}"),
        }
        let (role, metadata): (String, Option<serde_json::Value>) =
            sqlx::query_as("SELECT role, metadata FROM engine.chat_messages WHERE session_id = $1")
                .bind(s.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(role, "user");
        assert!(
            metadata.is_none(),
            "metadata should be NULL on plain user rows"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    #[allow(clippy::type_complexity)] // sqlx tuple query — type alias would add noise
    async fn assistant_batch_round_trips_filter_audit(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000001A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };

        let triggers = serde_json::json!({
            "random": 0.3,
            "models": ["deepseek/deepseek-v4-flash"],
            "traits": { "any": ["nsfw_boost"], "when": "absent" }
        });
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "filtered reply".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: Some(FilterAudit {
                pre_filter_content: "raw reply".into(),
                filter_model: "anthropic/claude-haiku-4.5".into(),
                filter_triggers: triggers.clone(),
                f_client_msg_id: "f_01J0000000000000000000001Z".into(),
                f_generation_id: Some("gen_filter_abc".into()),
            }),
            metadata: None,
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();

        let (content, pre_filter, filter_model, filter_triggers, f_client, f_gen): (
            String,
            Option<String>,
            Option<String>,
            Option<serde_json::Value>,
            Option<String>,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT content, pre_filter_content, filter_model, filter_triggers, \
                    f_client_msg_id, f_generation_id \
             FROM engine.chat_messages WHERE role = 'assistant' AND session_id = $1",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(content, "filtered reply");
        assert_eq!(pre_filter.as_deref(), Some("raw reply"));
        assert_eq!(filter_model.as_deref(), Some("anthropic/claude-haiku-4.5"));
        assert_eq!(filter_triggers, Some(triggers));
        assert_eq!(f_client.as_deref(), Some("f_01J0000000000000000000001Z"));
        assert_eq!(f_gen.as_deref(), Some("gen_filter_abc"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_batch_filter_audit_columns_default_null(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000002A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "plain reply".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: None,
            metadata: None,
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE role='assistant' AND session_id=$1 \
               AND pre_filter_content IS NULL AND filter_model IS NULL \
               AND filter_triggers IS NULL AND f_client_msg_id IS NULL \
               AND f_generation_id IS NULL",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn migration_0019_adds_chat_messages_columns(pool: PgPool) {
        // Probe the six new columns by name. Each query should succeed (NULL on
        // legacy rows). If any column is missing, the SELECT errors out.
        for col in [
            "metadata",
            "pre_filter_content",
            "filter_model",
            "filter_triggers",
            "f_client_msg_id",
            "f_generation_id",
        ] {
            let q = format!("SELECT {col} FROM engine.chat_messages LIMIT 0");
            sqlx::query(&q)
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("expected column {col} on engine.chat_messages: {e}"));
        }
        // The filter-audit index exists; 0019's tip-amount index was dropped
        // by the folded 0066 data migration (its replay test left with the file).
        let idx_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_indexes \
             WHERE schemaname = 'engine' \
               AND tablename = 'chat_messages' \
               AND indexname = 'chat_messages_f_client_msg_id_uidx'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(idx_count, 1, "the filter-audit index should exist");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_batch_filter_audit_with_none_generation_id_writes_null(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000003A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "filtered no gen".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: Some(FilterAudit {
                pre_filter_content: "raw".into(),
                filter_model: "anthropic/claude-haiku-4.5".into(),
                filter_triggers: serde_json::json!({}),
                f_client_msg_id: "f_01J0000000000000000000003Z".into(),
                f_generation_id: None,
            }),
            metadata: None,
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();
        let (pre_filter, f_gen): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT pre_filter_content, f_generation_id \
             FROM engine.chat_messages \
             WHERE role='assistant' AND session_id=$1",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(pre_filter.as_deref(), Some("raw"));
        assert!(
            f_gen.is_none(),
            "f_generation_id should be NULL when None inside Some(FilterAudit)"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_batch_filter_triggers_json_null_persists_as_sql_null(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000004A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        // Empty-trigger case: filter ran (filter_model set) but no predicates
        // fired, so filter_triggers is JSON null → must land as SQL NULL.
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "filtered empty-trigger".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: Some(FilterAudit {
                pre_filter_content: "raw".into(),
                filter_model: "anthropic/claude-haiku-4.5".into(),
                filter_triggers: serde_json::Value::Null,
                f_client_msg_id: "f_01J0000000000000000000004Z".into(),
                f_generation_id: None,
            }),
            metadata: None,
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();
        // filter_triggers IS NULL (SQL NULL), but filter_model IS NOT NULL —
        // the "filter ran with no predicates" signal.
        let (triggers_is_null, model_is_set): (bool, bool) = sqlx::query_as(
            "SELECT filter_triggers IS NULL, filter_model IS NOT NULL \
             FROM engine.chat_messages \
             WHERE role='assistant' AND session_id=$1",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(triggers_is_null, "JSON null must persist as SQL NULL");
        assert!(
            model_is_set,
            "filter_model retained as the filter-ran signal"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_batch_persists_metadata_with_prompt_traits(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000004A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        let metadata = serde_json::json!({ "prompt_traits": ["nsfw_boost", "tsundere"] });
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "hi".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: None,
            metadata: Some(metadata.clone()),
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();
        let m: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT metadata FROM engine.chat_messages \
             WHERE role='assistant' AND session_id=$1",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(m, Some(metadata));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_batch_metadata_default_null(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000005A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "hi".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: None,
            metadata: None,
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();
        let m: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT metadata FROM engine.chat_messages \
             WHERE role='assistant' AND session_id=$1",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(m.is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_batch_persists_metadata_with_tier(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen_chat_xyz").await;
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000006A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        let metadata = serde_json::json!({
            "prompt_traits": ["nsfw_boost"],
            "tier": "gold"
        });
        let row = AssistantInsert {
            llm_attempts: None,
            gateway_errors: None,
            id: Uuid::new_v4(),
            content: "hi".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: Some("gen_chat_xyz".into()),
            filter_audit: None,
            metadata: Some(metadata.clone()),
            speaker_session_id: None,
        };
        repo.insert_assistant_batch(s.id, user_msg_id, &[row])
            .await
            .unwrap();
        let m: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT metadata FROM engine.chat_messages \
             WHERE role='assistant' AND session_id=$1",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(m, Some(metadata));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_user_input_rewrite_stamps_audit_keeps_content(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let session = throwaway_session(&pool).await;
        let umid = match repo
            .upsert_user_message_idempotent(
                session.id,
                "1111",
                "01J0000000000000000000000A",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => unreachable!(),
        };

        repo.set_user_input_rewrite(
            umid,
            "那你平常都怎么放松呀？",
            "fast/in",
            Some("meaningless digits"),
            Some("gen-x"),
        )
        .await
        .unwrap();

        let (content, pre, model, triggers, fgen): (
            String,
            Option<String>,
            Option<String>,
            Option<serde_json::Value>,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT content, pre_filter_content, filter_model, filter_triggers, f_generation_id \
             FROM engine.chat_messages WHERE id = $1",
        )
        .bind(umid)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(content, "1111", "original content must be preserved");
        assert_eq!(pre.as_deref(), Some("那你平常都怎么放松呀？"));
        assert_eq!(model.as_deref(), Some("fast/in"));
        assert_eq!(
            triggers,
            Some(serde_json::json!({"reason": "meaningless digits"}))
        );
        assert_eq!(fgen.as_deref(), Some("gen-x"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_user_input_rewrite_blank_reason_leaves_triggers_null(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let session = throwaway_session(&pool).await;
        let umid = match repo
            .upsert_user_message_idempotent(
                session.id,
                "????",
                "01J0000000000000000000000B",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => unreachable!(),
        };
        repo.set_user_input_rewrite(umid, "你今天过得怎么样？", "fast/in", Some("  "), None)
            .await
            .unwrap();
        let triggers: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT filter_triggers FROM engine.chat_messages WHERE id = $1")
                .bind(umid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            triggers.is_none(),
            "blank reason → SQL NULL filter_triggers"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_assistant_batch_round_trips_llm_attempts_and_gateway_errors(pool: PgPool) {
        let attempts = serde_json::json!([{
            "task": "chat_companion",
            "model": "x-ai/grok-4.20",
            "http_status": 529,
            "provider_code": "529",
            "message": "code=529: Overloaded"
        }]);
        let gateway = serde_json::json!([{
            "task": "chat_companion",
            "kind": "chain_exhausted",
            "message": "all candidates failed"
        }]);

        let session = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        // user_message_id is FK-referenced since 0058.
        let driving = crate::testutil::seed_chat_message(&pool, session.id).await;
        let id = Uuid::new_v4();
        repo.insert_assistant_batch(
            session.id,
            driving,
            &[AssistantInsert {
                id,
                content: "hi".into(),
                assistant_action_type: "reply".into(),
                continues_from_message_id: None,
                truncated: false,
                generation_id: None,
                filter_audit: None,
                metadata: None,
                llm_attempts: Some(attempts.clone()),
                gateway_errors: Some(gateway.clone()),
                speaker_session_id: None,
            }],
        )
        .await
        .unwrap();

        let (got_a, got_g): (Option<serde_json::Value>, Option<serde_json::Value>) =
            sqlx::query_as(
                "SELECT llm_attempts, gateway_errors FROM engine.chat_messages WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(got_a.unwrap()[0]["http_status"], 529);
        assert_eq!(got_g.unwrap()[0]["kind"], "chain_exhausted");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_user_llm_failures_stamps_the_user_row_only(pool: PgPool) {
        // The input filter rewrites the user message, so its failures belong on
        // the user row — where its success audit already lives.
        let repo = ChatRepo { pool: &pool };
        let session = throwaway_session(&pool).await;
        let umid = match repo
            .upsert_user_message_idempotent(
                session.id,
                "hello",
                "01J0000000000000000000000C",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => unreachable!(),
        };

        let attempts = serde_json::json!([{
            "task": "chat_input_filter",
            "model": "infilt/primary",
            "http_status": 429,
            "message": "code=429: rate limited"
        }]);
        repo.set_user_llm_failures(umid, Some(attempts), None)
            .await
            .unwrap();

        let (content, got): (String, Option<serde_json::Value>) =
            sqlx::query_as("SELECT content, llm_attempts FROM engine.chat_messages WHERE id = $1")
                .bind(umid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(content, "hello", "content must be untouched");
        assert_eq!(got.unwrap()[0]["task"], "chat_input_filter");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_row_exposes_metadata_column(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        let meta = serde_json::json!({ "image_url": "https://x/y.png" });
        repo.upsert_user_message_idempotent(
            s.id,
            "hi",
            "01J0000000000000000000000A",
            "user",
            Some(&meta),
        )
        .await
        .unwrap();

        let rows = repo.history(s.id, 10, 0).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].metadata.as_ref().unwrap()["image_url"],
            "https://x/y.png"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_user_image_vision_merges_and_preserves(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();

        let seed = serde_json::json!({ "image_url": "https://x/y.png" });
        let outcome = repo
            .upsert_user_message_idempotent(
                s.id,
                "",
                "01J000000000000000000VISION",
                "user",
                Some(&seed),
            )
            .await
            .unwrap();
        let uid = match outcome {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        let vision = serde_json::json!({
            "description": "a cat", "ocr_text": "", "people": "", "scene": "indoors"
        });
        repo.set_user_image_vision(uid, &vision, "vision-model", Some("gen-1"))
            .await
            .unwrap();

        let rows = repo.history(s.id, 10, 0).await.unwrap();
        let meta = rows[0].metadata.as_ref().unwrap();
        assert_eq!(meta["image_url"], "https://x/y.png"); // preserved
        assert_eq!(meta["vision"]["description"], "a cat");
        assert_eq!(meta["vision_model"], "vision-model");
        assert_eq!(meta["vision_generation_id"], "gen-1");
        assert_eq!(rows[0].content, ""); // untouched
    }

    async fn gift_row(pool: &PgPool, session_id: Uuid, action: serde_json::Value) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', '', jsonb_build_object('tier', 'gold', 'action', $2::jsonb)) \
             RETURNING id",
        )
        .bind(session_id)
        .bind(action)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn items_of(pool: &PgPool) -> Vec<(String, String, String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT kind, name, source, user_message_id \
             FROM engine.persona_instance_items ORDER BY created_at",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// Spec 2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md
    /// §2: an accepted `break_up` moves the status and lands chemistry in
    /// tier −1 in the one write, and says whether the felt tier fell; a
    /// refused one, and an answer that settles no status, cost nothing.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_accepted_break_up_costs_chemistry_and_reports_the_fall(pool: PgPool) {
        use crate::affinity::AffinityRepo;
        use eros_engine_core::affinity::AffinityTuning;
        use eros_engine_core::relationship::{RelationshipStatus, StatusAsk};
        use eros_engine_core::types::ActionResponse;
        let tuning = AffinityTuning::default();
        let repo = ChatRepo { pool: &pool };
        // (chemistry on both axes, the answer, whether a status ask rides on
        //  it) → (the fall reported, the status after, the chemistry after).
        for (chemistry, response, asks, fell, status, after) in [
            (
                0.7,
                ActionResponse::Accept,
                true,
                true,
                RelationshipStatus::Ex,
                -0.075,
            ),
            (
                0.1,
                ActionResponse::Accept,
                true,
                false,
                RelationshipStatus::Ex,
                -0.075,
            ),
            (
                -0.2,
                ActionResponse::Accept,
                true,
                false,
                RelationshipStatus::Ex,
                -0.2,
            ),
            (
                0.7,
                ActionResponse::Refuse,
                true,
                false,
                RelationshipStatus::Dating,
                0.7,
            ),
            (
                0.7,
                ActionResponse::Accept,
                false,
                false,
                RelationshipStatus::Dating,
                0.7,
            ),
        ] {
            let s = throwaway_session(&pool).await;
            let instance_id = s.instance_id.unwrap();
            AffinityRepo { pool: &pool }
                .load_or_create(s.id, s.user_id, instance_id)
                .await
                .unwrap();
            sqlx::query(
                "UPDATE engine.companion_affinity \
                    SET relationship_status = 'dating', intimacy = $2, tension = $2 \
                  WHERE session_id = $1",
            )
            .bind(s.id)
            .bind(chemistry)
            .execute(&pool)
            .await
            .unwrap();
            let id = gift_row(&pool, s.id, serde_json::json!({"type": "break_up"})).await;

            let reported = repo
                .set_action_response(
                    id,
                    response,
                    eros_engine_core::types::DecidedBy::Judge,
                    instance_id,
                    None,
                    None,
                    asks.then_some((s.id, StatusAsk::BreakUp, &tuning)),
                    None,
                )
                .await
                .unwrap();

            let what = format!("{chemistry} {response:?} asks={asks}");
            assert_eq!(reported.chem_fell, fell, "{what}");
            let a = AffinityRepo { pool: &pool }
                .load(s.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(a.relationship.status, status, "{what}");
            assert_eq!((a.intimacy, a.tension), (after, after), "{what}");
            let stored: String = sqlx::query_scalar(
                "SELECT metadata -> 'action' ->> 'response' FROM engine.chat_messages WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(stored, response.as_str(), "{what}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_accepted_gift_adds_one_item_and_a_refusal_removes_it(pool: PgPool) {
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "gift", "kind": "clothing", "name": "红色旗袍"}),
        )
        .await;
        let repo = ChatRepo { pool: &pool };

        repo.set_action_response(
            id,
            ActionResponse::Accept,
            eros_engine_core::types::DecidedBy::Judge,
            s.instance_id.unwrap(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        repo.set_action_response(
            id,
            ActionResponse::Accept,
            eros_engine_core::types::DecidedBy::Judge,
            s.instance_id.unwrap(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            items_of(&pool).await,
            vec![(
                "clothing".to_string(),
                "红色旗袍".to_string(),
                "gift".to_string(),
                Some(id)
            )],
            "accepting twice (a re-driven turn) adds one item"
        );
        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(meta["action"]["response"], "accept");
        assert_eq!(meta["tier"], "gold", "other metadata keys survive");

        repo.set_action_response(
            id,
            ActionResponse::Refuse,
            eros_engine_core::types::DecidedBy::Judge,
            s.instance_id.unwrap(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(
            items_of(&pool).await.is_empty(),
            "a flip to refuse removes it"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_non_gift_action_touches_no_item(pool: PgPool) {
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(&pool, s.id, serde_json::json!({"type": "kiss"})).await;
        ChatRepo { pool: &pool }
            .set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert!(items_of(&pool).await.is_empty());
    }

    async fn fame_rows(pool: &PgPool, user_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.user_metadata WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    /// Spec 2026-12-19-fame-design.md §4: the answer stored on the user's row
    /// moves the user's fame in the same transaction.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_accepted_action_raises_the_users_fame(pool: PgPool) {
        use crate::user_metadata::UserMetadataRepo;
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(&pool, s.id, serde_json::json!({"type": "hug"})).await;

        ChatRepo { pool: &pool }
            .set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                Some(0.02),
            )
            .await
            .unwrap();

        let fame = UserMetadataRepo { pool: &pool }
            .fame(s.user_id)
            .await
            .unwrap();
        assert!(near(fame, 0.02), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_refused_action_lowers_it(pool: PgPool) {
        use crate::user_metadata::UserMetadataRepo;
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(&pool, s.id, serde_json::json!({"type": "hug"})).await;

        ChatRepo { pool: &pool }
            .set_action_response(
                id,
                ActionResponse::Refuse,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                Some(0.02),
            )
            .await
            .unwrap();

        let fame = UserMetadataRepo { pool: &pool }
            .fame(s.user_id)
            .await
            .unwrap();
        assert!(near(fame, -0.01), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_action_without_a_value_moves_nothing(pool: PgPool) {
        use crate::user_metadata::UserMetadataRepo;
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "tip", "amount_usd": 5.0}),
        )
        .await;

        for response in [ActionResponse::Accept, ActionResponse::Refuse] {
            ChatRepo { pool: &pool }
                .set_action_response(
                    id,
                    response,
                    eros_engine_core::types::DecidedBy::Judge,
                    s.instance_id.unwrap(),
                    None,
                    None,
                    None,
                    None,
                )
                .await
                .unwrap();
        }

        assert_eq!(
            UserMetadataRepo { pool: &pool }
                .fame(s.user_id)
                .await
                .unwrap(),
            0.0
        );
        assert_eq!(fame_rows(&pool, s.user_id).await, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn storing_the_answer_twice_counts_once(pool: PgPool) {
        use crate::user_metadata::UserMetadataRepo;
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(&pool, s.id, serde_json::json!({"type": "hug"})).await;
        let repo = ChatRepo { pool: &pool };

        for _ in 0..2 {
            repo.set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                Some(0.02),
            )
            .await
            .unwrap();
        }

        let fame = UserMetadataRepo { pool: &pool }
            .fame(s.user_id)
            .await
            .unwrap();
        assert!(near(fame, 0.02), "{fame}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn fame_is_shared_across_a_users_sessions(pool: PgPool) {
        use crate::user_metadata::UserMetadataRepo;
        use eros_engine_core::types::ActionResponse;
        let owner = Uuid::new_v4();
        let repo = ChatRepo { pool: &pool };
        let mut sessions = Vec::new();
        for _ in 0..2 {
            let instance = seed_persona_instance(&pool, owner).await;
            sessions.push(repo.create_session(owner, instance).await.unwrap());
        }
        let (a, b) = (&sessions[0], &sessions[1]);
        assert_ne!(a.instance_id, b.instance_id);
        let accepted = gift_row(&pool, a.id, serde_json::json!({"type": "hug"})).await;
        let refused = gift_row(&pool, b.id, serde_json::json!({"type": "hug"})).await;

        repo.set_action_response(
            accepted,
            ActionResponse::Accept,
            eros_engine_core::types::DecidedBy::Judge,
            a.instance_id.unwrap(),
            None,
            None,
            None,
            Some(0.02),
        )
        .await
        .unwrap();
        repo.set_action_response(
            refused,
            ActionResponse::Refuse,
            eros_engine_core::types::DecidedBy::Judge,
            b.instance_id.unwrap(),
            None,
            None,
            None,
            Some(0.02),
        )
        .await
        .unwrap();

        let fame = UserMetadataRepo { pool: &pool }.fame(owner).await.unwrap();
        assert!(near(fame, 0.01), "{fame}");
        assert_eq!(fame_rows(&pool, owner).await, 1);
    }

    /// A together action's turn at a fixed, microsecond-aligned instant.
    fn together_at() -> DateTime<Utc> {
        use chrono::TimeZone;
        Utc.with_ymd_and_hms(2026, 11, 20, 12, 0, 0).unwrap()
    }

    /// An event of `kind` from `from` to `to`, written directly.
    async fn put_event(
        pool: &PgPool,
        s: &ChatSession,
        kind: &str,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, $3, $3, $4, $5) RETURNING id",
        )
        .bind(s.instance_id.unwrap())
        .bind(s.id)
        .bind(kind)
        .bind(from)
        .bind(to)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn event_span(pool: &PgPool, id: Uuid) -> (DateTime<Utc>, DateTime<Utc>) {
        sqlx::query_as("SELECT started_at, ends_at FROM engine.persona_events WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// `(event_key, started_at, ends_at)` of every event of `kind`.
    async fn events_of(pool: &PgPool, kind: &str) -> Vec<(String, DateTime<Utc>, DateTime<Utc>)> {
        sqlx::query_as(
            "SELECT event_key, started_at, ends_at FROM engine.persona_events WHERE kind = $1",
        )
        .bind(kind)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// An accepted together action places its event with her answer: the
    /// incident under way ends there, a background keeps going, and a second
    /// write of the same turn places nothing (spec 2026-11-20-together-
    /// actions-state-in-picture-and-genome-routes-design.md §5).
    #[sqlx::test(migrations = "./migrations")]
    async fn an_accepted_together_action_places_its_event_once(pool: PgPool) {
        use crate::events::NewEvent;
        use eros_engine_core::events::EventKind;
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let instance = s.instance_id.unwrap();
        let t = together_at();
        let m = chrono::Duration::minutes;
        let incident = put_event(&pool, &s, "reading", t - m(10), t + m(50)).await;
        let trip = put_event(&pool, &s, "short_trip", t - m(600), t + m(2000)).await;
        let id = gift_row(&pool, s.id, serde_json::json!({"type": "shower_together"})).await;
        let key = format!("action:{id}:showering_together");
        let repo = ChatRepo { pool: &pool };

        for (at, retry) in [(t, false), (t + m(1), true)] {
            let place = NewEvent {
                instance_id: instance,
                session_id: s.id,
                event_key: &key,
                kind: EventKind::ShoweringTogether,
                started_at: at,
                ends_at: at + m(30),
            };
            repo.set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                instance,
                None,
                Some(&place),
                None,
                None,
            )
            .await
            .unwrap_or_else(|e| panic!("retry={retry}: {e}"));
        }

        assert_eq!(
            events_of(&pool, "showering_together").await,
            vec![(key, t, t + m(30))],
            "one row, uncut by the second write"
        );
        assert_eq!(event_span(&pool, incident).await, (t - m(10), t));
        assert_eq!(event_span(&pool, trip).await, (t - m(600), t + m(2000)));
        let response: String = sqlx::query_scalar(
            "SELECT metadata->'action'->>'response' FROM engine.chat_messages WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(response, "accept");
    }

    /// A refusal places nothing, and neither does an accept while a date of
    /// the instance has not ended: its `on_a_date` is left as it is.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_refused_or_dated_together_action_places_nothing(pool: PgPool) {
        use crate::events::NewEvent;
        use eros_engine_core::events::EventKind;
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let instance = s.instance_id.unwrap();
        let t = together_at();
        let m = chrono::Duration::minutes;
        let repo = ChatRepo { pool: &pool };
        let place = |key: &'static str| NewEvent {
            instance_id: instance,
            session_id: s.id,
            event_key: key,
            kind: EventKind::SaunaTogether,
            started_at: t,
            ends_at: t + m(60),
        };

        let refused = gift_row(&pool, s.id, serde_json::json!({"type": "sauna_together"})).await;
        repo.set_action_response(
            refused,
            ActionResponse::Refuse,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            Some(&place("refused")),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(events_of(&pool, "sauna_together").await.is_empty());

        let date = put_event(&pool, &s, "on_a_date", t - m(10), t + m(50)).await;
        let dated = gift_row(&pool, s.id, serde_json::json!({"type": "sauna_together"})).await;
        repo.set_action_response(
            dated,
            ActionResponse::Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            Some(&place("dated")),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(events_of(&pool, "sauna_together").await.is_empty());
        assert_eq!(event_span(&pool, date).await, (t - m(10), t + m(50)));
        let response: String = sqlx::query_scalar(
            "SELECT metadata->'action'->>'response' FROM engine.chat_messages WHERE id = $1",
        )
        .bind(dated)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(response, "accept", "her answer is stored all the same");
    }

    /// Spec 2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-
    /// custom-together-design.md §8.3; spec 2026-12-05-fkk-and-thrill-moves-
    /// design.md §5.3: an accepted together action places a row that points
    /// at the user's own message, a `custom_together`'s and a
    /// `jog_together`'s alike.
    #[sqlx::test(migrations = "./migrations")]
    async fn an_accepted_custom_together_points_at_the_user_row(pool: PgPool) {
        use crate::events::NewEvent;
        use eros_engine_core::events::EventKind;
        use eros_engine_core::types::ActionResponse::Accept;
        let s = throwaway_session(&pool).await;
        let instance = s.instance_id.unwrap();
        let t = together_at();
        let m = chrono::Duration::minutes;
        let repo = ChatRepo { pool: &pool };
        let message_of = |kind: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Option<Uuid>>(
                    "SELECT message_id FROM engine.persona_events WHERE kind = $1",
                )
                .bind(kind)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };

        let custom = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "custom_together", "text": "去海边放烟花"}),
        )
        .await;
        let key = format!("action:{custom}:custom_together");
        let place = NewEvent {
            instance_id: instance,
            session_id: s.id,
            event_key: &key,
            kind: EventKind::CustomTogether,
            started_at: t,
            ends_at: t + m(60),
        };
        // A second write of the same turn changes nothing.
        for _ in 0..2 {
            repo.set_action_response(
                custom,
                Accept,
                eros_engine_core::types::DecidedBy::Judge,
                instance,
                None,
                Some(&place),
                None,
                None,
            )
            .await
            .unwrap();
        }
        assert_eq!(
            events_of(&pool, "custom_together").await,
            vec![(key, t, t + m(60))]
        );
        assert_eq!(message_of("custom_together").await, Some(custom));

        // The next turn's `jog_together` ends it, and points at its own message.
        let jog = gift_row(&pool, s.id, serde_json::json!({"type": "jog_together"})).await;
        let jog_key = format!("action:{jog}:jogging_together");
        repo.set_action_response(
            jog,
            Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            Some(&NewEvent {
                instance_id: instance,
                session_id: s.id,
                event_key: &jog_key,
                kind: EventKind::JoggingTogether,
                started_at: t + m(5),
                ends_at: t + m(65),
            }),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(message_of("jogging_together").await, Some(jog));
        assert_eq!(
            message_of("custom_together").await,
            Some(custom),
            "the earlier row keeps its pointer"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn accepted_give_and_kiss_write_journal_rows_refuse_writes_none(pool: PgPool) {
        use chrono_tz::Asia::Tokyo;
        use eros_engine_core::types::ActionResponse::{Accept, Refuse};
        let s = throwaway_session(&pool).await;
        let instance = s.instance_id.unwrap();
        let repo = ChatRepo { pool: &pool };
        // (dedup key, kind, summary, message) in write order.
        let journal = || async {
            sqlx::query_as::<_, (String, String, String, Option<Uuid>)>(
                "SELECT dedup_key, kind, summary, message_id \
                 FROM engine.relationship_journal \
                 WHERE instance_id = $1 ORDER BY created_at, id",
            )
            .bind(instance)
            .fetch_all(&pool)
            .await
            .unwrap()
        };
        let named_give = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2}),
        )
        .await;
        let plain_give = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "give", "item": "food", "quantity": 1}),
        )
        .await;
        let dress = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "gift", "kind": "clothing", "name": "红色旗袍"}),
        )
        .await;
        let tip = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "tip", "amount_usd": 5.0}),
        )
        .await;
        let kiss = gift_row(&pool, s.id, serde_json::json!({"type": "kiss"})).await;
        let later_kiss = gift_row(&pool, s.id, serde_json::json!({"type": "kiss"})).await;
        let hug = gift_row(&pool, s.id, serde_json::json!({"type": "hug"})).await;
        let custom = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "custom", "text": "wave"}),
        )
        .await;
        let malformed = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "gift", "kind": "shoes", "name": "高跟鞋"}),
        )
        .await;
        let no_action: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', 'hi', '{\"tier\":\"gold\"}'::jsonb) RETURNING id",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // A refusal, a gesture the journal skips, a malformed gift and a row
        // without an action leave nothing.
        for (id, response) in [
            (named_give, Refuse),
            (kiss, Refuse),
            (hug, Accept),
            (custom, Accept),
            (malformed, Accept),
            (no_action, Accept),
        ] {
            repo.set_action_response(
                id,
                response,
                eros_engine_core::types::DecidedBy::Judge,
                instance,
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        }
        assert!(journal().await.is_empty());

        // A re-driven turn accepts the same give twice: one row.
        for _ in 0..2 {
            repo.set_action_response(
                named_give,
                Accept,
                eros_engine_core::types::DecidedBy::Judge,
                instance,
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        }
        repo.set_action_response(
            plain_give,
            Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        repo.set_action_response(
            dress,
            Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        repo.set_action_response(
            tip,
            Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let day_before = crate::journal::local_date(Utc::now(), Some(Tokyo));
        repo.set_action_response(
            kiss,
            Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            Some(Tokyo),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let day_after = crate::journal::local_date(Utc::now(), Some(Tokyo));
        // Only the first accepted kiss counts.
        repo.set_action_response(
            later_kiss,
            Accept,
            eros_engine_core::types::DecidedBy::Judge,
            instance,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let row = |key: String, kind: &str, summary: &str, message: Uuid| {
            (key, kind.to_string(), summary.to_string(), Some(message))
        };
        assert_eq!(
            journal().await,
            vec![
                row(
                    format!("gift:{named_give}"),
                    "gift",
                    "用户送了你威士忌",
                    named_give
                ),
                row(
                    format!("gift:{plain_give}"),
                    "gift",
                    "用户送了你一份礼物",
                    plain_give
                ),
                row(format!("gift:{dress}"), "gift", "用户送了你红色旗袍", dress),
                row(format!("gift:{tip}"), "gift", "用户给了你打赏", tip),
                row(
                    "first_intimacy:real".to_string(),
                    "first_intimacy",
                    "用户亲了你，你接受了",
                    kiss
                ),
            ]
        );
        let (on, source, realm, recurrence): (chrono::NaiveDate, String, String, String) =
            sqlx::query_as(
                "SELECT occurred_on, source, realm, recurrence \
                 FROM engine.relationship_journal WHERE dedup_key = 'first_intimacy:real'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!((day_before..=day_after).contains(&on), "dated {on}");
        assert_eq!(
            (source.as_str(), realm.as_str(), recurrence.as_str()),
            ("engine", "real", "none")
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_malformed_stored_gift_still_records_the_response(pool: PgPool) {
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        for action in [
            serde_json::json!({"type": "gift", "kind": "shoes", "name": "高跟鞋"}),
            serde_json::json!({"type": "gift", "kind": "item"}),
        ] {
            let id = gift_row(&pool, s.id, action).await;
            repo.set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                None,
            )
            .await
            .expect("a malformed gift must not fail the write");
            let r: Option<String> = sqlx::query_scalar(
                "SELECT metadata #>> '{action,response}' FROM engine.chat_messages WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(r.as_deref(), Some("accept"));
        }
        assert!(items_of(&pool).await.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_gift_item_outlives_its_message_and_dies_with_its_instance(pool: PgPool) {
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id = gift_row(
            &pool,
            s.id,
            serde_json::json!({"type": "gift", "kind": "item", "name": "摩托车"}),
        )
        .await;
        ChatRepo { pool: &pool }
            .set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            items_of(&pool).await,
            vec![(
                "item".to_string(),
                "摩托车".to_string(),
                "gift".to_string(),
                None
            )]
        );
        sqlx::query("DELETE FROM engine.persona_instances WHERE id = $1")
            .bind(s.instance_id.unwrap())
            .execute(&pool)
            .await
            .unwrap();
        assert!(items_of(&pool).await.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_image_meta_merge(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        // minimal session + user row + assistant row
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo.create_session(user_id, instance_id).await.unwrap();
        let u = match repo
            .upsert_user_message_idempotent(
                s.id,
                "hi",
                "client-msg-id-abcdefghij012345",
                "user",
                None,
            )
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            _ => panic!(),
        };
        let aid = Uuid::new_v4();
        repo.insert_assistant_batch(
            s.id,
            u,
            &[AssistantInsert {
                llm_attempts: None,
                gateway_errors: None,
                id: aid,
                content: String::new(),
                assistant_action_type: "reply".into(),
                continues_from_message_id: None,
                truncated: false,
                generation_id: None,
                filter_audit: None,
                metadata: None,
                speaker_session_id: None,
            }],
        )
        .await
        .unwrap();

        let image = serde_json::json!({"prompt":"a cat","style":"realistic","model":"img-a"});
        repo.merge_assistant_image_meta(s.id, aid, &image)
            .await
            .unwrap();

        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(aid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(meta["image"]["prompt"], "a cat");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn merge_assistant_metadata_key_writes_under_named_key(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let user_msg_id = match repo
            .upsert_user_message_idempotent(s.id, "hi", "01J0000000000000000000002A", "user", None)
            .await
            .unwrap()
        {
            UpsertUserOutcome::Inserted { message_id } => message_id,
            other => panic!("{other:?}"),
        };
        let msg_id = Uuid::new_v4();
        repo.insert_assistant_batch(
            s.id,
            user_msg_id,
            &[AssistantInsert {
                llm_attempts: None,
                gateway_errors: None,
                id: msg_id,
                content: "fell through to text".into(),
                assistant_action_type: "reply".into(),
                continues_from_message_id: None,
                truncated: false,
                generation_id: None,
                filter_audit: None,
                metadata: None,
                speaker_session_id: None,
            }],
        )
        .await
        .unwrap();

        let value = serde_json::json!({ "prompt": "a selfie", "attempts": [] });
        repo.merge_assistant_metadata_key(s.id, msg_id, "image_failed", &value)
            .await
            .unwrap();

        let meta: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(msg_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let meta = meta.unwrap();
        assert_eq!(meta["image_failed"]["prompt"], "a selfie");

        // Wrong session must not write (IDOR guard).
        repo.merge_assistant_metadata_key(Uuid::new_v4(), msg_id, "x", &serde_json::json!(1))
            .await
            .unwrap();
        let meta2: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(msg_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let meta2 = meta2.unwrap();
        assert!(
            meta2.get("x").is_none(),
            "cross-session write must be a no-op"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn channel_column_accepts_voice_and_null_rejects_other(pool: PgPool) {
        // Minimal session to satisfy FKs.
        let session_id = throwaway_session(&pool).await.id;

        // NULL channel (default) — ok.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content) VALUES ($1, 'user', 'a')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        // 'voice' — ok.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel) VALUES ($1, 'user', 'b', 'voice')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        // 'bogus' — rejected by CHECK.
        let err = sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel) VALUES ($1, 'user', 'c', 'bogus')",
        )
        .bind(session_id)
        .execute(&pool)
        .await;
        assert!(
            err.is_err(),
            "channel = 'bogus' must violate the CHECK constraint"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn voice_inserts_are_marked_and_idempotent(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen-1").await;
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };

        // User insert: idempotent on client_msg_id.
        let cmid = "01J9000000000000000000VOICE";
        let u1 = match repo
            .insert_voice_user_message(session_id, "hello", cmid, None)
            .await
            .unwrap()
        {
            VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };
        match repo
            .insert_voice_user_message(session_id, "hello again", cmid, None)
            .await
            .unwrap()
        {
            VoiceUserInsert::Duplicate(id) => {
                assert_eq!(id, u1, "same client_msg_id must return the same row id");
            }
            other => panic!("expected Duplicate, got {other:?}"),
        }

        let (role, channel): (String, Option<String>) =
            sqlx::query_as("SELECT role, channel FROM engine.chat_messages WHERE id = $1")
                .bind(u1)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(role, "user");
        assert_eq!(channel.as_deref(), Some("voice"));

        // Assistant insert.
        let aid: Uuid = ulid::Ulid::new().into();
        repo.insert_voice_assistant_message(
            session_id,
            u1,
            aid,
            "hi there",
            Some("gen-1"),
            false,
            Some(&serde_json::json!({"affinity_scope": "both"})),
            None,
            None,
        )
        .await
        .unwrap();
        let (role, aat, channel, scope): (String, Option<String>, Option<String>, Option<String>) =
            sqlx::query_as(
                "SELECT role, assistant_action_type, channel, metadata->>'affinity_scope' \
                 FROM engine.chat_messages WHERE id = $1",
            )
            .bind(aid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(role, "assistant");
        assert_eq!(aat.as_deref(), Some("reply"));
        assert_eq!(channel.as_deref(), Some("voice"));
        assert_eq!(scope.as_deref(), Some("both"));

        // history() returns both, chronologically, and content survives.
        let h = repo.history(session_id, 10, 0).await.unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].role, "user");
        assert_eq!(h[1].role, "assistant");
        assert_eq!(h[1].content, "hi there");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn voice_user_insert_writes_metadata_verbatim(pool: PgPool) {
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };

        let raw = serde_json::json!({
            "affinity_scope_raw": "full",
            "memory_scope_raw": "none",
        });
        let id = match repo
            .insert_voice_user_message(session_id, "hi", "01J9RAWMETA000000000000001", Some(&raw))
            .await
            .unwrap()
        {
            VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };
        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(meta, raw, "metadata must be written verbatim");

        // None ⇒ SQL NULL, same shape as every pre-existing voice user row.
        let id2 = match repo
            .insert_voice_user_message(session_id, "hi", "01J9RAWMETA000000000000002", None)
            .await
            .unwrap()
        {
            VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };
        let is_null: bool =
            sqlx::query_scalar("SELECT metadata IS NULL FROM engine.chat_messages WHERE id = $1")
                .bind(id2)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(is_null, "no raw fields ⇒ metadata stays NULL");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn voice_insert_duplicate_against_a_text_tip_row_is_not_500(pool: PgPool) {
        // A voice request reusing a client_msg_id that already exists on a
        // text-channel tip row must be classified as Duplicate (→ 409), not
        // error out with RowNotFound (→ 500). The unique index is
        // channel-agnostic, so the conflict-recovery SELECT must not filter.
        let session_id = throwaway_session(&pool).await.id;
        let cmid = "01J9000000000000000000GIFT1";
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, client_msg_id, metadata) \
             VALUES ($1, 'user', '', $2, '{\"action\": {\"type\": \"tip\", \"amount_usd\": 20.0}}'::jsonb)",
        )
        .bind(session_id)
        .bind(cmid)
        .execute(&pool)
        .await
        .unwrap();

        let repo = ChatRepo { pool: &pool };
        // Must NOT panic (no RowNotFound → no 500); must be Duplicate.
        let out = repo
            .insert_voice_user_message(session_id, "hi", cmid, None)
            .await
            .unwrap();
        assert!(
            matches!(out, VoiceUserInsert::Duplicate(_)),
            "voice insert colliding with a text tip row must be Duplicate, got {out:?}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn voice_user_insert_bumps_last_active_at(pool: PgPool) {
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };

        // Backdate so the bump is unambiguous regardless of clock resolution.
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '1 hour' \
             WHERE id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let before: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        let out = repo
            .insert_voice_user_message(session_id, "hi", "01J9000000000000000000BUMP1", None)
            .await
            .unwrap();
        assert!(
            matches!(out, VoiceUserInsert::Inserted(_)),
            "expected Inserted, got {out:?}"
        );

        let after: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            after > before,
            "a fresh voice user insert must bump last_active_at"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn voice_user_insert_duplicate_does_not_bump_last_active_at(pool: PgPool) {
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };
        let cmid = "01J9000000000000000000BUMP2";

        let first = match repo
            .insert_voice_user_message(session_id, "hi", cmid, None)
            .await
            .unwrap()
        {
            VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // Backdate so a stray bump on the duplicate branch would be visible.
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '1 hour' \
             WHERE id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let before: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        let out = repo
            .insert_voice_user_message(session_id, "hi again", cmid, None)
            .await
            .unwrap();
        match out {
            VoiceUserInsert::Duplicate(id) => assert_eq!(id, first),
            other => panic!("expected Duplicate, got {other:?}"),
        }

        let after: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            after, before,
            "a duplicate voice user insert must NOT bump last_active_at (would reorder \
             sibling-session selection for a replayed client_msg_id)"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn voice_assistant_insert_bumps_last_active_at(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen-1").await;
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };

        let user_message_id = match repo
            .insert_voice_user_message(session_id, "hi", "01J9000000000000000000BUMP3", None)
            .await
            .unwrap()
        {
            VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // Backdate so the assistant-insert bump is unambiguous.
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '1 hour' \
             WHERE id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let before: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        let aid: Uuid = ulid::Ulid::new().into();
        repo.insert_voice_assistant_message(
            session_id,
            user_message_id,
            aid,
            "hi there",
            Some("gen-1"),
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let after: DateTime<Utc> =
            sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            after > before,
            "a voice assistant insert must bump last_active_at"
        );
    }

    /// Seeds a fresh voice session plus its one user turn via the real store
    /// methods (`throwaway_session` + `insert_voice_user_message`) rather than
    /// duplicating their genome/instance/session SQL inline.
    async fn seed_voice_turn(pool: &PgPool, content: &str) -> (Uuid, Uuid) {
        let session_id = throwaway_session(pool).await.id;
        let repo = ChatRepo { pool };
        let user_mid = match repo
            .insert_voice_user_message(
                session_id,
                content,
                &format!("cmid-{}", Uuid::new_v4()),
                None,
            )
            .await
            .unwrap()
        {
            VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };
        (session_id, user_mid)
    }

    /// Generator-vs-generator race, no interrupt marker involved: e.g. an
    /// orphaned generator from a dead connection is still alive (TCP
    /// retransmission keeps it going for tens of seconds) when the client's
    /// retry lands its OWN generator for the same turn. Migration 0041 keeps
    /// this to one row, but the surviving row must be entirely the SAME
    /// call's data — `content`, `truncated`, AND the audit columns —  never a
    /// mix of one generation's `content` with a DIFFERENT generation's
    /// `generation_id` (which would corrupt OpenRouter reconciliation).
    #[sqlx::test(migrations = "./migrations")]
    #[allow(clippy::type_complexity)] // sqlx tuple query — type alias would add noise
    async fn voice_assistant_insert_is_idempotent_on_user_message(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        for g in ["gen-0", "gen-1"] {
            crate::testutil::seed_generation(&pool, g).await;
        }
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello").await;

        // Generator A writes first — no interrupt marker on the user row.
        repo.insert_voice_assistant_message(
            session_id,
            user_mid,
            Uuid::new_v4(),
            "first",
            Some("gen-0"),
            true,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        // Generator B conflicts on the same row with DIFFERENT content AND a
        // DIFFERENT generation_id. Must NOT create a second row; must be
        // last-writer-wins on every column (content included), so the
        // surviving row never pairs A's content with B's generation_id.
        repo.insert_voice_assistant_message(
            session_id,
            user_mid,
            Uuid::new_v4(),
            "second",
            Some("gen-1"),
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let rows: Vec<(String, Option<String>, bool)> = sqlx::query_as(
            "SELECT content, generation_id, truncated FROM engine.chat_messages \
             WHERE user_message_id = $1 AND role = 'assistant' AND channel = 'voice'",
        )
        .bind(user_mid)
        .fetch_all(&pool)
        .await
        .unwrap();

        assert_eq!(
            rows.len(),
            1,
            "exactly one assistant reply per voice user turn"
        );
        assert_eq!(
            rows[0].0, "second",
            "no interrupt marker ⇒ last-writer-wins on content, not first-writer-wins"
        );
        assert_eq!(
            rows[0].1.as_deref(),
            Some("gen-1"),
            "generation_id must match the surviving content's call, never a stale earlier generation"
        );
        assert!(
            !rows[0].2,
            "truncated must come from the same writer as content"
        );
        // What used to be a `usage` assertion here: since B1 the row carries
        // no usage of its own, and the generation_id assertion above is what
        // now pins "the audit came from the surviving writer" — it is the only
        // thing linking this row to a call, so a stale one would be visible.
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn repair_state_reports_reply_marker_and_content(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello there").await;

        // Fresh turn: nothing yet.
        let st = repo
            .voice_turn_repair_state(user_mid)
            .await
            .unwrap()
            .expect("seed_voice_turn produces an actual voice user turn");
        assert!(!st.has_reply);
        assert!(!st.interrupted);
        assert_eq!(
            st.content, "hello there",
            "the persisted utterance comes back"
        );

        // A reply flips has_reply.
        repo.insert_voice_assistant_message(
            session_id,
            user_mid,
            Uuid::new_v4(),
            "hi",
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let st = repo
            .voice_turn_repair_state(user_mid)
            .await
            .unwrap()
            .expect("still an actual voice user turn");
        assert!(st.has_reply);
        assert!(!st.interrupted);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn repair_state_reports_interrupt_marker(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (_session_id, user_mid) = seed_voice_turn(&pool, "hello").await;
        sqlx::query(
            "UPDATE engine.chat_messages \
             SET metadata = COALESCE(metadata,'{}'::jsonb) || '{\"voice_interrupt\": true}'::jsonb \
             WHERE id = $1",
        )
        .bind(user_mid)
        .execute(&pool)
        .await
        .unwrap();

        let st = repo
            .voice_turn_repair_state(user_mid)
            .await
            .unwrap()
            .expect("still an actual voice user turn");
        assert!(
            st.interrupted,
            "the marker must be visible to the repair gate"
        );
        assert!(!st.has_reply);
    }

    /// `insert_voice_user_message`'s conflict lookup that supplies
    /// `user_message_id` is deliberately role-agnostic (the colliding row can
    /// be a text-channel `user` row reached via `message/stream` against the
    /// same session id, since that route has no channel guard). The repair
    /// gate must independently refuse to treat it as a repairable voice turn.
    #[sqlx::test(migrations = "./migrations")]
    async fn repair_state_is_none_for_non_voice_user_rows(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let session_id = throwaway_session(&pool).await.id;

        let text_user_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, client_msg_id) \
             VALUES ($1, 'user', 'hi', 'cid-text') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            repo.voice_turn_repair_state(text_user_id)
                .await
                .unwrap()
                .is_none(),
            "a channel-less (text) user row must never be reported as a repairable voice turn"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_turn_lookup_classifies_missing_stale_and_latest(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (session_id, _first) = seed_voice_turn(&pool, "one").await;

        // Give the first turn a client_msg_id, then add a newer one.
        sqlx::query(
            "UPDATE engine.chat_messages SET client_msg_id = 'CID-ONE' WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        assert!(matches!(
            repo.resolve_latest_voice_user_turn(session_id, "NOPE")
                .await
                .unwrap(),
            LatestTurnLookup::NotFound
        ));
        assert!(matches!(
            repo.resolve_latest_voice_user_turn(session_id, "CID-ONE")
                .await
                .unwrap(),
            LatestTurnLookup::Latest(_)
        ));

        let second: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel, client_msg_id) \
             VALUES ($1,'user','two','voice','CID-TWO') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert!(
            matches!(
                repo.resolve_latest_voice_user_turn(session_id, "CID-ONE")
                    .await
                    .unwrap(),
                LatestTurnLookup::Stale
            ),
            "an older turn must not be interruptible"
        );
        assert_eq!(
            repo.resolve_latest_voice_user_turn(session_id, "CID-TWO")
                .await
                .unwrap(),
            LatestTurnLookup::Latest(second)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_turn_lookup_ignores_non_voice_rows_on_both_sides(pool: PgPool) {
        // A voice session can hold non-voice user rows: `routes/companion_stream.rs`
        // has no session-channel gate, so a text turn can land in one. Both sides
        // of the lookup must stay inside the voice channel.
        let repo = ChatRepo { pool: &pool };
        let (session_id, _voice) = seed_voice_turn(&pool, "spoken").await;
        sqlx::query(
            "UPDATE engine.chat_messages SET client_msg_id = 'CID-VOICE' WHERE session_id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        // A NEWER text-channel user row lands in the same session.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, client_msg_id) \
             VALUES ($1,'user','typed','CID-TEXT')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        // The text row must not be interruptible — otherwise a caller could mark
        // it and hang a channel='voice' assistant reply off a text turn.
        assert_eq!(
            repo.resolve_latest_voice_user_turn(session_id, "CID-TEXT")
                .await
                .unwrap(),
            LatestTurnLookup::NotFound,
            "a text-channel row must never resolve as an interruptible voice turn"
        );

        // And it must not shadow the genuine voice turn into Stale, which would
        // block a legitimate barge-in.
        assert!(
            matches!(
                repo.resolve_latest_voice_user_turn(session_id, "CID-VOICE")
                    .await
                    .unwrap(),
                LatestTurnLookup::Latest(_)
            ),
            "a newer text row must not make the latest voice turn look stale"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn channel_check_accepts_product_qa_and_rejects_unknown(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let session_id = throwaway_session(&pool).await.id;

        // product_qa accepted
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel) \
             VALUES ($1, 'assistant', 'answer', 'product_qa')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .expect("product_qa channel accepted");

        // unknown channel rejected by the named CHECK
        let err = sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel) \
             VALUES ($1, 'assistant', 'x', 'bogus')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .expect_err("bogus channel rejected");
        assert!(err.to_string().contains("chat_messages_channel_check"));

        // ChatMessage projection surfaces the column
        let rows = repo.history(session_id, 10, 0).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].channel.as_deref(), Some("product_qa"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn sessions_are_channel_scoped(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;

        let text = repo.create_session(user_id, instance_id).await.unwrap();

        // No voice session yet → nothing to resume on the voice channel.
        assert!(repo
            .resume_latest_session(user_id, instance_id, "voice")
            .await
            .unwrap()
            .is_none());

        let voice = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();

        // Each channel resumes ITS OWN latest session, even though the other
        // channel's session is more recent.
        let resumed_text = repo
            .resume_latest_session(user_id, instance_id, "text")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resumed_text.id, text.id);

        let resumed_voice = repo
            .resume_latest_session(user_id, instance_id, "voice")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resumed_voice.id, voice.id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_sibling_voice_session_excludes_current_and_text_channel(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;

        // The only session that should ever come back: an older voice
        // session for the same user × instance.
        let sibling = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '2 hours' \
             WHERE id = $1",
        )
        .bind(sibling.id)
        .execute(&pool)
        .await
        .unwrap();

        // Decoy: a text-channel session, more recently active than `sibling`.
        // If the channel filter were missing, this would be picked instead.
        let text_decoy = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "text")
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '1 hour' \
             WHERE id = $1",
        )
        .bind(text_decoy.id)
        .execute(&pool)
        .await
        .unwrap();

        // Current: the voice session we exclude by id. Left at its default
        // `now()` last_active_at — the most recent of all three — so a
        // missing `id <> $3` filter would wrongly return it instead of
        // `sibling`.
        let current = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();

        let found = repo
            .latest_sibling_voice_session(user_id, instance_id, current.id)
            .await
            .unwrap();
        assert_eq!(
            found.map(|s| s.id),
            Some(sibling.id),
            "must exclude the current session and any text-channel session"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_sibling_voice_session_orders_by_last_active_at(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let current = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();

        let older = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '2 hours' \
             WHERE id = $1",
        )
        .bind(older.id)
        .execute(&pool)
        .await
        .unwrap();

        let newer = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.chat_sessions SET last_active_at = now() - interval '1 minute' \
             WHERE id = $1",
        )
        .bind(newer.id)
        .execute(&pool)
        .await
        .unwrap();

        let found = repo
            .latest_sibling_voice_session(user_id, instance_id, current.id)
            .await
            .unwrap()
            .expect("a sibling voice session exists");
        assert_eq!(
            found.id, newer.id,
            "must return the most-recently-active sibling"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_sibling_voice_session_none_when_no_sibling(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let current = repo
            .create_session_with_metadata(user_id, instance_id, serde_json::json!({}), "voice")
            .await
            .unwrap();

        let found = repo
            .latest_sibling_voice_session(user_id, instance_id, current.id)
            .await
            .unwrap();
        assert!(
            found.is_none(),
            "no other voice session exists for this user × instance"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_voice_bootstrap_writes_once_then_noops(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let snapshot = serde_json::json!({
            "tail": "上次聊到这里",
            "prior_session_id": Uuid::new_v4().to_string(),
        });

        let rows = repo.set_voice_bootstrap(s.id, &snapshot).await.unwrap();
        assert_eq!(rows, 1, "first write must succeed");

        let loaded = repo.get_session(s.id).await.unwrap().unwrap();
        assert_eq!(loaded.metadata["voice_bootstrap"], snapshot);

        // Second call with a DIFFERENT snapshot must no-op — the key is
        // already present.
        let other_snapshot = serde_json::json!({"tail": "should never be written"});
        let rows2 = repo
            .set_voice_bootstrap(s.id, &other_snapshot)
            .await
            .unwrap();
        assert_eq!(
            rows2, 0,
            "second write must be a no-op (key already present)"
        );

        let loaded2 = repo.get_session(s.id).await.unwrap().unwrap();
        assert_eq!(
            loaded2.metadata["voice_bootstrap"], snapshot,
            "original snapshot must be preserved, not overwritten"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn no_bootstrap_is_stored_for_an_erased_user(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (erased, kept) = (Uuid::new_v4(), Uuid::new_v4());
        let mut sessions = Vec::new();
        for user in [erased, kept] {
            let instance = seed_persona_instance(&pool, user).await;
            let session = repo
                .create_session_with_metadata(user, instance, serde_json::json!({}), "voice")
                .await
                .unwrap();
            sessions.push(session.id);
        }
        crate::erasure::ErasureRepo { pool: &pool }
            .erase_user(erased)
            .await
            .unwrap();
        let snapshot = serde_json::json!({"prev_call": "x"});

        let rows = repo.set_voice_bootstrap(sessions[0], &snapshot).await;
        assert_eq!(rows.unwrap(), 0);
        let stored = repo.get_session(sessions[0]).await.unwrap().unwrap();
        assert!(stored.metadata.get("voice_bootstrap").is_none());

        let rows = repo.set_voice_bootstrap(sessions[1], &snapshot).await;
        assert_eq!(rows.unwrap(), 1);
        let stored = repo.get_session(sessions[1]).await.unwrap().unwrap();
        assert_eq!(stored.metadata["voice_bootstrap"], snapshot);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_voice_bootstrap_preserves_other_metadata_keys(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let s = repo
            .create_session_with_metadata(
                user_id,
                instance_id,
                serde_json::json!({"is_demo": true}),
                "voice",
            )
            .await
            .unwrap();

        let snapshot = serde_json::json!({"tail": "接上次"});
        let rows = repo.set_voice_bootstrap(s.id, &snapshot).await.unwrap();
        assert_eq!(rows, 1);

        let loaded = repo.get_session(s.id).await.unwrap().unwrap();
        assert_eq!(
            loaded.metadata["is_demo"],
            serde_json::json!(true),
            "pre-existing metadata keys must survive the merge"
        );
        assert_eq!(loaded.metadata["voice_bootstrap"], snapshot);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn interrupt_inserts_spoken_text_and_marks_user_row(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello").await;

        let aid = repo
            .upsert_voice_interrupt(session_id, user_mid, Uuid::new_v4(), "你今天过得")
            .await
            .unwrap()
            .expect("a row is written when text was played");

        let (content, truncated): (String, bool) =
            sqlx::query_as("SELECT content, truncated FROM engine.chat_messages WHERE id = $1")
                .bind(aid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(content, "你今天过得");
        assert!(truncated);

        let marked: bool = sqlx::query_scalar(
            "SELECT COALESCE(metadata->>'voice_interrupt','false')::bool \
               FROM engine.chat_messages WHERE id = $1",
        )
        .bind(user_mid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(marked, "the user row carries the marker");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn interrupt_with_empty_text_marks_but_writes_no_row(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello").await;

        let out = repo
            .upsert_voice_interrupt(session_id, user_mid, Uuid::new_v4(), "")
            .await
            .unwrap();
        assert!(
            out.is_none(),
            "empty spoken_text must never write assistant content"
        );

        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
              WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_mid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);

        let marked: bool = sqlx::query_scalar(
            "SELECT COALESCE(metadata->>'voice_interrupt','false')::bool \
               FROM engine.chat_messages WHERE id = $1",
        )
        .bind(user_mid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(marked, "still distinguishable from a disconnect");
    }

    /// The race the empty-text branch cannot close with `ON CONFLICT` alone:
    /// the client hears nothing and interrupts BEFORE the generator commits.
    /// `insert_voice_assistant_message` must see the marker (via the shared
    /// user-row lock) and decline to insert — the "absent + empty" contract
    /// cell requires no assistant row at all, not a full untruncated reply
    /// masquerading as a normal completion.
    #[sqlx::test(migrations = "./migrations")]
    async fn empty_interrupt_then_generator_leaves_no_assistant_row(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello").await;

        let out = repo
            .upsert_voice_interrupt(session_id, user_mid, Uuid::new_v4(), "")
            .await
            .unwrap();
        assert!(out.is_none());

        // The generator was still alive and only now reaches its own insert.
        repo.insert_voice_assistant_message(
            session_id,
            user_mid,
            Uuid::new_v4(),
            "generated much more",
            Some("gen-late"),
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
              WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_mid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            n, 0,
            "the generator must decline to insert once the turn is marked interrupted with nothing played"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn interrupt_after_completion_overwrites_content_keeps_audit(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        crate::testutil::seed_generation(&pool, "gen-9").await;
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello").await;
        let scope = serde_json::json!({"affinity_scope": "both"});
        repo.insert_voice_assistant_message(
            session_id,
            user_mid,
            Uuid::new_v4(),
            "the whole sentence",
            Some("gen-9"),
            false,
            Some(&scope),
            None,
            None,
        )
        .await
        .unwrap();

        repo.upsert_voice_interrupt(session_id, user_mid, Uuid::new_v4(), "the whole")
            .await
            .unwrap()
            .expect("returns the existing row's id");

        let (content, gen, truncated, meta): (String, Option<String>, bool, serde_json::Value) =
            sqlx::query_as(
                "SELECT content, generation_id, truncated, metadata \
               FROM engine.chat_messages \
              WHERE user_message_id = $1 AND role = 'assistant'",
            )
            .bind(user_mid)
            .fetch_one(&pool)
            .await
            .unwrap();

        assert_eq!(content, "the whole", "content is what was actually heard");
        // Since B1 the join key IS the billing audit: it reaches the
        // engine.llm_generations row that holds the model and the spend.
        assert_eq!(gen.as_deref(), Some("gen-9"), "billing audit survives");
        assert!(truncated);
        assert_eq!(
            meta["affinity_scope"], "both",
            "generator metadata preserved"
        );
        assert_eq!(
            meta["voice_interrupt"], true,
            "marker merged in, not replacing"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn interrupt_with_empty_text_leaves_completed_reply_alone(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let (session_id, user_mid) = seed_voice_turn(&pool, "hello").await;
        repo.insert_voice_assistant_message(
            session_id,
            user_mid,
            Uuid::new_v4(),
            "already said this",
            None,
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        repo.upsert_voice_interrupt(session_id, user_mid, Uuid::new_v4(), "")
            .await
            .unwrap();

        let content: String = sqlx::query_scalar(
            "SELECT content FROM engine.chat_messages \
              WHERE user_message_id = $1 AND role = 'assistant'",
        )
        .bind(user_mid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            content, "already said this",
            "degenerate case is non-destructive"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn double_write_race_is_order_independent(pool: PgPool) {
        // generation_id is FK-referenced since 0060.
        for g in ["gen-a", "gen-b"] {
            crate::testutil::seed_generation(&pool, g).await;
        }
        let repo = ChatRepo { pool: &pool };

        // Order A: interrupt first, generator second.
        let (s1, u1) = seed_voice_turn(&pool, "hello").await;
        repo.upsert_voice_interrupt(s1, u1, Uuid::new_v4(), "heard this much")
            .await
            .unwrap();
        repo.insert_voice_assistant_message(
            s1,
            u1,
            Uuid::new_v4(),
            "generated much more",
            Some("gen-a"),
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        // Order B: generator first, interrupt second.
        let (s2, u2) = seed_voice_turn(&pool, "hello").await;
        repo.insert_voice_assistant_message(
            s2,
            u2,
            Uuid::new_v4(),
            "generated much more",
            Some("gen-b"),
            false,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        repo.upsert_voice_interrupt(s2, u2, Uuid::new_v4(), "heard this much")
            .await
            .unwrap();

        for (uid, gen) in [(u1, "gen-a"), (u2, "gen-b")] {
            let rows: Vec<(String, Option<String>)> = sqlx::query_as(
                "SELECT content, generation_id FROM engine.chat_messages \
                  WHERE user_message_id = $1 AND role = 'assistant'",
            )
            .bind(uid)
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(rows.len(), 1, "one row regardless of arrival order");
            assert_eq!(
                rows[0].0, "heard this much",
                "content is always the interrupt's"
            );
            assert_eq!(
                rows[0].1.as_deref(),
                Some(gen),
                "audit is always the generator's"
            );
        }
    }

    /// Writer 1 (design §4.1): the read endpoint stamps what the user did not
    /// author, and only that.
    #[sqlx::test(migrations = "./migrations")]
    async fn mark_session_read_stamps_only_companion_authored_rows(pool: PgPool) {
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };
        for role in ["user", "user", "assistant", "system_error"] {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content) VALUES ($1, $2, 'x')",
            )
            .bind(session_id)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
        }

        let marked = repo.mark_session_read(session_id).await.unwrap();
        assert_eq!(
            marked, 2,
            "assistant + system_error — the rows addressed to the human"
        );

        let unread: Vec<Option<DateTime<Utc>>> = sqlx::query_scalar(
            "SELECT read_at FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'user'",
        )
        .bind(session_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(unread.len(), 2);
        assert!(
            unread.iter().all(Option::is_none),
            "'user' belongs to the engine's writer"
        );

        let stamped = |pool: PgPool| async move {
            sqlx::query_scalar::<_, DateTime<Utc>>(
                "SELECT read_at FROM engine.chat_messages \
                 WHERE session_id = $1 AND role = 'assistant'",
            )
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let first = stamped(pool.clone()).await;

        assert_eq!(
            repo.mark_session_read(session_id).await.unwrap(),
            0,
            "marked counts real transitions, so a repeat call reports none"
        );
        assert_eq!(
            stamped(pool.clone()).await,
            first,
            "a stamp records the first read, never the latest"
        );
    }

    /// Writer 2 (design §5): the engine stamps the driving user row, and only
    /// a `role='user'` one.
    #[sqlx::test(migrations = "./migrations")]
    async fn mark_user_message_consumed_stamps_a_user_row_once(pool: PgPool) {
        let session_id = throwaway_session(&pool).await.id;
        let repo = ChatRepo { pool: &pool };
        let insert = |role: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages (session_id, role, content) \
                     VALUES ($1, $2, 'x') RETURNING id",
                )
                .bind(session_id)
                .bind(role)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let user_id = insert("user").await;
        let assistant_id = insert("assistant").await;

        let sent_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT sent_at FROM engine.chat_messages WHERE id = $1")
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap();

        repo.mark_user_message_consumed(user_id).await.unwrap();
        let read_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT read_at FROM engine.chat_messages WHERE id = $1")
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(read_at >= sent_at, "read after the row was written");

        // A replayed turn must not walk the stamp forward.
        repo.mark_user_message_consumed(user_id).await.unwrap();
        let again: DateTime<Utc> =
            sqlx::query_scalar("SELECT read_at FROM engine.chat_messages WHERE id = $1")
                .bind(user_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(read_at, again, "replay is a no-op");

        // The endpoint's rows are not this writer's business.
        repo.mark_user_message_consumed(assistant_id).await.unwrap();
        let untouched: Vec<Option<DateTime<Utc>>> =
            sqlx::query_scalar("SELECT read_at FROM engine.chat_messages WHERE id = ANY($1)")
                .bind(vec![assistant_id])
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(
            untouched.iter().all(Option::is_none),
            "role='user' is the whole of this writer's scope"
        );
    }

    fn proactive_row(local_date: &str, content: &str) -> ProactiveInsert {
        ProactiveInsert {
            id: Uuid::new_v4(),
            content: content.into(),
            generation_id: None,
            metadata: serde_json::json!({ "proactive": "holiday", "local_date": local_date }),
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn one_proactive_greeting_per_session_and_local_date(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let other = throwaway_session(&pool).await;
        let since = Utc::now() - chrono::Duration::days(1);

        let first = repo
            .insert_proactive_message(s.id, since, &proactive_row("2026-09-25", "中秋快乐"))
            .await
            .unwrap()
            .expect("the first greeting lands");
        assert_eq!(first.role, "assistant");
        assert_eq!(first.assistant_action_type.as_deref(), Some("proactive"));
        assert_eq!(first.user_message_id, None);
        assert!(
            repo.insert_proactive_message(s.id, since, &proactive_row("2026-09-25", "again"))
                .await
                .unwrap()
                .is_none(),
            "same session and local date is a no-op"
        );
        assert!(repo
            .insert_proactive_message(s.id, since, &proactive_row("2026-09-26", "next day"))
            .await
            .unwrap()
            .is_some());
        assert!(repo
            .insert_proactive_message(
                other.id,
                since,
                &proactive_row("2026-09-25", "other session")
            )
            .await
            .unwrap()
            .is_some());

        let found = repo
            .proactive_greeting_on(s.id, "2026-09-25")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, first.id);
        assert!(repo
            .proactive_greeting_on(s.id, "2026-09-24")
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn assistant_action_type_check_still_rejects_unknown_values(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let err = sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, assistant_action_type) \
             VALUES ($1, 'assistant', 'x', 'bogus')",
        )
        .bind(s.id)
        .execute(&pool)
        .await;
        assert!(err.is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn has_message_since_reads_sent_at(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let hour_ago = Utc::now() - chrono::Duration::hours(1);
        assert!(!repo.has_message_since(s.id, hour_ago).await.unwrap());
        repo.append_message(s.id, "user", "hi").await.unwrap();
        assert!(repo.has_message_since(s.id, hour_ago).await.unwrap());
        assert!(!repo
            .has_message_since(s.id, Utc::now() + chrono::Duration::hours(1))
            .await
            .unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn has_message_since_ignores_a_proactive_greeting(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let since = Utc::now() - chrono::Duration::hours(1);
        repo.insert_proactive_message(s.id, since, &proactive_row("2026-09-25", "中秋快乐"))
            .await
            .unwrap()
            .expect("the greeting lands");
        assert!(
            !repo.has_message_since(s.id, since).await.unwrap(),
            "a proactive greeting alone is not `a message`"
        );
        repo.append_message(s.id, "user", "hi").await.unwrap();
        assert!(
            repo.has_message_since(s.id, since).await.unwrap(),
            "a real user message does count"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_proactive_message_is_atomic_with_the_inactivity_gate(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;

        // A message strictly before `since` does not block the insert.
        let before_id = repo
            .append_message(s.id, "user", "yesterday")
            .await
            .unwrap();
        let before_sent_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT sent_at FROM engine.chat_messages WHERE id = $1")
                .bind(before_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let since = before_sent_at + chrono::Duration::microseconds(1);
        assert!(
            repo.insert_proactive_message(s.id, since, &proactive_row("2026-09-25", "中秋快乐"))
                .await
                .unwrap()
                .is_some(),
            "a message strictly before `since` does not block the greeting"
        );

        // A message landing at/after `since` blocks the insert — a different
        // local date, so the per-date unique index is not what blocks it.
        let since2 = Utc::now() - chrono::Duration::seconds(1);
        repo.append_message(s.id, "user", "just now").await.unwrap();
        let blocked = repo
            .insert_proactive_message(s.id, since2, &proactive_row("2026-09-26", "next day"))
            .await
            .unwrap();
        assert!(blocked.is_none(), "a message landed since `since`");
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND metadata->>'local_date' = '2026-09-26'",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rows, 0, "the blocked insert must write nothing");
    }

    fn opener_row(open_key: &str, content: &str) -> ProactiveInsert {
        ProactiveInsert {
            id: Uuid::new_v4(),
            content: content.into(),
            generation_id: None,
            metadata: serde_json::json!({ "proactive": "just_opened", "open_key": open_key }),
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn one_opener_per_session_and_open_key(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let other = throwaway_session(&pool).await;
        // A cutoff after every row, so only the unique index can block.
        let since = Utc::now() + chrono::Duration::hours(1);

        let first = repo
            .insert_open_message(s.id, since, &opener_row("visit-1", "来啦"))
            .await
            .unwrap()
            .expect("the first opener lands");
        assert_eq!(first.role, "assistant");
        assert_eq!(first.assistant_action_type.as_deref(), Some("proactive"));
        assert_eq!(first.user_message_id, None);
        assert!(
            repo.insert_open_message(s.id, since, &opener_row("visit-1", "again"))
                .await
                .unwrap()
                .is_none(),
            "same session and key is a no-op"
        );
        assert!(
            repo.insert_open_message(other.id, since, &opener_row("visit-1", "other session"))
                .await
                .unwrap()
                .is_some(),
            "a key is scoped to its session"
        );
        // A holiday greeting carries no open_key and never meets this index.
        assert!(repo
            .insert_proactive_message(s.id, since, &proactive_row("2026-09-25", "中秋快乐"))
            .await
            .unwrap()
            .is_some());
        assert!(repo
            .insert_open_message(s.id, since, &opener_row("visit-2", "又来啦"))
            .await
            .unwrap()
            .is_some());

        assert_eq!(
            repo.open_message(s.id, "visit-1")
                .await
                .unwrap()
                .unwrap()
                .id,
            first.id
        );
        assert!(repo.open_message(s.id, "visit-3").await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn insert_open_message_yields_to_a_message_since_the_request_began(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let since = Utc::now() - chrono::Duration::seconds(1);
        repo.append_message(s.id, "user", "我先说").await.unwrap();
        assert!(repo
            .insert_open_message(s.id, since, &opener_row("visit-1", "来啦"))
            .await
            .unwrap()
            .is_none());
        assert!(
            repo.open_message(s.id, "visit-1").await.unwrap().is_none(),
            "the blocked insert must write nothing"
        );

        // A holiday greeting since the cutoff does not block an opener.
        let t = throwaway_session(&pool).await;
        repo.insert_proactive_message(t.id, since, &proactive_row("2026-09-25", "中秋快乐"))
            .await
            .unwrap()
            .expect("the greeting lands");
        assert!(repo
            .insert_open_message(t.id, since, &opener_row("visit-1", "来啦"))
            .await
            .unwrap()
            .is_some());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_birthday_greeting_is_exempt_like_a_holiday_greeting(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let since = Utc::now() - chrono::Duration::seconds(1);
        let mut row = proactive_row("2026-09-25", "今天是我生日");
        row.metadata = serde_json::json!({ "proactive": "birthday", "local_date": "2026-09-25" });
        repo.insert_proactive_message(s.id, since, &row)
            .await
            .unwrap()
            .expect("the birthday greeting lands");

        assert!(
            !repo.has_message_since(s.id, since).await.unwrap(),
            "a birthday greeting is not someone speaking"
        );
        assert!(
            repo.insert_open_message(s.id, since, &opener_row("visit-1", "来啦"))
                .await
                .unwrap()
                .is_some(),
            "a birthday greeting does not block an opener"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_opener_counts_as_a_message_for_the_holiday_path(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let since = Utc::now() - chrono::Duration::hours(1);
        repo.insert_open_message(s.id, since, &opener_row("visit-1", "来啦"))
            .await
            .unwrap()
            .expect("the opener lands");
        assert!(
            repo.has_message_since(s.id, since).await.unwrap(),
            "the persona already spoke"
        );
        assert!(
            repo.insert_proactive_message(s.id, since, &proactive_row("2026-09-25", "中秋快乐"))
                .await
                .unwrap()
                .is_none(),
            "the holiday greeting's re-check sees the opener too"
        );
    }

    /// An event of the session's instance, with an `ok` script.
    async fn scripted_event(pool: &PgPool, s: &ChatSession) -> Uuid {
        let event: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             SELECT instance_id, id, 'e', 'busy', '2026-10-01T00:00:00Z', \
                    '2026-10-01T09:00:00Z' \
               FROM engine.chat_sessions WHERE id = $1 RETURNING id",
        )
        .bind(s.id)
        .fetch_one(pool)
        .await
        .unwrap();
        let beats = vec!["one".to_string()];
        ScriptRepo { pool }
            .insert_if_live(
                s.id,
                &NewScript {
                    event_id: event,
                    group_name: "work",
                    script: Some(("p", &beats)),
                    generation_id: None,
                    llm_attempts: None,
                    gateway_errors: None,
                },
            )
            .await
            .unwrap();
        event
    }

    async fn beat_rows(pool: &PgPool) -> Vec<(Uuid, i16, Option<Uuid>)> {
        sqlx::query_as("SELECT event_id, beat, message_id FROM engine.persona_event_beats")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    async fn last_active_at(pool: &PgPool, session_id: Uuid) -> DateTime<Utc> {
        sqlx::query_scalar("SELECT last_active_at FROM engine.chat_sessions WHERE id = $1")
            .bind(session_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn set_last_active_at(pool: &PgPool, session_id: Uuid, at: DateTime<Utc>) {
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = $2 WHERE id = $1")
            .bind(session_id)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_beat_message_lands_with_its_row(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let event = scripted_event(&pool, &s).await;
        let before: DateTime<Utc> = "2026-10-01T00:00:00Z".parse().unwrap();
        set_last_active_at(&pool, s.id, before).await;

        let row = opener_row("visit-1", "改到一半");
        let message = repo
            .insert_beat_message(s.id, before, &row, event, 0)
            .await
            .unwrap()
            .expect("the beat lands");

        assert_eq!(message.id, row.id);
        assert_eq!(message.assistant_action_type.as_deref(), Some("proactive"));
        assert_eq!(beat_rows(&pool).await, vec![(event, 0, Some(message.id))]);
        assert!(last_active_at(&pool, s.id).await > before);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_beat_already_spoken_writes_nothing(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let event = scripted_event(&pool, &s).await;
        // A cutoff after every row, so only the beat's row can block.
        let since: DateTime<Utc> = "2099-01-01T00:00:00Z".parse().unwrap();
        let first = repo
            .insert_beat_message(s.id, since, &opener_row("visit-1", "first"), event, 0)
            .await
            .unwrap()
            .expect("the beat lands");
        let before: DateTime<Utc> = "2026-10-01T00:00:00Z".parse().unwrap();
        set_last_active_at(&pool, s.id, before).await;

        let again = repo
            .insert_beat_message(s.id, since, &opener_row("visit-2", "again"), event, 0)
            .await
            .unwrap();

        assert!(again.is_none());
        let proactive: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages WHERE assistant_action_type = 'proactive'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(proactive, vec![first.id]);
        assert_eq!(beat_rows(&pool).await, vec![(event, 0, Some(first.id))]);
        assert_eq!(last_active_at(&pool, s.id).await, before);
    }

    /// The script an archive or an erase removed while she was speaking: her
    /// line yields.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_beat_whose_script_is_gone_writes_nothing(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let event = scripted_event(&pool, &s).await;
        sqlx::query("DELETE FROM engine.persona_event_scripts WHERE event_id = $1")
            .bind(event)
            .execute(&pool)
            .await
            .unwrap();
        let before: DateTime<Utc> = "2026-10-01T00:00:00Z".parse().unwrap();
        set_last_active_at(&pool, s.id, before).await;

        let written = repo
            .insert_beat_message(s.id, before, &opener_row("visit-1", "改到一半"), event, 0)
            .await
            .unwrap();

        assert!(written.is_none());
        assert!(repo.open_message(s.id, "visit-1").await.unwrap().is_none());
        assert!(beat_rows(&pool).await.is_empty());
        assert_eq!(last_active_at(&pool, s.id).await, before);
    }

    /// Two requests speak the same beat under keys of their own: the second
    /// waits on the first's uncommitted beat row, then writes nothing.
    #[sqlx::test(migrations = "./migrations")]
    async fn two_keys_racing_for_one_beat_write_one(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let event = scripted_event(&pool, &s).await;
        let mut first = pool.begin().await.unwrap();
        let spoken: Uuid = sqlx::query_scalar(
            "WITH m AS ( \
               INSERT INTO engine.chat_messages \
                 (session_id, role, content, assistant_action_type, metadata) \
               VALUES ($1, 'assistant', 'first', 'proactive', '{\"open_key\": \"visit-1\"}') \
               RETURNING id) \
             INSERT INTO engine.persona_event_beats (event_id, beat, message_id) \
             SELECT $2, 0, id FROM m RETURNING message_id",
        )
        .bind(s.id)
        .bind(event)
        .fetch_one(&mut *first)
        .await
        .unwrap();

        // A cutoff after every row, so only the beat's row can block.
        let since: DateTime<Utc> = "2099-01-01T00:00:00Z".parse().unwrap();
        let second = tokio::spawn({
            let (pool, session) = (pool.clone(), s.id);
            async move {
                ChatRepo { pool: &pool }
                    .insert_beat_message(session, since, &opener_row("visit-2", "again"), event, 0)
                    .await
            }
        });
        crate::testutil::wait_for_lock_wait(&pool).await;
        first.commit().await.unwrap();

        assert!(second.await.unwrap().unwrap().is_none());
        let proactive: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages WHERE assistant_action_type = 'proactive'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(proactive, vec![spoken]);
        assert_eq!(beat_rows(&pool).await, vec![(event, 0, Some(spoken))]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_beat_yields_to_a_message_that_landed(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let event = scripted_event(&pool, &s).await;
        let since: DateTime<Utc> = "2026-10-01T01:00:00Z".parse().unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '我先说', $2)",
        )
        .bind(s.id)
        .bind(since + chrono::Duration::seconds(1))
        .execute(&pool)
        .await
        .unwrap();
        set_last_active_at(&pool, s.id, since).await;

        let row = opener_row("visit-1", "改到一半");
        assert!(repo
            .insert_beat_message(s.id, since, &row, event, 0)
            .await
            .unwrap()
            .is_none());

        assert!(repo.open_message(s.id, "visit-1").await.unwrap().is_none());
        assert!(beat_rows(&pool).await.is_empty());
        assert_eq!(last_active_at(&pool, s.id).await, since);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_user_message_is_the_newest_user_row(pool: PgPool) {
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        assert!(repo.latest_user_message(s.id).await.unwrap().is_none());
        repo.append_message(s.id, "user", "first").await.unwrap();
        let second = repo.append_message(s.id, "user", "second").await.unwrap();
        repo.append_message(s.id, "assistant", "reply")
            .await
            .unwrap();
        assert_eq!(
            repo.latest_user_message(s.id).await.unwrap().unwrap().id,
            second
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_scopes_reads_the_newest_assistant_row_carrying_both(pool: PgPool) {
        use eros_engine_core::scope::{AffinityScope, MemoryScope};
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        // Inserts a row `age_secs` seconds in the past, so a larger age is older.
        let put = |role: &'static str, age_secs: i64, metadata: serde_json::Value| {
            let pool = pool.clone();
            let session_id = s.id;
            async move {
                sqlx::query(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at, metadata) \
                     VALUES ($1, $2, '', now() - make_interval(secs => $3), $4)",
                )
                .bind(session_id)
                .bind(role)
                .bind(age_secs as f64)
                .bind(metadata)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let chemistry = serde_json::to_value(AffinityScope::chemistry()).unwrap();
        let bond = serde_json::to_value(AffinityScope::bond()).unwrap();

        assert!(
            repo.latest_scopes(s.id).await.unwrap().is_none(),
            "no assistant rows"
        );

        // A string where the object belongs does not parse.
        put(
            "assistant",
            60,
            serde_json::json!({"memory_scope": "full", "affinity_scope": "bond"}),
        )
        .await;
        assert!(repo.latest_scopes(s.id).await.unwrap().is_none());

        // The newest complete pair wins over newer rows that lack one half or
        // are not assistant rows.
        put(
            "assistant",
            50,
            serde_json::json!({"memory_scope": "full", "affinity_scope": chemistry}),
        )
        .await;
        put(
            "user",
            40,
            serde_json::json!({"memory_scope": "none", "affinity_scope": bond}),
        )
        .await;
        put("assistant", 30, serde_json::json!({"memory_scope": "none"})).await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::Full, AffinityScope::chemistry()))
        );

        // The persona's own life-choice rows are her choice rows, not a caller
        // turn; they never stand in for the caller.
        put(
            "assistant",
            20,
            serde_json::json!({
                "proactive": "life_choice",
                "memory_scope": "neutral_and_relationship",
                "affinity_scope": bond,
            }),
        )
        .await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::Full, AffinityScope::chemistry()))
        );

        // Other proactive rows carry the caller's request scopes and count.
        put(
            "assistant",
            10,
            serde_json::json!({
                "proactive": "event",
                "memory_scope": "none",
                "affinity_scope": bond,
            }),
        )
        .await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::None, AffinityScope::bond()))
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_scopes_reads_through_sub_sessions(pool: PgPool) {
        use eros_engine_core::scope::{AffinityScope, MemoryScope};
        let repo = ChatRepo { pool: &pool };
        let s = throwaway_session(&pool).await;
        let sub = seed_sub_session(&pool, &s).await;
        let other = throwaway_session(&pool).await;
        let other_sub = seed_sub_session(&pool, &other).await;
        let put = |session: Uuid, at: &'static str, metadata: serde_json::Value| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at, metadata) \
                     VALUES ($1, 'assistant', '', $2::timestamptz, $3)",
                )
                .bind(session)
                .bind(at)
                .bind(metadata)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let scopes = |memory: &str, affinity: AffinityScope| serde_json::json!({"memory_scope": memory, "affinity_scope": affinity});

        put(
            s.id,
            "2026-10-01T09:00:00Z",
            scopes("full", AffinityScope::bond()),
        )
        .await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::Full, AffinityScope::bond()))
        );

        // The date's newer row wins for the parent.
        put(
            sub,
            "2026-10-01T09:30:00Z",
            scopes("none", AffinityScope::chemistry()),
        )
        .await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::None, AffinityScope::chemistry()))
        );

        // A parent row after the date takes over again.
        put(
            s.id,
            "2026-10-01T10:00:00Z",
            scopes("full", AffinityScope::bond()),
        )
        .await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::Full, AffinityScope::bond()))
        );

        // Another relationship's date is nobody's but its own.
        put(
            other_sub,
            "2026-10-01T11:00:00Z",
            scopes("none", AffinityScope::chemistry()),
        )
        .await;
        assert_eq!(
            repo.latest_scopes(s.id).await.unwrap(),
            Some((MemoryScope::Full, AffinityScope::bond()))
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_through_stops_at_the_instant(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let other = throwaway_session(&pool).await;
        for (n, at) in [
            "2026-10-01T09:00:00Z",
            "2026-10-01T09:01:00Z",
            "2026-10-01T09:02:00Z",
            "2026-10-01T09:03:00Z",
        ]
        .into_iter()
        .enumerate()
        {
            insert_row(&pool, s.id, "user", &format!("m{n}"), at).await;
        }
        insert_row(&pool, other.id, "user", "elsewhere", "2026-10-01T09:01:30Z").await;
        let repo = ChatRepo { pool: &pool };
        let contents =
            |rows: Vec<ChatMessage>| rows.into_iter().map(|m| m.content).collect::<Vec<_>>();

        // A row stamped exactly at the instant is in; later ones are out.
        assert_eq!(
            contents(
                repo.history_through(s.id, at("2026-10-01T09:02:00Z"), 10)
                    .await
                    .unwrap()
            ),
            ["m0", "m1", "m2"]
        );
        // The newest `limit` of them, oldest first.
        assert_eq!(
            contents(
                repo.history_through(s.id, at("2026-10-01T09:02:30Z"), 2)
                    .await
                    .unwrap()
            ),
            ["m1", "m2"]
        );
        assert!(repo
            .history_through(s.id, at("2026-10-01T08:59:00Z"), 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_action_response_writes_into_the_action_and_keeps_other_keys(pool: PgPool) {
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', '', '{\"tier\":\"gold\",\"action\":{\"type\":\"kiss\"}}'::jsonb) RETURNING id",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repo = ChatRepo { pool: &pool };
        repo.set_action_response(
            id,
            ActionResponse::Refuse,
            eros_engine_core::types::DecidedBy::Judge,
            s.instance_id.unwrap(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            meta,
            serde_json::json!({"tier": "gold", "action": {"type": "kiss", "response": "refuse", "decided_by": "judge"}})
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_action_response_writes_who_decided_beside_the_answer(pool: PgPool) {
        use eros_engine_core::types::{ActionResponse, DecidedBy};
        let s = throwaway_session(&pool).await;
        let insert = |meta: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                     VALUES ($1, 'user', '', $2::jsonb) RETURNING id",
                )
                .bind(s.id)
                .bind(meta)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let id = insert(r#"{"action":{"type":"hug"},"other":1}"#).await;
        let plain = insert(r#"{"other":1}"#).await;
        let repo = ChatRepo { pool: &pool };
        let meta_of = |id: Uuid| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, serde_json::Value>(
                    "SELECT metadata FROM engine.chat_messages WHERE id = $1",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        for (response, by, stored) in [
            (
                ActionResponse::Refuse,
                DecidedBy::TasteRoll,
                serde_json::json!({"type": "hug", "response": "refuse", "decided_by": "taste_roll"}),
            ),
            (
                ActionResponse::Accept,
                DecidedBy::Judge,
                serde_json::json!({"type": "hug", "response": "accept", "decided_by": "judge"}),
            ),
        ] {
            for row in [id, plain] {
                repo.set_action_response(
                    row,
                    response,
                    by,
                    s.instance_id.unwrap(),
                    None,
                    None,
                    None,
                    None,
                )
                .await
                .unwrap();
            }
            assert_eq!(
                meta_of(id).await,
                serde_json::json!({"other": 1, "action": stored})
            );
            assert_eq!(meta_of(plain).await, serde_json::json!({"other": 1}));
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_action_response_leaves_a_row_without_an_action_alone(pool: PgPool) {
        use eros_engine_core::types::ActionResponse;
        let s = throwaway_session(&pool).await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'user', 'hi', '{\"tier\":\"gold\"}'::jsonb) RETURNING id",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        ChatRepo { pool: &pool }
            .set_action_response(
                id,
                ActionResponse::Accept,
                eros_engine_core::types::DecidedBy::Judge,
                s.instance_id.unwrap(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(meta, serde_json::json!({"tier": "gold"}));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_projects_the_raw_action(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) VALUES \
             ($1, 'user', '', '{\"action\":{\"type\":\"hug\",\"response\":\"accept\"}}'::jsonb), \
             ($1, 'user', 'plain', NULL)",
        )
        .bind(s.id)
        .execute(&pool)
        .await
        .unwrap();
        let rows = ChatRepo { pool: &pool }
            .history_slim(s.id, 10, 0)
            .await
            .unwrap();
        let with: Vec<_> = rows.iter().filter_map(|r| r.action.clone()).collect();
        assert_eq!(
            with,
            vec![serde_json::json!({"type": "hug", "response": "accept"})]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_projects_the_proactive_name(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) VALUES \
             ($1, 'assistant', 'ask', '{\"proactive\":\"life_choice\"}'::jsonb), \
             ($1, 'assistant', 'plain', NULL)",
        )
        .bind(s.id)
        .execute(&pool)
        .await
        .unwrap();
        let rows = ChatRepo { pool: &pool }
            .history_slim(s.id, 10, 0)
            .await
            .unwrap();
        // One statement wrote both rows, so their order is the ids' tie-break.
        let mut named: Vec<_> = rows
            .iter()
            .map(|r| (r.content.as_str(), r.proactive.as_deref()))
            .collect();
        named.sort();
        assert_eq!(named, vec![("ask", Some("life_choice")), ("plain", None)]);
    }

    async fn insert_row(
        pool: &PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        sent_at: &str,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, $2, $3, $4::timestamptz) RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(sent_at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn react_at(pool: &PgPool, id: Uuid, emoji: &str, at: &str) {
        sqlx::query(
            "UPDATE engine.chat_messages SET reaction = $2, reacted_at = $3::timestamptz WHERE id = $1",
        )
        .bind(id)
        .bind(emoji)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_reaction_sets_both_and_keeps_the_time_on_the_same_emoji(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let a = insert_row(&pool, s.id, "assistant", "早", "2026-10-01T10:00:00Z").await;
        let repo = ChatRepo { pool: &pool };
        let (e1, t1) = repo.set_reaction(a, "❤️").await.unwrap().unwrap();
        assert_eq!(e1, "❤️");
        let (_, t2) = repo.set_reaction(a, "❤️").await.unwrap().unwrap();
        assert_eq!(t1, t2, "re-sending the current emoji keeps reacted_at");
        react_at(&pool, a, "❤️", "2026-10-01T10:00:00Z").await;
        let pinned: chrono::DateTime<chrono::Utc> = "2026-10-01T10:00:00Z".parse().unwrap();
        let (e3, t3) = repo.set_reaction(a, "🔥").await.unwrap().unwrap();
        assert_eq!(e3, "🔥");
        assert!(t3 > pinned, "a different emoji restamps");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn clear_reaction_clears_both_and_is_idempotent(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let a = insert_row(&pool, s.id, "assistant", "早", "2026-10-01T10:00:00Z").await;
        let repo = ChatRepo { pool: &pool };
        repo.set_reaction(a, "👍").await.unwrap();
        repo.clear_reaction(a).await.unwrap();
        repo.clear_reaction(a).await.unwrap();
        let (r, t): (Option<String>, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as("SELECT reaction, reacted_at FROM engine.chat_messages WHERE id = $1")
                .bind(a)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((r, t), (None, None));
    }

    /// The user's reaction lives on her rows, and half a reaction on none.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_user_reaction_lives_on_assistant_rows_only(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let u = insert_row(&pool, s.id, "user", "hi", "2026-10-01T10:00:00Z").await;
        let repo = ChatRepo { pool: &pool };
        assert!(repo.set_reaction(u, "👍").await.unwrap().is_none());
        let half = sqlx::query("UPDATE engine.chat_messages SET reaction = '👍' WHERE id = $1")
            .bind(u)
            .execute(&pool)
            .await
            .unwrap_err();
        assert!(
            half.to_string().contains("chat_messages_reaction_pair"),
            "{half}"
        );
    }

    async fn reaction_of(pool: &PgPool, id: Uuid) -> Option<String> {
        sqlx::query_scalar("SELECT reaction FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// Spec 2026-12-05-chat-reaction-design.md §7: her reaction is written
    /// once, on a user row that has none.
    #[sqlx::test(migrations = "./migrations")]
    async fn her_reaction_lands_on_a_user_row_once(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let u = insert_row(&pool, s.id, "user", "我升职了", "2026-10-01T10:00:00Z").await;
        let repo = ChatRepo { pool: &pool };
        assert!(repo
            .set_character_reaction_if_live(s.id, u, "🎉")
            .await
            .unwrap());
        let at: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT reacted_at FROM engine.chat_messages WHERE id = $1")
                .bind(u)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(at.is_some());
        assert!(!repo
            .set_character_reaction_if_live(s.id, u, "❤️")
            .await
            .unwrap());
        assert_eq!(reaction_of(&pool, u).await.as_deref(), Some("🎉"));
    }

    /// Her reaction is stamped when it is written, not when its transaction
    /// began: a wait on the session's lock must not date it before a message
    /// the user sent meanwhile, or no later turn's window would hold it.
    #[sqlx::test(migrations = "./migrations")]
    async fn her_reaction_is_stamped_when_written(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let u = insert_row(&pool, s.id, "user", "我升职了", "2026-10-01T10:00:00Z").await;
        let mut holder = pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM engine.chat_sessions WHERE id = $1 FOR UPDATE")
            .bind(s.id)
            .execute(&mut *holder)
            .await
            .unwrap();
        let writer = {
            let pool = pool.clone();
            tokio::spawn(async move {
                ChatRepo { pool: &pool }
                    .set_character_reaction_if_live(s.id, u, "🎉")
                    .await
                    .unwrap()
            })
        };
        // The writer is waiting on the lock by now.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let meanwhile: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT clock_timestamp()")
                .fetch_one(&mut *holder)
                .await
                .unwrap();
        holder.commit().await.unwrap();
        assert!(writer.await.unwrap());
        let at: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT reacted_at FROM engine.chat_messages WHERE id = $1")
                .bind(u)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            at > meanwhile,
            "stamped {at}, lock released after {meanwhile}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn her_reaction_never_lands_on_an_assistant_row(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let a = insert_row(&pool, s.id, "assistant", "早", "2026-10-01T10:00:00Z").await;
        assert!(!ChatRepo { pool: &pool }
            .set_character_reaction_if_live(s.id, a, "🎉")
            .await
            .unwrap());
        assert_eq!(reaction_of(&pool, a).await, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn her_reaction_skips_an_archived_session(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let u = insert_row(&pool, s.id, "user", "hi", "2026-10-01T10:00:00Z").await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(s.id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!ChatRepo { pool: &pool }
            .set_character_reaction_if_live(s.id, u, "🎉")
            .await
            .unwrap());
        assert_eq!(reaction_of(&pool, u).await, None);
    }

    /// Spec 2026-12-05-chat-reaction-design.md §9: the window returns the
    /// user's reactions and hers, each with the side its row is on; a user
    /// row's text is the effective one.
    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_reads_both_sides(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let u1 = insert_row(&pool, s.id, "user", "原话", "2026-10-01T10:00:00Z").await;
        sqlx::query(
            "UPDATE engine.chat_messages SET pre_filter_content = '我升职了', \
             metadata = '{\"action\": {\"type\": \"hug\"}, \"image_url\": \"https://x/y.png\"}' \
             WHERE id = $1",
        )
        .bind(u1)
        .execute(&pool)
        .await
        .unwrap();
        let a1 = insert_row(&pool, s.id, "assistant", "恭喜", "2026-10-01T10:00:05Z").await;
        let u2 = insert_row(&pool, s.id, "user", "这一条", "2026-10-01T11:00:00Z").await;
        react_at(&pool, u1, "🎉", "2026-10-01T10:00:06Z").await;
        react_at(&pool, a1, "❤️", "2026-10-01T10:20:00Z").await;

        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, u2)
            .await
            .unwrap();
        let seen: Vec<(&str, &str, &str, bool, bool)> = got
            .iter()
            .map(|r| {
                (
                    r.role.as_str(),
                    r.content.as_str(),
                    r.reaction.as_str(),
                    r.is_action,
                    r.has_image_url,
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                ("user", "我升职了", "🎉", true, true),
                ("assistant", "恭喜", "❤️", false, false),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_previous_user_row_bounds_orders_and_excludes_product_qa(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let old = insert_row(&pool, s.id, "assistant", "旧的那句", "2026-10-01T09:00:00Z").await;
        let _u1 = insert_row(&pool, s.id, "user", "上一条", "2026-10-01T10:00:00Z").await;
        let a1 = insert_row(
            &pool,
            s.id,
            "assistant",
            "今晚想吃什么",
            "2026-10-01T10:00:05Z",
        )
        .await;
        let a2 = insert_row(&pool, s.id, "assistant", "", "2026-10-01T10:00:06Z").await;
        let qa = insert_row(&pool, s.id, "assistant", "产品说明", "2026-10-01T10:00:07Z").await;
        sqlx::query("UPDATE engine.chat_messages SET channel = 'product_qa' WHERE id = $1")
            .bind(qa)
            .execute(&pool)
            .await
            .unwrap();
        let u2 = insert_row(&pool, s.id, "user", "这一条", "2026-10-01T11:00:00Z").await;
        react_at(&pool, old, "😂", "2026-10-01T09:30:00Z").await; // before the previous user row
        react_at(&pool, a2, "🔥", "2026-10-01T10:30:00Z").await;
        react_at(&pool, a1, "❤️", "2026-10-01T10:20:00Z").await;
        react_at(&pool, qa, "👍", "2026-10-01T10:40:00Z").await;

        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, u2)
            .await
            .unwrap();
        let seen: Vec<(&str, &str)> = got
            .iter()
            .map(|r| (r.content.as_str(), r.reaction.as_str()))
            .collect();
        assert_eq!(seen, vec![("今晚想吃什么", "❤️"), ("", "🔥")]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_previous_user_row_with_no_previous_user_row(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let greet = insert_row(&pool, s.id, "assistant", "你好呀", "2026-10-01T09:00:00Z").await;
        let first = insert_row(&pool, s.id, "user", "嗨", "2026-10-01T10:00:00Z").await;
        react_at(&pool, greet, "👋", "2026-10-01T09:10:00Z").await;
        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, first)
            .await
            .unwrap();
        assert_eq!(
            got.len(),
            1,
            "no previous user row: the session's start is the bound"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_previous_user_row_ignores_the_history_window(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let far = insert_row(&pool, s.id, "assistant", "很久以前", "2026-09-01T09:00:00Z").await;
        for i in 0..30 {
            insert_row(
                &pool,
                s.id,
                "assistant",
                &format!("填充{i}"),
                &format!("2026-09-02T09:{i:02}:00Z"),
            )
            .await;
        }
        let _prev = insert_row(&pool, s.id, "user", "上一条", "2026-10-01T10:00:00Z").await;
        let cur = insert_row(&pool, s.id, "user", "这一条", "2026-10-01T11:00:00Z").await;
        react_at(&pool, far, "❤️", "2026-10-01T10:30:00Z").await;
        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, cur)
            .await
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].content, "很久以前");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_previous_user_row_stops_at_the_current_row(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let a = insert_row(&pool, s.id, "assistant", "早", "2026-10-01T09:00:00Z").await;
        let _prev = insert_row(&pool, s.id, "user", "上一条", "2026-10-01T10:00:00Z").await;
        let cur = insert_row(&pool, s.id, "user", "这一条", "2026-10-01T11:00:00Z").await;
        let b = insert_row(&pool, s.id, "assistant", "晚", "2026-10-01T10:10:00Z").await;
        react_at(&pool, b, "❤️", "2026-10-01T10:30:00Z").await;
        react_at(&pool, a, "🔥", "2026-10-01T11:30:00Z").await;
        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, cur)
            .await
            .unwrap();
        let seen: Vec<(&str, &str)> = got
            .iter()
            .map(|r| (r.content.as_str(), r.reaction.as_str()))
            .collect();
        assert_eq!(seen, vec![("晚", "❤️")]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_previous_user_row_is_empty_for_a_foreign_message_id(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let a = insert_row(&pool, s.id, "assistant", "早", "2026-10-01T10:00:00Z").await;
        react_at(&pool, a, "❤️", "2026-10-01T10:30:00Z").await;
        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, Uuid::new_v4())
            .await
            .unwrap();
        assert!(got.is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reactions_since_previous_user_row_flags_image_rows(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let _prev = insert_row(&pool, s.id, "user", "上一条", "2026-10-01T10:00:00Z").await;
        let img = insert_row(&pool, s.id, "assistant", "", "2026-10-01T10:00:05Z").await;
        let txt = insert_row(&pool, s.id, "assistant", "文字", "2026-10-01T10:00:06Z").await;
        let cur = insert_row(&pool, s.id, "user", "这一条", "2026-10-01T11:00:00Z").await;
        sqlx::query("UPDATE engine.chat_messages SET metadata = $2::jsonb WHERE id = $1")
            .bind(img)
            .bind(r#"{"image": {"caption": "海边"}}"#)
            .execute(&pool)
            .await
            .unwrap();
        react_at(&pool, img, "🔥", "2026-10-01T10:20:00Z").await;
        react_at(&pool, txt, "❤️", "2026-10-01T10:30:00Z").await;
        let got = ChatRepo { pool: &pool }
            .reactions_since_previous_user_row(s.id, cur)
            .await
            .unwrap();
        let seen: Vec<(bool, &str)> = got
            .iter()
            .map(|r| (r.is_image, r.content.as_str()))
            .collect();
        assert_eq!(seen, vec![(true, ""), (false, "文字")]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_slim_projects_the_reaction(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let a = insert_row(&pool, s.id, "assistant", "早", "2026-10-01T10:00:00Z").await;
        react_at(&pool, a, "❤️", "2026-10-01T10:30:00Z").await;
        let rows = ChatRepo { pool: &pool }
            .history_slim(s.id, 10, 0)
            .await
            .unwrap();
        assert_eq!(rows[0].reaction.as_deref(), Some("❤️"));
        assert!(rows[0].reacted_at.is_some());
    }

    async fn insert_user_row(
        pool: &PgPool,
        session_id: Uuid,
        sent_at: &str,
        metadata: serde_json::Value,
        channel: Option<&str>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at, metadata, channel) \
             VALUES ($1, 'user', '', $2::timestamptz, $3, $4) RETURNING id",
        )
        .bind(session_id)
        .bind(sent_at)
        .bind(metadata)
        .bind(channel)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_action_metadata_reads_text_user_rows_newest_first_before_the_anchor(
        pool: PgPool,
    ) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", json!({"n": 1}), None).await;
        insert_row(&pool, s.id, "assistant", "a", "2026-10-01T09:01:00Z").await;
        insert_user_row(
            &pool,
            s.id,
            "2026-10-01T09:02:00Z",
            json!({"n": 2}),
            Some("product_qa"),
        )
        .await;
        insert_user_row(&pool, s.id, "2026-10-01T09:03:00Z", json!({"n": 3}), None).await;
        let anchor =
            insert_user_row(&pool, s.id, "2026-10-01T09:04:00Z", json!({"n": 4}), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T09:05:00Z", json!({"n": 5}), None).await;
        let repo = ChatRepo { pool: &pool };

        let before = repo
            .user_action_metadata(s.id, Some(anchor), 5)
            .await
            .unwrap();
        assert_eq!(before, vec![Some(json!({"n": 3})), Some(json!({"n": 1}))]);

        let newest = repo.user_action_metadata(s.id, None, 5).await.unwrap();
        assert_eq!(
            newest,
            vec![
                Some(json!({"n": 5})),
                Some(json!({"n": 4})),
                Some(json!({"n": 3})),
                Some(json!({"n": 1})),
            ]
        );

        let two = repo.user_action_metadata(s.id, None, 2).await.unwrap();
        assert_eq!(two, vec![Some(json!({"n": 5})), Some(json!({"n": 4}))]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_action_metadata_breaks_sent_at_ties_by_id(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let at = "2026-10-01T09:00:00Z";
        let mut ids = Vec::new();
        for n in 0..3 {
            ids.push((
                insert_user_row(&pool, s.id, at, json!({"n": n}), None).await,
                n,
            ));
        }
        ids.sort_by_key(|a| std::cmp::Reverse(a.0)); // newest first = id descending on a tie
        let anchor = ids[0].0;
        let got = ChatRepo { pool: &pool }
            .user_action_metadata(s.id, Some(anchor), 5)
            .await
            .unwrap();
        assert_eq!(
            got,
            vec![Some(json!({"n": ids[1].1})), Some(json!({"n": ids[2].1}))]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_action_metadata_with_a_foreign_anchor_reads_nothing(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let other = throwaway_session(&pool).await;
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", json!({"n": 1}), None).await;
        let foreign = insert_user_row(
            &pool,
            other.id,
            "2026-10-01T10:00:00Z",
            json!({"n": 9}),
            None,
        )
        .await;
        let repo = ChatRepo { pool: &pool };
        assert!(repo
            .user_action_metadata(s.id, Some(foreign), 5)
            .await
            .unwrap()
            .is_empty());
        assert!(repo
            .user_action_metadata(s.id, Some(Uuid::new_v4()), 5)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_action_metadata_reads_the_parent_and_its_sub_sessions(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let sub = seed_sub_session(&pool, &s).await;
        let other = throwaway_session(&pool).await;
        let other_sub = seed_sub_session(&pool, &other).await;
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", json!({"n": 1}), None).await;
        let in_date = insert_user_row(
            &pool,
            sub,
            "2026-10-01T09:30:00Z",
            json!({"n": 2, "action": {"type": "give"}}),
            None,
        )
        .await;
        let after =
            insert_user_row(&pool, s.id, "2026-10-01T10:00:00Z", json!({"n": 3}), None).await;
        insert_user_row(
            &pool,
            other_sub,
            "2026-10-01T09:45:00Z",
            json!({"n": 9}),
            None,
        )
        .await;
        let repo = ChatRepo { pool: &pool };

        // The date's rows interleave with the parent's by time.
        assert_eq!(
            repo.user_action_metadata(s.id, None, 5).await.unwrap(),
            vec![
                Some(json!({"n": 3})),
                Some(json!({"n": 2, "action": {"type": "give"}})),
                Some(json!({"n": 1})),
            ]
        );
        // An anchor in the sub-session pages the parent's view.
        assert_eq!(
            repo.user_action_metadata(s.id, Some(in_date), 5)
                .await
                .unwrap(),
            vec![Some(json!({"n": 1}))]
        );
        assert_eq!(
            repo.user_action_metadata(s.id, Some(after), 5)
                .await
                .unwrap()
                .len(),
            2
        );
        // The sub-session's own id reads only itself.
        assert_eq!(
            repo.user_action_metadata(sub, None, 5).await.unwrap(),
            vec![Some(json!({"n": 2, "action": {"type": "give"}}))]
        );
        // Another relationship's sub-session is not an anchor here.
        let foreign = insert_user_row(
            &pool,
            other_sub,
            "2026-10-01T09:50:00Z",
            json!({"n": 10}),
            None,
        )
        .await;
        assert!(repo
            .user_action_metadata(s.id, Some(foreign), 5)
            .await
            .unwrap()
            .is_empty());
    }

    /// A rating in the shape stored before `hunger` and `stamina` were
    /// removed, so reads cover rows written then.
    fn rated(social: &str) -> serde_json::Value {
        serde_json::json!({"needs": {"hunger": "mid", "social": social, "stamina": "mid", "emotional": "mid"}})
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_needs_writes_the_key_and_keeps_the_rest(pool: PgPool) {
        use eros_engine_core::drives::State;
        use eros_engine_core::needs::snapshot_json;
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let id = insert_user_row(
            &pool,
            s.id,
            "2026-10-01T09:00:00Z",
            json!({"action": {"type": "hug"}}),
            None,
        )
        .await;
        let repo = ChatRepo { pool: &pool };
        let mut state = State::at_rest(0);
        state.base.social = 0.25;
        repo.set_needs(id, &snapshot_json(&state, &Default::default()))
            .await
            .unwrap();
        let meta: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(meta["action"], json!({"type": "hug"}));
        assert_eq!(meta["needs"], snapshot_json(&state, &Default::default()));
        state.base.social = 0.75;
        repo.set_needs(id, &snapshot_json(&state, &Default::default()))
            .await
            .unwrap();
        let social: f64 = sqlx::query_scalar(
            "SELECT (metadata->'needs'->'base'->>'social')::float8 FROM engine.chat_messages WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(social, 0.75);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn set_needs_on_a_row_without_metadata(pool: PgPool) {
        use eros_engine_core::drives::State;
        use eros_engine_core::needs::snapshot_json;
        let s = throwaway_session(&pool).await;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', '') RETURNING id",
        )
        .bind(s.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = State::at_rest(0);
        ChatRepo { pool: &pool }
            .set_needs(id, &snapshot_json(&state, &Default::default()))
            .await
            .unwrap();
        let v: i64 = sqlx::query_scalar(
            "SELECT (metadata->'needs'->>'v')::int8 FROM engine.chat_messages WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(v, 2);
    }

    async fn metadata_of(pool: &PgPool, id: Uuid) -> serde_json::Value {
        sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn label_needs_applies_the_label_to_the_rows_state(pool: PgPool) {
        use eros_engine_core::drives::{apply_label, Label, State};
        use eros_engine_core::needs::{snapshot_json, Marks};
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let state = State::at_rest(0);
        let mut marks = Marks {
            woke_at: Some(at("2026-12-01T09:00:00Z")),
            ..Default::default()
        };
        marks.voiced.social = 1;
        let id = insert_user_row(
            &pool,
            s.id,
            "2026-12-01T10:00:00Z",
            json!({"client": "x", "needs": snapshot_json(&state, &marks)}),
            None,
        )
        .await;

        assert!(ChatRepo { pool: &pool }
            .label_needs(id, Label::Cold)
            .await
            .unwrap());

        let meta = metadata_of(&pool, id).await;
        let labelled = apply_label(&state, Label::Cold, at("2026-12-01T10:00:00Z"));
        assert_eq!(meta["needs"], snapshot_json(&labelled, &marks));
        assert_eq!(
            meta["needs"]["labels"][0]["at"].as_str().map(at),
            Some(at("2026-12-01T10:00:00Z"))
        );
        assert_eq!(meta["client"], json!("x"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn label_needs_is_dropped_once_a_later_user_row_exists(pool: PgPool) {
        use eros_engine_core::drives::{Label, State};
        use eros_engine_core::needs::snapshot_json;
        use serde_json::json;
        let meta = json!({"needs": snapshot_json(&State::at_rest(0), &Default::default())});
        let repo = ChatRepo { pool: &pool };
        let sent = "2026-12-01T10:00:00Z";
        let later = "2026-12-01T10:00:05Z";

        let s = throwaway_session(&pool).await;
        let id = insert_user_row(&pool, s.id, sent, meta.clone(), None).await;
        insert_user_row(&pool, s.id, later, json!({}), None).await;
        let before: String =
            sqlx::query_scalar("SELECT metadata::text FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!repo.label_needs(id, Label::Cold).await.unwrap());
        let after: String =
            sqlx::query_scalar("SELECT metadata::text FROM engine.chat_messages WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(after, before);

        // A later reply of the same session and a later user row of another
        // one are not later messages of the user here.
        let s = throwaway_session(&pool).await;
        let id = insert_user_row(&pool, s.id, sent, meta.clone(), None).await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'assistant', '', $2)",
        )
        .bind(s.id)
        .bind(at(later))
        .execute(&pool)
        .await
        .unwrap();
        let other = throwaway_session(&pool).await;
        insert_user_row(&pool, other.id, later, json!({}), None).await;
        assert!(repo.label_needs(id, Label::Cold).await.unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn label_needs_leaves_a_row_without_a_state(pool: PgPool) {
        use eros_engine_core::drives::{Label, State};
        use eros_engine_core::needs::snapshot_json;
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        let snapshot = snapshot_json(&State::at_rest(0), &Default::default());
        let mut later_version = snapshot.clone();
        later_version["v"] = json!(3);
        // Each row is the newest user row when it is labelled.
        for (sent, meta) in [
            ("2026-12-01T10:00:00Z", json!({"client": "x"})),
            ("2026-12-01T10:00:01Z", rated("low")),
            ("2026-12-01T10:00:02Z", json!({"needs": later_version})),
        ] {
            let id = insert_user_row(&pool, s.id, sent, meta.clone(), None).await;
            assert!(!repo.label_needs(id, Label::Cold).await.unwrap());
            assert_eq!(metadata_of(&pool, id).await, meta);
        }

        let meta = json!({ "needs": snapshot });
        let reply: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             VALUES ($1, 'assistant', '', $2) RETURNING id",
        )
        .bind(s.id)
        .bind(&meta)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!repo.label_needs(reply, Label::Cold).await.unwrap());
        assert_eq!(metadata_of(&pool, reply).await, meta);

        assert!(!repo.label_needs(Uuid::new_v4(), Label::Cold).await.unwrap());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn label_needs_applies_a_label_once(pool: PgPool) {
        use eros_engine_core::drives::{Label, State};
        use eros_engine_core::needs::snapshot_json;
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        let meta = json!({"needs": snapshot_json(&State::at_rest(0), &Default::default())});
        let id = insert_user_row(&pool, s.id, "2026-12-01T10:00:00Z", meta, None).await;
        let text = || {
            sqlx::query_scalar::<_, String>(
                "SELECT metadata::text FROM engine.chat_messages WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
        };

        assert!(repo.label_needs(id, Label::Cold).await.unwrap());
        let first = text().await.unwrap();
        assert!(!repo.label_needs(id, Label::Cold).await.unwrap());
        assert!(!repo.label_needs(id, Label::Hostile).await.unwrap());
        assert_eq!(text().await.unwrap(), first);
    }

    /// A stored state is matched as written: its values are not all short
    /// decimals.
    #[sqlx::test(migrations = "./migrations")]
    async fn label_needs_labels_a_state_of_long_decimals(pool: PgPool) {
        use eros_engine_core::drives::{Label, State};
        use eros_engine_core::needs::snapshot_json;
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        for i in 1..=200_u32 {
            let mut state = State::at_rest(0);
            let x = f64::from(i);
            state.base.social = x.sqrt().fract();
            state.base.emotional = (x * 0.7).sin().abs();
            state.mood.social = x.ln_1p().fract();
            state.mood.emotional = 1.0 / (x + 2.0);
            let meta = json!({"needs": snapshot_json(&state, &Default::default())});
            // Each row is the newest user row when it is labelled.
            let sent = format!("2026-12-01T10:{:02}:{:02}Z", i / 60, i % 60);
            let id = insert_user_row(&pool, s.id, &sent, meta, None).await;
            assert!(repo.label_needs(id, Label::Cold).await.unwrap(), "row {i}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn label_needs_does_not_overwrite_a_needs_value_changed_under_it(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let s1 = snapshot(0.25)["needs"].clone();
        let mut s2 = s1.clone();
        s2["voiced"] = json!({"social": 1});
        assert_ne!(s1, s2);
        let id = insert_user_row(
            &pool,
            s.id,
            "2026-12-01T10:00:00Z",
            json!({ "needs": s1 }),
            None,
        )
        .await;
        sqlx::query("UPDATE engine.chat_messages SET metadata = $2 WHERE id = $1")
            .bind(id)
            .bind(json!({ "needs": s2 }))
            .execute(&pool)
            .await
            .unwrap();
        let new = snapshot(0.75)["needs"].clone();
        let write = |expected: &serde_json::Value| {
            sqlx::query(LABEL_NEEDS_UPDATE)
                .bind(id)
                .bind(new.clone())
                .bind(expected.to_string())
                .execute(&pool)
        };

        assert_eq!(write(&s1).await.unwrap().rows_affected(), 0);
        assert_eq!(metadata_of(&pool, id).await["needs"], s2);
        assert_eq!(write(&s2).await.unwrap().rows_affected(), 1);
        assert_eq!(metadata_of(&pool, id).await["needs"], new);
    }

    /// A stored state whose `social` is `base`.
    fn snapshot(social: f64) -> serde_json::Value {
        let mut state = eros_engine_core::drives::State::at_rest(0);
        state.base.social = social;
        serde_json::json!({ "needs": eros_engine_core::needs::snapshot_json(&state, &Default::default()) })
    }

    fn social_of(r: &NeedsRating) -> f64 {
        match &r.stored {
            eros_engine_core::needs::Stored::State(s, _) => s.base.social,
            eros_engine_core::needs::Stored::Levels(_) => panic!("a rating, not a state"),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_needs_reads_the_newest_snapshot_across_the_instance(pool: PgPool) {
        use serde_json::json;
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, owner).await;
        let repo = ChatRepo { pool: &pool };
        let a = repo.create_session(owner, instance).await.unwrap();
        let b = repo.create_session(owner, instance).await.unwrap();
        // Same owner, another persona: must never leak in.
        let other_instance = seed_persona_instance(&pool, owner).await;
        let other = repo.create_session(owner, other_instance).await.unwrap();
        insert_user_row(&pool, a.id, "2026-10-01T09:00:00Z", snapshot(0.2), None).await;
        insert_user_row(&pool, b.id, "2026-10-01T10:00:00Z", snapshot(0.8), None).await;
        insert_user_row(&pool, a.id, "2026-10-01T11:00:00Z", json!({}), None).await;
        insert_user_row(&pool, other.id, "2026-10-01T12:00:00Z", snapshot(0.5), None).await;

        let got = repo.latest_needs(instance, None).await.unwrap().unwrap();
        assert_eq!(social_of(&got), 0.8);
        assert_eq!(got.rated_at, at("2026-10-01T10:00:00Z"));
        assert_eq!(got.anchor_at, None);
        assert!(repo
            .latest_needs(Uuid::new_v4(), None)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_needs_with_an_anchor_reads_strictly_before_it(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, owner).await;
        let repo = ChatRepo { pool: &pool };
        let s = repo.create_session(owner, instance).await.unwrap();
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", snapshot(0.2), None).await;
        let anchor =
            insert_user_row(&pool, s.id, "2026-10-01T10:00:00Z", snapshot(0.8), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T11:00:00Z", snapshot(0.5), None).await;

        let got = repo
            .latest_needs(instance, Some(anchor))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            social_of(&got),
            0.2,
            "the anchor's own snapshot is excluded"
        );
        assert_eq!(got.rated_at, at("2026-10-01T09:00:00Z"));
        assert_eq!(got.anchor_at, Some(at("2026-10-01T10:00:00Z")));
        assert!(repo
            .latest_needs(instance, Some(Uuid::new_v4()))
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn latest_needs_through_a_row_reads_at_or_before_it(pool: PgPool) {
        use serde_json::json;
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, owner).await;
        let repo = ChatRepo { pool: &pool };
        let s = repo.create_session(owner, instance).await.unwrap();
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", snapshot(0.2), None).await;
        let own = insert_user_row(&pool, s.id, "2026-10-01T10:00:00Z", snapshot(0.8), None).await;
        let bare = insert_user_row(&pool, s.id, "2026-10-01T10:30:00Z", json!({}), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T11:00:00Z", snapshot(0.5), None).await;

        let got = repo
            .latest_needs_through(instance, own)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(social_of(&got), 0.8, "the row's own snapshot is included");
        assert_eq!(got.rated_at, at("2026-10-01T10:00:00Z"));
        assert_eq!(got.anchor_at, None);
        let got = repo
            .latest_needs_through(instance, bare)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(social_of(&got), 0.8, "a later snapshot is not");
        assert!(repo
            .latest_needs_through(instance, Uuid::new_v4())
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_old_rating_is_still_read(pool: PgPool) {
        use eros_engine_core::needs::{NeedLevel, Stored};
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, owner).await;
        let repo = ChatRepo { pool: &pool };
        let s = repo.create_session(owner, instance).await.unwrap();
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", rated("high"), None).await;
        let got = repo.latest_needs(instance, None).await.unwrap().unwrap();
        let Stored::Levels(levels) = got.stored else {
            panic!("an old rating reads as levels");
        };
        assert_eq!(levels.social, NeedLevel::High);
        assert_eq!(levels.outing, NeedLevel::Mid);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_newest_snapshot_that_does_not_parse_reads_as_none(pool: PgPool) {
        use serde_json::json;
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, owner).await;
        let repo = ChatRepo { pool: &pool };
        let s = repo.create_session(owner, instance).await.unwrap();
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", snapshot(0.2), None).await;
        for (minute, broken) in [
            json!({"needs": {"social": "starving"}}),
            json!({"needs": {"v": 2}}),
        ]
        .into_iter()
        .enumerate()
        {
            let sent = format!("2026-10-01T10:0{minute}:00Z");
            insert_user_row(&pool, s.id, &sent, broken, None).await;
            assert!(repo.latest_needs(instance, None).await.unwrap().is_none());
        }
    }

    /// A row written by a later version (after a rollback, say) is passed
    /// over: the newest snapshot this version reads is the one used, so her
    /// state is not reset.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_snapshot_of_a_later_version_is_skipped(pool: PgPool) {
        use serde_json::json;
        let owner = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, owner).await;
        let repo = ChatRepo { pool: &pool };
        let s = repo.create_session(owner, instance).await.unwrap();
        insert_user_row(&pool, s.id, "2026-10-01T09:00:00Z", snapshot(0.2), None).await;
        let later = insert_user_row(
            &pool,
            s.id,
            "2026-10-01T10:00:00Z",
            json!({"needs": {"v": 3, "state": {}}}),
            None,
        )
        .await;
        let got = repo.latest_needs(instance, None).await.unwrap().unwrap();
        assert_eq!(social_of(&got), 0.2);
        assert_eq!(got.rated_at, at("2026-10-01T09:00:00Z"));
        // The same holds when a turn anchors after the later row.
        let anchor = insert_user_row(&pool, s.id, "2026-10-01T11:00:00Z", json!({}), None).await;
        let got = repo
            .latest_needs(instance, Some(anchor))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(social_of(&got), 0.2);
        let _ = later;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn turn_timing_orders_rows_of_one_instant_by_id(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        let id = |n: u128| Uuid::from_u128(n);
        let put = |n: u128, role: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "INSERT INTO engine.chat_messages (id, session_id, role, content, sent_at) \
                     VALUES ($1, $2, $3, '', '2026-10-01T10:00:00Z')",
                )
                .bind(id(n))
                .bind(s.id)
                .bind(role)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        // Five rows of the same instant; the turn's own is number 3.
        put(1, "user").await;
        put(2, "assistant").await;
        put(3, "user").await;
        put(4, "assistant").await;
        put(5, "user").await;
        let t = repo.turn_timing(id(3)).await.unwrap().unwrap();
        assert_eq!(t.recent_user_messages, 2, "rows 1 and 3, not 5");
        assert_eq!(
            t.previous_reply_at,
            Some(at("2026-10-01T10:00:00Z")),
            "row 2 sorts before the turn; row 4 does not"
        );
        let first = repo.turn_timing(id(1)).await.unwrap().unwrap();
        assert_eq!(first.recent_user_messages, 1);
        assert_eq!(first.previous_reply_at, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn turn_timing_looks_for_her_reply_in_the_last_minute_only(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        insert_row(&pool, s.id, "assistant", "嗯", "2026-10-01T09:58:00Z").await;
        let row = insert_user_row(&pool, s.id, "2026-10-01T10:00:00Z", json!({}), None).await;
        let t = ChatRepo { pool: &pool }
            .turn_timing(row)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            t.previous_reply_at, None,
            "two minutes back is not a quick reply"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn turn_timing_reads_the_row_the_reply_before_and_the_recent_count(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        // Eleven minutes back: outside the window.
        insert_user_row(&pool, s.id, "2026-10-01T09:49:00Z", json!({}), None).await;
        insert_row(&pool, s.id, "assistant", "早", "2026-10-01T09:49:30Z").await;
        insert_user_row(&pool, s.id, "2026-10-01T09:55:00Z", json!({}), None).await;
        insert_row(&pool, s.id, "assistant", "嗯", "2026-10-01T09:59:20Z").await;
        let row = insert_user_row(&pool, s.id, "2026-10-01T10:00:00Z", json!({}), None).await;
        // A reply that came after the row is not "before" it.
        insert_row(&pool, s.id, "assistant", "好", "2026-10-01T10:00:05Z").await;
        insert_user_row(&pool, s.id, "2026-10-01T10:01:00Z", json!({}), None).await;

        let t = repo.turn_timing(row).await.unwrap().unwrap();
        assert_eq!(t.sent_at, at("2026-10-01T10:00:00Z"));
        assert_eq!(t.previous_reply_at, Some(at("2026-10-01T09:59:20Z")));
        assert_eq!(t.recent_user_messages, 2, "09:55 and itself");

        let first = throwaway_session(&pool).await;
        let only = insert_user_row(&pool, first.id, "2026-10-01T10:00:00Z", json!({}), None).await;
        let t = repo.turn_timing(only).await.unwrap().unwrap();
        assert_eq!(t.previous_reply_at, None);
        assert_eq!(t.recent_user_messages, 1);
        assert!(repo.turn_timing(Uuid::new_v4()).await.unwrap().is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_message_times_are_the_earlier_user_rows_newest_first(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let other = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        insert_user_row(&pool, s.id, "2026-10-01T00:10:00Z", json!({}), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T00:50:00Z", json!({}), None).await;
        insert_row(&pool, s.id, "assistant", "嗯", "2026-10-01T00:50:20Z").await;
        insert_user_row(&pool, s.id, "2026-10-01T01:05:00Z", json!({}), None).await;
        insert_user_row(&pool, other.id, "2026-10-01T01:10:00Z", json!({}), None).await;
        // Another session of the same persona: a message there reached her too.
        let sibling = repo
            .create_session(s.user_id, s.instance_id.unwrap())
            .await
            .unwrap();
        insert_user_row(&pool, sibling.id, "2026-10-01T01:15:00Z", json!({}), None).await;
        let row = insert_user_row(&pool, s.id, "2026-10-01T01:20:00Z", json!({}), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T01:30:00Z", json!({}), None).await;

        assert_eq!(
            repo.user_message_times(row, at("2026-10-01T00:30:00Z"))
                .await
                .unwrap(),
            [
                at("2026-10-01T01:15:00Z"),
                at("2026-10-01T01:05:00Z"),
                at("2026-10-01T00:50:00Z")
            ],
            "her replies, another persona's session, the row itself and later rows are left out"
        );
        assert_eq!(
            repo.user_message_times(row, at("2026-10-01T00:50:00Z"))
                .await
                .unwrap()
                .len(),
            3,
            "`since` is inclusive"
        );
        assert!(repo
            .user_message_times(Uuid::new_v4(), at("2026-10-01T00:00:00Z"))
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn user_messages_before_are_the_earlier_user_rows_with_ids_newest_first(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let other = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        insert_user_row(&pool, s.id, "2026-10-01T00:10:00Z", json!({}), None).await;
        let first = insert_user_row(&pool, s.id, "2026-10-01T00:50:00Z", json!({}), None).await;
        insert_row(&pool, s.id, "assistant", "嗯", "2026-10-01T00:50:20Z").await;
        let second = insert_user_row(&pool, s.id, "2026-10-01T01:05:00Z", json!({}), None).await;
        insert_user_row(&pool, other.id, "2026-10-01T01:10:00Z", json!({}), None).await;
        // Another session of the same persona: a message there reached her too.
        let sibling = repo
            .create_session(s.user_id, s.instance_id.unwrap())
            .await
            .unwrap();
        let third =
            insert_user_row(&pool, sibling.id, "2026-10-01T01:15:00Z", json!({}), None).await;
        let row = insert_user_row(&pool, s.id, "2026-10-01T01:20:00Z", json!({}), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T01:30:00Z", json!({}), None).await;

        assert_eq!(
            repo.user_messages_before(row, at("2026-10-01T00:30:00Z"))
                .await
                .unwrap(),
            [
                (third, at("2026-10-01T01:15:00Z")),
                (second, at("2026-10-01T01:05:00Z")),
                (first, at("2026-10-01T00:50:00Z")),
            ],
            "her replies, another persona's session, the row itself and later rows are left out"
        );
        assert_eq!(
            repo.user_messages_before(row, at("2026-10-01T00:50:00Z"))
                .await
                .unwrap()
                .len(),
            3,
            "`since` is inclusive"
        );
        assert!(repo
            .user_messages_before(Uuid::new_v4(), at("2026-10-01T00:00:00Z"))
            .await
            .unwrap()
            .is_empty());
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §5.3: a burst answered as one turn is one message and the
    /// rows she answers with are one message, over her 1:1 text sessions.
    #[sqlx::test(migrations = "./migrations")]
    async fn messages_with_user_counts_messages_and_not_rows(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let (user, instance) = (s.user_id, s.instance_id.unwrap());
        let repo = ChatRepo { pool: &pool };
        let sibling = repo.create_session(user, instance).await.unwrap().id;
        let other = throwaway_session(&pool).await.id;
        let put = |session: Uuid, role: &'static str, to: Option<Uuid>, qa: bool| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages \
                         (session_id, role, content, user_message_id, channel) \
                     VALUES ($1, $2, '嗯', $3, $4) RETURNING id",
                )
                .bind(session)
                .bind(role)
                .bind(to)
                .bind(qa.then_some("product_qa"))
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let count = || repo.messages_with_user(instance, user);
        assert_eq!(count().await.unwrap(), 0);

        // Three lines answered as one turn, with two rows.
        let mut lines = Vec::new();
        for _ in 0..3 {
            lines.push(put(s.id, "user", None, false).await);
        }
        assert_eq!(count().await.unwrap(), 3, "not merged yet");
        let queue = |message: Uuid, into: Option<Uuid>| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_turn_queue \
                         (session_id, user_message_id, user_id, status, merged_into) \
                     VALUES ($1, $2, $3, \
                             CASE WHEN $4::uuid IS NULL THEN 'done' ELSE 'merged' END, $4) \
                     RETURNING id",
                )
                .bind(s.id)
                .bind(message)
                .bind(user)
                .bind(into)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let driving = queue(lines[2], None).await;
        queue(lines[0], Some(driving)).await;
        queue(lines[1], Some(driving)).await;
        put(s.id, "assistant", Some(lines[2]), false).await;
        put(s.id, "assistant", Some(lines[2]), false).await;
        assert_eq!(count().await.unwrap(), 2);

        // A message of hers that answers nothing, and another session.
        put(s.id, "assistant", None, false).await;
        put(sibling, "user", None, false).await;
        assert_eq!(count().await.unwrap(), 4);

        // Product help, another persona, a voice session or a date.
        put(s.id, "user", None, true).await;
        put(s.id, "assistant", None, true).await;
        put(other, "user", None, false).await;
        assert_eq!(count().await.unwrap(), 4);
        for channel in ["voice", "activity"] {
            let spoken = repo.create_session(user, instance).await.unwrap().id;
            sqlx::query("UPDATE engine.chat_sessions SET channel = $2 WHERE id = $1")
                .bind(spoken)
                .bind(channel)
                .execute(&pool)
                .await
                .unwrap();
            put(spoken, "user", None, false).await;
            assert_eq!(count().await.unwrap(), 4, "{channel}");
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn last_user_message_at_is_the_newest_user_row_of_the_persona(pool: PgPool) {
        use serde_json::json;
        let s = throwaway_session(&pool).await;
        let instance = s.instance_id.unwrap();
        let other = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        assert_eq!(repo.last_user_message_at(instance).await.unwrap(), None);
        insert_user_row(&pool, s.id, "2026-10-01T00:10:00Z", json!({}), None).await;
        insert_user_row(&pool, s.id, "2026-10-01T00:50:00Z", json!({}), None).await;
        insert_row(&pool, s.id, "assistant", "嗯", "2026-10-01T00:55:00Z").await;
        insert_user_row(&pool, other.id, "2026-10-01T02:00:00Z", json!({}), None).await;
        assert_eq!(
            repo.last_user_message_at(instance).await.unwrap(),
            Some(at("2026-10-01T00:50:00Z"))
        );
        // Any session of hers counts.
        let sibling = repo.create_session(s.user_id, instance).await.unwrap();
        insert_user_row(&pool, sibling.id, "2026-10-01T01:00:00Z", json!({}), None).await;
        assert_eq!(
            repo.last_user_message_at(instance).await.unwrap(),
            Some(at("2026-10-01T01:00:00Z"))
        );
    }

    fn event_row(meta: serde_json::Value) -> ProactiveInsert {
        ProactiveInsert {
            id: Uuid::new_v4(),
            content: "刚被叫去加班".into(),
            generation_id: None,
            metadata: meta,
            llm_attempts: None,
            gateway_errors: None,
        }
    }

    fn t(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_event_counts_as_a_message_for_openers_and_holidays(pool: PgPool) {
        let s = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        let since = t("2026-10-01T09:00:00Z");
        crate::events::EventRepo { pool: &pool }
            .insert(
                &crate::events::NewEvent {
                    instance_id: s.instance_id.unwrap(),
                    session_id: s.id,
                    event_key: "k1",
                    kind: eros_engine_core::events::EventKind::TempWork,
                    started_at: t("2026-10-01T10:00:00Z"),
                    ends_at: t("2026-10-01T14:00:00Z"),
                },
                Some(&event_row(serde_json::json!({"proactive": "event"}))),
            )
            .await
            .unwrap()
            .unwrap();
        assert!(repo.has_message_since(s.id, since).await.unwrap());
        let opener = event_row(serde_json::json!({"proactive": "just_opened", "open_key": "o1"}));
        assert!(
            repo.insert_open_message(s.id, since, &opener)
                .await
                .unwrap()
                .is_none(),
            "an opener yields to an event that landed after its request began"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_instruction_row_is_marked_and_is_no_line(pool: PgPool) {
        let session = throwaway_session(&pool).await;
        let repo = ChatRepo { pool: &pool };
        let typed = seed_row(&pool, session.id, "user", "看看你", 1, None, None).await;
        let picture = seed_row(&pool, session.id, "assistant", "好呀", 2, None, None).await;

        let alone = repo
            .insert_instruction_row(session.id, "换套衣服", picture)
            .await
            .unwrap();
        let row = AssistantInsert {
            id: Uuid::new_v4(),
            content: "给你".into(),
            assistant_action_type: "reply".into(),
            continues_from_message_id: None,
            truncated: false,
            generation_id: None,
            filter_audit: None,
            metadata: None,
            llm_attempts: None,
            gateway_errors: None,
            speaker_session_id: None,
        };
        let with_picture = repo
            .insert_instruction_turn(session.id, "换个背景", picture, &row)
            .await
            .unwrap();

        for id in [alone, with_picture] {
            let metadata: serde_json::Value =
                sqlx::query_scalar("SELECT metadata FROM engine.chat_messages WHERE id = $1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(
                metadata,
                serde_json::json!({"reply_to_message_id": picture, "image_edit": true})
            );
        }

        let lines = crate::user_view::UserViewRepo { pool: &pool }
            .unread_lines(session.user_id, 10)
            .await
            .unwrap();
        assert_eq!(lines.iter().map(|l| l.id).collect::<Vec<_>>(), [typed]);
    }

    /// The contents `window_rows` returns, and its cut count.
    async fn window(
        pool: &PgPool,
        session_id: Uuid,
        since: Option<i64>,
        before: Uuid,
        limit: i64,
    ) -> (Vec<String>, i64) {
        // `seed_row` counts its seconds from 2026-10-12T00:00:00Z.
        let since = since.map(|s| DateTime::from_timestamp(1_791_763_200 + s, 0).unwrap());
        let (rows, cut) = ChatRepo { pool }
            .window_rows(session_id, since, before, limit)
            .await
            .unwrap();
        (rows.into_iter().map(|r| r.content).collect(), cut)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn window_rows_keeps_turns_together(pool: PgPool) {
        let s = throwaway_session(&pool).await.id;
        let u0 = seed_row(&pool, s, "user", "u0", 0, None, None).await;
        seed_row(&pool, s, "assistant", "a0", 5, Some(u0), None).await;
        let u1 = seed_row(&pool, s, "user", "u1", 10, None, None).await;
        let u2 = seed_row(&pool, s, "user", "u2", 11, None, None).await;
        seed_row(&pool, s, "assistant", "a1", 12, Some(u1), None).await;
        seed_row(&pool, s, "assistant", "a2", 13, Some(u2), None).await;
        seed_row(&pool, s, "assistant", "unprompted", 20, None, None).await;
        let u3 = seed_row(&pool, s, "user", "u3", 30, None, None).await;
        let now = seed_row(&pool, s, "user", "now", 40, None, None).await;
        seed_row(&pool, s, "assistant", "a3", 41, Some(u3), None).await;
        seed_row(&pool, s, "assistant", "a-now", 42, Some(now), None).await;

        let (got, cut) = window(&pool, s, Some(0), now, 40).await;
        assert_eq!(got, ["u1", "a1", "u2", "a2", "unprompted", "u3", "a3"]);
        assert_eq!(cut, 0);

        let (got, _) = window(&pool, s, None, now, 40).await;
        assert_eq!(got[..2], ["u0", "a0"]);
        assert_eq!(got.len(), 9);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn window_rows_leaves_out_what_is_settled(pool: PgPool) {
        let s = throwaway_session(&pool).await.id;
        // (user line, metadata, channel)
        let turns = [
            (
                "refused hug",
                Some(serde_json::json!({"action": {"type": "hug", "response": "refuse"}})),
                None,
            ),
            (
                "accepted date",
                Some(serde_json::json!({"action": {"type": "date", "response": "accept"}})),
                None,
            ),
            ("question", None, Some("product_qa")),
            ("spoken", None, Some("voice")),
            (
                "accepted hug",
                Some(serde_json::json!({"action": {"type": "hug", "response": "accept"}})),
                None,
            ),
            ("ghosted", None, None),
            ("ok", None, None),
        ];
        for (i, (line, metadata, channel)) in turns.into_iter().enumerate() {
            let secs = i as i64 * 10;
            let u = seed_row(&pool, s, "user", line, secs, None, None).await;
            sqlx::query(
                "UPDATE engine.chat_messages \
                    SET metadata = $2, channel = $3, ghost_decision = $4 WHERE id = $1",
            )
            .bind(u)
            .bind(metadata)
            .bind(channel)
            .bind(line == "ghosted")
            .execute(&pool)
            .await
            .unwrap();
            if line != "ghosted" {
                let reply = format!("re {line}");
                let a = seed_row(&pool, s, "assistant", &reply, secs + 1, Some(u), None).await;
                sqlx::query("UPDATE engine.chat_messages SET channel = $2 WHERE id = $1")
                    .bind(a)
                    .bind(channel)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        }
        let now = seed_row(&pool, s, "user", "now", 100, None, None).await;

        let (got, cut) = window(&pool, s, None, now, 40).await;
        assert_eq!(
            got,
            ["accepted hug", "re accepted hug", "ghosted", "ok", "re ok"]
        );
        assert_eq!(cut, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn window_rows_cuts_the_oldest(pool: PgPool) {
        let s = throwaway_session(&pool).await.id;
        for i in 0..45 {
            seed_row(&pool, s, "user", &format!("m{i}"), i, None, None).await;
        }
        let now = seed_row(&pool, s, "user", "now", 100, None, None).await;

        let (got, cut) = window(&pool, s, None, now, 40).await;
        let newest: Vec<String> = (5..45).map(|i| format!("m{i}")).collect();
        assert_eq!(got, newest);
        assert_eq!(cut, 5);
    }

    // ── A burst read as one message ───────────────────────────────────

    /// A session's rows laid out by hand: `sent_at` runs in minutes.
    struct Burst {
        pool: PgPool,
        session: Uuid,
    }

    impl Burst {
        async fn new(pool: PgPool) -> Self {
            let session = throwaway_session(&pool).await.id;
            Self { pool, session }
        }

        async fn say(&self, minute: i64, role: &str, content: &str, answers: Option<Uuid>) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.chat_messages \
                     (session_id, role, content, user_message_id, sent_at) \
                 VALUES ($1, $2, $3, $4, \
                         timestamptz '2026-12-01 08:00+00' + make_interval(mins => $5::int)) \
                 RETURNING id",
            )
            .bind(self.session)
            .bind(role)
            .bind(content)
            .bind(answers)
            .bind(minute)
            .fetch_one(&self.pool)
            .await
            .unwrap()
        }

        async fn user(&self, minute: i64, content: &str) -> Uuid {
            self.say(minute, "user", content, None).await
        }

        async fn reply(&self, minute: i64, content: &str, to: Uuid) -> Uuid {
            self.say(minute, "assistant", content, Some(to)).await
        }

        /// Queue rows for `lines` in order, all merged into the last one.
        async fn merge(&self, lines: &[Uuid]) {
            let (driving, earlier) = lines.split_last().unwrap();
            let queue = |message: Uuid, n: usize, into: Option<Uuid>| async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_turn_queue \
                         (session_id, user_message_id, user_id, status, merged_into, created_at) \
                     VALUES ($1, $2, gen_random_uuid(), \
                             CASE WHEN $3::uuid IS NULL THEN 'done' ELSE 'merged' END, $3, \
                             now() + make_interval(secs => $4::float8)) RETURNING id",
                )
                .bind(self.session)
                .bind(message)
                .bind(into)
                .bind(n as f64)
                .fetch_one(&self.pool)
                .await
                .unwrap()
            };
            let into = queue(*driving, earlier.len(), None).await;
            for (n, line) in earlier.iter().enumerate() {
                queue(*line, n, Some(into)).await;
            }
        }

        async fn window(&self, anchor: Uuid, limit: i64) -> Vec<String> {
            ChatRepo { pool: &self.pool }
                .history_up_to(self.session, anchor, limit)
                .await
                .unwrap()
                .into_iter()
                .map(|m| m.content)
                .collect()
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn history_up_to_reads_a_burst_as_one_message(pool: PgPool) {
        let s = Burst::new(pool).await;
        let hi = s.user(0, "hi").await;
        s.reply(1, "hello", hi).await;
        let a = s.user(2, "a").await;
        let b = s.user(3, "b").await;
        let c = s.user(4, "c").await;
        s.merge(&[a, b, c]).await;
        assert_eq!(s.window(c, 2).await, ["hello", "a\nb\nc"]);
        let rows = ChatRepo { pool: &s.pool }
            .history_up_to(s.session, c, 2)
            .await
            .unwrap();
        assert_eq!(rows[1].id, c);

        // A later turn reads it the same way.
        s.reply(5, "all three", c).await;
        let d = s.user(6, "d").await;
        assert_eq!(s.window(d, 3).await, ["a\nb\nc", "all three", "d"]);

        // The routes' read keeps every line.
        let stored = ChatRepo { pool: &s.pool }
            .history(s.session, 50, 0)
            .await
            .unwrap();
        assert_eq!(stored.len(), 7);
        assert_eq!(stored[4].content, "c");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_line_merged_into_a_newer_turn_stands_in_an_older_window(pool: PgPool) {
        let s = Burst::new(pool).await;
        let b = s.user(0, "b").await;
        let x = s.user(1, "x").await;
        let g = s.user(2, "g").await;
        s.merge(&[b, g]).await;
        assert_eq!(s.window(x, 10).await, ["b", "x"]);
        assert_eq!(s.window(g, 10).await, ["x", "b\ng"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_reply_stored_after_the_anchor_stands_after_its_message(pool: PgPool) {
        let s = Burst::new(pool).await;
        let a = s.user(0, "a").await;
        let b = s.user(1, "b").await;
        s.reply(2, "to a", a).await;
        s.reply(3, "to a, too", a).await;
        s.reply(4, "to b", b).await;
        let c = s.user(5, "c").await;
        s.reply(6, "to c", c).await;
        assert_eq!(s.window(b, 10).await, ["a", "to a", "to a, too", "b"]);
        assert_eq!(s.window(b, 2).await, ["to a, too", "b"]);
        assert_eq!(
            s.window(c, 10).await,
            ["a", "to a", "to a, too", "b", "to b", "c"]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_assistant_anchor_is_last_and_reads_nothing_after_it(pool: PgPool) {
        let s = Burst::new(pool).await;
        let a = s.user(0, "a").await;
        let b = s.user(1, "b").await;
        let to_a = s.reply(2, "to a", a).await;
        s.reply(3, "to b", b).await;
        assert_eq!(s.window(to_a, 10).await, ["a", "b", "to a"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_stretch_leaves_out_the_lines_of_its_own_turn(pool: PgPool) {
        let s = Burst::new(pool).await;
        let old = s.user(0, "old").await;
        let a = s.user(1, "a").await;
        let x = s.user(2, "x").await;
        s.reply(3, "to x", x).await;
        let b = s.user(4, "b").await;
        s.merge(&[a, b]).await;
        let (rows, cut) = ChatRepo { pool: &s.pool }
            .window_rows(s.session, None, b, 40)
            .await
            .unwrap();
        let said: Vec<_> = rows.iter().map(|m| m.content.as_str()).collect();
        assert_eq!((said, cut), (vec!["old", "x", "to x"], 0));

        // A later stretch reads every line of that turn.
        s.merge(&[old]).await;
        let c = s.user(5, "c").await;
        let (rows, _) = ChatRepo { pool: &s.pool }
            .window_rows(s.session, None, c, 40)
            .await
            .unwrap();
        assert_eq!(rows.len(), 5);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn marking_a_turn_marks_all_its_lines(pool: PgPool) {
        let s = Burst::new(pool).await;
        let other = s.user(0, "other").await;
        let a = s.user(1, "a").await;
        let b = s.user(2, "b").await;
        s.merge(&[a, b]).await;
        let repo = ChatRepo { pool: &s.pool };
        repo.mark_user_message_consumed(b).await.unwrap();
        let marked: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages \
             WHERE read_at IS NOT NULL ORDER BY sent_at",
        )
        .fetch_all(&s.pool)
        .await
        .unwrap();
        assert_eq!(marked, [a, b]);
        assert_ne!(marked[0], other);
    }
}
