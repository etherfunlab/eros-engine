// SPDX-License-Identifier: AGPL-3.0-only
//! Message reactions (spec 2026-10-05-message-reactions-design.md §5): set,
//! clear, and the deployment's allowed range.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::chat::ChatRepo;
use eros_engine_store::group::GroupRepo;

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::reaction::ReactionAllowlist;
use crate::routes::companion::require_session_for_user;
use crate::state::AppState;

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ReactionRequest {
    /// Exactly one standard emoji; skin-tone variants included.
    pub emoji: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ReactionResponse {
    pub message_id: Uuid,
    /// The emoji as stored: fully qualified.
    pub emoji: String,
    pub reacted_at: DateTime<Utc>,
}

/// A row's reaction as the history routes return it: the user's on an
/// assistant row, of a 1:1 session or of a group; hers on a user row of a 1:1
/// session.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ReactionView {
    pub emoji: String,
    pub reacted_at: DateTime<Utc>,
}

/// The history routes' view of a row's reaction; `None` unless both columns
/// are set (the table's CHECK keeps them together).
pub(crate) fn reaction_view(
    emoji: Option<String>,
    at: Option<DateTime<Utc>>,
) -> Option<ReactionView> {
    Some(ReactionView {
        emoji: emoji?,
        reacted_at: at?,
    })
}

/// One group member's reaction on a user row of a group, as the history
/// routes return it (spec 2026-12-07-group-seven-members-and-group-chat-
/// reaction-design.md §8).
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct GroupReactionView {
    /// The member's 1:1 session — the id a group line carries as
    /// `speaker_session_id`. Omitted once that session is gone; the reaction
    /// stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member_session_id: Option<Uuid>,
    pub emoji: String,
    pub reacted_at: DateTime<Utc>,
}

/// The reactions on these group messages, each message's oldest first.
/// Messages with none are absent from the map.
pub(crate) async fn group_reactions_for(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<GroupReactionView>>, AppError> {
    let mut by_message: HashMap<Uuid, Vec<GroupReactionView>> = HashMap::new();
    for r in (GroupRepo { pool }).reactions_for(ids).await? {
        by_message
            .entry(r.message_id)
            .or_default()
            .push(GroupReactionView {
                member_session_id: r.member_session_id,
                emoji: r.emoji,
                reacted_at: r.reacted_at,
            });
    }
    Ok(by_message)
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ReactionAllowlistResponse {
    /// `null`: every standard emoji. Otherwise the allowed base emoji, in the
    /// deployment's order; every skin tone of a listed emoji is allowed.
    pub allowed: Option<Vec<String>>,
}

/// Ownership first, then the message, then the body — a caller never learns
/// whether an emoji is valid on a session it does not own.
pub(crate) async fn set_reaction_for(
    state: &AppState,
    session_id: Uuid,
    message_id: Uuid,
    user_id: Uuid,
    emoji: &str,
) -> Result<ReactionResponse, AppError> {
    let repo = assistant_row(state, session_id, message_id, user_id).await?;
    let emoji = crate::reaction::validate(emoji, state.config.reaction_emoji.as_ref())
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let (emoji, reacted_at) = repo
        .set_reaction(message_id, emoji)
        .await?
        .ok_or_else(|| AppError::Conflict("not an assistant message".into()))?;
    Ok(ReactionResponse {
        message_id,
        emoji,
        reacted_at,
    })
}

pub(crate) async fn clear_reaction_for(
    state: &AppState,
    session_id: Uuid,
    message_id: Uuid,
    user_id: Uuid,
) -> Result<(), AppError> {
    assistant_row(state, session_id, message_id, user_id)
        .await?
        .clear_reaction(message_id)
        .await?;
    Ok(())
}

/// The shared checks: the session is the caller's, the message is in it, and
/// it is an assistant row. A 1:1 session and a group take the same path; in a
/// group the row is a member's line.
async fn assistant_row<'a>(
    state: &'a AppState,
    session_id: Uuid,
    message_id: Uuid,
    user_id: Uuid,
) -> Result<ChatRepo<'a>, AppError> {
    require_session_for_user(state, session_id, user_id).await?;
    let repo = ChatRepo { pool: &state.pool };
    let row = repo
        .message_by_id_in_session(session_id, message_id)
        .await?
        .ok_or_else(|| AppError::NotFound("no such message".into()))?;
    if row.role != "assistant" {
        return Err(AppError::Conflict("not an assistant message".into()));
    }
    Ok(repo)
}

pub(crate) fn allowlist_response(allow: Option<&ReactionAllowlist>) -> ReactionAllowlistResponse {
    ReactionAllowlistResponse {
        allowed: allow.map(|a| a.listing().iter().map(|s| s.to_string()).collect()),
    }
}

#[utoipa::path(
    put,
    path = "/v2/comp/session/{session_id}/message/{message_id}/reaction",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id, of a 1:1 session or a group"),
        ("message_id" = Uuid, Path, description = "An assistant message in that session; in a group, a member's line")
    ),
    request_body = ReactionRequest,
    responses(
        (status = 200, body = ReactionResponse),
        (status = 400, description = "not exactly one standard emoji, or not allowed on this deployment"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session or message not found"),
        (status = 409, description = "not an assistant message")
    ),
    security(("bearer" = []))
)]
async fn put_reaction(
    State(state): State<AppState>,
    Path((session_id, message_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<ReactionRequest>,
) -> Result<Json<ReactionResponse>, AppError> {
    set_reaction_for(&state, session_id, message_id, user_id, &req.emoji)
        .await
        .map(Json)
}

#[utoipa::path(
    delete,
    path = "/v2/comp/session/{session_id}/message/{message_id}/reaction",
    tag = "companion",
    params(
        ("session_id" = Uuid, Path, description = "Chat session id, of a 1:1 session or a group"),
        ("message_id" = Uuid, Path, description = "An assistant message in that session; in a group, a member's line")
    ),
    responses(
        (status = 204, description = "reaction cleared (or there was none)"),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, description = "not your session"),
        (status = 404, description = "session or message not found"),
        (status = 409, description = "not an assistant message")
    ),
    security(("bearer" = []))
)]
async fn delete_reaction(
    State(state): State<AppState>,
    Path((session_id, message_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<StatusCode, AppError> {
    clear_reaction_for(&state, session_id, message_id, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/v2/comp/reactions",
    tag = "companion",
    responses(
        (status = 200, body = ReactionAllowlistResponse),
        (status = 401, description = "missing or invalid bearer")
    ),
    security(("bearer" = []))
)]
async fn get_reaction_allowlist(State(state): State<AppState>) -> Json<ReactionAllowlistResponse> {
    Json(allowlist_response(state.config.reaction_emoji.as_ref()))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(put_reaction, delete_reaction))
        .routes(routes!(get_reaction_allowlist))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{seed_genome, seed_instance, seed_session};
    use sqlx::PgPool;

    #[test]
    fn reaction_view_needs_both_halves() {
        let at = chrono::DateTime::<Utc>::from_timestamp(1_760_000_000, 0).unwrap();
        let v = reaction_view(Some("❤️".into()), Some(at)).unwrap();
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            serde_json::json!({"emoji": "❤️", "reacted_at": at})
        );
        assert!(reaction_view(None, None).is_none());
        assert!(reaction_view(Some("❤️".into()), None).is_none());
    }

    async fn seeded(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
        let user_id = Uuid::new_v4();
        let genome = seed_genome(pool, "Aria").await;
        let instance = seed_instance(pool, genome, user_id).await;
        let session = seed_session(pool, user_id, instance).await;
        let mut ids = Vec::new();
        for role in ["user", "assistant"] {
            ids.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages (session_id, role, content) \
                     VALUES ($1, $2, 'x') RETURNING id",
                )
                .bind(session)
                .bind(role)
                .fetch_one(pool)
                .await
                .unwrap(),
            );
        }
        (user_id, session, ids[0], ids[1])
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn set_replace_and_clear(pool: PgPool) {
        let (user, session, _u, a) = seeded(&pool).await;
        let state = test_state(pool.clone());
        let r = set_reaction_for(&state, session, a, user, "❤")
            .await
            .unwrap();
        assert_eq!((r.message_id, r.emoji.as_str()), (a, "❤️"));
        let again = set_reaction_for(&state, session, a, user, "❤️")
            .await
            .unwrap();
        assert_eq!(again.reacted_at, r.reacted_at, "same emoji keeps the time");
        let other = set_reaction_for(&state, session, a, user, "👍🏽")
            .await
            .unwrap();
        assert_eq!(other.emoji, "👍🏽");
        clear_reaction_for(&state, session, a, user).await.unwrap();
        clear_reaction_for(&state, session, a, user).await.unwrap();
    }

    /// A group session takes the same path as a 1:1 one (spec 2026-12-28-
    /// group-user-reaction-and-claims-released-on-stop-design.md §1).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_user_reacts_to_a_member_line_in_a_group(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let group = crate::routes::companion::testutil::seed_group_session(&pool, user_id).await;
        let mut ids = Vec::new();
        for role in ["user", "assistant"] {
            ids.push(
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages (session_id, role, content) \
                     VALUES ($1, $2, 'x') RETURNING id",
                )
                .bind(group)
                .bind(role)
                .fetch_one(&pool)
                .await
                .unwrap(),
            );
        }
        let (mine, line) = (ids[0], ids[1]);
        let state = test_state(pool.clone());

        let set = set_reaction_for(&state, group, line, user_id, "❤")
            .await
            .unwrap();
        assert_eq!((set.message_id, set.emoji.as_str()), (line, "❤️"));
        let other = set_reaction_for(&state, group, line, user_id, "🔥")
            .await
            .unwrap();
        assert_eq!(other.emoji, "🔥", "a second emoji replaces the first");
        clear_reaction_for(&state, group, line, user_id)
            .await
            .unwrap();
        clear_reaction_for(&state, group, line, user_id)
            .await
            .unwrap();

        let err = set_reaction_for(&state, group, mine, user_id, "❤")
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m == "not an assistant message"),
            "{err:?}"
        );
        assert!(matches!(
            set_reaction_for(&state, group, line, Uuid::new_v4(), "❤").await,
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            set_reaction_for(&state, group, line, user_id, "ok").await,
            Err(AppError::BadRequest(_))
        ));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn errors_in_order(pool: PgPool) {
        let (user, session, u, a) = seeded(&pool).await;
        let state = test_state(pool.clone());
        let stranger = Uuid::new_v4();
        assert!(matches!(
            set_reaction_for(&state, session, a, stranger, "👍").await,
            Err(AppError::Forbidden(_))
        ));
        assert!(matches!(
            set_reaction_for(&state, Uuid::new_v4(), a, user, "👍").await,
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            set_reaction_for(&state, session, Uuid::new_v4(), user, "👍").await,
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            set_reaction_for(&state, session, u, user, "👍").await,
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            clear_reaction_for(&state, session, u, user).await,
            Err(AppError::Conflict(_))
        ));
        assert!(matches!(
            set_reaction_for(&state, session, a, user, "ok").await,
            Err(AppError::BadRequest(_))
        ));
        // Ownership before body: a stranger with a bad emoji still gets 403.
        assert!(matches!(
            set_reaction_for(&state, session, a, stranger, "ok").await,
            Err(AppError::Forbidden(_))
        ));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn disallowed_emoji_is_400(pool: PgPool) {
        let (user, session, _u, a) = seeded(&pool).await;
        let mut state = test_state(pool.clone());
        state.config.reaction_emoji =
            crate::reaction::ReactionAllowlist::parse(Some("👍")).unwrap();
        assert!(matches!(
            set_reaction_for(&state, session, a, user, "🔥").await,
            Err(AppError::BadRequest(_))
        ));
        assert_eq!(
            set_reaction_for(&state, session, a, user, "👍🏿")
                .await
                .unwrap()
                .emoji,
            "👍🏿"
        );
    }

    #[test]
    fn allowlist_response_shapes() {
        assert_eq!(
            serde_json::to_value(allowlist_response(None)).unwrap(),
            serde_json::json!({"allowed": null})
        );
        let a = crate::reaction::ReactionAllowlist::parse(Some("👍🏽, ❤")).unwrap();
        assert_eq!(
            serde_json::to_value(allowlist_response(a.as_ref())).unwrap(),
            serde_json::json!({"allowed": ["👍", "❤️"]})
        );
    }
}
