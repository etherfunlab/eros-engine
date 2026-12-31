// SPDX-License-Identifier: AGPL-3.0-only

//! Group chat management (spec 2026-10-12-group-chat-design.md §4.1). The send
//! route lives here too (§4.2).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::group::{normalize_title, GROUP_TITLE_MAX_CHARS, MAX_GROUP_MEMBERS};
use eros_engine_store::group::{Group, GroupRepo, MemberRefusal};

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::state::AppState;

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct CreateGroupRequest {
    #[serde(default)]
    #[schema(max_length = 64)]
    pub title: Option<String>,
    /// 1..=64 of the caller's own 1:1 text sessions, in join order.
    pub member_session_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct RenameGroupRequest {
    /// `null` clears the title.
    #[schema(max_length = 64)]
    pub title: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct AddMemberRequest {
    pub member_session_id: Uuid,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct SetMemberAdminRequest {
    pub admin: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct GroupMemberDto {
    pub member_session_id: Uuid,
    pub instance_id: Uuid,
    pub joined_at: DateTime<Utc>,
    /// Flagged as an admin of the group.
    pub admin: bool,
}

/// The group's newest visible message: a user or assistant row that is not
/// a product answer and has text or an image.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct GroupLastMessageDto {
    pub message_id: Uuid,
    /// `user` or `assistant`.
    pub role: String,
    /// The speaker's member session on an assistant row; `null` on a user row.
    pub speaker_session_id: Option<Uuid>,
    /// The content, trimmed and cut to its first 120 characters.
    pub preview: String,
    pub is_image: bool,
    pub sent_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct GroupDto {
    pub group_id: Uuid,
    pub title: Option<String>,
    pub members: Vec<GroupMemberDto>,
    pub created_at: DateTime<Utc>,
    pub last_active_at: DateTime<Utc>,
    /// `null` for a group with no visible message yet.
    pub last_message: Option<GroupLastMessageDto>,
    /// Rows a `POST /comp/chat/{session_id}/read` call would stamp that a
    /// client shows: the group's visible assistant rows with no `read_at`.
    /// `0` when none.
    pub unread_count: i64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct GroupListResponse {
    pub groups: Vec<GroupDto>,
}

pub(crate) fn group_dto(g: &Group) -> GroupDto {
    GroupDto {
        group_id: g.id,
        title: g.title.clone(),
        members: g
            .members
            .iter()
            .map(|m| GroupMemberDto {
                member_session_id: m.member_session_id,
                instance_id: m.instance_id,
                joined_at: m.joined_at,
                admin: m.is_admin,
            })
            .collect(),
        created_at: g.created_at,
        last_active_at: g.last_active_at,
        last_message: g.last_message.as_ref().map(|m| GroupLastMessageDto {
            message_id: m.message_id,
            role: m.role.clone(),
            speaker_session_id: m.speaker_session_id,
            preview: m.preview.clone(),
            is_image: m.is_image,
            sent_at: m.sent_at,
        }),
        unread_count: g.unread_count,
    }
}

/// Every refusal on the group routes carries the stream routes' coded body:
/// `{code, message, user_message}`.
fn pre(status: StatusCode, code: &'static str, message: &str, user_message: &str) -> AppError {
    AppError::StreamPre(crate::error::StreamPreError {
        status,
        code,
        message: message.into(),
        user_message: user_message.into(),
        original_user_message_id: None,
    })
}

/// The group is unknown, dissolved or not the caller's.
fn group_not_found() -> AppError {
    pre(
        StatusCode::NOT_FOUND,
        "group_not_found",
        "group not found",
        "群聊不存在",
    )
}

fn refusal(r: MemberRefusal) -> AppError {
    match r {
        MemberRefusal::NotFound => pre(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "member session not found",
            "会话不存在",
        ),
        MemberRefusal::WrongChannel => pre(
            StatusCode::CONFLICT,
            "wrong_channel",
            "member session is not a text session",
            "会话类型不匹配",
        ),
        MemberRefusal::Archived => pre(
            StatusCode::CONFLICT,
            "session_archived",
            "member session is archived",
            "这段关系已归档",
        ),
        MemberRefusal::Byoc => crate::byoc::unsupported("group chat"),
        MemberRefusal::InstanceAlreadyMember => pre(
            StatusCode::CONFLICT,
            "instance_already_member",
            "the persona is already in the group",
            "这个角色已经在群里了",
        ),
        MemberRefusal::GroupFull => pre(
            StatusCode::CONFLICT,
            "group_full",
            &format!("the group already has {MAX_GROUP_MEMBERS} members"),
            &format!("群里最多 {MAX_GROUP_MEMBERS} 位角色"),
        ),
    }
}

fn member_not_found() -> AppError {
    pre(
        StatusCode::NOT_FOUND,
        "member_not_found",
        "the session is not a member of this group",
        "这个角色不在群里",
    )
}

fn title_arg(raw: Option<&str>) -> Result<Option<String>, AppError> {
    match raw {
        None => Ok(None),
        Some(t) => normalize_title(t).map(Some).ok_or_else(|| {
            pre(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_title",
                &format!(
                    "title must be 1 to {GROUP_TITLE_MAX_CHARS} characters after trimming, \
                     with no control character"
                ),
                "群名称无效",
            )
        }),
    }
}

async fn owned(state: &AppState, group_id: Uuid, user_id: Uuid) -> Result<Group, AppError> {
    GroupRepo { pool: &state.pool }
        .get(group_id, user_id)
        .await?
        .ok_or_else(group_not_found)
}

#[utoipa::path(post, path = "/v2/comp/group", tag = "group",
    request_body = CreateGroupRequest,
    responses(
        (status = 200, body = GroupDto),
        (status = 400, description = "`byoc_unsupported`: a member session belongs to a BYOC instance", body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 404, description = "`session_not_found`: a member session is unknown or not the caller's", body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 409, description = "`group_full`, `wrong_channel`, `session_archived` or `instance_already_member`", body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 422, description = "`invalid_title`, or `unprocessable` for an empty member list", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn create_group(
    State(state): State<AppState>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<CreateGroupRequest>,
) -> Result<Json<GroupDto>, AppError> {
    if req.member_session_ids.is_empty() {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "member_session_ids must not be empty",
            "请至少选择一位角色",
        ));
    }
    let title = title_arg(req.title.as_deref())?;
    let g = GroupRepo { pool: &state.pool }
        .create(user_id, title.as_deref(), &req.member_session_ids)
        .await?
        .map_err(refusal)?;
    Ok(Json(group_dto(&g)))
}

#[utoipa::path(get, path = "/v2/comp/groups", tag = "group",
    responses((status = 200, body = GroupListResponse)), security(("bearer" = [])))]
async fn list_groups(
    State(state): State<AppState>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<Json<GroupListResponse>, AppError> {
    let groups = GroupRepo { pool: &state.pool }.list(user_id).await?;
    Ok(Json(GroupListResponse {
        groups: groups.iter().map(group_dto).collect(),
    }))
}

#[utoipa::path(get, path = "/v2/comp/group/{group_id}", tag = "group",
    params(("group_id" = Uuid, Path)),
    responses(
        (status = 200, body = GroupDto),
        (status = 404, description = "`group_not_found`", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn get_group(
    State(state): State<AppState>,
    Path(group_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<Json<GroupDto>, AppError> {
    Ok(Json(group_dto(&owned(&state, group_id, user_id).await?)))
}

#[utoipa::path(patch, path = "/v2/comp/group/{group_id}", tag = "group",
    params(("group_id" = Uuid, Path)), request_body = RenameGroupRequest,
    responses(
        (status = 200, body = GroupDto),
        (status = 404, description = "`group_not_found`", body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 422, description = "`invalid_title`", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn rename_group(
    State(state): State<AppState>,
    Path(group_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<RenameGroupRequest>,
) -> Result<Json<GroupDto>, AppError> {
    let title = title_arg(req.title.as_deref())?;
    let repo = GroupRepo { pool: &state.pool };
    if !repo.rename(group_id, user_id, title.as_deref()).await? {
        return Err(group_not_found());
    }
    Ok(Json(group_dto(&owned(&state, group_id, user_id).await?)))
}

#[utoipa::path(post, path = "/v2/comp/group/{group_id}/members", tag = "group",
    params(("group_id" = Uuid, Path)), request_body = AddMemberRequest,
    responses(
        (status = 200, body = GroupDto),
        (status = 400, description = "`byoc_unsupported`: the member session belongs to a BYOC instance", body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 404, description = "`group_not_found`, or `session_not_found` for the member session", body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 409, description = "`group_full`, `wrong_channel`, `session_archived` or `instance_already_member`", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn add_member(
    State(state): State<AppState>,
    Path(group_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<AddMemberRequest>,
) -> Result<Json<GroupDto>, AppError> {
    owned(&state, group_id, user_id).await?;
    GroupRepo { pool: &state.pool }
        .add_member(group_id, user_id, req.member_session_id)
        .await?
        .map_err(refusal)?;
    Ok(Json(group_dto(&owned(&state, group_id, user_id).await?)))
}

#[utoipa::path(patch, path = "/v2/comp/group/{group_id}/members/{member_session_id}", tag = "group",
    params(("group_id" = Uuid, Path), ("member_session_id" = Uuid, Path)),
    request_body = SetMemberAdminRequest,
    responses(
        (status = 200, body = GroupDto),
        (status = 404, description = "`group_not_found`, or `member_not_found` when the session is not a member", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn set_member_admin(
    State(state): State<AppState>,
    Path((group_id, member_session_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<SetMemberAdminRequest>,
) -> Result<Json<GroupDto>, AppError> {
    owned(&state, group_id, user_id).await?;
    let repo = GroupRepo { pool: &state.pool };
    if !repo
        .set_admin(group_id, user_id, member_session_id, req.admin)
        .await?
    {
        return Err(member_not_found());
    }
    Ok(Json(group_dto(&owned(&state, group_id, user_id).await?)))
}

#[utoipa::path(delete, path = "/v2/comp/group/{group_id}/members/{member_session_id}", tag = "group",
    params(("group_id" = Uuid, Path), ("member_session_id" = Uuid, Path)),
    responses(
        (status = 204),
        (status = 404, description = "`group_not_found`, or `member_not_found` when the session is not a member", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn remove_member(
    State(state): State<AppState>,
    Path((group_id, member_session_id)): Path<(Uuid, Uuid)>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<StatusCode, AppError> {
    owned(&state, group_id, user_id).await?;
    let repo = GroupRepo { pool: &state.pool };
    if !repo
        .remove_member(group_id, user_id, member_session_id)
        .await?
    {
        return Err(member_not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(delete, path = "/v2/comp/group/{group_id}", tag = "group",
    params(("group_id" = Uuid, Path)),
    responses(
        (status = 204),
        (status = 404, description = "`group_not_found`", body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn archive_group(
    State(state): State<AppState>,
    Path(group_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<StatusCode, AppError> {
    let repo = GroupRepo { pool: &state.pool };
    if !repo.archive(group_id, user_id).await? {
        return Err(group_not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct GroupSendRequest {
    pub content: String,
    pub client_msg_id: String,
    #[serde(default)]
    pub prompt_traits: Option<Vec<crate::routes::companion::PromptTraitDto>>,
    /// The 1:1 OpenRouter audit passthrough, with the same caps; it rides
    /// each speaker's reply call.
    #[serde(default)]
    pub audit: Option<crate::routes::companion::LlmAuditDto>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub image: Option<crate::routes::companion_stream::ImageReplyParams>,
    #[serde(default)]
    pub user_timezone: Option<String>,
    #[serde(default)]
    pub user_country: Option<String>,
    #[serde(default)]
    pub user_region: Option<String>,
    /// The language the user reads, as a BCP 47 tag (`zh-Hant`, `pt-BR`), for
    /// what the World system writes them. Absent ⇒ read off their messages;
    /// not shaped like a tag ⇒ treated as absent. The chat prompt does not
    /// read it.
    #[serde(default)]
    pub user_language: Option<String>,
    /// Member sessions the user @-mentioned; each must be seated.
    #[serde(default)]
    pub mentions: Vec<Uuid>,
    /// Member sessions the user just added; each must be seated. With it,
    /// `content` may be blank.
    #[serde(default)]
    pub joined: Vec<Uuid>,
    /// Per-speaker scopes keyed by `member_session_id` (spec
    /// 2026-10-26-group-member-scopes-and-last-message-design.md §2): a
    /// speaker without an entry runs on the engine defaults; a key that is not
    /// a seated member is refused like a stray mention.
    #[serde(default)]
    pub member_scopes: Option<std::collections::HashMap<Uuid, MemberScopeDto>>,
    /// The `member_session_id`s the client computed this send against. When
    /// present and not the same set as the group's active members, the send is
    /// refused with `409 members_changed` before anything is written or any
    /// model is called. Absent: no check.
    #[serde(default)]
    pub expected_members: Option<Vec<Uuid>>,
    /// Refused: group turns run on the deployment's key only.
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub byok: Option<serde_json::Value>,
}

/// One speaker's scopes on the group send: the 1:1 send's two fields.
#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
pub struct MemberScopeDto {
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub memory_scope: Option<eros_engine_core::scope::MemoryScope>,
    #[serde(default)]
    pub affinity_scope: Option<crate::routes::companion_stream::AffinityScopeDto>,
}

fn duplicate_in_progress(user_message_id: Uuid) -> AppError {
    AppError::StreamPre(crate::error::StreamPreError {
        status: StatusCode::CONFLICT,
        code: "duplicate_in_progress",
        message: "same (session_id, client_msg_id) is still generating".into(),
        user_message: "上一条消息正在处理中，请稍候".into(),
        original_user_message_id: Some(user_message_id),
    })
}

#[utoipa::path(post, path = "/v2/comp/group/{group_id}/message/stream", tag = "group",
    params(("group_id" = Uuid, Path)), request_body = GroupSendRequest,
    responses(
        (status = 200, description = "SSE: reasoning* → cast → (meta → delta* → done → image_request? | meta → done{truncated:true} → speaker_error | speaker_error)×N → final. \
            A failed speaker emits `meta → done{truncated:true}` for each attempt and then `speaker_error` when its chain is exhausted, \
            or a bare `speaker_error` when its request could not be built or its image row could not be persisted. \
            A terminal `error` can replace anything after the first frame.", content_type = "text/event-stream"),
        (status = 400, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 404, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 409, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 422, body = crate::routes::companion_stream::StreamPreErrorBody),
        (status = 429, body = crate::routes::companion_stream::StreamPreErrorBody),
    ),
    security(("bearer" = [])))]
async fn send_group_message_stream(
    State(state): State<AppState>,
    Path(group_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
    Json(req): Json<GroupSendRequest>,
) -> Result<
    axum::response::sse::Sse<
        impl futures_util::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
    >,
    AppError,
> {
    use crate::pipeline::stream::ProtocolFrame;
    use crate::routes::companion_stream::{
        validate_image_params, validate_send_basics, CONCURRENT_STREAMS_PER_USER,
    };
    use axum::response::sse::{Event, KeepAlive, Sse};
    use eros_engine_store::chat::ChatRepo;
    use eros_engine_store::chat_queue::{ChatQueueRepo, ClaimedEnqueueOutcome};

    if req.content.trim().is_empty() && req.joined.is_empty() {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "content must not be empty",
            "请输入一条消息",
        ));
    }
    validate_send_basics(&req.content, &req.client_msg_id, req.tier.as_deref())?;
    validate_image_params(req.image.as_ref())?;
    if req.byok.is_some() {
        return Err(pre(
            StatusCode::BAD_REQUEST,
            "invalid_payload",
            "byok is not available on group turns",
            "请求无效",
        ));
    }
    if req.image.as_ref().is_some_and(|i| i.force) {
        return Err(pre(
            StatusCode::BAD_REQUEST,
            "invalid_payload",
            "image.force has no single persona to force on a group turn",
            "请求无效",
        ));
    }
    let prompt_traits = crate::routes::companion::validate_prompt_traits(
        req.prompt_traits.as_deref().unwrap_or(&[]),
    )
    .map_err(|e| {
        pre(
            StatusCode::BAD_REQUEST,
            "invalid_payload",
            &e.to_string(),
            "请求无效",
        )
    })?;
    let audit = crate::routes::companion::validate_llm_audit(req.audit.clone()).map_err(|e| {
        pre(
            StatusCode::BAD_REQUEST,
            "invalid_payload",
            &e.to_string(),
            "请求无效",
        )
    })?;

    let session = ChatRepo { pool: &state.pool }
        .get_session(group_id)
        .await?
        .filter(|s| s.user_id == user_id)
        .ok_or_else(group_not_found)?;
    if session.channel != "group" {
        return Err(pre(
            StatusCode::CONFLICT,
            "wrong_channel",
            &format!("session is a {}-channel session", session.channel),
            "会话类型不匹配",
        ));
    }
    let members = GroupRepo { pool: &state.pool }
        .active_members(group_id)
        .await?;
    if members.is_empty() {
        return Err(pre(
            StatusCode::CONFLICT,
            "group_empty",
            "the group has no members",
            "群里还没有角色",
        ));
    }
    if req
        .mentions
        .iter()
        .any(|m| !members.iter().any(|x| x.member_session_id == *m))
    {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "a mention is not a seated member",
            "点名的角色不在群里",
        ));
    }
    if req
        .joined
        .iter()
        .any(|j| !members.iter().any(|x| x.member_session_id == *j))
    {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "a joined session is not a seated member",
            "新成员不在群里",
        ));
    }
    // Every id is a member by now, so the list this builds is no longer than
    // the group.
    let mut joined: Vec<Uuid> = Vec::new();
    for j in &req.joined {
        if !joined.contains(j) {
            joined.push(*j);
        }
    }
    let member_scopes = req.member_scopes.clone().unwrap_or_default();
    if member_scopes
        .keys()
        .any(|k| !members.iter().any(|x| x.member_session_id == *k))
    {
        return Err(pre(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "a member scope names a session that is not a seated member",
            "scope 指到的角色不在群里",
        ));
    }
    // The turn below runs on this same `members` read, so a match here means
    // the director picks its speakers from exactly the seats the client checked.
    if let Some(expected) = &req.expected_members {
        let want: std::collections::HashSet<Uuid> = expected.iter().copied().collect();
        let have: std::collections::HashSet<Uuid> =
            members.iter().map(|m| m.member_session_id).collect();
        if want != have {
            return Err(pre(
                StatusCode::CONFLICT,
                "members_changed",
                "expected_members does not match the group's active members",
                "群成员有变动，请刷新后再发",
            ));
        }
    }

    let guard = state
        .stream_slots
        .try_acquire(user_id, CONCURRENT_STREAMS_PER_USER)
        .ok_or_else(|| {
            pre(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                &format!("per-user stream cap reached ({CONCURRENT_STREAMS_PER_USER})"),
                "请求过多，请稍后再试",
            )
        })?;

    let mut metadata = serde_json::Map::new();
    if !req.mentions.is_empty() {
        metadata.insert("mentions".into(), serde_json::json!(req.mentions));
    }
    if !joined.is_empty() {
        metadata.insert("joined".into(), serde_json::json!(joined));
    }
    crate::holiday::record_raw(
        &mut metadata,
        req.user_timezone.as_deref(),
        req.user_country.as_deref(),
        req.user_region.as_deref(),
    );
    crate::user_voice::record_language(&mut metadata, req.user_language.as_deref());
    let metadata = (!metadata.is_empty()).then_some(serde_json::Value::Object(metadata));
    let params = serde_json::to_value(crate::routes::companion_async::QueuedTurnParams {
        tier: req.tier.clone(),
        prompt_traits: req.prompt_traits.clone(),
        audit: req.audit.clone(),
        image: req.image.clone(),
        user_timezone: crate::holiday::bounded_raw(req.user_timezone.as_deref()),
        user_country: crate::holiday::bounded_raw(req.user_country.as_deref()),
        user_region: crate::holiday::bounded_raw(req.user_region.as_deref()),
        ..Default::default()
    })
    .expect("QueuedTurnParams serializes");
    let outcome = ChatQueueRepo { pool: &state.pool }
        .enqueue_user_message_claimed(
            group_id,
            &req.content,
            &req.client_msg_id,
            "user",
            metadata.as_ref(),
            user_id,
            &params,
        )
        .await?;

    let proto: std::pin::Pin<Box<dyn futures_util::Stream<Item = ProtocolFrame> + Send>> =
        match outcome {
            ClaimedEnqueueOutcome::Claimed {
                user_message_id,
                queue_id,
            } => {
                let turn = crate::pipeline::group::GroupTurn {
                    group_session_id: group_id,
                    user_id,
                    user_message_id,
                    content: req.content.clone(),
                    title: session.title.clone(),
                    members,
                    mentions: req.mentions.clone(),
                    joined,
                    member_scopes,
                    prompt_traits,
                    audit,
                    tier: req.tier.clone(),
                    user_locale: crate::holiday::UserLocale::resolve(
                        req.user_timezone.as_deref(),
                        req.user_country.as_deref(),
                        req.user_region.as_deref(),
                    ),
                    image: req.image.clone(),
                };
                let claimed = eros_engine_store::chat_queue::ClaimedTurn {
                    queue_id,
                    session_id: group_id,
                    user_message_id,
                    user_id,
                    attempts: 1,
                    params: Some(params),
                    lines: Vec::new(),
                };
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ProtocolFrame>();
                let st = state.clone();
                // The detached task owns the turn and the stream slot; the SSE
                // body is only a tap, so a disconnect never cancels the turn.
                tokio::spawn(async move {
                    let _guard = guard;
                    // `tx` moves into the drive and drops with it when the
                    // budget expires; this clone carries the timeout frame.
                    let timeout_tx = tx.clone();
                    let timeout = st.config.chat_queue.generation_timeout;
                    let outcome = match tokio::time::timeout(
                        timeout,
                        crate::pipeline::group::drive_group_to_exhaustion(
                            std::sync::Arc::new(st.clone()),
                            turn,
                            tx,
                        ),
                    )
                    .await
                    {
                        Ok(o) => o,
                        Err(_) => {
                            let _ = timeout_tx.send(ProtocolFrame::Error {
                                code: crate::pipeline::stream::StreamErrorCode::GenerationTimeout,
                                retryable: true,
                                message: "generation timeout".into(),
                                user_message: "生成超时，请稍后再试".into(),
                                upstream_status: None,
                                provider_code: None,
                            });
                            crate::pipeline::chat_queue::TurnOutcome::Failure(
                                "generation timeout".into(),
                            )
                        }
                    };
                    // Close the SSE body before the settle write.
                    drop(timeout_tx);
                    crate::pipeline::chat_queue::settle_turn(
                        &st,
                        &claimed,
                        outcome,
                        crate::pipeline::chat_queue::SettleMode::TerminalOnFailure,
                    )
                    .await;
                    st.chat_queue_notify.notify_one();
                });
                Box::pin(async_stream::stream! {
                    while let Some(f) = rx.recv().await {
                        yield f;
                    }
                })
            }
            ClaimedEnqueueOutcome::Replay {
                user_message_id,
                ghost,
                assistant_chain,
            } => {
                drop(guard);
                // An earlier speaker's row makes the turn look served while
                // later speakers are still running; replay only a settled turn.
                let status: Option<String> = sqlx::query_scalar(
                    "SELECT status FROM engine.chat_turn_queue WHERE user_message_id = $1",
                )
                .bind(user_message_id)
                .fetch_optional(&state.pool)
                .await?;
                if status.as_deref() == Some("claimed") {
                    return Err(duplicate_in_progress(user_message_id));
                }
                // The chain captured above may predate later speakers; reload
                // it now that the turn is settled.
                let assistant_chain = if assistant_chain.is_empty() {
                    assistant_chain
                } else {
                    eros_engine_store::chat::ChatRepo { pool: &state.pool }
                        .replay_chain(user_message_id)
                        .await?
                };
                Box::pin(crate::pipeline::stream::replay_stream(
                    std::sync::Arc::new(state.clone()),
                    group_id,
                    user_id,
                    ghost,
                    assistant_chain,
                ))
            }
            ClaimedEnqueueOutcome::DuplicateInProgress { user_message_id } => {
                return Err(duplicate_in_progress(user_message_id));
            }
            ClaimedEnqueueOutcome::DuplicateFailed { user_message_id } => {
                return Err(AppError::StreamPre(crate::error::StreamPreError {
                    status: StatusCode::CONFLICT,
                    code: "duplicate_failed",
                    message: "same (session_id, client_msg_id) terminally failed; \
                              a same-id retry can never succeed"
                        .into(),
                    user_message: "这条消息发送失败，请重新发送".into(),
                    original_user_message_id: Some(user_message_id),
                }));
            }
        };

    let sse = futures_util::StreamExt::map(proto, |frame: ProtocolFrame| {
        let json =
            serde_json::to_string(&frame).expect("ProtocolFrame serialization is infallible");
        Ok::<_, std::convert::Infallible>(Event::default().data(json))
    });
    Ok(Sse::new(sse).keep_alive(
        KeepAlive::new()
            .interval(std::time::Duration::from_secs(15))
            .text("ping"),
    ))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(create_group))
        .routes(routes!(list_groups))
        .routes(routes!(get_group, rename_group, archive_group))
        .routes(routes!(add_member))
        .routes(routes!(set_member_admin, remove_member))
        .routes(routes!(send_group_message_stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_byoc_session, seed_persona_instance, seed_session,
        send_request,
    };
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use serde_json::{json, Value};
    use sqlx::PgPool;

    fn req(method: &str, uri: &str, user: Uuid, body: Option<Value>) -> Request<Body> {
        let b = Request::builder().method(method).uri(uri).header(
            header::AUTHORIZATION,
            format!("Bearer {}", mint_test_jwt(user)),
        );
        match body {
            Some(v) => b
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&v).unwrap()))
                .unwrap(),
            None => b.body(Body::empty()).unwrap(),
        }
    }

    async fn member(pool: &PgPool, user: Uuid) -> Uuid {
        let instance = seed_persona_instance(pool, user).await;
        seed_session(pool, user, instance).await
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn create_patch_add_kick_archive(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let b = member(&pool, user).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));

        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"title": " 周末爬山 ", "member_session_ids": [a]})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["title"], "周末爬山");
        let gid = body["group_id"].as_str().unwrap().to_string();

        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                &format!("/v2/comp/group/{gid}/members"),
                user,
                Some(json!({"member_session_id": b})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["members"].as_array().unwrap().len(), 2);

        let (s, body) = send_request(
            &mut app,
            req(
                "PATCH",
                &format!("/v2/comp/group/{gid}"),
                user,
                Some(json!({"title": null})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(body["title"].is_null());

        let (s, _) = send_request(
            &mut app,
            req(
                "DELETE",
                &format!("/v2/comp/group/{gid}/members/{a}"),
                user,
                None,
            ),
        )
        .await;
        assert_eq!(s, StatusCode::NO_CONTENT);

        let (s, body) = send_request(&mut app, req("GET", "/v2/comp/groups", user, None)).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["groups"][0]["members"].as_array().unwrap().len(), 1);

        let (s, _) = send_request(
            &mut app,
            req("DELETE", &format!("/v2/comp/group/{gid}"), user, None),
        )
        .await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        let (s, _) = send_request(
            &mut app,
            req("GET", &format!("/v2/comp/group/{gid}"), user, None),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn create_with_foreign_session_is_404(pool: PgPool) {
        let user = Uuid::new_v4();
        let foreign = member(&pool, Uuid::new_v4()).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": [foreign]})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "session_not_found", "{body}");
    }

    async fn group_session_rows(pool: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.chat_sessions WHERE channel = 'group'")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn group_refuses_a_byoc_member(pool: PgPool) {
        let user = Uuid::new_v4();
        let genome_member = member(&pool, user).await;
        let (_, byoc_member) = seed_byoc_session(&pool, user).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));

        for members in [vec![byoc_member], vec![genome_member, byoc_member]] {
            let (s, body) = send_request(
                &mut app,
                req(
                    "POST",
                    "/v2/comp/group",
                    user,
                    Some(json!({"member_session_ids": members})),
                ),
            )
            .await;
            assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(body["code"], "byoc_unsupported", "{body}");
            assert_eq!(group_session_rows(&pool).await, 0, "the group rolled back");
        }

        let (_, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": [genome_member]})),
            ),
        )
        .await;
        let gid = body["group_id"].as_str().unwrap().to_string();
        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                &format!("/v2/comp/group/{gid}/members"),
                user,
                Some(json!({"member_session_id": byoc_member})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "byoc_unsupported", "{body}");
        let seated: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_session_members WHERE member_session_id = $1",
        )
        .bind(byoc_member)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(seated, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn add_member_refusals_carry_their_codes(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (_, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": [a]})),
            ),
        )
        .await;
        let gid = body["group_id"].as_str().unwrap().to_string();

        let instance = seed_persona_instance(&pool, user).await;
        let voice = eros_engine_store::chat::ChatRepo { pool: &pool }
            .create_session_with_metadata(user, instance, json!({}), "voice")
            .await
            .unwrap()
            .id;
        let archived = member(&pool, user).await;
        sqlx::query("UPDATE engine.chat_sessions SET archived = true WHERE id = $1")
            .bind(archived)
            .execute(&pool)
            .await
            .unwrap();
        let foreign = member(&pool, Uuid::new_v4()).await;
        let cases = [
            (voice, StatusCode::CONFLICT, "wrong_channel"),
            (archived, StatusCode::CONFLICT, "session_archived"),
            (a, StatusCode::CONFLICT, "instance_already_member"),
            (foreign, StatusCode::NOT_FOUND, "session_not_found"),
        ];
        for (session, status, code) in cases {
            let (s, body) = send_request(
                &mut app,
                req(
                    "POST",
                    &format!("/v2/comp/group/{gid}/members"),
                    user,
                    Some(json!({"member_session_id": session})),
                ),
            )
            .await;
            assert_eq!((s, body["code"].as_str()), (status, Some(code)), "{body}");
            assert!(body["user_message"].is_string(), "{body}");
        }

        let (s, body) = send_request(
            &mut app,
            req(
                "DELETE",
                &format!("/v2/comp/group/{gid}/members/{voice}"),
                user,
                None,
            ),
        )
        .await;
        assert_eq!(
            (s, body["code"].as_str()),
            (StatusCode::NOT_FOUND, Some("member_not_found")),
            "{body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn full_group_and_empty_create_are_refused(pool: PgPool) {
        let user = Uuid::new_v4();
        let mut ids = Vec::new();
        for _ in 0..MAX_GROUP_MEMBERS + 1 {
            ids.push(member(&pool, user).await);
        }
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": ids})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(body["code"], "group_full", "{body}");
        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": []})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["code"], "unprocessable", "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_of_sixty_four_is_created(pool: PgPool) {
        let user = Uuid::new_v4();
        let mut ids = Vec::new();
        for _ in 0..MAX_GROUP_MEMBERS {
            ids.push(member(&pool, user).await);
        }
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (s, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": ids})),
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(MAX_GROUP_MEMBERS, 64);
        assert_eq!(body["members"].as_array().unwrap().len(), 64);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn patch_title_rejects_blank_unicode(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (_, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": [a]})),
            ),
        )
        .await;
        let gid = body["group_id"].as_str().unwrap().to_string();
        for bad in ["　　", "a\u{0007}b"] {
            let (s, body) = send_request(
                &mut app,
                req(
                    "PATCH",
                    &format!("/v2/comp/group/{gid}"),
                    user,
                    Some(json!({"title": bad})),
                ),
            )
            .await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad:?}");
            assert_eq!(body["code"], "invalid_title", "{body}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_the_speaker(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let g = eros_engine_store::group::GroupRepo { pool: &pool }
            .create(user, None, &[a])
            .await
            .unwrap()
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, speaker_session_id) \
             VALUES ($1, 'assistant', '嗨', $2)",
        )
        .bind(g.id)
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (s, body) = send_request(
            &mut app,
            req("GET", &format!("/comp/chat/{}/history", g.id), user, None),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let entry = &body["messages"][0];
        assert_eq!(entry["speaker_session_id"], a.to_string());
    }

    /// Spec 2026-12-28-group-user-reaction-and-claims-released-on-stop-design.md
    /// §1: the user sets a reaction on a member's line through the 1:1 route,
    /// both history routes give it back on that row as `reaction`, and
    /// clearing it takes it off. A user row never carries `reaction`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_the_users_reaction_on_a_member_line(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let repo = eros_engine_store::group::GroupRepo { pool: &pool };
        let g = repo.create(user, None, &[a]).await.unwrap().unwrap();
        let mine: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '我升职了', '2026-10-01T10:00:00Z') RETURNING id",
        )
        .bind(g.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let line: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages \
                 (session_id, role, content, sent_at, speaker_session_id) \
             VALUES ($1, 'assistant', '恭喜', '2026-10-01T10:00:01Z', $2) RETURNING id",
        )
        .bind(g.id)
        .bind(a)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let reaction = |id: Uuid| format!("/v2/comp/session/{}/message/{id}/reaction", g.id);
        let (s, body) = send_request(
            &mut app,
            req("PUT", &reaction(line), user, Some(json!({"emoji": "❤"}))),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["emoji"], "❤️", "stored fully qualified: {body}");
        let (s, body) = send_request(
            &mut app,
            req("PUT", &reaction(mine), user, Some(json!({"emoji": "❤"}))),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "the user's own row: {body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|m| m.contains("not an assistant message")),
            "{body}"
        );

        let histories = [
            format!("/comp/chat/{}/history", g.id),
            format!("/bff/v1/comp/chat/{}/history", g.id),
        ];
        for uri in &histories {
            let (s, body) = send_request(&mut app, req("GET", uri, user, None)).await;
            assert_eq!(s, StatusCode::OK, "{uri}: {body}");
            let rows = body["messages"].as_array().unwrap();
            let row = |id: Uuid| {
                rows.iter()
                    .find(|m| m["id"] == id.to_string())
                    .unwrap_or_else(|| panic!("{uri}: row {id} missing: {body}"))
            };
            assert_eq!(row(line)["reaction"]["emoji"], "❤️", "{uri}: {}", row(line));
            row(line)["reaction"]["reacted_at"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .unwrap_or_else(|| panic!("{uri}: reacted_at is not a timestamp: {}", row(line)));
            assert!(row(line).get("reactions").is_none(), "{uri}: {}", row(line));
            assert!(row(mine).get("reaction").is_none(), "{uri}: {}", row(mine));
        }

        let (s, _) = send_request(&mut app, req("DELETE", &reaction(line), user, None)).await;
        assert_eq!(s, StatusCode::NO_CONTENT);
        for uri in &histories {
            let (_, body) = send_request(&mut app, req("GET", uri, user, None)).await;
            assert!(
                body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|m| m.get("reaction").is_none()),
                "{uri}: cleared: {body}"
            );
        }
    }

    /// Spec 2026-12-07-group-seven-members-and-group-chat-reaction-design.md
    /// §8: a group user row lists its members' reactions, oldest first, the
    /// reactor of a deleted session without `member_session_id`; no other row
    /// carries the key, and no row carries `reaction` while the user has
    /// reacted to none.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_members_reactions_on_a_group_user_row(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let b = member(&pool, user).await;
        let repo = eros_engine_store::group::GroupRepo { pool: &pool };
        let g = repo.create(user, None, &[a, b]).await.unwrap().unwrap();
        let insert = |role: &'static str, content: &'static str, at: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, Uuid>(
                    "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                     VALUES ($1, $2, $3, $4::timestamptz) RETURNING id",
                )
                .bind(g.id)
                .bind(role)
                .bind(content)
                .bind(at)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let reacted = insert("user", "我升职了", "2026-10-01T10:00:00Z").await;
        let bare = insert("user", "晚安", "2026-10-01T10:00:02Z").await;
        let line = insert("assistant", "恭喜", "2026-10-01T10:00:01Z").await;
        assert!(repo
            .add_reaction_if_live(g.id, reacted, b, "🎉")
            .await
            .unwrap());
        assert!(repo
            .add_reaction_if_live(g.id, reacted, a, "❤️")
            .await
            .unwrap());
        sqlx::query("DELETE FROM engine.chat_sessions WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await
            .unwrap();

        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        for uri in [
            format!("/comp/chat/{}/history", g.id),
            format!("/bff/v1/comp/chat/{}/history", g.id),
        ] {
            let (s, body) = send_request(&mut app, req("GET", &uri, user, None)).await;
            assert_eq!(s, StatusCode::OK, "{uri}: {body}");
            let rows = body["messages"].as_array().unwrap();
            let row = |id: Uuid| {
                rows.iter()
                    .find(|m| m["id"] == id.to_string())
                    .unwrap_or_else(|| panic!("{uri}: row {id} missing: {body}"))
            };

            let reactions = row(reacted)["reactions"].as_array().unwrap_or_else(|| {
                panic!("{uri}: no reactions array: {}", row(reacted));
            });
            assert_eq!(reactions.len(), 2, "{uri}: {reactions:?}");
            assert_eq!(reactions[0]["member_session_id"], b.to_string(), "{uri}");
            assert_eq!(reactions[0]["emoji"], "🎉", "{uri}");
            assert_eq!(reactions[1]["emoji"], "❤️", "{uri}");
            assert!(
                reactions[1].get("member_session_id").is_none(),
                "{uri}: a deleted reactor has no member_session_id: {}",
                reactions[1]
            );
            let at = |r: &Value| -> DateTime<Utc> {
                r["reacted_at"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or_else(|| panic!("{uri}: reacted_at is not a timestamp: {r}"))
            };
            assert!(
                at(&reactions[0]) <= at(&reactions[1]),
                "{uri}: oldest first"
            );

            for id in [bare, line] {
                assert!(
                    row(id).get("reactions").is_none(),
                    "{uri}: a row without reactions omits the key: {}",
                    row(id)
                );
            }
            for m in rows {
                assert!(
                    m.get("reaction").is_none(),
                    "{uri}: 1:1 key on a group: {m}"
                );
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_admin_flag_is_set_by_patch_and_rides_the_group_dto(pool: PgPool) {
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let b = member(&pool, user).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (_, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                user,
                Some(json!({"member_session_ids": [a, b]})),
            ),
        )
        .await;
        let gid = body["group_id"].as_str().unwrap().to_string();
        let g = format!("/v2/comp/group/{gid}");
        let patch = |who: Uuid, member: Uuid, admin: bool| {
            req(
                "PATCH",
                &format!("{g}/members/{member}"),
                who,
                Some(json!({"admin": admin})),
            )
        };

        let (s, body) = send_request(&mut app, patch(user, a, true)).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["members"][0]["admin"], true, "{body}");
        assert_eq!(body["members"][1]["admin"], false, "{body}");

        let (s, body) = send_request(&mut app, req("GET", &g, user, None)).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["members"][0]["admin"], true, "{body}");
        assert_eq!(body["members"][1]["admin"], false, "{body}");

        let (s, body) = send_request(&mut app, patch(user, a, false)).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["members"][0]["admin"], false, "{body}");

        let (s, body) = send_request(&mut app, patch(user, Uuid::new_v4(), true)).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "member_not_found", "{body}");

        let (s, body) = send_request(&mut app, patch(Uuid::new_v4(), a, true)).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "group_not_found", "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stranger_gets_404_and_changes_nothing(pool: PgPool) {
        let owner = Uuid::new_v4();
        let stranger = Uuid::new_v4();
        let a = member(&pool, owner).await;
        let mut app = build_router(crate::routes::companion::test_state(pool.clone()));
        let (_, body) = send_request(
            &mut app,
            req(
                "POST",
                "/v2/comp/group",
                owner,
                Some(json!({"title": "keep", "member_session_ids": [a]})),
            ),
        )
        .await;
        let gid = body["group_id"].as_str().unwrap().to_string();

        let g = format!("/v2/comp/group/{gid}");
        let attempts = [
            req("GET", &g, stranger, None),
            req("PATCH", &g, stranger, Some(json!({"title": "x"}))),
            req(
                "POST",
                &format!("{g}/members"),
                stranger,
                Some(json!({"member_session_id": a})),
            ),
            req("DELETE", &format!("{g}/members/{a}"), stranger, None),
            req("DELETE", &g, stranger, None),
        ];
        for r in attempts {
            let (s, body) = send_request(&mut app, r).await;
            assert_eq!(s, StatusCode::NOT_FOUND);
            assert_eq!(body["code"], "group_not_found", "{body}");
        }
        let (s, body) = send_request(&mut app, req("GET", &g, owner, None)).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["title"], "keep");
        assert_eq!(body["members"].as_array().unwrap().len(), 1);
    }

    struct Fixture {
        app: axum::Router,
        pool: PgPool,
        user: Uuid,
        group: Uuid,
        a: Uuid,
        b: Uuid,
        /// No director casts this fixture's turns.
        rule_cast: bool,
        _server: wiremock::MockServer,
    }

    async fn name_member(pool: &PgPool, session: Uuid, name: &str) {
        sqlx::query(
            "UPDATE engine.persona_genomes g SET name = $2, tip_personality = '爱聊天' \
             FROM engine.persona_instances pi, engine.chat_sessions s \
             WHERE s.id = $1 AND pi.id = s.instance_id AND g.id = pi.genome_id",
        )
        .bind(session)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    }

    fn sse(frames: &[String]) -> String {
        let mut s: String = frames.iter().map(|f| format!("data: {f}\n\n")).collect();
        s.push_str("data: [DONE]\n\n");
        s
    }

    async fn fixture(
        pool: PgPool,
        director_body: Option<String>,
        chat_status: u16,
        gen_timeout: Option<std::time::Duration>,
    ) -> Fixture {
        fixture_with(pool, director_body, chat_status, gen_timeout, "", |_| {}).await
    }

    /// [`fixture`] with extra `[tasks.*]` TOML and a last word on the state.
    async fn fixture_with(
        pool: PgPool,
        director_body: Option<String>,
        chat_status: u16,
        gen_timeout: Option<std::time::Duration>,
        extra_toml: &str,
        tweak: impl FnOnce(&mut AppState),
    ) -> Fixture {
        use wiremock::matchers::{body_partial_json, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let director_body_present = director_body.is_some();
        let user = Uuid::new_v4();
        let a = member(&pool, user).await;
        let b = member(&pool, user).await;
        name_member(&pool, a, "小美").await;
        name_member(&pool, b, "阿哲").await;
        let g = eros_engine_store::group::GroupRepo { pool: &pool }
            .create(user, Some("周末爬山"), &[a, b])
            .await
            .unwrap()
            .unwrap();

        let server = MockServer::start().await;
        if let Some(body) = director_body {
            Mock::given(path("/api/v1/chat/completions"))
                .and(body_partial_json(json!({"model": "dir-model"})))
                .respond_with(
                    ResponseTemplate::new(200)
                        .insert_header("content-type", "text/event-stream")
                        .set_body_raw(body, "text/event-stream"),
                )
                .mount(&server)
                .await;
        }
        let chat = if chat_status == 200 {
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_raw(
                    sse(&[
                        r#"{"choices":[{"delta":{"content":"好呀"}}],"id":"gen-chat"}"#.to_string(),
                    ]),
                    "text/event-stream",
                )
        } else {
            ResponseTemplate::new(chat_status)
        };
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "chat-model"})))
            .respond_with(chat)
            .mount(&server)
            .await;

        let director_section = if director_body_present {
            "[tasks.group_director]\nmodel = \"dir-model\"\nfallback = []\nfilter_prompt = \"direct\"\n"
        } else {
            ""
        };
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[tasks.chat_companion]\nmodel = \"chat-model\"\nfallback = []\n{director_section}{extra_toml}"
        ))
        .unwrap();
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(cfg);
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", server.uri()),
            ),
        );
        if let Some(t) = gen_timeout {
            state.config.chat_queue.generation_timeout = t;
        }
        tweak(&mut state);
        Fixture {
            app: build_router(state),
            pool,
            user,
            group: g.id,
            a,
            b,
            rule_cast: !director_body_present,
            _server: server,
        }
    }

    /// Send a group message. Without a director the cast is random except for
    /// the mentioned members, so a body that says nothing about mentions
    /// mentions both, and they answer in join order.
    async fn send(f: &mut Fixture, mut body: Value) -> (StatusCode, String) {
        use tower::Service;
        if f.rule_cast && body.get("mentions").is_none() {
            body["mentions"] = json!([f.a, f.b]);
        }
        let req = req(
            "POST",
            &format!("/v2/comp/group/{}/message/stream", f.group),
            f.user,
            Some(body),
        );
        let resp = f.app.call(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn director_sse(verdict: &str) -> String {
        let escaped = verdict.replace('"', "\\\"");
        sse(&[
            r#"{"choices":[{"delta":{"reasoning":"阿哲被点名了"}}]}"#.to_string(),
            format!(r#"{{"choices":[{{"delta":{{"content":"{escaped}"}}}}],"id":"gen-dir"}}"#),
        ])
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_member_scope_for_a_stranger_is_422(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let stranger = Uuid::new_v4().to_string();
        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JSSSSSSSSSSSSSSSSSSSSSSG",
                   "member_scopes":{stranger:{"memory_scope":"neutral_only"}}}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.chat_messages WHERE session_id = $1")
                .bind(f.group)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(rows, 0, "nothing enqueued");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn expected_members_that_differ_from_the_seats_are_409_and_write_nothing(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let rows = |pool: PgPool, group: Uuid| async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1",
            )
            .bind(group)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let (a, b) = (f.a, f.b);
        // A seat the client missed, a seat that is not there, and an empty list.
        for (i, expected) in [vec![a], vec![a, b, Uuid::new_v4()], vec![]]
            .into_iter()
            .enumerate()
        {
            let (s, body) = send(
                &mut f,
                json!({"content":"嗨","client_msg_id":format!("01JEXPECTED{i}SSSSSSSSSSSSSG"),
                       "expected_members":expected}),
            )
            .await;
            assert_eq!(s, StatusCode::CONFLICT, "{body}");
            assert!(body.contains("members_changed"), "{body}");
        }
        // A join send is held to the same check.
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JEXPECTEDJSSSSSSSSSSSSSG",
                   "joined":[b],"expected_members":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT, "{body}");
        assert!(body.contains("members_changed"), "{body}");
        assert_eq!(rows(f.pool.clone(), f.group).await, 0, "nothing enqueued");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn expected_members_matching_the_seats_in_any_order_send(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        let (a, b) = (f.a, f.b);
        let (s, body) = send(
            &mut f,
            json!({"content":"周末去哪","client_msg_id":"01JEXPECTEDOKSSSSSSSSSSSSG",
                   "expected_members":[b, a, b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn member_scopes_reach_their_speakers(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null},{"member":"m2","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        let a_key = f.a.to_string();
        let (s, body) = send(
            &mut f,
            json!({"content":"周末去哪","client_msg_id":"01JSCOPESSSSSSSSSSSSSSSSSG",
                   "member_scopes":{a_key:{"memory_scope":"neutral_only","affinity_scope":"chemistry"}}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let rows: Vec<(Option<Uuid>, serde_json::Value)> = sqlx::query_as(
            "SELECT speaker_session_id, metadata FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' ORDER BY sent_at, id",
        )
        .bind(f.group)
        .fetch_all(&f.pool)
        .await
        .unwrap();
        let of = |who: Uuid| {
            rows.iter()
                .find(|(s, _)| *s == Some(who))
                .map(|(_, m)| m.clone())
                .unwrap_or_else(|| panic!("no row for {who}: {rows:?}"))
        };
        let a = of(f.a);
        assert_eq!(a["memory_scope"], "neutral_only");
        assert_eq!(
            (
                &a["affinity_scope"]["trust"],
                &a["affinity_scope"]["warmth"]
            ),
            (&json!(true), &json!(false)),
            "chemistry axes for A: {a}"
        );
        let b = of(f.b);
        assert_eq!(b["memory_scope"], "neutral_and_relationship");
        assert_eq!(
            (
                &b["affinity_scope"]["warmth"],
                &b["affinity_scope"]["trust"]
            ),
            (&json!(true), &json!(false)),
            "bond axes for B: {b}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn group_dto_carries_last_message_and_unread_count(pool: PgPool) {
        use tower::Service;
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"周末去哪","client_msg_id":"01JLASTMSGSSSSSSSSSSSSSSSG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let uris = [
            "/v2/comp/groups".to_string(),
            format!("/v2/comp/group/{}", f.group),
        ];
        let mut counts = Vec::new();
        for uri in &uris {
            let r = f.app.call(req("GET", uri, f.user, None)).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            let dto = if uri.ends_with("groups") {
                v["groups"][0].clone()
            } else {
                v
            };
            assert_eq!(dto["last_message"]["role"], "assistant", "{uri}: {dto}");
            assert_eq!(dto["last_message"]["speaker_session_id"], json!(f.a));
            assert_eq!(dto["last_message"]["is_image"], false);
            assert!(!dto["last_message"]["preview"].as_str().unwrap().is_empty());
            let n = dto["unread_count"].as_i64().expect("a count");
            assert!(n > 0, "{uri}: {dto}");
            counts.push(n);
        }
        assert_eq!(counts[0], counts[1], "both routes count alike");

        // Reading the group clears the count on both routes.
        let r = f
            .app
            .call(req(
                "POST",
                &format!("/comp/chat/{}/read", f.group),
                f.user,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        for uri in &uris {
            let r = f.app.call(req("GET", uri, f.user, None)).await.unwrap();
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            let dto = if uri.ends_with("groups") {
                v["groups"][0].clone()
            } else {
                v
            };
            assert_eq!(dto["unread_count"], json!(0), "{uri}: {dto}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_directed_turn_streams_in_order_and_writes_no_affinity(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m2","action":"reply_text","inner_state":"有点兴奋","reply_mode":null,"clothing":null},{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"阿哲你去不去","client_msg_id":"01J7777777777777777777777G"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("missing {needle}: {body}"))
        };
        let reasoning = at(r#""type":"reasoning""#);
        let cast = at(r#""type":"cast""#);
        let first_meta = at(&format!(r#""speaker_session_id":"{}""#, f.b));
        let second_meta = at(&format!(r#""speaker_session_id":"{}""#, f.a));
        let fin = at(r#""type":"final""#);
        assert!(
            reasoning < cast && cast < first_meta && first_meta < second_meta && second_meta < fin,
            "{body}"
        );

        let speakers: Vec<Option<Uuid>> = sqlx::query_scalar(
            "SELECT speaker_session_id FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' ORDER BY sent_at, id",
        )
        .bind(f.group)
        .fetch_all(&f.pool)
        .await
        .unwrap();
        assert_eq!(speakers, vec![Some(f.b), Some(f.a)]);

        let affinity: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.companion_affinity WHERE user_id = $1")
                .bind(f.user)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        assert_eq!(affinity, 0);

        let (status, has_reasoning): (String, bool) = sqlx::query_as(
            "SELECT status, payload ? 'reasoning' FROM engine.companion_decision_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!((status.as_str(), has_reasoning), ("ok", true));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_later_speaker_hears_the_earlier_one(pool: PgPool) {
        use wiremock::matchers::body_string_contains;
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null},{"member":"m2","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        // The second speaker's request carries m1's persisted line, prefixed.
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "chat-model"}),
            ))
            .and(body_string_contains("小美：好呀"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        sse(&[r#"{"choices":[{"delta":{"content":"我也去"}}]}"#.to_string()]),
                        "text/event-stream",
                    ),
            )
            .with_priority(1)
            .expect(1)
            .mount(&f._server)
            .await;
        let (s, body) = send(
            &mut f,
            json!({"content":"去爬山吗","client_msg_id":"01J8888888888888888888888G"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert!(body.contains("我也去"), "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_director_lets_the_mentioned_members_answer_in_that_order(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let mentions = json!([f.b, f.a]);
        let (_, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01J9999999999999999999999G",
                   "mentions":mentions, "user_timezone":"Asia/Taipei", "user_language":"zh-Hant"}),
        )
        .await;
        let metadata: serde_json::Value = sqlx::query_scalar(
            "SELECT metadata FROM engine.chat_messages WHERE role = 'user' AND content = '大家好'",
        )
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(
            metadata,
            json!({"mentions": mentions, "user_timezone": "Asia/Taipei", "user_language": "zh-Hant"})
        );
        let a = body
            .find(&format!(r#""member_session_id":"{}""#, f.a))
            .unwrap();
        let b = body
            .find(&format!(r#""member_session_id":"{}""#, f.b))
            .unwrap();
        assert!(b < a, "cast in the order mentioned: {body}");
        assert!(!body.contains("reasoning"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_director_and_no_mention_seats_one_of_two(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let (_, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01J9999999999999999999999G","mentions":[]}),
        )
        .await;
        assert_eq!(body.matches(r#""member_session_id":"#).count(), 1, "{body}");
        assert_eq!(body.matches(r#""type":"final""#).count(), 1, "{body}");
    }

    /// The last fifth of the budget starts nobody: the turn ends as an answered
    /// one, and the member left out is named.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_speaker_with_no_time_left_is_skipped(pool: PgPool) {
        let mut f = fixture(pool, None, 200, Some(std::time::Duration::from_secs(8))).await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "chat-model"}),
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        sse(&[r#"{"choices":[{"delta":{"content":"慢慢说"}}]}"#.to_string()]),
                        "text/event-stream",
                    )
                    .set_delay(std::time::Duration::from_millis(6500)),
            )
            .with_priority(1)
            .expect(1)
            .mount(&f._server)
            .await;
        let (_, body) = send(
            &mut f,
            json!({"content":"在吗","client_msg_id":"01JLLLLLLLLLLLLLLLLLLLLLLG"}),
        )
        .await;
        assert!(body.contains("慢慢说"), "{body}");
        let skipped = format!(
            r#""type":"speaker_error","speaker_session_id":"{}","code":"generation_timeout""#,
            f.b
        );
        assert!(body.contains(&skipped), "{body}");
        assert!(body.contains(r#""type":"final""#), "{body}");
        assert!(!body.contains(r#""type":"error""#), "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn group_speaker_request_carries_default_tone(pool: PgPool) {
        let rule = eros_engine_llm::model_config::BodyRule {
            tasks: None,
            tones: Some(vec!["default".into()]),
            models: None,
            params: json!({"marker": "d"}).as_object().unwrap().clone(),
        };
        let mut f = fixture_with(pool, None, 200, None, "", |state| {
            state.openrouter = std::sync::Arc::new(
                (*state.openrouter)
                    .clone()
                    .with_openrouter_body_rules(vec![rule]),
            );
        })
        .await;
        let (s, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01JGROUPTONEDEFAULT0000000"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let speakers: Vec<Value> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .filter(|b| b["model"] == "chat-model")
            .collect();
        assert!(!speakers.is_empty());
        for b in &speakers {
            assert_eq!(b["marker"], "d", "{b}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_unparseable_director_falls_back(pool: PgPool) {
        let mut f = fixture(
            pool,
            Some(sse(&[
                r#"{"choices":[{"delta":{"content":"m2 先说"}}]}"#.to_string()
            ])),
            200,
            None,
        )
        .await;
        let mentions = json!([f.a, f.b]);
        let (_, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JAAAAAAAAAAAAAAAAAAAAAAG","mentions":mentions}),
        )
        .await;
        assert_eq!(
            body.matches(r#""type":"meta""#).count(),
            2,
            "both members answer: {body}"
        );
        let status: String = sqlx::query_scalar(
            "SELECT status FROM engine.companion_decision_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(status, "parse_error");
    }

    /// The group turn's queue status once the detached task has settled it.
    async fn settled_status(pool: &PgPool, group: Uuid) -> String {
        let mut status = String::new();
        for _ in 0..100 {
            status = sqlx::query_scalar(
                "SELECT q.status FROM engine.chat_turn_queue q JOIN engine.chat_messages m ON m.id = q.user_message_id \
                 WHERE m.session_id = $1",
            )
            .bind(group)
            .fetch_one(pool)
            .await
            .unwrap();
            if status != "claimed" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        status
    }

    /// No fallback phrase: an exhausted chat chain ends the speaker's burst in
    /// an error instead of serving the canned line.
    async fn clear_fallback_phrases(pool: &PgPool) {
        sqlx::query(
            "UPDATE engine.error_handling_config SET payload = '[]'::jsonb \
             WHERE kind = 'chat_stream_failure_fallback_phrases'",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn every_speaker_failing_ends_in_error(pool: PgPool) {
        let mut f = fixture(pool, None, 500, None).await;
        clear_fallback_phrases(&f.pool).await;
        let (_, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JBBBBBBBBBBBBBBBBBBBBBBG"}),
        )
        .await;
        assert_eq!(
            body.matches(r#""type":"speaker_error""#).count(),
            2,
            "{body}"
        );
        assert!(body.contains(r#""type":"error""#), "{body}");
        // Each failed attempt left a truncated row, so the turn counts as
        // served: it settles `done` and writes no notice.
        assert_eq!(settled_status(&f.pool, f.group).await, "done");
        let notices: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1 AND role = 'system_error'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(notices, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_seatable_member_ends_in_error_and_a_notice(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        sqlx::query(
            "UPDATE engine.persona_instances SET status = 'archived' \
             WHERE id IN (SELECT instance_id FROM engine.chat_sessions WHERE id = ANY($1))",
        )
        .bind(vec![f.a, f.b])
        .execute(&f.pool)
        .await
        .unwrap();
        let (_, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JBBBBBBBBBBBBBBBBBBBBBBG"}),
        )
        .await;
        assert!(body.contains(r#""type":"error""#), "{body}");
        assert!(!body.contains(r#""type":"cast""#), "{body}");
        // settle runs on the detached task; poll for it.
        let mut notices = 0i64;
        for _ in 0..100 {
            notices = sqlx::query_scalar(
                "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1 AND role = 'system_error'",
            )
            .bind(f.group)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            if notices > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(notices, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn one_failing_speaker_does_not_stop_the_relay(pool: PgPool) {
        use wiremock::matchers::body_string_contains;
        // 阿哲 is mentioned first, so he fails FIRST and 小美 still answers
        // after him.
        let mut f = fixture(pool, None, 200, None).await;
        let mentions = json!([f.b, f.a]);
        clear_fallback_phrases(&f.pool).await;
        // 阿哲 speaks first; his request is the one WITHOUT 小美's line.
        // Fail every chat call whose body names 阿哲's own block line …
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "chat-model"}),
            ))
            .and(body_string_contains("在场的还有：\\n- 小美"))
            .respond_with(wiremock::ResponseTemplate::new(500))
            .with_priority(1)
            .mount(&f._server)
            .await;
        let (_, body) = send(
            &mut f,
            json!({"content":"在吗","client_msg_id":"01JMMMMMMMMMMMMMMMMMMMMMMG","mentions":mentions}),
        )
        .await;
        let err = body
            .find(r#""type":"speaker_error""#)
            .unwrap_or_else(|| panic!("{body}"));
        let later = body
            .find(&format!(r#""speaker_session_id":"{}""#, f.a))
            .unwrap_or_else(|| panic!("{body}"));
        assert!(err < later, "the relay continued after the failure: {body}");
        assert!(body.contains(r#""type":"final""#), "{body}");
        // The failed attempt leaves a truncated bubble, as on a 1:1 turn.
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' AND NOT truncated",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(rows, 1);
        assert_eq!(settled_status(&f.pool, f.group).await, "done");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn inactive_persona_is_not_seated(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        sqlx::query(
            "UPDATE engine.persona_instances SET status = 'archived' \
                     WHERE id = (SELECT instance_id FROM engine.chat_sessions WHERE id = $1)",
        )
        .bind(f.a)
        .execute(&f.pool)
        .await
        .unwrap();
        let (_, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JCCCCCCCCCCCCCCCCCCCCCCG"}),
        )
        .await;
        assert_eq!(body.matches(r#""type":"meta""#).count(), 1, "{body}");
        assert!(!body.contains(&f.a.to_string()), "{body}");
    }

    /// Members read a relation on the member line and nowhere else; the
    /// director reads the pair once, by handle.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_reads_the_members_relations(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null},{"member":"m2","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(pool, Some(director_sse(verdict)), 200, None, "", |state| {
            state.world_configured = true
        })
        .await;
        let mut ids: Vec<Uuid> = Vec::new();
        for session in [f.a, f.b] {
            ids.push(
                sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                    .bind(session)
                    .fetch_one(&f.pool)
                    .await
                    .unwrap(),
            );
        }
        eros_engine_store::relations::RelationRepo { pool: &f.pool }
            .put_frith(ids[0], ids[1], "小美是阿哲的老板", false)
            .await
            .unwrap();
        // m1 is close to m2; m2 is taken with m1.
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(f.user)
            .execute(&f.pool)
            .await
            .unwrap();
        let (close, taken) = ([0.5, 0.0], [0.0, 0.5]);
        let (ab, ba) = if ids[0] < ids[1] {
            (close, taken)
        } else {
            (taken, close)
        };
        sqlx::query(
            "INSERT INTO engine.persona_philias \
                 (a_instance_id, b_instance_id, ab_trust, ab_intrigue, ab_intimacy, ab_tension, \
                  ba_trust, ba_intrigue, ba_intimacy, ba_tension) \
             VALUES ($1, $2, $3, $3, $4, $4, $5, $5, $6, $6)",
        )
        .bind(ids[0].min(ids[1]))
        .bind(ids[0].max(ids[1]))
        .bind(ab[0])
        .bind(ab[1])
        .bind(ba[0])
        .bind(ba[1])
        .execute(&f.pool)
        .await
        .unwrap();
        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JRRRRRRRRRRRRRRRRRRRRRRG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let prompts: Vec<String> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.body_json::<Value>().unwrap())
            .filter_map(|b| {
                b["messages"]
                    .as_array()?
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .find(|c| c.contains("小美是阿哲的老板"))
                    .map(str::to_owned)
            })
            .collect();
        assert_eq!(
            prompts.len(),
            3,
            "the director and both speakers: {prompts:#?}"
        );
        for (p, want) in prompts.iter().zip([
            "[成员关系]\n- m1 与 m2：小美是阿哲的老板。m1 眼中：死党；m2 眼中：让你上头的陌生人\n",
            "小美是阿哲的老板。对你来说，TA是死党。\n只说你自己的话",
            "小美是阿哲的老板。对你来说，TA是让你上头的陌生人。\n只说你自己的话",
        ]) {
            assert!(p.contains(want), "{p}");
            assert!(!p.contains("[acquaintances]"), "{p}");
            assert_eq!(p.matches("小美是阿哲的老板").count(), 1, "{p}");
        }
        assert!(!prompts[1].contains("让你上头的陌生人"), "not m2's side");
        assert!(!prompts[2].contains("死党"), "not m1's side");
        assert!(prompts[1].contains("- 阿哲"), "m1 reads m2's line");
        assert!(prompts[2].contains("- 小美"), "m2 reads m1's line");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_admin_reads_her_role_and_the_others_read_it_too(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null},{"member":"m2","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        eros_engine_store::group::GroupRepo { pool: &f.pool }
            .set_admin(f.group, f.user, f.a, true)
            .await
            .unwrap();
        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JRRRRRRRRRRRRRRRRRRRRRRA"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let requests: Vec<String> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.body_json::<Value>().unwrap())
            .filter_map(|b| {
                Some(
                    b["messages"]
                        .as_array()?
                        .iter()
                        .filter_map(|m| m["content"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            })
            .collect();
        let director: Vec<&String> = requests.iter().filter(|p| p.contains("[成员]")).collect();
        assert_eq!(director.len(), 1, "{requests:#?}");
        assert!(director[0].contains("[管理员] bond="), "{}", director[0]);
        let speakers: Vec<&String> = requests
            .iter()
            .filter(|p| p.contains("[群聊]\n你现在"))
            .collect();
        assert_eq!(speakers.len(), 2, "{requests:#?}");
        assert!(
            speakers[0].contains("你是这个群的管理员。"),
            "{}",
            speakers[0]
        );
        assert!(!speakers[0].contains("（管理员）"), "{}", speakers[0]);
        assert!(speakers[1].contains("- 小美（管理员）"), "{}", speakers[1]);
        assert!(
            !speakers[1].contains("你是这个群的管理员。"),
            "{}",
            speakers[1]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn director_reads_the_members_1to1_affinity(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        // A close 1:1 relationship for 小美 (bond score 0.95 ⇒ tier 5, clear of the 0.90 edge after drift).
        let instance: Uuid =
            sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
                .bind(f.a)
                .fetch_one(&f.pool)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO engine.companion_affinity (session_id, user_id, instance_id, trust, intrigue) \
             VALUES ($1, $2, $3, 0.95, 0.95)",
        )
        .bind(f.a)
        .bind(f.user)
        .bind(instance)
        .execute(&f.pool)
        .await
        .unwrap();
        let before: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "SELECT updated_at FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(f.a)
        .fetch_one(&f.pool)
        .await
        .unwrap();

        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JKKKKKKKKKKKKKKKKKKKKKKG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        let bond: String = sqlx::query_scalar(
            "SELECT inputs->'members'->0->>'bond' FROM engine.companion_decision_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(bond, "soulmate", "the director sees the member's 1:1 tier");
        let after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "SELECT updated_at FROM engine.companion_affinity WHERE session_id = $1",
        )
        .bind(f.a)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(before, after, "the group read it and never wrote it");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_timeout_mid_relay_keeps_the_finished_speaker(pool: PgPool) {
        use wiremock::matchers::body_string_contains;
        // Both are mentioned: 小美 then 阿哲. 阿哲's request (it carries 小美's line)
        // hangs past the whole-turn budget.
        let mut f = fixture(pool, None, 200, Some(std::time::Duration::from_secs(2))).await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "chat-model"}),
            ))
            .and(body_string_contains("小美：好呀"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        sse(&[r#"{"choices":[{"delta":{"content":"迟到"}}]}"#.to_string()]),
                        "text/event-stream",
                    )
                    .set_delay(std::time::Duration::from_secs(10)),
            )
            .with_priority(1)
            .mount(&f._server)
            .await;
        let (_, body) = send(
            &mut f,
            json!({"content":"在吗","client_msg_id":"01JLLLLLLLLLLLLLLLLLLLLLLG"}),
        )
        .await;
        assert!(body.contains(r#""code":"generation_timeout""#), "{body}");
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(rows, 1, "小美's line stays persisted");
        // A served row makes the terminal settle `done`, with no notice.
        let mut status = String::new();
        for _ in 0..100 {
            status = sqlx::query_scalar(
                "SELECT q.status FROM engine.chat_turn_queue q JOIN engine.chat_messages m ON m.id = q.user_message_id \
                 WHERE m.session_id = $1",
            )
            .bind(f.group)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            if status != "claimed" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(status, "done");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn send_refusals(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        // The body checks the 1:1 route makes apply here too.
        let (s, _) = send(&mut f, json!({"content":"嗨","client_msg_id":"short"})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JNNNNNNNNNNNNNNNNNNNNNNG","image":{"aspect_ratio":"7:5"}}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JDDDDDDDDDDDDDDDDDDDDDDG","mentions":[Uuid::new_v4()]}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JEEEEEEEEEEEEEEEEEEEEEEG","image":{"force":true}}),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JFFFFFFFFFFFFFFFFFFFFFFG","byok":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        // A text session is the wrong channel; a stranger's group is 404.
        use tower::Service;
        let r = req(
            "POST",
            &format!("/v2/comp/group/{}/message/stream", f.a),
            f.user,
            Some(json!({"content":"嗨","client_msg_id":"01JGGGGGGGGGGGGGGGGGGGGGGG"})),
        );
        assert_eq!(f.app.call(r).await.unwrap().status(), StatusCode::CONFLICT);
        let r = req(
            "POST",
            &format!("/v2/comp/group/{}/message/stream", f.group),
            Uuid::new_v4(),
            Some(json!({"content":"嗨","client_msg_id":"01JHHHHHHHHHHHHHHHHHHHHHHG"})),
        );
        assert_eq!(f.app.call(r).await.unwrap().status(), StatusCode::NOT_FOUND);
        // Kick everyone: group_empty.
        for m in [f.a, f.b] {
            eros_engine_store::group::GroupRepo { pool: &f.pool }
                .remove_member(f.group, f.user, m)
                .await
                .unwrap();
        }
        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JJJJJJJJJJJJJJJJJJJJJJJG"}),
        )
        .await;
        assert_eq!(s, StatusCode::CONFLICT);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_dissolved_group_is_404(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        eros_engine_store::group::GroupRepo { pool: &f.pool }
            .archive(f.group, f.user)
            .await
            .unwrap();
        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JQQQQQQQQQQQQQQQQQQQQQQG"}),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["code"], "group_not_found", "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_resent_message_replays_the_speakers(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let msg = json!({"content":"嗨","client_msg_id":"01JPPPPPPPPPPPPPPPPPPPPPPG"});
        let (_, first) = send(&mut f, msg.clone()).await;
        assert_eq!(first.matches(r#""type":"meta""#).count(), 2, "{first}");
        // The resend replays only once the turn has settled.
        for _ in 0..100 {
            let status: String = sqlx::query_scalar(
                "SELECT q.status FROM engine.chat_turn_queue q JOIN engine.chat_messages m ON m.id = q.user_message_id \
                 WHERE m.session_id = $1",
            )
            .bind(f.group)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            if status != "claimed" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let (s, replay) = send(&mut f, msg).await;
        assert_eq!(s, StatusCode::OK, "{replay}");
        let a = replay
            .find(&format!(r#""speaker_session_id":"{}""#, f.a))
            .unwrap_or_else(|| panic!("{replay}"));
        let b = replay
            .find(&format!(r#""speaker_session_id":"{}""#, f.b))
            .unwrap_or_else(|| panic!("{replay}"));
        assert!(a < b, "{replay}");
        assert!(replay.contains(r#""type":"final""#), "{replay}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_resend_mid_relay_is_still_in_progress(pool: PgPool) {
        use tower::Service;
        use wiremock::matchers::body_string_contains;
        // Both are mentioned: 小美 then 阿哲. 阿哲's request (it carries 小美's line)
        // is held back, so the turn is still claimed once 小美's row lands.
        let mut f = fixture(pool, None, 200, None).await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "chat-model"}),
            ))
            .and(body_string_contains("小美：好呀"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        sse(&[r#"{"choices":[{"delta":{"content":"我也在"}}]}"#.to_string()]),
                        "text/event-stream",
                    )
                    .set_delay(std::time::Duration::from_secs(3)),
            )
            .with_priority(1)
            .mount(&f._server)
            .await;
        let msg = json!({"content":"在吗","client_msg_id":"01JVVVVVVVVVVVVVVVVVVVVVVG","mentions":[f.a, f.b]});
        let mut app = f.app.clone();
        let first_req = req(
            "POST",
            &format!("/v2/comp/group/{}/message/stream", f.group),
            f.user,
            Some(msg.clone()),
        );
        let first = tokio::spawn(async move {
            let resp = app.call(first_req).await.unwrap();
            let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                .await
                .unwrap();
            String::from_utf8(bytes.to_vec()).unwrap()
        });
        let mut landed = 0i64;
        for _ in 0..100 {
            landed = sqlx::query_scalar(
                "SELECT count(*) FROM engine.chat_messages WHERE session_id = $1 AND role = 'assistant'",
            )
            .bind(f.group)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            if landed > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(landed, 1, "小美's row landed while 阿哲 is held back");

        let (s, body) = send(&mut f, msg).await;
        assert_eq!(s, StatusCode::CONFLICT, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["code"], "duplicate_in_progress", "{body}");
        assert!(body["original_user_message_id"].is_string(), "{body}");

        let first = first.await.unwrap();
        assert!(first.contains("我也在"), "{first}");
        assert!(first.contains(r#""type":"final""#), "{first}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_audit_block_rides_each_speaker_and_is_validated(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "chat-model", "user": "u_group"}),
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(
                        sse(&[r#"{"choices":[{"delta":{"content":"嗯嗯"}}]}"#.to_string()]),
                        "text/event-stream",
                    ),
            )
            .with_priority(1)
            .expect(2)
            .mount(&f._server)
            .await;
        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JWWWWWWWWWWWWWWWWWWWWWWG","audit":{"user":"u_group"}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body.matches("嗯嗯").count(), 2, "{body}");

        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JXXXXXXXXXXXXXXXXXXXXXXG","audit":{"user":"u".repeat(257)}}),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["code"], "invalid_payload", "{body}");
    }

    /// Spec 2026-12-07-group-seven-members-and-group-chat-reaction-design.md
    /// §5, §6, through the route: one of two seats speaks, and both seats
    /// react to the user's row. Each call carries the request's audit user and
    /// reads the eight rows before the user's, oldest first, then what the
    /// turn's speaker said.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_turn_lets_both_seats_react_to_the_users_row(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            "[tasks.chat_reaction]\nmodel = \"reactor\"\nprobability = 1.0\n\
             filter_prompt = \"pick one\"\n",
            |_| {},
        )
        .await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "reactor"}),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-react",
                "model": "served/model",
                "choices": [{"message": {"content": "{\"emoji\":\"🎉\"}"}}],
                "usage": {"total_tokens": 10}
            })))
            .mount(&f._server)
            .await;
        // Ten rows before the user's: the call reads the newest eight.
        for i in 1..=10 {
            let (role, speaker) = if i % 2 == 1 {
                ("user", None)
            } else {
                ("assistant", Some(f.a))
            };
            sqlx::query(
                "INSERT INTO engine.chat_messages \
                     (session_id, role, content, speaker_session_id, sent_at) \
                 VALUES ($1, $2, $3, $4, '2026-01-01T00:00:00Z'::timestamptz \
                                          + make_interval(mins => $5))",
            )
            .bind(f.group)
            .bind(role)
            .bind(format!("第{i}句"))
            .bind(speaker)
            .bind(i)
            .execute(&f.pool)
            .await
            .unwrap();
        }

        let (s, body) = send(
            &mut f,
            json!({"content":"我升职了","client_msg_id":"01JREACTIONSSSSSSSSSSSSSSG",
                   "audit":{"user":"u_react"}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body.matches("好呀").count(), 1, "one seat spoke: {body}");

        let user_row: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.chat_messages WHERE session_id = $1 AND content = '我升职了'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        // Post-process runs on the detached task; poll for both reactions.
        let mut reactors: Vec<Uuid> = Vec::new();
        for _ in 0..100 {
            reactors = sqlx::query_scalar(
                "SELECT member_session_id FROM engine.chat_message_reactions \
                 WHERE message_id = $1 ORDER BY member_session_id",
            )
            .bind(user_row)
            .fetch_all(&f.pool)
            .await
            .unwrap();
            if reactors.len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let mut seats = vec![f.a, f.b];
        seats.sort();
        assert_eq!(reactors, seats, "one reaction per seat on the user's row");

        let bodies: Vec<Value> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("\"model\":\"reactor\""))
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        assert_eq!(bodies.len(), 2);
        assert!(
            bodies.iter().all(|b| b["user"] == "u_react"),
            "the request's audit user rides each call: {bodies:?}"
        );
        let payloads: Vec<&str> = bodies
            .iter()
            .map(|b| b["messages"][1]["content"].as_str().unwrap())
            .collect();
        for p in &payloads {
            let transcript = p
                .split("[最近对话]\n")
                .nth(1)
                .and_then(|t| t.split("\n\n[对方这条消息]").next())
                .unwrap_or_else(|| panic!("{p}"));
            assert_eq!(
                transcript,
                "用户：第3句\n小美：第4句\n用户：第5句\n小美：第6句\n\
                 用户：第7句\n小美：第8句\n用户：第9句\n小美：第10句",
                "the eight newest rows before the user's, oldest first"
            );
            assert!(p.contains("[对方这条消息]\n我升职了"), "{p}");
        }
        let speaker = payloads
            .iter()
            .filter(|p| p.contains("[她的回复]\n好呀"))
            .count();
        let silent = payloads
            .iter()
            .filter(|p| p.contains("[她的回复]\n（无）\n\n[群友的回复]\n"))
            .count();
        assert_eq!((speaker, silent), (1, 1), "{payloads:?}");
    }

    /// Spec 2026-12-07-group-seven-members-and-group-chat-reaction-design.md
    /// §9, through the route: the speaker's system prompt carries the
    /// reactions on the user's previous row, oldest first, her own as 你, the
    /// other seat and a member that is not seated by name.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_speakers_prompt_carries_the_members_reactions(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        // `c` is in neither the seats nor the window: only the reaction names her.
        let c = member(&f.pool, f.user).await;
        name_member(&f.pool, c, "老王").await;
        let u0: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '我升职了', '2026-01-01T00:00:00Z'::timestamptz) \
             RETURNING id",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        for (member, emoji, at) in [
            (f.a, "🎉", "2026-01-01T00:01:00Z"),
            (f.b, "❤️", "2026-01-01T00:02:00Z"),
            (c, "😂", "2026-01-01T00:03:00Z"),
        ] {
            sqlx::query(
                "INSERT INTO engine.chat_message_reactions \
                     (message_id, member_session_id, emoji, reacted_at) \
                 VALUES ($1, $2, $3, $4::timestamptz)",
            )
            .bind(u0)
            .bind(member)
            .bind(emoji)
            .bind(at)
            .execute(&f.pool)
            .await
            .unwrap();
        }

        let (s, body) = send(
            &mut f,
            json!({"content":"周末去哪","client_msg_id":"01JGROUPREACTIONSPROMPTSSG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body.matches("好呀").count(), 1, "one seat spoke: {body}");

        let systems: Vec<String> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("\"model\":\"chat-model\""))
            .map(|r| {
                let b: Value = serde_json::from_slice(&r.body).unwrap();
                b["messages"][0]["content"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(systems.len(), 1, "one speaker, one chat request");
        let system = &systems[0];
        assert!(
            system.contains(
                "\n\n[reactions]\n对方说的「我升职了」，你回了 🎉\n\
                 对方说的「我升职了」，阿哲回了 ❤️\n\
                 对方说的「我升职了」，老王回了 😂"
            ),
            "{system}"
        );
        assert_eq!(system.matches("[reactions]").count(), 1, "{system}");
        assert!(
            system.find("[reactions]").unwrap() < system.find("[群聊]").unwrap(),
            "the fragment comes before the group block: {system}"
        );
    }

    /// Spec 2026-12-28-group-user-reaction-and-claims-released-on-stop-design.md
    /// §1: the speaker reads the user's reactions on the members' lines, her
    /// own line as 「你说的」 and another member's by name — also one who is not
    /// seated and whose line has left the history window.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_speakers_prompt_carries_the_users_reactions_on_member_lines(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture(pool, Some(director_sse(verdict)), 200, None).await;
        let c = member(&f.pool, f.user).await;
        name_member(&f.pool, c, "老王").await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '我升职了', '2026-01-01T00:00:00Z'::timestamptz)",
        )
        .bind(f.group)
        .execute(&f.pool)
        .await
        .unwrap();
        // Enough later lines to push 老王's out of the history window: only
        // the reaction names her.
        let filler: Vec<String> = (0..crate::pipeline::handlers::HISTORY_WINDOW)
            .map(|i| format!("2026-01-01T00:10:{i:02}Z"))
            .collect();
        let reacted = [
            (
                c,
                "我先下了",
                "2026-01-01T00:00:05Z",
                "👍",
                "2026-01-01T00:03:00Z",
            ),
            (
                f.a,
                "今晚吃什么",
                "2026-01-01T00:00:10Z",
                "❤️",
                "2026-01-01T00:01:00Z",
            ),
            (
                f.b,
                "早点睡",
                "2026-01-01T00:00:20Z",
                "🔥",
                "2026-01-01T00:02:00Z",
            ),
        ]
        .map(|(who, text, at, emoji, reacted_at)| (who, text, at, Some(emoji), Some(reacted_at)));
        let later = filler.iter().map(|at| (f.b, "嗯", at.as_str(), None, None));
        for (speaker, content, sent_at, emoji, reacted_at) in reacted.into_iter().chain(later) {
            sqlx::query(
                "INSERT INTO engine.chat_messages \
                     (session_id, role, content, sent_at, speaker_session_id, \
                      reaction, reacted_at) \
                 VALUES ($1, 'assistant', $2, $3::timestamptz, $4, $5, $6::timestamptz)",
            )
            .bind(f.group)
            .bind(content)
            .bind(sent_at)
            .bind(speaker)
            .bind(emoji)
            .bind(reacted_at)
            .execute(&f.pool)
            .await
            .unwrap();
        }

        let (s, body) = send(
            &mut f,
            json!({"content":"周末去哪","client_msg_id":"01JGROUPUSERREACTIONSSSSSG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let systems: Vec<String> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| String::from_utf8_lossy(&r.body).contains("\"model\":\"chat-model\""))
            .map(|r| {
                let b: Value = serde_json::from_slice(&r.body).unwrap();
                b["messages"][0]["content"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(systems.len(), 1, "one speaker, one chat request");
        let system = &systems[0];
        assert!(
            system.contains(
                "\n\n[reactions]\n你说的「今晚吃什么」，对方回了 ❤️\n\
                 阿哲说的「早点睡」，对方回了 🔥\n\
                 老王说的「我先下了」，对方回了 👍"
            ),
            "{system}"
        );
        assert_eq!(system.matches("[reactions]").count(), 1, "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn each_speaker_logs_its_own_prompt(pool: PgPool) {
        let dir = std::env::temp_dir().join(format!("eros-group-promptlog-{}", Uuid::new_v4()));
        let d = dir.clone();
        let mut f = fixture_with(pool, None, 200, None, "", move |s| {
            s.config.prompt_log_dir = Some(d);
        })
        .await;
        let (s, _) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JSSSSSSSSSSSSSSSSSSSSSSG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        // The writes are fire-and-forget on the blocking pool; poll for them.
        let mut files: Vec<std::path::PathBuf> = Vec::new();
        for _ in 0..100 {
            files = std::fs::read_dir(&dir)
                .map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect())
                .unwrap_or_default();
            if files.len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(files.len(), 2, "one file per speaker: {files:?}");
        let mut speakers: Vec<String> = files
            .iter()
            .map(|p| {
                let text = std::fs::read_to_string(p).unwrap();
                assert!(
                    text.contains(&format!("# session:  {}\n", f.group)),
                    "{text}"
                );
                text.lines()
                    .find_map(|l| l.strip_prefix("# speaker:  "))
                    .unwrap_or_else(|| panic!("no speaker line: {text}"))
                    .to_string()
            })
            .collect();
        speakers.sort();
        let mut want = vec![f.a.to_string(), f.b.to_string()];
        want.sort();
        assert_eq!(speakers, want);
        std::fs::remove_dir_all(&dir).ok();
    }

    const COMPOSE_TASK: &str =
        "[tasks.chat_image_prompt_compose]\nmodel = \"composer-model\"\nfilter_prompt = \"COMPOSE\"\n";

    async fn mount_composer(server: &wiremock::MockServer) {
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "composer-model"}),
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-compose",
                "model": "composer-model",
                "choices": [{"message": {"content":
                    "{\"prompt\":\"she waves from the summit\",\"caption\":\"山顶挥手\"}"}}],
                "usage": {"total_tokens": 10}
            })))
            .mount(server)
            .await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_text_and_image_speaker_sends_the_picture_after_its_reply(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张照","client_msg_id":"01JTTTTTTTTTTTTTTTTTTTTTTG","image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("missing {needle}: {body}"))
        };
        let meta = at(&format!(r#""speaker_session_id":"{}""#, f.a));
        let delta = at(r#""type":"delta""#);
        let done = at(r#""type":"done""#);
        let image = at(r#""type":"image_request""#);
        let fin = at(r#""type":"final""#);
        assert!(
            meta < delta && delta < done && done < image && image < fin,
            "{body}"
        );
        let meta_line = body
            .lines()
            .find(|l| l.contains(r#""type":"meta""#))
            .unwrap();
        assert!(
            meta_line.contains(r#""action_type":"reply_text_image""#),
            "the meta frame is a text+image reply: {body}"
        );

        let (speaker, content, has_image): (Option<Uuid>, String, bool) = sqlx::query_as(
            "SELECT speaker_session_id, content, metadata ? 'image' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' AND NOT truncated",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(
            (speaker, content.as_str(), has_image),
            (Some(f.a), "好呀", true)
        );
    }

    /// Spec 2027-01-01-group-join-turn-group-admins-town-pictures-and-town-
    /// mentions-design.md §4.2: the composer reads the join line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_join_turns_picture_reads_the_join_line(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m2","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINTTTTTTTTTTTTTTTTTTG",
                   "joined":[b],"image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(cast_of(&body), vec![b], "{body}");
        let composer = sent_to(&f, "composer-model").await;
        assert_eq!(composer.len(), 1, "{body}");
        let read = texts(&composer[0]).join("\n");
        assert!(read.contains("（把阿哲拉进了群聊）"), "{read}");
    }

    async fn mount_failing_composer(server: &wiremock::MockServer) {
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "composer-model"}),
            ))
            .respond_with(wiremock::ResponseTemplate::new(500))
            .mount(server)
            .await;
    }

    async fn instance_of(pool: &PgPool, session: Uuid) -> Uuid {
        sqlx::query_scalar("SELECT instance_id FROM engine.chat_sessions WHERE id = $1")
            .bind(session)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// The `image_request` frame's JSON from a stream body.
    fn image_request_of(body: &str) -> Value {
        let line = body
            .lines()
            .find(|l| l.contains(r#""type":"image_request""#))
            .unwrap_or_else(|| panic!("no image_request: {body}"));
        serde_json::from_str(line.trim_start_matches("data: ")).unwrap()
    }

    async fn group_image_turn_carries_the_companion(pool: PgPool, action: &str, key: &str) {
        use tower::Service;
        let verdict = format!(
            r#"{{"speakers":[{{"member":"m1","action":"{action}","inner_state":null,"reply_mode":null,"clothing":null,"with":"m2"}}],"reason":null}}"#
        );
        let mut f = fixture_with(
            pool,
            Some(director_sse(&verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张合照","client_msg_id":key,"image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let b_instance = instance_of(&f.pool, f.b).await;
        let frame = image_request_of(&body);
        assert_eq!(
            frame["companion"]["member_session_id"],
            json!(f.b),
            "{frame}"
        );
        assert_eq!(frame["companion"]["instance_id"], json!(b_instance));
        let (message_id, marker): (Uuid, Value) = sqlx::query_as(
            "SELECT id, metadata->'image' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' AND metadata ? 'image'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(
            marker["companion"]["member_session_id"],
            json!(f.b),
            "{marker}"
        );
        let r = f
            .app
            .call(req(
                "GET",
                &format!("/comp/chat/{}/messages/{message_id}/image-request", f.group),
                f.user,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
            .await
            .unwrap();
        let restored: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            restored["companion"]["member_session_id"],
            json!(f.b),
            "{restored}"
        );
        assert_eq!(restored["companion"]["instance_id"], json!(b_instance));
        // The composer saw both.
        let inputs: Value = sqlx::query_scalar(
            "SELECT inputs FROM engine.chat_images_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(inputs["companion"]["name"], "阿哲", "{inputs}");
    }

    /// Spec 2026-12-27-withheld-picture-flag-design.md §3: with no `image`
    /// block a directed picture is withheld: a `reply` in the cast, the flag
    /// on her `meta` and on her history entry, and no prompt written.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_directed_picture_without_an_image_block_is_withheld(pool: PgPool) {
        use tower::Service;
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null,"with":"m2"}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张合照","client_msg_id":"01JGROUPWITHHELDPICTURESSG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let frames: Vec<Value> = body
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let of = |t: &str| {
            frames
                .iter()
                .find(|f| f["type"] == t)
                .unwrap_or_else(|| panic!("no {t}: {body}"))
        };
        assert_eq!(of("cast")["speakers"][0]["action_type"], "reply", "{body}");
        assert_eq!(of("meta")["image_withheld"], true, "{body}");
        assert!(!body.contains("image_request"), "{body}");
        let composed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_images_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(composed, 0);
        let reqs = f._server.received_requests().await.unwrap();
        assert!(
            !reqs
                .iter()
                .any(|r| String::from_utf8_lossy(&r.body).contains("composer-model")),
            "no prompt is written"
        );

        for path in ["/comp/chat", "/bff/v1/comp/chat"] {
            let r = f
                .app
                .call(req(
                    "GET",
                    &format!("{path}/{}/history", f.group),
                    f.user,
                    None,
                ))
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{path}");
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            let history: Value = serde_json::from_slice(&bytes).unwrap();
            let flags: Vec<(&str, Option<bool>)> = history["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    (
                        m["role"].as_str().unwrap(),
                        m.get("image_withheld").and_then(Value::as_bool),
                    )
                })
                .collect();
            assert_eq!(
                flags,
                [("user", None), ("assistant", Some(true))],
                "{path}: {history}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_image_turn_carries_the_companion(pool: PgPool) {
        group_image_turn_carries_the_companion(pool, "reply_image", "01JCOMPANIONIMAGEONLYSSSSG")
            .await;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_text_image_turn_carries_the_companion(pool: PgPool) {
        group_image_turn_carries_the_companion(
            pool,
            "reply_text_image",
            "01JCOMPANIONTEXTIMAGESSSSG",
        )
        .await;
    }

    /// What the composer is told she is doing is the speaker's own state: the
    /// second person's is not in it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_picture_names_the_speakers_state(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null,"with":"m2"}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        for (member, kind) in [(f.a, "on_a_train"), (f.b, "showering")] {
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, 'seed', $3, now() - interval '30 minutes', \
                         now() + interval '60 minutes')",
            )
            .bind(instance_of(&f.pool, member).await)
            .bind(member)
            .bind(kind)
            .execute(&f.pool)
            .await
            .unwrap();
        }
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张合照","client_msg_id":"01JGROUPSTATEIMAGEONLYSSSG","image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let reqs = f._server.received_requests().await.unwrap();
        let composer: Value = reqs
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .find(|b| b["model"] == "composer-model")
            .expect("the composer ran");
        let payload = composer["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .expect("the composer's user message");
        assert!(
            crate::prompt::without_day_part(payload)
                .contains("[身体状态]\n（无）\n\n[此刻状态]\n在坐火车\n\n[最近场景]"),
            "{payload}"
        );
        assert!(!payload.contains("洗澡中"), "{payload}");
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §5, §7: a
    /// group picture in the cooldown of her sauna reads neither the sauna nor
    /// its ladder; without a steward she wears what its start turn stored.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_picture_in_a_cooldown_wears_her_stored_outfit(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'seed', 'sauna_together', now() - interval '10 minutes', \
                     now() + interval '50 minutes')",
        )
        .bind(instance_of(&f.pool, f.a).await)
        .bind(f.a)
        .execute(&f.pool)
        .await
        .unwrap();
        crate::pipeline::scene::test_support::seed_outfit(
            &f.pool,
            instance_of(&f.pool, f.a).await,
            "身上只裹着一条浴巾",
            Some("engine"),
            None,
            chrono::Utc::now() - chrono::Duration::minutes(10),
        )
        .await;
        let a_key = f.a.to_string();
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张照","client_msg_id":"01JGROUPSAUNAIMAGESSSSSSSG","image":{},
                   "member_scopes":{a_key:{"affinity_scope":"full"}}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let reqs = f._server.received_requests().await.unwrap();
        let composer: Value = reqs
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .find(|b| b["model"] == "composer-model")
            .expect("the composer ran");
        let payload = composer["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .expect("the composer's user message");
        assert!(
            payload.contains("[此刻穿着]\n身上只裹着一条浴巾\n"),
            "{payload}"
        );
        assert!(!payload.contains("[此刻状态]"), "{payload}");
    }

    /// Spec 2026-11-27-passion-group-design.md §7.3: a group picture during
    /// sex reads nothing on and carries no `[亲密]`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_picture_during_sex_reads_nothing_on_without_intimacy(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'seed', 'having_sex_together', now() - interval '10 minutes', \
                     now() + interval '50 minutes')",
        )
        .bind(instance_of(&f.pool, f.a).await)
        .bind(f.a)
        .execute(&f.pool)
        .await
        .unwrap();
        let a_key = f.a.to_string();
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张照","client_msg_id":"01JGROUPSEXIMAGESSSSSSSSSSG","image":{},
                   "member_scopes":{a_key:{"affinity_scope":"full"}}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let reqs = f._server.received_requests().await.unwrap();
        let composer: Value = reqs
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .find(|b| b["model"] == "composer-model")
            .expect("the composer ran");
        let payload = composer["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .expect("the composer's user message");
        assert!(payload.contains("[此刻穿着]\n什么都没穿\n"), "{payload}");
        assert!(!payload.contains("[亲密]"), "{payload}");
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: a group
    /// text-and-picture turn in the cooldown of her swim shows her in the
    /// swimsuit its start turn stored, in the reply and in the picture.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_reply_and_picture_wear_her_stored_swimsuit(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        sqlx::query(
            "INSERT INTO engine.persona_events \
               (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'seed', 'swimming_together', now() - interval '10 minutes', \
                     now() + interval '50 minutes')",
        )
        .bind(instance_of(&f.pool, f.a).await)
        .bind(f.a)
        .execute(&f.pool)
        .await
        .unwrap();
        crate::pipeline::scene::test_support::seed_outfit(
            &f.pool,
            instance_of(&f.pool, f.a).await,
            "Bandeau bikini",
            Some("engine"),
            None,
            chrono::Utc::now() - chrono::Duration::minutes(10),
        )
        .await;
        let a_key = f.a.to_string();
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张照","client_msg_id":"01JGROUPSWIMTEXTIMAGESSSSG","image":{},
                   "member_scopes":{a_key:{"affinity_scope":"full"}}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let bodies: Vec<Value> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .collect();
        let chat = bodies
            .iter()
            .find(|b| b["model"] == "chat-model")
            .expect("the speaker's reply request");
        let system = chat["messages"][0]["content"]
            .as_str()
            .expect("the reply's system prompt");
        assert!(
            system.contains("- 此刻的穿着：Bandeau bikini\n"),
            "{system}"
        );
        let composer = bodies
            .iter()
            .find(|b| b["model"] == "composer-model")
            .expect("the composer ran");
        let payload = composer["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .expect("the composer's user message");
        assert!(
            payload.contains("[此刻穿着]\nBandeau bikini\n"),
            "{payload}"
        );
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: a group
    /// picture that shows the swimsuit she changed into and swam in records
    /// its `wear`, so that it is kept into the next swim.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_picture_keeps_the_wear_of_her_stored_outfit(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        crate::pipeline::scene::test_support::seed_outfit(
            &f.pool,
            instance_of(&f.pool, f.a).await,
            "红色连体泳衣",
            Some("engine"),
            Some("swimsuit"),
            chrono::Utc::now() - chrono::Duration::minutes(10),
        )
        .await;
        let a_key = f.a.to_string();
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张照","client_msg_id":"01JGROUPSWIMINHERITSSSSSSG","image":{},
                   "member_scopes":{a_key:{"affinity_scope":"full"}}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let reqs = f._server.received_requests().await.unwrap();
        let composer: Value = reqs
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .find(|b| b["model"] == "composer-model")
            .expect("the composer ran");
        let payload = composer["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .expect("the composer's user message");
        assert!(payload.contains("[此刻穿着]\n红色连体泳衣\n"), "{payload}");
        let inputs: Value = sqlx::query_scalar(
            "SELECT inputs FROM engine.chat_images_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(inputs["wear"], "swimsuit", "{inputs}");
        assert_eq!(inputs["clothing_source"], "engine", "{inputs}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_exhausted_composer_drops_the_companion_from_the_frame(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null,"with":"m2"}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_failing_composer(&f._server).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张合照","client_msg_id":"01JCOMPANIONEXHAUSTEDSSSSG","image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let frame = image_request_of(&body);
        assert!(
            frame.get("companion").is_none(),
            "solo portrait, no companion: {frame}"
        );
        let marker: Value = sqlx::query_scalar(
            "SELECT metadata->'image' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant' AND metadata ? 'image'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert!(marker.get("companion").is_none(), "{marker}");
        let inputs: Value = sqlx::query_scalar(
            "SELECT inputs FROM engine.chat_images_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(
            inputs["companion"]["name"], "阿哲",
            "the audit still records the ask: {inputs}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_image_only_speaker_sends_meta_done_then_the_picture(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null}],"reason":null}"#;
        let mut f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            COMPOSE_TASK,
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张照","client_msg_id":"01JUUUUUUUUUUUUUUUUUUUUUUG","image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let at = |needle: &str| {
            body.find(needle)
                .unwrap_or_else(|| panic!("missing {needle}: {body}"))
        };
        let meta = at(&format!(
            r#""action_type":"reply_image","speaker_session_id":"{}""#,
            f.a
        ));
        let done = at(r#""type":"done""#);
        let image = at(r#""type":"image_request""#);
        let fin = at(r#""type":"final""#);
        assert!(meta < done && done < image && image < fin, "{body}");
        assert!(!body.contains(r#""type":"delta""#), "{body}");

        let (speaker, content, has_image): (Option<Uuid>, String, bool) = sqlx::query_as(
            "SELECT speaker_session_id, content, metadata ? 'image' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(
            (speaker, content.as_str(), has_image),
            (Some(f.a), "", true)
        );
    }

    /// A group whose director has `m1` draw a picture with `m2`, the steward
    /// on and answering `米色开衫` after `delay`.
    async fn steward_picture_fixture(pool: PgPool, delay: std::time::Duration) -> Fixture {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_image","inner_state":null,"reply_mode":null,"clothing":null,"with":"m2"}],"reason":null}"#;
        let f = fixture_with(
            pool,
            Some(director_sse(verdict)),
            200,
            None,
            &format!(
                "{COMPOSE_TASK}[tasks.pde_wardrobe]\nmodel = \"steward-model\"\n\
                 filter_prompt = \"DRESS\"\n"
            ),
            |_| {},
        )
        .await;
        mount_composer(&f._server).await;
        wiremock::Mock::given(wiremock::matchers::path("/api/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"model": "steward-model"}),
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({
                        "id": "gen-steward",
                        "model": "steward-model",
                        "choices": [{"message": {"content": "米色开衫"}}],
                    }))
                    .set_delay(delay),
            )
            .mount(&f._server)
            .await;
        f
    }

    /// Spec 2026-11-28-wardrobe-steward-design.md §5.1: a cue without
    /// clothing leaves the speaker's picture to the steward, asked once for
    /// the speaker; the second person is not dressed.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn steward_dresses_a_group_picture(pool: PgPool) {
        let mut f = steward_picture_fixture(pool, std::time::Duration::ZERO).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张合照","client_msg_id":"01JGROUPSTEWARDIMAGESSSSSG","image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");

        let bodies: Vec<Value> = f
            ._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
            .collect();
        let steward = bodies
            .iter()
            .filter(|b| b["model"] == "steward-model")
            .count();
        assert_eq!(steward, 1, "one steward request, for the speaker");
        let composer = bodies
            .iter()
            .find(|b| b["model"] == "composer-model")
            .expect("the composer ran");
        let payload = composer["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .expect("the composer's user message");
        assert!(payload.contains("[此刻穿着]\n米色开衫\n"), "{payload}");
        let (instance, inputs): (Uuid, Value) = sqlx::query_as(
            "SELECT instance_id, inputs FROM engine.chat_images_events WHERE session_id = $1",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(instance, instance_of(&f.pool, f.a).await);
        assert_eq!(inputs["clothing_source"], "steward", "{inputs}");
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2: a speaker's
    /// picture writes her outfit to her own scene state.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_picture_writes_the_speakers_outfit(pool: PgPool) {
        let mut f = steward_picture_fixture(pool, std::time::Duration::ZERO).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"拍张合照","client_msg_id":"01JGROUPOUTFITSTOREDSSSSSG","image":{}}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let speaker_instance = instance_of(&f.pool, f.a).await;
        assert_eq!(
            crate::pipeline::scene::test_support::outfit_row(&f.pool, speaker_instance)
                .await
                .unwrap()
                .1
                .as_deref(),
            Some("steward")
        );
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2, §6.5: the
    /// write checks the speaker's own 1:1 session, not the group's. Her
    /// relationship archived once the turn has read the group's members
    /// leaves the group live and her scene state unwritten; the picture and
    /// its audit row go on.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_picture_after_an_archive_writes_nothing(pool: PgPool) {
        let mut f = steward_picture_fixture(pool, std::time::Duration::from_secs(2)).await;
        let (pool, user, group) = (f.pool.clone(), f.user, f.group);
        let speaker_instance = instance_of(&pool, f.a).await;
        let ((s, body), ()) = tokio::join!(
            send(
                &mut f,
                json!({"content":"拍张合照","client_msg_id":"01JGROUPOUTFITARCHIVEDSSSG","image":{}}),
            ),
            async {
                // The route reads the group's members before it stores the
                // user message; the turn runs on that read.
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
                loop {
                    let stored: i64 = sqlx::query_scalar(
                        "SELECT count(*) FROM engine.chat_messages \
                         WHERE session_id = $1 AND role = 'user'",
                    )
                    .bind(group)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                    if stored > 0 {
                        break;
                    }
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "the user message was never stored"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                eros_engine_store::session_archive::SessionArchiveRepo { pool: &pool }
                    .archive_relationship(user, speaker_instance)
                    .await
                    .unwrap();
                // The entrance writes the audit row and the outfit together:
                // a row already here means the picture outran the archive,
                // whose own delete leaves the state empty whatever guards the
                // write.
                let pictures: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM engine.chat_images_events WHERE session_id = $1",
                )
                .bind(group)
                .fetch_one(&pool)
                .await
                .unwrap();
                assert_eq!(
                    pictures, 0,
                    "the picture reached the entrance before the archive"
                );
            },
        );
        assert_eq!(s, StatusCode::OK, "{body}");
        let inputs: Value = sqlx::query_scalar(
            "SELECT inputs FROM engine.chat_images_events WHERE session_id = $1",
        )
        .bind(group)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(inputs["clothing_source"], "steward", "{inputs}");
        assert_eq!(
            crate::pipeline::scene::test_support::outfit_row(&pool, speaker_instance).await,
            None
        );
    }

    /// Spec 2026-11-28-wardrobe-steward-design.md §8: with the steward on, a
    /// cue's clothing leaves no outfit line in the speaker's reply; with it
    /// off, the line is the cue's.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn steward_on_drops_the_director_clothing(pool: PgPool) {
        let verdict = r#"{"speakers":[{"member":"m1","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":"运动背心"}],"reason":null}"#;
        for (steward, client_msg_id) in [
            (false, "01JDIRECTORCLOTHINGOFFSSSG"),
            (true, "01JDIRECTORCLOTHINGONSSSSG"),
        ] {
            let extra = if steward {
                format!(
                    "{COMPOSE_TASK}[tasks.pde_wardrobe]\nmodel = \"steward-model\"\n\
                     filter_prompt = \"DRESS\"\n"
                )
            } else {
                COMPOSE_TASK.to_string()
            };
            let mut f = fixture_with(
                pool.clone(),
                Some(director_sse(verdict)),
                200,
                None,
                &extra,
                |_| {},
            )
            .await;
            let (s, body) = send(
                &mut f,
                json!({"content":"在干嘛","client_msg_id":client_msg_id}),
            )
            .await;
            assert_eq!(s, StatusCode::OK, "{body}");
            let chat: Value = f
                ._server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
                .find(|b| b["model"] == "chat-model")
                .expect("the speaker's reply request");
            let system = chat["messages"][0]["content"]
                .as_str()
                .expect("the reply's system prompt");
            if steward {
                assert!(!system.contains("此刻的穿着"), "{system}");
                assert!(!system.contains("运动背心"), "{system}");
            } else {
                assert!(system.contains("- 此刻的穿着：运动背心"), "{system}");
            }
        }
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §7: in the
    /// cooldown of an fkk jog the speaker's reply shows the cue's clothing as
    /// it is, on a turn that draws and on one that does not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_reply_in_an_fkk_jogs_cooldown_shows_her_clothing_as_it_is(pool: PgPool) {
        let half = crate::prompt::half_undressed("运动背心");
        for (action, client_msg_id) in [
            ("reply_text", "01JGROUPFKKJOGTEXTFULLSSSG"),
            ("reply_text_image", "01JGROUPFKKJOGIMAGEFULLSSG"),
        ] {
            let verdict = format!(
                r#"{{"speakers":[{{"member":"m1","action":"{action}","inner_state":null,"reply_mode":null,"clothing":"运动背心"}}],"reason":null}}"#
            );
            let mut f = fixture_with(
                pool.clone(),
                Some(director_sse(&verdict)),
                200,
                None,
                COMPOSE_TASK,
                |_| {},
            )
            .await;
            mount_composer(&f._server).await;
            let asked: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                 VALUES ($1, 'user', '', $2) RETURNING id",
            )
            .bind(f.a)
            .bind(json!({"action": {"type": "jog_together", "fkk": true, "response": "accept"}}))
            .fetch_one(&f.pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at, message_id) \
                 VALUES ($1, $2, 'k', 'jogging_together', now() - interval '10 minutes', \
                         now() + interval '50 minutes', $3)",
            )
            .bind(instance_of(&f.pool, f.a).await)
            .bind(f.a)
            .bind(asked)
            .execute(&f.pool)
            .await
            .unwrap();
            let mut body = json!({"content": "在干嘛", "client_msg_id": client_msg_id,
                   "member_scopes": {f.a.to_string(): {"affinity_scope": "full"}}});
            if action == "reply_text_image" {
                body["image"] = json!({});
            }
            let (s, resp) = send(&mut f, body).await;
            assert_eq!(s, StatusCode::OK, "{resp}");
            let bodies: Vec<Value> = f
                ._server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
                .collect();
            assert_eq!(
                bodies.iter().any(|b| b["model"] == "composer-model"),
                action == "reply_text_image",
                "{action}: the turn draws only when asked to"
            );
            let chat = bodies
                .iter()
                .find(|b| b["model"] == "chat-model")
                .expect("the speaker's reply request");
            let system = chat["messages"][0]["content"]
                .as_str()
                .expect("the reply's system prompt");
            assert!(system.contains("- 此刻的穿着：运动背心"), "{system}");
            assert!(!system.contains(&half), "{action}: {system}");
        }
    }

    /// Spec 2026-12-09-world-classes-six-together-actions-leaf-makeup-thunder-design.md
    /// §6: while she changes clothes, a group reply shows the cue's clothing
    /// half undone for any pair and without fkk, on a turn that draws and on
    /// one that does not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_reply_while_she_changes_is_half_undone_for_any_pair(pool: PgPool) {
        let half = crate::prompt::half_undressed("运动背心");
        for (action, compatible, client_msg_id) in [
            ("reply_text", true, "01JGROUPCHANGINGTEXTFULLSG"),
            ("reply_text_image", true, "01JGROUPCHANGINGIMAGEFULLG"),
            ("reply_text", false, "01JGROUPCHANGINGTEXTBONDSG"),
        ] {
            let verdict = format!(
                r#"{{"speakers":[{{"member":"m1","action":"{action}","inner_state":null,"reply_mode":null,"clothing":"运动背心"}}],"reason":null}}"#
            );
            let mut f = fixture_with(
                pool.clone(),
                Some(director_sse(&verdict)),
                200,
                None,
                COMPOSE_TASK,
                |_| {},
            )
            .await;
            mount_composer(&f._server).await;
            sqlx::query(
                "INSERT INTO engine.persona_events \
                   (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, 'k', 'changing_clothes', now() - interval '5 minutes', \
                         now() + interval '25 minutes')",
            )
            .bind(instance_of(&f.pool, f.a).await)
            .bind(f.a)
            .execute(&f.pool)
            .await
            .unwrap();
            let mut body = json!({"content": "在干嘛", "client_msg_id": client_msg_id});
            if compatible {
                body["member_scopes"] = json!({f.a.to_string(): {"affinity_scope": "full"}});
            }
            if action == "reply_text_image" {
                body["image"] = json!({});
            }
            let (s, resp) = send(&mut f, body).await;
            assert_eq!(s, StatusCode::OK, "{resp}");
            let bodies: Vec<Value> = f
                ._server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
                .collect();
            assert_eq!(
                bodies.iter().any(|b| b["model"] == "composer-model"),
                action == "reply_text_image",
                "{action}: the turn draws only when asked to"
            );
            let system = bodies
                .iter()
                .find(|b| b["model"] == "chat-model")
                .expect("the speaker's reply request")["messages"][0]["content"]
                .as_str()
                .expect("the reply's system prompt")
                .to_owned();
            assert!(
                system.contains(&format!("- 此刻的穿着：{half}")),
                "{action} compatible={compatible}: {system}"
            );
        }
    }

    /// The bodies the mock server was sent for `model`, in order.
    async fn sent_to(f: &Fixture, model: &str) -> Vec<Value> {
        f._server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.body_json::<Value>().unwrap())
            .filter(|b| b["model"] == model)
            .collect()
    }

    /// Each message's text of one model request, in order.
    fn texts(request: &Value) -> Vec<&str> {
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["content"].as_str())
            .collect()
    }

    /// The member sessions of a turn's `cast` frame, in order.
    fn cast_of(body: &str) -> Vec<Uuid> {
        let cast: Value = body
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .find(|f| f["type"] == "cast")
            .unwrap_or_else(|| panic!("{body}"));
        cast["speakers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["member_session_id"].as_str().unwrap().parse().unwrap())
            .collect()
    }

    /// A director's verdict in which each of `handles` answers with text.
    fn text_verdict(handles: &[&str]) -> String {
        let speakers: Vec<String> = handles
            .iter()
            .map(|h| {
                format!(
                    r#"{{"member":"{h}","action":"reply_text","inner_state":null,"reply_mode":null,"clothing":null}}"#
                )
            })
            .collect();
        format!(r#"{{"speakers":[{}],"reason":null}}"#, speakers.join(","))
    }

    /// Spec 2027-01-01-group-join-turn-group-admins-town-pictures-and-town-
    /// mentions-design.md §4.2, §4.4, §4.5: the row keeps what was sent, and
    /// the newcomer reads the join line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_join_turn_with_no_text_lets_the_newcomer_speak(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINAAAAAAAAAAAAAAAAAAG",
                   "mentions":[],"joined":[b, b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(cast_of(&body), vec![b], "{body}");
        assert!(body.contains(r#""type":"final""#), "{body}");
        let (content, metadata): (String, Value) = sqlx::query_as(
            "SELECT content, metadata FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'user'",
        )
        .bind(f.group)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(content, "");
        assert_eq!(metadata, json!({ "joined": [b] }));
        let speakers = sent_to(&f, "chat-model").await;
        assert_eq!(speakers.len(), 1);
        let read = texts(&speakers[0]);
        assert!(
            read[0].contains("\n你刚被对方拉进这个群。\n只说"),
            "{}",
            read[0]
        );
        assert_eq!(*read.last().unwrap(), "用户：（把阿哲拉进了群聊）");
    }

    /// Spec §4.3, §4.4: the director reads the newcomers by handle; with no
    /// text the cast is cut to three, with text it is not.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_join_turn_tells_the_director_who_is_new_and_cuts_a_silent_cast_to_three(
        pool: PgPool,
    ) {
        let verdict = text_verdict(&["m1", "m2", "m3", "m4", "m5"]);
        let mut f = fixture(pool, Some(director_sse(&verdict)), 200, None).await;
        let mut added = Vec::new();
        for name in ["小兰", "丁丁", "小娥"] {
            let session = member(&f.pool, f.user).await;
            name_member(&f.pool, session, name).await;
            eros_engine_store::group::GroupRepo { pool: &f.pool }
                .add_member(f.group, f.user, session)
                .await
                .unwrap()
                .unwrap();
            added.push(session);
        }
        let joined = json!([added[1], added[2]]);
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINBBBBBBBBBBBBBBBBBBG","joined":joined}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(cast_of(&body), vec![f.a, f.b, added[0]], "{body}");
        settled_status(&f.pool, f.group).await;
        let (s, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01JJOINCCCCCCCCCCCCCCCCCCG","joined":joined}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(cast_of(&body).len(), 5, "{body}");
        let director = sent_to(&f, "dir-model").await;
        assert_eq!(director.len(), 2);
        for (request, want) in director.iter().zip([
            "[新成员] 丁丁（m4）、小娥（m5）刚被用户拉进群。\
             安排 1 到 3 位发言：新成员打招呼，或在场的成员招呼新成员，都可以。\n\
             \n[用户最新消息]\n（把丁丁、小娥拉进了群聊）",
            "[新成员] 丁丁（m4）、小娥（m5）刚被用户拉进群。\n\
             \n[用户最新消息]\n（把丁丁、小娥拉进了群聊）大家好",
        ]) {
            let read = texts(request);
            assert!(read[1].ends_with(want), "{}", read[1]);
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_old_member_reads_who_joined(pool: PgPool) {
        let mut f = fixture(pool, Some(director_sse(&text_verdict(&["m1"]))), 200, None).await;
        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01JJOINDDDDDDDDDDDDDDDDDDG","joined":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let speakers = sent_to(&f, "chat-model").await;
        assert_eq!(speakers.len(), 1);
        let read = texts(&speakers[0]);
        assert!(
            read[0].contains("\n阿哲刚被对方拉进这个群。\n只说"),
            "{}",
            read[0]
        );
        assert!(!read[0].contains("你刚被"), "{}", read[0]);
        assert_eq!(*read.last().unwrap(), "用户：（把阿哲拉进了群聊）大家好");
    }

    /// Spec §4.4: the mentioned first, then the newcomers up to three.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_join_turns_rule_cast_is_the_mentioned_then_the_newcomers(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let (a, b) = (f.a, f.b);
        let (_, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01JJOINEEEEEEEEEEEEEEEEEEG",
                   "mentions":[b],"joined":[a, b]}),
        )
        .await;
        assert_eq!(cast_of(&body), vec![b, a], "{body}");
    }

    /// Spec §4.6: nothing was said, so nothing is remembered or reacted to.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_silent_join_turn_writes_no_memory_and_rolls_no_reaction(pool: PgPool) {
        use wiremock::matchers::{body_partial_json, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let embedder = MockServer::start().await;
        Mock::given(path("/v1/embeddings"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data": [{"embedding": vec![0.1_f32; 512]}]})),
            )
            .mount(&embedder)
            .await;
        let embedding = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            embedder.uri()
        ))
        .unwrap();
        let mut f = fixture_with(
            pool,
            None,
            200,
            None,
            "[tasks.chat_reaction]\nmodel = \"reactor\"\nprobability = 1.0\n\
             filter_prompt = \"pick one\"\n",
            |state| {
                state.embed = std::sync::Arc::new(
                    eros_engine_llm::embedding::EmbeddingRouter::from_config_with(
                        &embedding,
                        |k| (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string()),
                    )
                    .unwrap(),
                )
            },
        )
        .await;
        Mock::given(path("/api/v1/chat/completions"))
            .and(body_partial_json(json!({"model": "reactor"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "gen-react",
                "model": "served/model",
                "choices": [{"message": {"content": "{\"emoji\":\"🎉\"}"}}],
                "usage": {"total_tokens": 10}
            })))
            .mount(&f._server)
            .await;
        // What the group remembers, and which rows were reacted to.
        let kept = |pool: PgPool, group: Uuid| async move {
            let memories: Vec<String> = sqlx::query_scalar(
                "SELECT content FROM engine.companion_memories WHERE session_id = $1",
            )
            .bind(group)
            .fetch_all(&pool)
            .await
            .unwrap();
            let reacted: Vec<String> = sqlx::query_scalar(
                "SELECT m.content FROM engine.chat_message_reactions r \
                 JOIN engine.chat_messages m ON m.id = r.message_id",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            (memories, reacted)
        };

        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINFFFFFFFFFFFFFFFFFFG",
                   "mentions":[],"joined":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(settled_status(&f.pool, f.group).await, "done");
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(kept(f.pool.clone(), f.group).await, (vec![], vec![]));
        assert!(sent_to(&f, "reactor").await.is_empty());

        let (s, body) = send(
            &mut f,
            json!({"content":"大家好","client_msg_id":"01JJOINGGGGGGGGGGGGGGGGGGG",
                   "mentions":[],"joined":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let mut now = (vec![], vec![]);
        for _ in 0..100 {
            now = kept(f.pool.clone(), f.group).await;
            if now.0.len() >= 2 && now.1.len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let twice = |s: &str| vec![s.to_string(); 2];
        assert_eq!(now, (twice("（群聊）用户：大家好"), twice("大家好")));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn joined_must_be_seated_and_blank_content_needs_joined(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let (b, stranger) = (f.b, Uuid::new_v4());
        for (id, joined, message) in [
            (
                "01JJOINHHHHHHHHHHHHHHHHHHG",
                json!([b, stranger]),
                "a joined session is not a seated member",
            ),
            (
                "01JJOINJJJJJJJJJJJJJJJJJJG",
                json!([]),
                "content must not be empty",
            ),
        ] {
            let (s, body) = send(
                &mut f,
                json!({"content":"  ","client_msg_id":id,"mentions":[],"joined":joined}),
            )
            .await;
            assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["code"], "unprocessable", "{body}");
            assert_eq!(body["message"], message, "{body}");
        }
        let stored = |pool: PgPool, group: Uuid| async move {
            sqlx::query_scalar::<_, String>(
                "SELECT content FROM engine.chat_messages WHERE session_id = $1 AND role = 'user'",
            )
            .bind(group)
            .fetch_all(&pool)
            .await
            .unwrap()
        };
        assert!(stored(f.pool.clone(), f.group).await.is_empty());
        let (s, body) = send(
            &mut f,
            json!({"content":"  ","client_msg_id":"01JJOINKKKKKKKKKKKKKKKKKKG",
                   "mentions":[],"joined":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(stored(f.pool.clone(), f.group).await, vec!["  "]);
        let speakers = sent_to(&f, "chat-model").await;
        assert_eq!(
            *texts(&speakers[0]).last().unwrap(),
            "用户：（把阿哲拉进了群聊）"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_newcomer_who_cannot_be_seated_is_left_out(pool: PgPool) {
        let mut f = fixture(pool, Some(director_sse(&text_verdict(&["m1"]))), 200, None).await;
        sqlx::query(
            "UPDATE engine.persona_instances SET status = 'archived' \
                     WHERE id = (SELECT instance_id FROM engine.chat_sessions WHERE id = $1)",
        )
        .bind(f.b)
        .execute(&f.pool)
        .await
        .unwrap();
        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINLLLLLLLLLLLLLLLLLLG","joined":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(cast_of(&body), vec![f.a], "{body}");
        assert!(body.contains(r#""type":"final""#), "{body}");
        let director = sent_to(&f, "dir-model").await;
        let read = texts(&director[0]);
        assert!(!read[1].contains("[新成员]"), "{}", read[1]);
        assert!(
            read[1].ends_with("[用户最新消息]\n（把阿哲拉进了群聊）"),
            "she is still named: {}",
            read[1]
        );
        let speakers = sent_to(&f, "chat-model").await;
        let read = texts(&speakers[0]);
        assert!(!read[0].contains("拉进这个群"), "{}", read[0]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_settled_join_turn_replays(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        let b = f.b;
        let msg = json!({"content":"","client_msg_id":"01JJOINMMMMMMMMMMMMMMMMMMG",
                         "mentions":[],"joined":[b]});
        let (s, first) = send(&mut f, msg.clone()).await;
        assert_eq!(s, StatusCode::OK, "{first}");
        assert_eq!(settled_status(&f.pool, f.group).await, "done");
        let (s, replay) = send(&mut f, msg).await;
        assert_eq!(s, StatusCode::OK, "{replay}");
        for kind in ["meta", "delta", "done", "final"] {
            assert_eq!(
                replay.matches(&format!(r#""type":"{kind}""#)).count(),
                1,
                "{kind}: {replay}"
            );
        }
        assert!(
            replay.contains(&format!(r#""speaker_session_id":"{b}""#)),
            "{replay}"
        );
        assert_eq!(
            sent_to(&f, "chat-model").await.len(),
            1,
            "the resend called no model"
        );
    }

    /// Spec 2027-01-01-group-join-turn-group-admins-town-pictures-and-town-
    /// mentions-design.md §4.2: a later turn's director and speakers read the
    /// join row as the join line, naming a newcomer who has since left.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_later_turn_reads_the_join_row_and_a_removed_newcomer_keeps_her_name(pool: PgPool) {
        let mut f = fixture(pool, Some(director_sse(&text_verdict(&["m1"]))), 200, None).await;
        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINNNNNNNNNNNNNNNNNNNG","joined":[b]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(settled_status(&f.pool, f.group).await, "done");
        assert!(eros_engine_store::group::GroupRepo { pool: &f.pool }
            .remove_member(f.group, f.user, b)
            .await
            .unwrap());
        let (s, body) = send(
            &mut f,
            json!({"content":"嗨","client_msg_id":"01JJOINPPPPPPPPPPPPPPPPPPG"}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let line = "用户：（把阿哲拉进了群聊）";
        let director = sent_to(&f, "dir-model").await;
        let read = texts(&director[1]);
        let recent = read[1].split("[最近群聊]").nth(1).expect("a transcript");
        assert!(recent.contains(line), "{}", read[1]);
        let speakers = sent_to(&f, "chat-model").await;
        let read = texts(&speakers[1]);
        assert!(read.contains(&line), "{read:?}");
    }

    /// Both history routes give `joined` on the join row and on no other.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn history_carries_joined_on_the_join_row_only(pool: PgPool) {
        use tower::Service;
        let mut f = fixture(pool, None, 200, None).await;
        let b = f.b;
        for msg in [
            json!({"content":"","client_msg_id":"01JJOINQQQQQQQQQQQQQQQQQQG",
                   "mentions":[],"joined":[b]}),
            json!({"content":"嗨","client_msg_id":"01JJOINRRRRRRRRRRRRRRRRRRG","mentions":[b]}),
        ] {
            let (s, body) = send(&mut f, msg).await;
            assert_eq!(s, StatusCode::OK, "{body}");
            assert_eq!(settled_status(&f.pool, f.group).await, "done");
        }
        for uri in [
            format!("/comp/chat/{}/history", f.group),
            format!("/bff/v1/comp/chat/{}/history", f.group),
        ] {
            let r = f.app.call(req("GET", &uri, f.user, None)).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{uri}");
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            let v: Value = serde_json::from_slice(&bytes).unwrap();
            let rows = v["messages"].as_array().unwrap();
            let users: Vec<&Value> = rows.iter().filter(|m| m["role"] == "user").collect();
            assert_eq!(users.len(), 2, "{uri}: {v}");
            assert_eq!(users[0]["joined"], json!([b]), "{uri}: {v}");
            assert_eq!(users[0]["content"], "", "{uri}: {v}");
            assert!(users[1].get("joined").is_none(), "{uri}: {v}");
            for m in rows.iter().filter(|m| m["role"] == "assistant") {
                assert!(m.get("joined").is_none(), "{uri}: {v}");
            }
        }
    }

    /// A join row with no text is not a row a client shows.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_blank_join_row_is_no_last_message(pool: PgPool) {
        use tower::Service;
        async fn last_message(f: &mut Fixture) -> Value {
            let uri = format!("/v2/comp/group/{}", f.group);
            let r = f.app.call(req("GET", &uri, f.user, None)).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()["last_message"].clone()
        }
        let msg = |b: Uuid| {
            json!({"content":"","client_msg_id":"01JJOINSSSSSSSSSSSSSSSSSSG",
                   "mentions":[],"joined":[b]})
        };

        let mut failed = fixture(pool.clone(), None, 500, None).await;
        clear_fallback_phrases(&failed.pool).await;
        let b = failed.b;
        let (s, body) = send(&mut failed, msg(b)).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        settled_status(&failed.pool, failed.group).await;
        assert_eq!(last_message(&mut failed).await, Value::Null);

        let mut f = fixture(pool, None, 200, None).await;
        let b = f.b;
        let (s, body) = send(&mut f, msg(b)).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(settled_status(&f.pool, f.group).await, "done");
        assert_eq!(last_message(&mut f).await["role"], "assistant");
    }

    /// With no newcomer to seat and nobody mentioned, the rule casts as on an
    /// ordinary turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_join_turn_with_nobody_seatable_falls_back_to_the_ordinary_cast(pool: PgPool) {
        let mut f = fixture(pool, None, 200, None).await;
        sqlx::query(
            "UPDATE engine.persona_instances SET status = 'archived' \
             WHERE id = (SELECT instance_id FROM engine.chat_sessions WHERE id = $1)",
        )
        .bind(f.b)
        .execute(&f.pool)
        .await
        .unwrap();
        let b = f.b;
        let (s, body) = send(
            &mut f,
            json!({"content":"","client_msg_id":"01JJOINVVVVVVVVVVVVVVVVVVG",
                   "joined":[b],"mentions":[]}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(cast_of(&body), vec![f.a], "{body}");
        assert!(body.contains(r#""type":"final""#), "{body}");
    }
}
