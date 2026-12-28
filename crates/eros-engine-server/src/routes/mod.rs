// SPDX-License-Identifier: AGPL-3.0-only
//! Top-level route composition.
//!
//! The HTTP surface is split into three independently-authed sub-trees:
//!   * Public:        `/healthz` — no auth
//!   * Bearer JWT:    `/comp/*`, `/bff/v1/*`, `/world/*`, `/persona/*` — Supabase JWT (see auth::middleware)
//!   * Service secrets: `/svc/v1/*` — four sub-trees, each behind its own secret header
//!     (`x-insights-export-secret`, `x-views-export-secret`, `x-user-erase-secret`,
//!     `x-genome-write-secret`); a sub-tree is mounted only when its secret is configured
//!   * Caller secret: when `CALLER_SECRET` is set, the Bearer-JWT tree also needs
//!     `x-caller-secret`, checked before the JWT
//!
//! The auth layer is applied to the `/comp` + `/bff` merge, NOT the
//! top-level merge, so the public `/healthz` route stays unauthenticated
//! after the outer merge.

use axum::middleware::from_fn_with_state;
use utoipa_axum::router::OpenApiRouter;

use crate::auth::middleware::{require_auth, require_caller_secret};
use crate::state::{AppState, Gate};

pub mod activities;
pub mod bff;
pub mod byoc;
pub mod companion;
pub mod companion_async;
pub mod companion_stream;
pub mod dto;
pub mod genomes;
pub mod group;
pub mod health;
pub mod image_edit;
pub mod life_choices;
pub mod message_search;
pub(crate) mod paging;
pub mod persona;
pub mod persona_items;
pub mod reaction;
pub mod relations;
pub mod session_effects;
pub mod session_events;
pub mod session_open;
pub mod speech;
pub mod svc;
pub mod user_rows;
pub mod video_compose;
pub mod voice;
pub mod world_reads;
pub mod world_roster;
pub mod world_town;

/// Compose the full app router with auth layers attached.
///
/// The `#[utoipa::path]` annotations on companion handlers
/// already include the full route prefix, so we MERGE rather than NEST:
/// nesting would double the prefix to `/comp/comp/...`. Each auth layer
/// attaches only to its merged sub-router, so the public `/healthz`
/// route stays unauthenticated even after the outer merge.
pub fn router(state: AppState) -> OpenApiRouter<AppState> {
    let comp = OpenApiRouter::new()
        .merge(companion::router())
        .merge(companion_async::router())
        .merge(companion_stream::router())
        .merge(voice::router())
        .merge(speech::router())
        .merge(bff::router())
        .merge(byoc::router())
        .merge(world_reads::router())
        .merge(world_roster::router())
        .merge(world_town::router())
        .merge(persona::router())
        .merge(persona_items::router())
        .merge(relations::router())
        .merge(image_edit::router())
        .merge(video_compose::router())
        .merge(session_effects::router())
        .merge(session_open::router())
        .merge(session_events::router())
        .merge(life_choices::router())
        .merge(activities::router())
        .merge(reaction::router())
        .merge(group::router())
        .merge(user_rows::router())
        .merge(message_search::router())
        .layer(from_fn_with_state(state.clone(), require_auth))
        .layer(from_fn_with_state(state.clone(), require_caller_secret));

    let mut app = OpenApiRouter::new().merge(health::router()).merge(comp);
    // Service sub-trees: secret-admitted, each mounted only when the
    // deployment set a key for it: its own secret (INSIGHTS_EXPORT_SECRET,
    // VIEWS_EXPORT_SECRET, USER_ERASE_SECRET, GENOME_WRITE_SECRET) or a master
    // key that covers it. Separate secrets keep a consumer of one stream from
    // reaching another's routes. An unconfigured sub-tree answers exactly as
    // any unknown path does, so it does not confirm the feature exists.
    let mounted = |gate| !state.config.keys(gate).is_empty();
    if mounted(Gate::InsightsExport) {
        app = app.merge(svc::router());
    }
    if mounted(Gate::ViewsExport) {
        app = app.merge(svc::views_router());
    }
    if mounted(Gate::UserErase) {
        app = app.merge(svc::erase_router());
    }
    if mounted(Gate::GenomeWrite) {
        app = app.merge(genomes::router());
    }
    // Tombstones carry ids only: any read secret opens them.
    if mounted(Gate::InsightsExport) || mounted(Gate::ViewsExport) {
        app = app.merge(svc::rows_router());
    }
    app
}

/// Same shape as [`router`] for OpenAPI extraction purposes, minus the auth
/// middleware (which doesn't affect the spec) and minus any need for a real
/// `AppState` (which would otherwise require a live DB pool). Used by the
/// `print-openapi` subcommand and the CI drift check.
pub fn router_for_openapi() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(health::router())
        .merge(companion::router())
        .merge(companion_async::router())
        .merge(companion_stream::router())
        .merge(voice::router())
        .merge(speech::router())
        .merge(bff::router())
        .merge(byoc::router())
        .merge(world_reads::router())
        .merge(world_roster::router())
        .merge(world_town::router())
        .merge(persona::router())
        .merge(persona_items::router())
        .merge(relations::router())
        .merge(image_edit::router())
        .merge(video_compose::router())
        .merge(session_effects::router())
        .merge(session_open::router())
        .merge(session_events::router())
        .merge(life_choices::router())
        .merge(activities::router())
        .merge(reaction::router())
        .merge(group::router())
        .merge(user_rows::router())
        .merge(message_search::router())
        .merge(svc::router())
        .merge(svc::views_router())
        .merge(svc::erase_router())
        .merge(svc::rows_router())
        .merge(genomes::router())
}

/// The generated OpenAPI document as JSON, for tests that assert on the wire
/// contract itself (path presence, `deprecated` flags) rather than on handler
/// behaviour.
#[cfg(test)]
pub(crate) fn openapi_for_tests() -> serde_json::Value {
    let (_router, api) = router_for_openapi().split_for_parts();
    serde_json::to_value(api).expect("openapi serialises")
}

#[cfg(test)]
mod caller_gate_tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::Router;
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{build_router, mint_test_jwt, send_request};

    const KEY_A: &str = "0123456789abcdef0123456789abcdef";
    const KEY_B: &str = "fedcba9876543210fedcba9876543210";

    fn app(pool: PgPool, keys: &[&str], byoc: Option<&str>, insights: Option<&str>) -> Router {
        let mut state = test_state(pool);
        state.config.caller_secret.secrets = keys.iter().map(|k| k.to_string()).collect();
        state.config.byoc.caller_secret = byoc.map(String::from);
        state.config.insights_export.secret = insights.map(String::from);
        build_router(state)
    }

    /// `method uri`, with a bearer for a fresh user when `bearer`, and the
    /// given `(header, value)` pairs.
    fn req(method: &str, uri: &str, bearer: bool, headers: &[(&str, &str)]) -> Request<Body> {
        let mut b = Request::builder().method(method).uri(uri);
        if bearer {
            b = b.header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(Uuid::new_v4())),
            );
        }
        for (name, value) in headers {
            b = b.header(*name, *value);
        }
        b.body(Body::empty()).unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gate_off_leaves_the_tree_as_today(pool: PgPool) {
        let mut app = app(pool, &[], None, None);
        let (status, body) = send_request(&mut app, req("GET", "/v2/comp/groups", true, &[])).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gate_refuses_a_missing_header(pool: PgPool) {
        let mut app = app(pool, &[KEY_A], None, None);
        let (status, body) = send_request(&mut app, req("GET", "/v2/comp/groups", true, &[])).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "caller_forbidden");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gate_refuses_a_wrong_value_without_echoing_it(pool: PgPool) {
        let mut app = app(pool, &[KEY_A], None, None);
        let wrong = [("x-caller-secret", KEY_B)];
        let (status, body) =
            send_request(&mut app, req("GET", "/v2/comp/groups", true, &wrong)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "caller_forbidden");
        let shown = body.to_string();
        assert!(!shown.contains(KEY_A) && !shown.contains(KEY_B), "{shown}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gate_runs_before_jwt_auth(pool: PgPool) {
        let mut app = app(pool, &[KEY_A], None, None);
        let (status, body) =
            send_request(&mut app, req("GET", "/v2/comp/groups", false, &[])).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "no caller secret outranks no bearer"
        );
        assert_eq!(body["code"], "caller_forbidden");
        let right = [("x-caller-secret", KEY_A)];
        let (status, _) =
            send_request(&mut app, req("GET", "/v2/comp/groups", false, &right)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "admitted, then JWT auth");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gate_admits_every_rotation_key(pool: PgPool) {
        let mut app = app(pool, &[KEY_A, KEY_B], None, None);
        for key in [KEY_A, KEY_B] {
            let h = [("x-caller-secret", key)];
            let (status, body) =
                send_request(&mut app, req("GET", "/v2/comp/groups", true, &h)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn gate_leaves_healthz_and_svc_open(pool: PgPool) {
        let mut app = app(pool, &[KEY_A], None, Some(KEY_B));
        let (status, _) = send_request(&mut app, req("GET", "/healthz", false, &[])).await;
        assert_eq!(status, StatusCode::OK);
        let svc = [("x-insights-export-secret", KEY_B)];
        let (status, body) = send_request(
            &mut app,
            req("GET", "/svc/v1/memories/changes", false, &svc),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn byoc_needs_the_caller_secret_too(pool: PgPool) {
        let mut app = app(pool, &[KEY_A], Some(KEY_B), None);
        let byoc_only = [("x-byoc-caller-secret", KEY_B)];
        let (status, body) = send_request(
            &mut app,
            req("POST", "/v2/comp/byoc/init", true, &byoc_only),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "caller_forbidden");
        let both = [("x-byoc-caller-secret", KEY_B), ("x-caller-secret", KEY_A)];
        let (status, body) =
            send_request(&mut app, req("POST", "/v2/comp/byoc/init", true, &both)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

#[cfg(test)]
mod master_secret_tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::Router;
    use sqlx::PgPool;
    use utoipa::OpenApi;
    use utoipa_axum::router::OpenApiRouter;
    use uuid::Uuid;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_persona_instance, send_request,
    };
    use crate::state::AppState;

    const SUPER: &str = "super-0123456789abcdef0123456789abcdef";
    const ADMIN: &str = "admin-0123456789abcdef0123456789abcdef";
    const OWN: &str = "own-0123456789abcdef0123456789abcdef01";
    const KEY_A: &str = "0123456789abcdef0123456789abcdef";

    fn app(pool: PgPool, configure: impl FnOnce(&mut AppState)) -> Router {
        let mut state = test_state(pool);
        configure(&mut state);
        build_router(state)
    }

    fn req(method: &str, uri: &str, bearer: bool, headers: &[(&str, &str)]) -> Request<Body> {
        let mut b = Request::builder().method(method).uri(uri);
        if bearer {
            b = b.header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(Uuid::new_v4())),
            );
        }
        for (name, value) in headers {
            b = b.header(*name, *value);
        }
        b.body(Body::empty()).unwrap()
    }

    fn erase_uri() -> String {
        format!("/svc/v1/users/{}/erase", Uuid::new_v4())
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn super_alone_mounts_and_admits_every_sub_tree(pool: PgPool) {
        let mut app = app(pool, |s| s.config.masters.super_secret = Some(SUPER.into()));
        for (method, uri, header) in [
            ("POST", erase_uri(), "x-user-erase-secret"),
            (
                "GET",
                "/svc/v1/memories/changes".to_string(),
                "x-insights-export-secret",
            ),
            (
                "GET",
                "/svc/v1/rows/deletions".to_string(),
                "x-insights-export-secret",
            ),
        ] {
            let (status, body) =
                send_request(&mut app, req(method, &uri, false, &[(header, SUPER)])).await;
            assert_eq!(status, StatusCode::OK, "{method} {uri}: {body}");
            let (status, _) =
                send_request(&mut app, req(method, &uri, false, &[(header, "wrong")])).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{method} {uri} with a wrong key"
            );
        }
        // A master key does not switch the caller gate on.
        let (status, body) = send_request(&mut app, req("GET", "/v2/comp/groups", true, &[])).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_retired_routes_answer_as_unknown_paths(pool: PgPool) {
        let user = Uuid::new_v4();
        let instance = seed_persona_instance(&pool, user).await;
        let (fact, group) = (Uuid::new_v4(), Uuid::new_v4());
        let mut app = app(pool, |s| s.config.masters.super_secret = Some(SUPER.into()));
        let bearer = format!("Bearer {}", mint_test_jwt(user));
        let as_user = |method: &str, uri: &str| {
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::AUTHORIZATION, &bearer)
                .header("x-insights-export-secret", SUPER)
                .header("x-facts-export-secret", SUPER)
                .body(Body::empty())
                .unwrap()
        };

        for (method, uri) in [
            ("GET", format!("/comp/user/{user}/profile")),
            ("GET", format!("/comp/instance/{instance}/profile")),
            (
                "GET",
                format!("/v2/comp/instance/{instance}/insight/character"),
            ),
            ("GET", format!("/v2/comp/instance/{instance}/insight/user")),
            ("GET", format!("/v2/comp/user/{user}/facts")),
            ("DELETE", format!("/v2/comp/user/{user}/facts/{fact}")),
            ("GET", format!("/v2/comp/user/{user}/fact-groups")),
            (
                "DELETE",
                format!("/v2/comp/user/{user}/fact-groups/{group}"),
            ),
            ("GET", "/svc/v1/insights/changes".to_string()),
            ("GET", "/svc/v1/facts/changes".to_string()),
            ("GET", "/svc/v1/facts/deletions".to_string()),
        ] {
            let unknown_uri = if uri.starts_with("/svc/") {
                "/svc/v1/no-such-route"
            } else {
                "/comp/no-such-route"
            };
            let unknown = send_request(&mut app, as_user(method, unknown_uri)).await;
            assert_eq!(unknown.0, StatusCode::NOT_FOUND, "{method} {unknown_uri}");
            // The body too: a handler's own 404 carries one.
            let answer = send_request(&mut app, as_user(method, &uri)).await;
            assert_eq!(answer, unknown, "{method} {uri}");
        }
    }

    #[test]
    fn the_openapi_document_names_no_retired_route() {
        // The security schemes live on the full document, as `print-openapi`
        // builds it.
        let (_router, api) =
            OpenApiRouter::<AppState>::with_openapi(<crate::openapi::ApiDoc as OpenApi>::openapi())
                .merge(super::router_for_openapi())
                .split_for_parts();
        let api = serde_json::to_value(api).unwrap();
        for path in [
            "/comp/user/{user_id}/profile",
            "/comp/instance/{instance_id}/profile",
            "/v2/comp/instance/{instance_id}/insight/character",
            "/v2/comp/instance/{instance_id}/insight/user",
            "/v2/comp/user/{user_id}/facts",
            "/v2/comp/user/{user_id}/facts/{fact_id}",
            "/v2/comp/user/{user_id}/fact-groups",
            "/v2/comp/user/{user_id}/fact-groups/{group_id}",
            "/svc/v1/insights/changes",
            "/svc/v1/facts/changes",
            "/svc/v1/facts/deletions",
        ] {
            assert!(api["paths"].get(path).is_none(), "{path}");
        }
        for path in [
            "/svc/v1/memories/changes",
            "/svc/v1/insights/deletions",
            "/svc/v1/rows/deletions",
        ] {
            assert!(api["paths"].get(path).is_some(), "{path}");
        }
        let mut schemes: Vec<&String> = api["components"]["securitySchemes"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        schemes.sort_unstable();
        assert_eq!(
            schemes,
            [
                "bearer",
                "caller_secret",
                "genome_write_secret",
                "insights_export_secret",
                "user_erase_secret",
                "views_export_secret",
            ]
        );
        for name in [
            "ProfileResponse",
            "CharacterProfileResponse",
            "CharacterInsightResponse",
            "UserInsightResponse",
            "OwnedFact",
            "OwnedFactGroup",
            "InsightExportRow",
            "FactExportRow",
        ] {
            assert!(api["components"]["schemas"].get(name).is_none(), "{name}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn admin_alone_leaves_user_erase_unmounted(pool: PgPool) {
        let mut app = app(pool, |s| s.config.masters.admin_secret = Some(ADMIN.into()));
        let erase = [("x-user-erase-secret", ADMIN)];
        let (unknown, _) = send_request(
            &mut app,
            req("POST", "/svc-does-not-exist/zzz", false, &erase),
        )
        .await;
        let (status, _) = send_request(&mut app, req("POST", &erase_uri(), false, &erase)).await;
        assert_eq!(
            status, unknown,
            "the erase route must look like an unknown path"
        );

        let (status, body) = send_request(
            &mut app,
            req(
                "GET",
                "/svc/v1/memories/changes",
                false,
                &[("x-insights-export-secret", ADMIN)],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn admin_is_refused_on_a_mounted_erase_route(pool: PgPool) {
        let mut app = app(pool, |s| {
            s.config.user_erase.secret = Some(OWN.into());
            s.config.masters.admin_secret = Some(ADMIN.into());
        });
        let uri = erase_uri();
        let (status, _) = send_request(
            &mut app,
            req("POST", &uri, false, &[("x-user-erase-secret", ADMIN)]),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = send_request(
            &mut app,
            req("POST", &uri, false, &[("x-user-erase-secret", OWN)]),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_master_passes_the_caller_gate_once_it_is_on(pool: PgPool) {
        let mut app = app(pool, |s| {
            s.config.caller_secret.secrets = vec![KEY_A.into()];
            s.config.masters.super_secret = Some(SUPER.into());
            s.config.masters.admin_secret = Some(ADMIN.into());
        });
        let (status, body) = send_request(&mut app, req("GET", "/v2/comp/groups", true, &[])).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "caller_forbidden");
        for key in [KEY_A, SUPER, ADMIN] {
            let (status, body) = send_request(
                &mut app,
                req("GET", "/v2/comp/groups", true, &[("x-caller-secret", key)]),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    }

    /// BYOC with no secret of its own: a master key turns it on, and passes
    /// both gates of a deployment that also runs the caller gate.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_master_turns_byoc_on(pool: PgPool) {
        let mut app = app(pool, |s| {
            s.config.caller_secret.secrets = vec![KEY_A.into()];
            s.config.masters.admin_secret = Some(ADMIN.into());
        });
        let both = [("x-byoc-caller-secret", ADMIN), ("x-caller-secret", ADMIN)];
        let (status, body) =
            send_request(&mut app, req("POST", "/v2/comp/byoc/init", true, &both)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}
