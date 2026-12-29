// SPDX-License-Identifier: AGPL-3.0-only
//! Service-to-service routes (`/svc/v1/*`).
//!
//! A third auth class next to the public and bearer-JWT sub-trees: admitted by
//! a shared secret header, never by a user token. The class is split into
//! sub-trees, each behind its own secret so a consumer holds only the
//! credential for the streams it reads:
//!   * insights: `memories/changes`, `insights/deletions`
//!     (`x-insights-export-secret`)
//!   * views: `views/changes`, `views/deletions`, `bios/changes`
//!     (`x-views-export-secret`)
//!   * user erase: `users/{user_id}/erase` (`x-user-erase-secret`)
//!   * genome write: `genomes`, `genomes/{id}` (`x-genome-write-secret`),
//!     in `routes::genomes`
//!
//! A sub-tree is left unmounted when the deployment did not configure its
//! secret (see `routes::router`), so an unconfigured deployment answers on
//! those paths exactly as it does for any unknown path.
//!
//! The erasure stream rides both read secrets: a mirror of memories and a
//! mirror of views each have to learn which users to drop, and neither is given
//! the other's credential to do it.

use std::collections::BTreeMap;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_store::erasure::ErasureRepo;
use eros_engine_store::memory::{MemoryRepo, ProfileMemoryChange};
use eros_engine_store::row_deletion::RowDeletionRepo;
use eros_engine_store::user_bio::{BioChange, UserBioRepo};
use eros_engine_store::user_view::{LeveledView, UserViewRepo};

use crate::byok::admitted_key;
use crate::error::AppError;
use crate::state::{AppState, Gate};

pub(crate) const EXPORT_SECRET_HEADER: &str = "x-insights-export-secret";
pub(crate) const VIEWS_SECRET_HEADER: &str = "x-views-export-secret";
pub(crate) const ERASE_SECRET_HEADER: &str = "x-user-erase-secret";
const DEFAULT_LIMIT: i64 = 500;
const MAX_LIMIT: i64 = 1000;

/// Default 500, clamped to 1..=1000.
fn clamp_limit(requested: Option<i64>) -> i64 {
    requested.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

/// 403 unless `header` carries one of `keys` (`ServerConfig::keys`). A
/// sub-tree is only mounted when it has a key, so an empty list is
/// unreachable in practice; it still fails closed. `what` names the sub-tree
/// in the error text.
pub(crate) fn admit_with(
    headers: &HeaderMap,
    keys: &[&str],
    header: &str,
    what: &str,
) -> Result<(), AppError> {
    if keys.is_empty() {
        return Err(AppError::Forbidden(format!("{what} is not enabled")));
    }
    let sent = headers
        .get(header)
        .map(|v| v.as_bytes())
        .unwrap_or_default();
    match admitted_key(keys, sent) {
        Some(_) => Ok(()),
        None => Err(AppError::Forbidden(format!(
            "{what} secret missing or wrong"
        ))),
    }
}

fn admit(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    admit_with(
        headers,
        &state.config.keys(Gate::InsightsExport),
        EXPORT_SECRET_HEADER,
        "insights export",
    )
}

fn admit_views(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    admit_with(
        headers,
        &state.config.keys(Gate::ViewsExport),
        VIEWS_SECRET_HEADER,
        "views export",
    )
}

/// Any read secret, each under its own header: the rows tombstones carry ids
/// only. A header is never compared with another sub-tree's secret.
fn admit_any_read(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    admit(state, headers).or_else(|_| admit_views(state, headers))
}

fn admit_erase(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    admit_with(
        headers,
        &state.config.keys(Gate::UserErase),
        ERASE_SECRET_HEADER,
        "user erase",
    )
}

/// One extracted profile-layer memory as exported. No embedding.
#[derive(Serialize, ToSchema)]
pub struct MemoryExportRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub content: String,
    pub category: String,
    /// The extraction metadata, verbatim; `null` when the extraction wrote none.
    #[schema(value_type = Option<Object>)]
    pub metadata: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

impl From<ProfileMemoryChange> for MemoryExportRow {
    fn from(r: ProfileMemoryChange) -> Self {
        Self {
            id: r.id,
            user_id: r.user_id,
            content: r.content,
            category: r.category,
            metadata: r.metadata,
            created_at: r.created_at,
        }
    }
}

/// Keyset position. Pass both fields back as `since` + `after_id`.
#[derive(Serialize, ToSchema)]
pub struct MemoryChangesCursor {
    pub created_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct MemoryChangesResponse {
    pub memories: Vec<MemoryExportRow>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<MemoryChangesCursor>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MemoryChangesQuery {
    /// RFC 3339. Default: Unix epoch (walk everything).
    pub since: Option<DateTime<Utc>>,
    /// Tie-break within `since`. Default: nil UUID. Pass `next.id`.
    pub after_id: Option<Uuid>,
    /// Default 500, clamped to 1..=1000.
    pub limit: Option<i64>,
}

/// Extracted profile-layer memories created since a keyset cursor, for a
/// downstream service that builds on the facts the engine extracted about a
/// user. Raw-turn rows and relationship-layer rows are not exported. A row its
/// owner deletes is named in `GET /svc/v1/rows/deletions`; a mirror drops a
/// user's rows when `GET /svc/v1/insights/deletions` names the user.
#[utoipa::path(
    get,
    path = "/svc/v1/memories/changes",
    tag = "svc",
    params(MemoryChangesQuery),
    responses(
        (status = 200, body = MemoryChangesResponse),
        (status = 403, description = "x-insights-export-secret missing or wrong")
    ),
    security(("insights_export_secret" = []))
)]
async fn memories_changes(
    State(state): State<AppState>,
    headers: HeaderMap,
    q: Result<Query<MemoryChangesQuery>, QueryRejection>,
) -> Result<Json<MemoryChangesResponse>, AppError> {
    // Extraction of `q` happens before this body runs, but a rejected query is
    // only reported after admission succeeds: a caller without the secret gets
    // 403 even when its query string is malformed, and no DB access precedes `admit`.
    admit(&state, &headers)?;
    let Query(q) = q.map_err(|e| AppError::BadRequest(e.body_text()))?;
    let since = q.since.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    let after_id = q.after_id.unwrap_or(Uuid::nil());
    let limit = clamp_limit(q.limit);

    let rows = MemoryRepo { pool: &state.pool }
        .list_profile_changes(since, after_id, limit)
        .await?;
    let next = if rows.len() as i64 == limit {
        rows.last().map(|r| MemoryChangesCursor {
            created_at: r.created_at,
            id: r.id,
        })
    } else {
        None
    };
    Ok(Json(MemoryChangesResponse {
        memories: rows.into_iter().map(MemoryExportRow::from).collect(),
        next,
    }))
}

/// One user's erasure tombstone as exported.
#[derive(Serialize, ToSchema)]
pub struct ErasureExportRow {
    pub user_id: Uuid,
    pub erased_at: DateTime<Utc>,
}

/// Keyset position. Pass both fields back as `since` + `after_user`.
#[derive(Serialize, ToSchema)]
pub struct ErasureCursor {
    pub erased_at: DateTime<Utc>,
    pub user_id: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct ErasuresResponse {
    pub erasures: Vec<ErasureExportRow>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<ErasureCursor>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ErasuresQuery {
    /// RFC 3339. Default: Unix epoch (walk everything).
    pub since: Option<DateTime<Utc>>,
    /// Tie-break within `since`. Default: nil UUID. Pass `next.user_id`.
    pub after_user: Option<Uuid>,
    /// Default 500, clamped to 1..=1000.
    pub limit: Option<i64>,
}

/// One page of the erasure stream. Callers admit before they get here.
async fn erasures_page(
    state: &AppState,
    q: Result<Query<ErasuresQuery>, QueryRejection>,
) -> Result<Json<ErasuresResponse>, AppError> {
    let Query(q) = q.map_err(|e| AppError::BadRequest(e.body_text()))?;
    let since = q.since.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    let after_user = q.after_user.unwrap_or(Uuid::nil());
    let limit = clamp_limit(q.limit);

    let rows = ErasureRepo { pool: &state.pool }
        .list_changes(since, after_user, limit)
        .await?;
    let next = if rows.len() as i64 == limit {
        rows.last().map(|r| ErasureCursor {
            erased_at: r.erased_at,
            user_id: r.user_id,
        })
    } else {
        None
    };
    Ok(Json(ErasuresResponse {
        erasures: rows
            .into_iter()
            .map(|r| ErasureExportRow {
                user_id: r.user_id,
                erased_at: r.erased_at,
            })
            .collect(),
        next,
    }))
}

/// Users whose data the engine erased since a keyset cursor, for the mirror of
/// memories to drop in turn. Readable with the insights secret so that mirror
/// needs no second credential.
#[utoipa::path(
    get,
    path = "/svc/v1/insights/deletions",
    tag = "svc",
    params(ErasuresQuery),
    responses(
        (status = 200, body = ErasuresResponse),
        (status = 403, description = "x-insights-export-secret missing or wrong")
    ),
    security(("insights_export_secret" = []))
)]
async fn insights_deletions(
    State(state): State<AppState>,
    headers: HeaderMap,
    q: Result<Query<ErasuresQuery>, QueryRejection>,
) -> Result<Json<ErasuresResponse>, AppError> {
    // Admission before the query error, no DB access before `admit`.
    admit(&state, &headers)?;
    erasures_page(&state, q).await
}

/// One view as exported, with its level. Its evidence stays inside the engine.
#[derive(Serialize, ToSchema)]
pub struct ViewExportRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub category: String,
    pub statement: String,
    /// `past`, `low`, `mid` or `high`; `null` when the deployment has no
    /// `[tasks.view_extraction]` section.
    pub level: Option<String>,
    pub updated_at: DateTime<Utc>,
}

impl From<LeveledView> for ViewExportRow {
    fn from(v: LeveledView) -> Self {
        Self {
            id: v.id,
            user_id: v.user_id,
            category: v.category,
            statement: v.statement,
            level: v.confidence.map(|c| c.level.as_str().to_string()),
            updated_at: v.updated_at,
        }
    }
}

/// Keyset position. Pass both fields back as `since` + `after_id`.
#[derive(Serialize, ToSchema)]
pub struct ViewChangesCursor {
    pub updated_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct ViewChangesResponse {
    pub views: Vec<ViewExportRow>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<ViewChangesCursor>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ViewChangesQuery {
    /// RFC 3339. Default: Unix epoch (walk everything).
    pub since: Option<DateTime<Utc>>,
    /// Tie-break within `since`. Default: nil UUID. Pass `next.id`.
    pub after_id: Option<Uuid>,
    /// Default 500, clamped to 1..=1000.
    pub limit: Option<i64>,
}

/// Views changed since a keyset cursor, for a downstream service that mirrors
/// how each user regards people and things. A view reappears whenever its
/// statement changes or evidence is added to it. `level` is computed as the
/// page is read. Three changes to it do not move `updated_at`: evidence lost
/// with a deleted message or with an archived relationship, after either of
/// which a mirrored level can lag until the view next changes, and a changed
/// confidence rule (thresholds changed, the task section added or removed),
/// after which a mirror re-reads the stream from the start. A view its owner
/// deletes, or the engine evicts or merges away, is named in
/// `GET /svc/v1/rows/deletions`; a whole user's views go with erasure, see
/// `/svc/v1/views/deletions`. `world` views hold political and religious
/// positions, which is why this stream has a secret of its own. `updated_at`
/// is the writing transaction's start, so re-read with the same overlap the
/// other streams advise.
#[utoipa::path(
    get,
    path = "/svc/v1/views/changes",
    tag = "svc",
    params(ViewChangesQuery),
    responses(
        (status = 200, body = ViewChangesResponse),
        (status = 403, description = "x-views-export-secret missing or wrong")
    ),
    security(("views_export_secret" = []))
)]
async fn views_changes(
    State(state): State<AppState>,
    headers: HeaderMap,
    q: Result<Query<ViewChangesQuery>, QueryRejection>,
) -> Result<Json<ViewChangesResponse>, AppError> {
    // As in `memories_changes`: admission before the query error, no DB access
    // before `admit_views`.
    admit_views(&state, &headers)?;
    let Query(q) = q.map_err(|e| AppError::BadRequest(e.body_text()))?;
    let since = q.since.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    let after_id = q.after_id.unwrap_or(Uuid::nil());
    let limit = clamp_limit(q.limit);

    let rule = state.model_config.view_settings().map(|s| s.rule);
    let views = UserViewRepo { pool: &state.pool }
        .list_changes(since, after_id, limit, rule.as_ref())
        .await?;
    let next = if views.len() as i64 == limit {
        views.last().map(|v| ViewChangesCursor {
            updated_at: v.updated_at,
            id: v.id,
        })
    } else {
        None
    };
    Ok(Json(ViewChangesResponse {
        views: views.into_iter().map(ViewExportRow::from).collect(),
        next,
    }))
}

/// Users whose data the engine erased since a keyset cursor, for the views
/// mirror to drop in turn. The same stream as `/svc/v1/insights/deletions`,
/// readable with the views secret so that mirror needs no second credential.
#[utoipa::path(
    get,
    path = "/svc/v1/views/deletions",
    tag = "svc",
    params(ErasuresQuery),
    responses(
        (status = 200, body = ErasuresResponse),
        (status = 403, description = "x-views-export-secret missing or wrong")
    ),
    security(("views_export_secret" = []))
)]
async fn views_deletions(
    State(state): State<AppState>,
    headers: HeaderMap,
    q: Result<Query<ErasuresQuery>, QueryRejection>,
) -> Result<Json<ErasuresResponse>, AppError> {
    // Admission before the query error, no DB access before `admit_views`.
    admit_views(&state, &headers)?;
    erasures_page(&state, q).await
}

/// One user's bio as exported.
#[derive(Serialize, ToSchema)]
pub struct BioExportRow {
    pub user_id: Uuid,
    /// `null`: the bio was cleared, and a mirror drops its copy.
    pub bio: Option<String>,
    pub changed_at: DateTime<Utc>,
}

impl From<BioChange> for BioExportRow {
    fn from(b: BioChange) -> Self {
        Self {
            user_id: b.user_id,
            bio: b.bio,
            changed_at: b.changed_at,
        }
    }
}

/// Keyset position. Pass both fields back as `since` + `after_user`.
#[derive(Serialize, ToSchema)]
pub struct BioChangesCursor {
    pub changed_at: DateTime<Utc>,
    pub user_id: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct BioChangesResponse {
    pub bios: Vec<BioExportRow>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<BioChangesCursor>,
}

/// Bios written or cleared since a keyset cursor: one short paragraph per user,
/// for a downstream service that has to know what kind of person someone is.
/// A user has one row, which moves to the end whenever their bio is written
/// again or cleared; the cleared ones come with `bio: null`. A bio is cleared
/// the moment its user deletes a shared memory or a view, and written again
/// within minutes when enough is left. It is drawn from the views, so it takes
/// their secret. A user whose data was erased has no row here, see
/// `/svc/v1/views/deletions`. `changed_at` is the writing transaction's start,
/// so re-read with the same overlap the other streams advise.
#[utoipa::path(
    get,
    path = "/svc/v1/bios/changes",
    tag = "svc",
    params(ErasuresQuery),
    responses(
        (status = 200, body = BioChangesResponse),
        (status = 403, description = "x-views-export-secret missing or wrong")
    ),
    security(("views_export_secret" = []))
)]
async fn bios_changes(
    State(state): State<AppState>,
    headers: HeaderMap,
    q: Result<Query<ErasuresQuery>, QueryRejection>,
) -> Result<Json<BioChangesResponse>, AppError> {
    // Admission before the query error, no DB access before `admit_views`.
    admit_views(&state, &headers)?;
    let Query(q) = q.map_err(|e| AppError::BadRequest(e.body_text()))?;
    let since = q.since.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    let after_user = q.after_user.unwrap_or(Uuid::nil());
    let limit = clamp_limit(q.limit);

    let rows = UserBioRepo { pool: &state.pool }
        .list_changes(since, after_user, limit)
        .await?;
    let next = if rows.len() as i64 == limit {
        rows.last().map(|r| BioChangesCursor {
            changed_at: r.changed_at,
            user_id: r.user_id,
        })
    } else {
        None
    };
    Ok(Json(BioChangesResponse {
        bios: rows.into_iter().map(BioExportRow::from).collect(),
        next,
    }))
}

/// What one erase call removed, by table. Every covered table is listed, with 0
/// when it had nothing to do.
#[derive(Serialize, ToSchema)]
pub struct EraseResponse {
    pub user_id: Uuid,
    /// The tombstone's timestamp. A repeat call moves it forward.
    pub erased_at: DateTime<Utc>,
    /// Rows removed, by table.
    pub deleted: BTreeMap<String, i64>,
    /// Rows kept with their content cleared, by table. Counts only rows that
    /// still carried content, so a repeat reports 0.
    pub blanked: BTreeMap<String, i64>,
}

/// Erase everything the engine derived about a user, and list the user on the
/// deletion streams.
///
/// For a deployment to call when the user deletes their account. Derived rows
/// (views, memories, world and story content, her place and outfit, and the
/// relationship scanner's rows) are deleted. Audit and event rows keep their
/// ids and timestamps but lose their payloads and free text; relationship state
/// keeps its numbers and loses its generated summary, and the voice bootstrap
/// frozen on a session (the views, memories and arc it copied) is removed. Chat
/// sessions and messages belong to the caller and are otherwise not touched.
///
/// Idempotent: a repeat finds nothing left to erase, reports 0 everywhere and
/// re-stamps the tombstone.
///
/// The erasure is permanent. From the first call on, the engine derives
/// nothing more about the user: no view, memory or relationship scan is
/// written, and the dreaming backfill skips the chat history the caller kept.
/// A turn the user still sends is answered; its audit rows carry content until
/// a repeat call blanks them.
///
/// Call this BEFORE deleting the user's sessions or persona instances: the
/// scene state and the relationship scanner's tables are keyed by instance
/// alone and are reached only while the instance row exists.
#[utoipa::path(
    post,
    path = "/svc/v1/users/{user_id}/erase",
    tag = "svc",
    params(("user_id" = Uuid, Path, description = "The user to erase")),
    responses(
        (status = 200, body = EraseResponse),
        (status = 403, description = "x-user-erase-secret missing or wrong")
    ),
    security(("user_erase_secret" = []))
)]
async fn erase_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    user_id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<EraseResponse>, AppError> {
    // As in the read routes: admission before the path error, no DB access
    // before `admit_erase`.
    admit_erase(&state, &headers)?;
    let Path(user_id) = user_id.map_err(|e| AppError::BadRequest(e.body_text()))?;

    let report = ErasureRepo { pool: &state.pool }
        .erase_user(user_id)
        .await?;
    let named = |m: BTreeMap<&'static str, i64>| -> BTreeMap<String, i64> {
        m.into_iter().map(|(t, n)| (t.to_string(), n)).collect()
    };
    Ok(Json(EraseResponse {
        user_id,
        erased_at: report.erased_at,
        deleted: named(report.deleted),
        blanked: named(report.blanked),
    }))
}

/// Insights sub-tree: mounted under `INSIGHTS_EXPORT_SECRET`.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(memories_changes))
        .routes(routes!(insights_deletions))
}

/// Views sub-tree: mounted under `VIEWS_EXPORT_SECRET`.
pub fn views_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(views_changes))
        .routes(routes!(bios_changes))
        .routes(routes!(views_deletions))
}

/// One tombstone of `GET /svc/v1/rows/deletions`.
#[derive(Serialize, ToSchema)]
pub struct RowDeletionExportRow {
    /// `memory` (an extracted memory: a row `memories/changes` exported, or a
    /// private one it never did) or `view` (a row `views/changes` exported).
    /// Skip a kind you do not know, and an id you never held.
    pub kind: String,
    /// The id the deleted row had in its changes stream.
    pub id: Uuid,
    pub deleted_at: DateTime<Utc>,
}

/// Keyset position. Pass both fields back as `since` + `after_id`.
#[derive(Serialize, ToSchema)]
pub struct RowDeletionCursor {
    pub deleted_at: DateTime<Utc>,
    pub id: Uuid,
}

#[derive(Serialize, ToSchema)]
pub struct RowDeletionsResponse {
    pub deletions: Vec<RowDeletionExportRow>,
    /// Present iff the page is full; `null` means the walk is complete.
    pub next: Option<RowDeletionCursor>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RowDeletionsQuery {
    /// RFC 3339. Default: Unix epoch (walk everything).
    pub since: Option<DateTime<Utc>>,
    /// Tie-break within `since`. Default: nil UUID. Pass `next.id`.
    pub after_id: Option<Uuid>,
    /// Default 500, clamped to 1..=1000.
    pub limit: Option<i64>,
}

/// Single rows their owner deleted: an extracted memory or a view (which the
/// engine also evicts and merges away), ids only. A deleted id never reappears
/// in a changes stream; the same statement extracted again later is a new row.
/// User erasure is not reported here: see `/svc/v1/insights/deletions` (or
/// `/svc/v1/views/deletions`).
/// `deleted_at` is the deleting transaction's start, so re-read with the same
/// overlap the other streams advise. Opened by any read secret.
#[utoipa::path(
    get,
    path = "/svc/v1/rows/deletions",
    tag = "svc",
    params(RowDeletionsQuery),
    responses(
        (status = 200, body = RowDeletionsResponse),
        (status = 403, description = "no read secret matched its header")
    ),
    security(
        ("insights_export_secret" = []),
        ("views_export_secret" = [])
    )
)]
async fn rows_deletions(
    State(state): State<AppState>,
    headers: HeaderMap,
    q: Result<Query<RowDeletionsQuery>, QueryRejection>,
) -> Result<Json<RowDeletionsResponse>, AppError> {
    admit_any_read(&state, &headers)?;
    let Query(q) = q.map_err(|e| AppError::BadRequest(e.body_text()))?;
    let since = q.since.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    let after_id = q.after_id.unwrap_or(Uuid::nil());
    let limit = clamp_limit(q.limit);

    let rows = RowDeletionRepo { pool: &state.pool }
        .list_changes(since, after_id, limit)
        .await?;
    let next = if rows.len() as i64 == limit {
        rows.last().map(|r| RowDeletionCursor {
            deleted_at: r.deleted_at,
            id: r.id,
        })
    } else {
        None
    };
    Ok(Json(RowDeletionsResponse {
        deletions: rows
            .into_iter()
            .map(|r| RowDeletionExportRow {
                kind: r.kind,
                id: r.id,
                deleted_at: r.deleted_at,
            })
            .collect(),
        next,
    }))
}

/// Row-deletion stream: mounted when any read secret is set.
pub fn rows_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(rows_deletions))
}

/// User-erase sub-tree: mounted under `USER_ERASE_SECRET`.
pub fn erase_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(erase_user))
}

#[cfg(test)]
mod tests {
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use axum::Router;
    use chrono::{TimeZone, Utc};
    use tower::ServiceExt;
    use uuid::Uuid;

    use super::{clamp_limit, ERASE_SECRET_HEADER, EXPORT_SECRET_HEADER, VIEWS_SECRET_HEADER};
    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::build_router;
    use crate::state::AppState;
    use crate::view_context::tests::{seed_view, views_state};
    use eros_engine_core::views::Level;

    const SECRET: &str = "0123456789abcdef0123456789abcdef";
    const ERASE_SECRET: &str = "abcdef0123456789abcdef0123456789";
    const VIEWS_SECRET: &str = "9876543210fedcba9876543210fedcba";

    fn app_with_secret(pool: sqlx::PgPool, secret: Option<&str>) -> Router {
        app_with_secrets(pool, secret, None)
    }

    /// The two sub-trees are configured independently.
    fn app_with_secrets(pool: sqlx::PgPool, insights: Option<&str>, erase: Option<&str>) -> Router {
        let mut state = test_state(pool);
        state.config.insights_export.secret = insights.map(String::from);
        state.config.user_erase.secret = erase.map(String::from);
        build_router(state)
    }

    async fn get(app: Router, uri: &str, secret: Option<&str>) -> (StatusCode, serde_json::Value) {
        get_with(app, uri, EXPORT_SECRET_HEADER, secret).await
    }

    async fn get_with(
        app: Router,
        uri: &str,
        header: &str,
        secret: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        send_with(app, Request::get(uri), header, secret).await
    }

    async fn post_with(
        app: Router,
        uri: &str,
        header: &str,
        secret: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        send_with(app, Request::post(uri), header, secret).await
    }

    async fn send_with(
        app: Router,
        mut req: axum::http::request::Builder,
        header: &str,
        secret: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        if let Some(s) = secret {
            req = req.header(header, s);
        }
        let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1 << 20).await.unwrap();
        let body = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
        };
        (status, body)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn unmounted_when_secret_unset_behaves_like_any_unknown_path(pool: sqlx::PgPool) {
        let (svc, _) = get(
            app_with_secret(pool.clone(), None),
            "/svc/v1/memories/changes",
            Some(SECRET),
        )
        .await;
        let (unknown, _) = get(
            app_with_secret(pool, None),
            "/svc-does-not-exist/zzz",
            Some(SECRET),
        )
        .await;
        assert_eq!(
            svc, unknown,
            "/svc must be indistinguishable from an unknown path"
        );
        assert_ne!(svc, StatusCode::FORBIDDEN);
        assert_ne!(svc, StatusCode::OK);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn missing_or_wrong_secret_is_forbidden(pool: sqlx::PgPool) {
        let (status, body) = get(
            app_with_secret(pool.clone(), Some(SECRET)),
            "/svc/v1/memories/changes",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "forbidden");

        let (status, wrong_body) = get(
            app_with_secret(pool.clone(), Some(SECRET)),
            "/svc/v1/memories/changes",
            Some("wrong"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(wrong_body["error"], "forbidden");

        // Same length as the configured secret, last byte changed.
        let mut same_len = SECRET.as_bytes().to_vec();
        *same_len.last_mut().unwrap() ^= 0x01;
        let same_len = String::from_utf8(same_len).unwrap();
        assert_eq!(same_len.len(), SECRET.len());
        let (status, same_len_body) = get(
            app_with_secret(pool, Some(SECRET)),
            "/svc/v1/memories/changes",
            Some(&same_len),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            same_len_body, body,
            "wrong secret body equals missing-header body"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn admission_outranks_query_errors(pool: sqlx::PgPool) {
        for secret in [None, Some("wrong")] {
            let (status, body) = get(
                app_with_secret(pool.clone(), Some(SECRET)),
                "/svc/v1/memories/changes?limit=abc",
                secret,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "secret={secret:?}");
            assert_eq!(body["error"], "forbidden");
        }

        let (status, body) = get(
            app_with_secret(pool, Some(SECRET)),
            "/svc/v1/memories/changes?limit=abc",
            Some(SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "bad_request");
    }

    #[test]
    fn clamp_limit_defaults_and_bounds() {
        assert_eq!(clamp_limit(None), 500);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(-5)), 1);
        assert_eq!(clamp_limit(Some(5000)), 1000);
        assert_eq!(clamp_limit(Some(7)), 7);
    }

    async fn seed_memory(
        pool: &sqlx::PgPool,
        user: Uuid,
        instance: Option<Uuid>,
        category: Option<&str>,
        at: chrono::DateTime<Utc>,
    ) -> Uuid {
        let session = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user)
        .bind(instance)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO engine.companion_memories \
               (session_id, user_id, instance_id, content, embedding, category, metadata, created_at) \
             VALUES ($1, $2, $3, '用户喜欢爵士乐', array_fill(0::real, ARRAY[512])::vector, \
                     $4, $5, $6) \
             RETURNING id",
        )
        .bind(session)
        .bind(user)
        .bind(instance)
        .bind(category)
        .bind(category.map(|_| serde_json::json!({"confidence": "high"})))
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn memories_export_only_extracted_profile_rows(pool: sqlx::PgPool) {
        use crate::routes::companion::testutil::seed_persona_instance;

        let t = Utc.with_ymd_and_hms(2026, 10, 13, 12, 0, 0).unwrap();
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let extracted = seed_memory(&pool, user, None, Some("preference"), t).await;
        seed_memory(&pool, user, None, None, t).await; // a raw turn
        seed_memory(&pool, user, Some(instance), Some("preference"), t).await; // relationship

        let (status, body) = get(
            app_with_secret(pool, Some(SECRET)),
            "/svc/v1/memories/changes",
            Some(SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({
                "memories": [{
                    "id": extracted,
                    "user_id": user,
                    "content": "用户喜欢爵士乐",
                    "category": "preference",
                    "metadata": {"confidence": "high"},
                    "created_at": "2026-10-13T12:00:00Z",
                }],
                "next": null,
            })
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn memories_full_page_carries_next_and_short_page_does_not(pool: sqlx::PgPool) {
        let t = Utc.with_ymd_and_hms(2026, 10, 13, 12, 0, 0).unwrap();
        let user = Uuid::new_v4();
        let mut ids = [
            seed_memory(&pool, user, None, Some("fact"), t).await,
            seed_memory(&pool, user, None, Some("fact"), t).await,
            seed_memory(&pool, user, None, Some("fact"), t).await,
        ];
        ids.sort();

        let (status, p1) = get(
            app_with_secret(pool.clone(), Some(SECRET)),
            "/svc/v1/memories/changes?limit=2",
            Some(SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(p1["memories"].as_array().unwrap().len(), 2);
        assert!(p1["next"].is_object(), "full page must carry next");

        let next_ts = p1["next"]["created_at"].as_str().unwrap();
        let next_id = p1["next"]["id"].as_str().unwrap();
        let (status, p2) = get(
            app_with_secret(pool, Some(SECRET)),
            &format!("/svc/v1/memories/changes?limit=2&since={next_ts}&after_id={next_id}"),
            Some(SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(p2["memories"].as_array().unwrap().len(), 1);
        assert!(p2["next"].is_null(), "short page must not carry next");

        let walked: Vec<String> = p1["memories"]
            .as_array()
            .unwrap()
            .iter()
            .chain(p2["memories"].as_array().unwrap())
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect();
        let expected: Vec<String> = ids.iter().map(|u| u.to_string()).collect();
        assert_eq!(walked, expected);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn memories_export_admits_like_the_insights_export(pool: sqlx::PgPool) {
        for secret in [None, Some("wrong")] {
            let (status, body) = get(
                app_with_secret(pool.clone(), Some(SECRET)),
                "/svc/v1/memories/changes?limit=abc",
                secret,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "secret={secret:?}");
            assert_eq!(body["error"], "forbidden");
        }
        let (status, body) = get(
            app_with_secret(pool.clone(), Some(SECRET)),
            "/svc/v1/memories/changes?limit=abc",
            Some(SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "bad_request");

        let (unmounted, _) = get(
            app_with_secret(pool.clone(), None),
            "/svc/v1/memories/changes",
            Some(SECRET),
        )
        .await;
        let (unknown, _) = get(
            app_with_secret(pool, None),
            "/svc-does-not-exist/zzz",
            Some(SECRET),
        )
        .await;
        assert_eq!(unmounted, unknown);
    }

    #[test]
    fn openapi_lists_the_memories_export_route() {
        let api = crate::routes::openapi_for_tests();
        assert!(api["paths"]["/svc/v1/memories/changes"]["get"].is_object());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn erase_secret_mounts_nothing_in_the_other_sub_trees(pool: sqlx::PgPool) {
        let app = || app_with_secrets(pool.clone(), None, Some(ERASE_SECRET));
        let (unknown, _) = get_with(
            app(),
            "/svc-does-not-exist/zzz",
            ERASE_SECRET_HEADER,
            Some(ERASE_SECRET),
        )
        .await;
        for uri in ["/svc/v1/memories/changes", "/svc/v1/insights/deletions"] {
            let (status, _) = get_with(app(), uri, ERASE_SECRET_HEADER, Some(ERASE_SECRET)).await;
            assert_eq!(status, unknown, "{uri}");
        }
    }

    async fn seed_erasure(pool: &sqlx::PgPool, at: chrono::DateTime<Utc>) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO engine.user_erasures (user_id, erased_at) VALUES ($1, $2)")
            .bind(id)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
        id
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insights_deletions_pages_user_erasures(pool: sqlx::PgPool) {
        let t0 = Utc.with_ymd_and_hms(2026, 10, 13, 12, 0, 0).unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 10, 14, 12, 0, 0).unwrap();
        let first = seed_erasure(&pool, t0).await;
        let second = seed_erasure(&pool, t1).await;

        let app = || app_with_secret(pool.clone(), Some(SECRET));
        let uri = "/svc/v1/insights/deletions";
        let (status, body) = get(app(), uri, Some(SECRET)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            serde_json::json!({
                "erasures": [
                    {"user_id": first, "erased_at": "2026-10-13T12:00:00Z"},
                    {"user_id": second, "erased_at": "2026-10-14T12:00:00Z"},
                ],
                "next": null,
            })
        );

        let (_, p1) = get(app(), &format!("{uri}?limit=1"), Some(SECRET)).await;
        assert_eq!(p1["erasures"].as_array().unwrap().len(), 1);
        assert_eq!(
            p1["next"],
            serde_json::json!({"erased_at": "2026-10-13T12:00:00Z", "user_id": first})
        );
        let next_ts = p1["next"]["erased_at"].as_str().unwrap();
        let next_user = p1["next"]["user_id"].as_str().unwrap();
        let (_, p2) = get(
            app(),
            &format!("{uri}?limit=1&since={next_ts}&after_user={next_user}"),
            Some(SECRET),
        )
        .await;
        assert_eq!(
            p2["erasures"],
            serde_json::json!([{"user_id": second, "erased_at": "2026-10-14T12:00:00Z"}])
        );
        // limit == remaining rows: a full page still carries next.
        assert!(p2["next"].is_object());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn insights_deletions_admits_before_query_errors(pool: sqlx::PgPool) {
        let app = || app_with_secret(pool.clone(), Some(SECRET));
        let uri = "/svc/v1/insights/deletions?limit=abc";
        for sent in [None, Some("wrong")] {
            let (status, body) = get(app(), uri, sent).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "sent={sent:?}");
            assert_eq!(body["error"], "forbidden");
        }
        let (status, body) = get(app(), uri, Some(SECRET)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "bad_request");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_insights_secret_opens_what_it_opened(pool: sqlx::PgPool) {
        let app = || app_with_secret(pool.clone(), Some(SECRET));
        for uri in [
            "/svc/v1/memories/changes",
            "/svc/v1/insights/deletions",
            "/svc/v1/rows/deletions",
        ] {
            let (status, body) = get(app(), uri, Some(SECRET)).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        }
        let (status, _) = get_with(
            app(),
            "/svc/v1/rows/deletions",
            "x-facts-export-secret",
            Some(SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rows_deletions_admits_before_query_errors(pool: sqlx::PgPool) {
        let app = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), Some(SECRET));
        let uri = "/svc/v1/rows/deletions?limit=x";
        let (status, body) = get(app(), uri, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "forbidden");
        for (header, secret) in [
            (EXPORT_SECRET_HEADER, SECRET),
            (VIEWS_SECRET_HEADER, VIEWS_SECRET),
        ] {
            let (status, body) = get_with(app(), uri, header, Some(secret)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{header}");
            assert_eq!(body["error"], "bad_request");
        }
    }

    async fn tombstone_count(pool: &sqlx::PgPool, user: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM engine.user_erasures WHERE user_id = $1")
            .bind(user)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn erase_requires_its_own_secret_and_is_absent_without_it(pool: sqlx::PgPool) {
        let user = Uuid::new_v4();
        let uri = format!("/svc/v1/users/{user}/erase");

        // Unmounted without USER_ERASE_SECRET, whatever the other secrets are.
        let app = || app_with_secrets(pool.clone(), Some(SECRET), None);
        let (unknown, _) = post_with(
            app(),
            "/svc-does-not-exist/zzz",
            ERASE_SECRET_HEADER,
            Some(ERASE_SECRET),
        )
        .await;
        for (header, secret) in [
            (ERASE_SECRET_HEADER, ERASE_SECRET),
            (ERASE_SECRET_HEADER, SECRET),
            (EXPORT_SECRET_HEADER, SECRET),
        ] {
            let (status, _) = post_with(app(), &uri, header, Some(secret)).await;
            assert_eq!(status, unknown, "{header} must look like an unknown path");
        }

        // Mounted: only its own secret, only under its own header.
        let app = || app_with_secrets(pool.clone(), Some(SECRET), Some(ERASE_SECRET));
        for (header, sent) in [
            (ERASE_SECRET_HEADER, None),
            (ERASE_SECRET_HEADER, Some("wrong")),
            (ERASE_SECRET_HEADER, Some(SECRET)),
            (EXPORT_SECRET_HEADER, Some(ERASE_SECRET)),
        ] {
            let (status, body) = post_with(app(), &uri, header, sent).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{header} sent={sent:?}");
            assert_eq!(body["error"], "forbidden");
        }
        assert_eq!(
            tombstone_count(&pool, user).await,
            0,
            "a refused call erases nothing"
        );
        // The erase secret opens nothing in the other sub-trees.
        let (status, _) = get_with(
            app(),
            "/svc/v1/memories/changes",
            EXPORT_SECRET_HEADER,
            Some(ERASE_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Right secret: the user's rows go and the report says how many.
        let at = Utc.with_ymd_and_hms(2026, 10, 13, 12, 0, 0).unwrap();
        seed_memory(&pool, user, None, Some("fact"), at).await;
        seed_view(&pool, user, "love", "甲", Level::Past, at).await;
        let (status, body) = post_with(app(), &uri, ERASE_SECRET_HEADER, Some(ERASE_SECRET)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["user_id"], user.to_string());
        assert_eq!(body["deleted"]["companion_memories"], 1);
        assert_eq!(body["deleted"]["user_views"], 1);
        let erased_at = body["erased_at"].as_str().unwrap().to_string();
        let left: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM engine.companion_memories WHERE user_id = $1) \
                  + (SELECT count(*) FROM engine.user_views WHERE user_id = $1)",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(left, 0);
        assert_eq!(tombstone_count(&pool, user).await, 1);

        // A repeat is a 200 with nothing left to count, and moves the tombstone.
        let (status, again) = post_with(app(), &uri, ERASE_SECRET_HEADER, Some(ERASE_SECRET)).await;
        assert_eq!(status, StatusCode::OK);
        for map in ["deleted", "blanked"] {
            assert!(
                again[map]
                    .as_object()
                    .unwrap()
                    .values()
                    .all(|n| n.as_i64() == Some(0)),
                "{map}: {again}"
            );
        }
        assert_eq!(again["deleted"].as_object().unwrap().len(), 20);
        assert_eq!(again["blanked"].as_object().unwrap().len(), 8);
        let parse = |v: &str| chrono::DateTime::parse_from_rfc3339(v).unwrap();
        assert!(
            parse(again["erased_at"].as_str().unwrap()) > parse(&erased_at),
            "a repeat moves the tombstone forward"
        );
        assert_eq!(tombstone_count(&pool, user).await, 1);

        // A user the engine never saw is still a 200 with a tombstone.
        let stranger = Uuid::new_v4();
        let (status, body) = post_with(
            app(),
            &format!("/svc/v1/users/{stranger}/erase"),
            ERASE_SECRET_HEADER,
            Some(ERASE_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["user_id"], stranger.to_string());
        assert!(body["deleted"]
            .as_object()
            .unwrap()
            .values()
            .all(|n| n.as_i64() == Some(0)));
        assert_eq!(tombstone_count(&pool, stranger).await, 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn erase_with_a_malformed_user_id_is_refused_before_it_is_rejected(pool: sqlx::PgPool) {
        let app = || app_with_secrets(pool.clone(), None, Some(ERASE_SECRET));
        let uri = "/svc/v1/users/not-a-uuid/erase";
        let (status, body) = post_with(app(), uri, ERASE_SECRET_HEADER, Some("wrong")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "forbidden");
        let (status, body) = post_with(app(), uri, ERASE_SECRET_HEADER, Some(ERASE_SECRET)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "bad_request");
        let tombstones: i64 = sqlx::query_scalar("SELECT count(*) FROM engine.user_erasures")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tombstones, 0);
    }

    #[test]
    fn openapi_lists_new_svc_paths_and_schemes() {
        let api = crate::routes::openapi_for_tests();
        for (path, scheme) in [
            ("/svc/v1/insights/deletions", "insights_export_secret"),
            ("/svc/v1/rows/deletions", "insights_export_secret"),
            ("/svc/v1/views/changes", "views_export_secret"),
            ("/svc/v1/views/deletions", "views_export_secret"),
            ("/svc/v1/bios/changes", "views_export_secret"),
        ] {
            let op = &api["paths"][path]["get"];
            assert!(op.is_object(), "{path}");
            assert!(op["security"][0][scheme].is_array(), "{path} uses {scheme}");
        }
        let rows = &api["paths"]["/svc/v1/rows/deletions"]["get"]["security"];
        assert_eq!(
            rows,
            &serde_json::json!([
                {"insights_export_secret": []},
                {"views_export_secret": []},
            ])
        );
        let op = &api["paths"]["/svc/v1/users/{user_id}/erase"]["post"];
        assert!(op.is_object(), "the erase path is documented");
        assert!(op["security"][0]["user_erase_secret"].is_array());
        // The schemes live on the full document (`ApiDoc` + routes), as
        // `print-openapi` builds it.
        let (_router, full) =
            utoipa_axum::router::OpenApiRouter::<crate::state::AppState>::with_openapi(
                <crate::openapi::ApiDoc as utoipa::OpenApi>::openapi(),
            )
            .merge(crate::routes::router_for_openapi())
            .split_for_parts();
        let full = serde_json::to_value(full).unwrap();
        let schemes = &full["components"]["securitySchemes"];
        assert_eq!(
            schemes["views_export_secret"]["name"],
            "x-views-export-secret"
        );
        assert_eq!(schemes["views_export_secret"]["in"], "header");
        assert_eq!(schemes["user_erase_secret"]["name"], "x-user-erase-secret");
        assert_eq!(schemes["user_erase_secret"]["in"], "header");
    }

    // ── /svc/v1/rows/deletions (spec 2026-11-10-row-deletion §4.2) ──

    async fn tombstone(pool: &sqlx::PgPool, kind: &str, at: chrono::DateTime<Utc>) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO engine.row_deletions (kind, id, deleted_at) VALUES ($1, $2, $3)")
            .bind(kind)
            .bind(id)
            .bind(at)
            .execute(pool)
            .await
            .unwrap();
        id
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rows_deletions_pages_by_deleted_at_then_id(pool: sqlx::PgPool) {
        let t = Utc.with_ymd_and_hms(2026, 11, 10, 8, 0, 0).unwrap();
        let mut early = [
            tombstone(&pool, "view", t).await,
            tombstone(&pool, "memory", t).await,
        ];
        early.sort();
        let late = tombstone(&pool, "view", t + chrono::Duration::hours(1)).await;
        let app = || app_with_secret(pool.clone(), Some(SECRET));

        let (status, body) = get(app(), "/svc/v1/rows/deletions?limit=2", Some(SECRET)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let ids: Vec<&str> = body["deletions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec![early[0].to_string(), early[1].to_string()]);
        assert!(body["deletions"][0]["kind"].is_string());
        assert!(body["deletions"][0]["deleted_at"].is_string());
        let next = &body["next"];
        assert_eq!(next["id"], early[1].to_string());

        let uri = format!(
            "/svc/v1/rows/deletions?limit=2&since={}&after_id={}",
            next["deleted_at"]
                .as_str()
                .unwrap()
                .replace(':', "%3A")
                .replace('+', "%2B"),
            next["id"].as_str().unwrap()
        );
        let (status, body) = get(app(), &uri, Some(SECRET)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["deletions"][0]["id"], late.to_string());
        assert_eq!(body["deletions"].as_array().unwrap().len(), 1);
        assert!(body["next"].is_null());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rows_deletions_is_unmounted_without_either_read_secret(pool: sqlx::PgPool) {
        let (status, _) = get_with(
            app_with_secrets(pool.clone(), None, Some(SECRET)),
            "/svc/v1/rows/deletions",
            EXPORT_SECRET_HEADER,
            Some(SECRET),
        )
        .await;
        let (unknown, _) = get(
            app_with_secrets(pool, None, Some(SECRET)),
            "/svc-does-not-exist/zzz",
            Some(SECRET),
        )
        .await;
        assert_eq!(status, unknown);
    }

    // ── /svc/v1/views/* ──

    /// The router over `state` with the two read secrets set as given.
    fn app_with_views(mut state: AppState, views: Option<&str>, insights: Option<&str>) -> Router {
        state.config.views_export.secret = views.map(String::from);
        state.config.insights_export.secret = insights.map(String::from);
        build_router(state)
    }

    const VIEWS_ROUTES: [&str; 3] = [
        "/svc/v1/views/changes",
        "/svc/v1/views/deletions",
        "/svc/v1/bios/changes",
    ];

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_views_subtree_is_unmounted_without_its_secret(pool: sqlx::PgPool) {
        let app = || app_with_views(views_state(pool.clone()), None, Some(SECRET));
        let (unknown, _) =
            get_with(app(), "/svc-does-not-exist/zzz", VIEWS_SECRET_HEADER, None).await;
        for uri in VIEWS_ROUTES {
            for sent in [None, Some(SECRET)] {
                let (status, _) = get_with(app(), uri, VIEWS_SECRET_HEADER, sent).await;
                assert_eq!(status, unknown, "{uri} {sent:?}");
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_views_secret_opens_its_routes_and_no_other(pool: sqlx::PgPool) {
        let app = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), Some(SECRET));
        for uri in VIEWS_ROUTES {
            for (sent, expected) in [
                (Some(VIEWS_SECRET), StatusCode::OK),
                (None, StatusCode::FORBIDDEN),
                (Some(SECRET), StatusCode::FORBIDDEN),
            ] {
                let (status, _) = get_with(app(), uri, VIEWS_SECRET_HEADER, sent).await;
                assert_eq!(status, expected, "{uri} {sent:?}");
            }
        }
        let (other, header) = ("/svc/v1/memories/changes", EXPORT_SECRET_HEADER);
        let (status, _) = get_with(app(), other, header, Some(VIEWS_SECRET)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let views_only = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), None);
        let (unknown, _) = get_with(
            views_only(),
            "/svc-does-not-exist/zzz",
            VIEWS_SECRET_HEADER,
            None,
        )
        .await;
        let (status, _) = get_with(views_only(), other, header, Some(VIEWS_SECRET)).await;
        assert_eq!(status, unknown);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_master_key_opens_the_views_subtree(pool: sqlx::PgPool) {
        let master = "m".repeat(32);
        for admin in [true, false] {
            let app = || {
                let mut state = views_state(pool.clone());
                if admin {
                    state.config.masters.admin_secret = Some(master.clone());
                } else {
                    state.config.masters.super_secret = Some(master.clone());
                }
                app_with_views(state, None, None)
            };
            for uri in VIEWS_ROUTES {
                let (status, _) = get_with(app(), uri, VIEWS_SECRET_HEADER, Some(&master)).await;
                assert_eq!(status, StatusCode::OK, "{uri} admin={admin}");
            }
        }
    }

    /// Three views updated at one instant, a Mid `love`, a Past `taste` and a
    /// Low `world` one: the user and the views' ids.
    async fn seed_three_views(pool: &sqlx::PgPool) -> (Uuid, [Uuid; 3]) {
        let user = Uuid::new_v4();
        let at = Utc.with_ymd_and_hms(2026, 12, 10, 8, 0, 0).unwrap();
        let mid = seed_view(pool, user, "love", "甲", Level::Mid, at).await;
        let past = seed_view(pool, user, "taste", "乙", Level::Past, at).await;
        let low = seed_view(pool, user, "world", "丙", Level::Low, at).await;
        (user, [mid, past, low])
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_changes_pages_with_levels(pool: sqlx::PgPool) {
        let (user, [mid, past, low]) = seed_three_views(&pool).await;
        let app = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), None);

        let (status, body) = get_with(
            app(),
            "/svc/v1/views/changes?limit=2",
            VIEWS_SECRET_HEADER,
            Some(VIEWS_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let at = "2026-12-10T08:00:00Z";
        let mut expected = [
            (mid, "love", "甲", "mid"),
            (past, "taste", "乙", "past"),
            (low, "world", "丙", "low"),
        ];
        expected.sort();
        let expected = expected.map(|(id, category, statement, level)| {
            serde_json::json!({"id": id, "user_id": user, "category": category,
                "statement": statement, "level": level, "updated_at": at})
        });
        assert_eq!(body["views"], serde_json::json!(expected[..2]));
        let last = &expected[1]["id"];
        assert_eq!(
            body["next"],
            serde_json::json!({"updated_at": at, "id": last})
        );

        let last = last.as_str().unwrap();
        let (status, body) = get_with(
            app(),
            &format!("/svc/v1/views/changes?limit=2&since={at}&after_id={last}"),
            VIEWS_SECRET_HEADER,
            Some(VIEWS_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["views"], serde_json::json!(expected[2..]));
        assert!(body["next"].is_null());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn bios_changes_pages_the_written_and_the_cleared(pool: sqlx::PgPool) {
        let users = [1, 2, 3].map(Uuid::from_u128);
        for (user, bio, at) in [
            (users[0], None, Some("2026-12-10T08:00:00Z")),
            (users[1], Some("爱安静。"), Some("2026-12-10T08:00:00Z")),
            (users[2], None, None),
        ] {
            sqlx::query(
                "INSERT INTO engine.user_metadata (user_id, bio, bio_changed_at) \
                 VALUES ($1, $2, $3::timestamptz)",
            )
            .bind(user)
            .bind(bio)
            .bind(at.map(|at| at.parse::<chrono::DateTime<Utc>>().unwrap()))
            .execute(&pool)
            .await
            .unwrap();
        }
        let page = |query: String| {
            let app = app_with_views(test_state(pool.clone()), Some(VIEWS_SECRET), None);
            async move {
                let uri = format!("/svc/v1/bios/changes?limit=1{query}");
                let (status, body) =
                    get_with(app, &uri, VIEWS_SECRET_HEADER, Some(VIEWS_SECRET)).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                body
            }
        };
        let at = "2026-12-10T08:00:00Z";
        for (query, user, bio) in [
            (String::new(), users[0], None),
            (
                format!("&since={at}&after_user={}", users[0]),
                users[1],
                Some("爱安静。"),
            ),
        ] {
            assert_eq!(
                page(query).await,
                serde_json::json!({
                    "bios": [{"user_id": user, "bio": bio, "changed_at": at}],
                    "next": {"changed_at": at, "user_id": user},
                })
            );
        }
        assert_eq!(
            page(format!("&since={at}&after_user={}", users[1])).await,
            serde_json::json!({"bios": [], "next": null})
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_changes_has_null_levels_without_the_section(pool: sqlx::PgPool) {
        seed_three_views(&pool).await;
        let app = app_with_views(test_state(pool), Some(VIEWS_SECRET), None);
        let (status, body) = get_with(
            app,
            "/svc/v1/views/changes",
            VIEWS_SECRET_HEADER,
            Some(VIEWS_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let views = body["views"].as_array().unwrap();
        assert_eq!(views.len(), 3);
        for view in views {
            assert_eq!(view.get("level"), Some(&serde_json::Value::Null), "{view}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_routes_admit_before_query_errors(pool: sqlx::PgPool) {
        let app = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), None);
        for uri in VIEWS_ROUTES {
            let uri = format!("{uri}?limit=x");
            let (status, _) = get_with(app(), &uri, VIEWS_SECRET_HEADER, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
            let (status, _) = get_with(app(), &uri, VIEWS_SECRET_HEADER, Some(VIEWS_SECRET)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn views_deletions_pages_user_erasures(pool: sqlx::PgPool) {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 12, 14, 12, 0, 0).unwrap();
        let second = seed_erasure(&pool, t1).await;
        let first = seed_erasure(&pool, t0).await;
        let app = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), None);

        let (status, body) = get_with(
            app(),
            "/svc/v1/views/deletions",
            VIEWS_SECRET_HEADER,
            Some(VIEWS_SECRET),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            serde_json::json!({
                "erasures": [
                    {"user_id": first, "erased_at": "2026-12-13T12:00:00Z"},
                    {"user_id": second, "erased_at": "2026-12-14T12:00:00Z"},
                ],
                "next": null,
            })
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rows_deletions_opens_to_the_views_secret(pool: sqlx::PgPool) {
        let id = tombstone(
            &pool,
            "view",
            Utc.with_ymd_and_hms(2026, 12, 10, 8, 0, 0).unwrap(),
        )
        .await;
        let uri = "/svc/v1/rows/deletions";
        let views_only = || app_with_views(views_state(pool.clone()), Some(VIEWS_SECRET), None);

        let (status, body) =
            get_with(views_only(), uri, VIEWS_SECRET_HEADER, Some(VIEWS_SECRET)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body["deletions"],
            serde_json::json!([
                {"kind": "view", "id": id, "deleted_at": "2026-12-10T08:00:00Z"}
            ])
        );
        let (status, _) =
            get_with(views_only(), uri, EXPORT_SECRET_HEADER, Some(VIEWS_SECRET)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let erase_only = || app_with_secrets(pool.clone(), None, Some(ERASE_SECRET));
        let (status, _) =
            get_with(erase_only(), uri, VIEWS_SECRET_HEADER, Some(ERASE_SECRET)).await;
        let (unknown, _) = get_with(
            erase_only(),
            "/svc-does-not-exist/zzz",
            VIEWS_SECRET_HEADER,
            None,
        )
        .await;
        assert_eq!(status, unknown);
    }
}
