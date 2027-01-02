// SPDX-License-Identifier: AGPL-3.0-only
//! `GET /v2/comp/session/{session_id}/effects` — what accepted gives are still
//! doing to the persona (spec
//! docs/superpowers/specs/2026-10-12-given-item-lingering-effects-design.md §9.2).
//!
//! The state a text turn sent now would carry. The `body_state` stream frame
//! reports a turn's own state; this route reports the persona as she is now,
//! for a page that opens on a conversation and for async callers.

use axum::extract::{Extension, Path, State};
use axum::Json;
use serde::Serialize;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use eros_engine_core::effects::{ActiveEffect, EffectPhase};

use crate::auth::middleware::AuthUser;
use crate::error::AppError;
use crate::pipeline::event_script;
use crate::routes::companion_stream::{resolve_text_session, GivenItemDto, StreamPreErrorBody};
use crate::state::AppState;

/// Where an effect is on its curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EffectPhaseDto {
    Rising,
    Peak,
    Fading,
}

/// One active effect. Also the element shape of the `body_state` stream frame.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct EffectView {
    pub item: GivenItemDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub quantity: u8,
    /// 1–4; 4 only for a quantity above 5.
    pub level: u8,
    pub phase: EffectPhaseDto,
    /// This turn's step, 1-based.
    pub step: u8,
    /// How many turns the effect lasts: `min(quantity, 5)`.
    pub steps: u8,
}

impl From<&ActiveEffect> for EffectView {
    fn from(e: &ActiveEffect) -> Self {
        Self {
            item: e.item.into(),
            name: e.name.clone(),
            quantity: e.quantity,
            level: e.level,
            phase: match e.phase {
                EffectPhase::Rising => EffectPhaseDto::Rising,
                EffectPhase::Peak => EffectPhaseDto::Peak,
                EffectPhase::Fading => EffectPhaseDto::Fading,
            },
            step: e.step,
            steps: e.steps,
        }
    }
}

/// One need's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NeedLevelDto {
    Low,
    Mid,
    High,
}

impl From<eros_engine_core::needs::NeedLevel> for NeedLevelDto {
    fn from(l: eros_engine_core::needs::NeedLevel) -> Self {
        use eros_engine_core::needs::NeedLevel;
        match l {
            NeedLevel::Low => NeedLevelDto::Low,
            NeedLevel::Mid => NeedLevelDto::Mid,
            NeedLevel::High => NeedLevelDto::High,
        }
    }
}

/// The persona's needs and feelings as levels (spec
/// 2026-12-20-need-system-2-0-design.md §5, §10). Also the `needs` shape of
/// the `body_state` stream frame. The first four are needs: they rest at
/// `mid` (`indulgence` at `high` for a persona with a habit) and mean
/// something at both ends. The other six are feelings: they rest at `low`
/// and mean something as they rise.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct NeedsView {
    /// `high` wants company, `low` wants to be left alone.
    pub social: NeedLevelDto,
    /// `high` wants to be cared about, `low` feels content.
    pub emotional: NeedLevelDto,
    /// `high` wants to go out, `low` wants to stay in.
    pub outing: NeedLevelDto,
    /// `high` craves what she's hooked on: a smoke, a drink, weed, a coffee.
    pub indulgence: NeedLevelDto,
    /// Uneasy.
    pub anxiety: NeedLevelDto,
    /// Low in spirits.
    pub dejection: NeedLevelDto,
    /// On edge.
    pub irritability: NeedLevelDto,
    /// Afraid.
    pub fear: NeedLevelDto,
    /// In high spirits.
    pub elation: NeedLevelDto,
    /// In the mood to play.
    pub play: NeedLevelDto,
}

impl From<&eros_engine_core::needs::Levels> for NeedsView {
    fn from(l: &eros_engine_core::needs::Levels) -> Self {
        Self {
            social: l.needs.social.into(),
            emotional: l.needs.emotional.into(),
            outing: l.needs.outing.into(),
            indulgence: l.needs.indulgence.into(),
            anxiety: l.feelings.anxiety.into(),
            dejection: l.feelings.dejection.into(),
            irritability: l.feelings.irritability.into(),
            fear: l.feelings.fear.into(),
            elation: l.feelings.elation.into(),
            play: l.feelings.play.into(),
        }
    }
}

/// Her night's sleep. A persona sleeps six hours of every day on her card's
/// clock (`timezone`, with `chronotype` picking the hours); inside them she
/// is asleep once no message has reached her for half an hour and nothing
/// she is in the middle of is under way. A message sent while she is asleep
/// wakes her and is answered.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SleepView {
    /// Whether she is asleep now.
    pub asleep: bool,
    /// Asleep: when she wakes. Awake: when she next falls asleep with
    /// nothing new happening.
    pub until: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct EffectsResponse {
    /// Newest give first; empty when nothing is at work.
    pub effects: Vec<EffectView>,
    /// The persona's needs and feelings as they read now; `null` before her
    /// first judged turn, or when the deployment runs no LLM judge.
    pub needs: Option<NeedsView>,
    /// Her sleep; `null` for a persona whose card sets no valid `timezone`,
    /// who does not sleep.
    pub sleep: Option<SleepView>,
    /// The persona's foreground event under way now, or `null`. An action the
    /// user and she do together is not one, except `having_sex_together` and
    /// `asleep_together`: it only keeps other events from being drawn for 30
    /// minutes.
    pub event: Option<crate::routes::session_events::EventView>,
    /// The persona's background under way now (a trip or an illness), or
    /// `null`.
    pub background_event: Option<crate::routes::session_events::EventView>,
    /// Her period, or a late-period scare, under way now, or `null`. A
    /// period that came on her cycle has no `message_id`.
    pub cycle_event: Option<crate::routes::session_events::EventView>,
    /// The server time this response was computed for: the instant the
    /// carried needs and `changes_at` derive from. A client schedules its
    /// re-read by `changes_at - as_of`, counted from the moment it received
    /// the response, so the device clock does not matter.
    pub as_of: chrono::DateTime<chrono::Utc>,
    /// The earliest time at which this response changes with no new turn and
    /// no new event: the next change of a level in `needs`, `sleep.until`,
    /// the end of `event`, `background_event` or `cycle_event`, or the start
    /// of her next period. `null` when nothing changes on its own.
    pub changes_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The persona's date that is `ongoing`, or `ended` and not yet settled
    /// (spec 2026-11-12-activity-sub-session-design.md §10): its
    /// `sub_session_id` is where its turns are sent. Omitted otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<crate::routes::dto::ActivityView>,
}

/// The persona's lingering state from accepted gives, her needs and the
/// incident, the background (a trip or an illness) and her period under way,
/// as a text turn sent now would carry them, and her date until it is
/// settled. Her period, or a late-period scare, is `cycle_event`, not part of
/// the background.
#[utoipa::path(
    get,
    path = "/v2/comp/session/{session_id}/effects",
    tag = "companion",
    params(("session_id" = Uuid, Path, description = "Chat session id")),
    responses(
        (status = 200, body = EffectsResponse),
        (status = 401, description = "missing or invalid bearer"),
        (status = 403, body = StreamPreErrorBody),
        (status = 404, body = StreamPreErrorBody),
        (status = 409, body = StreamPreErrorBody),
    ),
    security(("bearer" = []))
)]
async fn get_effects(
    State(state): State<AppState>,
    Path(session_id): Path<Uuid>,
    Extension(AuthUser(user_id)): Extension<AuthUser>,
) -> Result<Json<EffectsResponse>, AppError> {
    let (_session, instance_id) = resolve_text_session(&state, session_id, user_id).await?;
    let now = chrono::Utc::now();
    let effects = crate::pipeline::handlers::load_effects(&state.pool, session_id, None).await?;
    // How `indulgence` returns, whether an event keeps her offline, and her
    // cycle depend on the persona. A BYOC instance has no genome, no events,
    // no cycle and no traits.
    let persona = eros_engine_store::persona::PersonaRepo { pool: &state.pool }
        .load_companion(instance_id)
        .await?;
    let traits = persona
        .as_ref()
        .map(crate::prompt::persona_traits)
        .unwrap_or_default();
    let current = eros_engine_store::events::EventRepo { pool: &state.pool }
        .current(instance_id, None, now, traits.cycle_health())
        .await?;
    let habits = persona
        .as_ref()
        .map(crate::prompt::persona_habits)
        .unwrap_or_default();
    // Her state folded to now, and when its levels next change with nothing
    // new happening.
    let sleeper = persona.as_ref().and_then(crate::prompt::persona_sleeper);
    let folded = if state.model_config.pde_enabled() {
        crate::pipeline::handlers::load_state(&state.pool, instance_id, None, now, habits, sleeper)
            .await?
    } else {
        None
    };
    let needs = folded
        .as_ref()
        .map(|f| eros_engine_core::needs::levels(&f.state));
    let needs_change = folded.as_ref().and_then(|f| {
        eros_engine_core::needs::next_level_change(
            &f.stored,
            f.stored_at,
            now,
            &f.inputs,
            &f.asleep,
            habits,
        )
    });
    // Her sleep now (spec 2026-12-20-need-system-2-0-design.md §10, §11.1),
    // by her clock, the last message to her and the incident under way.
    let sleep = match sleeper {
        Some(s) => {
            use eros_engine_core::sleep;
            let quiet_from = (eros_engine_store::chat::ChatRepo { pool: &state.pool })
                .last_user_message_at(instance_id)
                .await?
                .map(|sent| sent + chrono::Duration::minutes(sleep::QUIET_MINUTES))
                .unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC);
            let incidents: Vec<sleep::Span> = current
                .incident()
                .into_iter()
                .map(|e| sleep::Span {
                    from: e.started_at,
                    to: e.ends_at,
                })
                .collect();
            Some(sleep::status(
                &s.tz,
                s.chronotype,
                now,
                quiet_from,
                &incidents,
            ))
        }
        None => None,
    };
    // The beats still to speak of the events under way (spec
    // 2026-12-29-event-scriptwriter-design.md §10).
    let scripts = event_script::under_way(&state, &current, now)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(%session_id, error = %e, "effects: event scripts read failed");
            Vec::new()
        });
    let view = |e: &Option<eros_engine_store::events::EventRecord>| {
        e.as_ref().map(|e| {
            let left = scripts
                .iter()
                .find(|s| s.event_id == e.id)
                .map_or(0, |s| s.left());
            crate::routes::session_events::EventView::new(e, &traits).with_beats(left)
        })
    };
    let activity = eros_engine_store::activity::ActivityRepo { pool: &state.pool }
        .unsettled_for_instance(instance_id)
        .await?
        .map(|a| crate::routes::dto::ActivityView::from_record(&a, now));
    // Her next period start: while one is under way it is later than that
    // period's end, so the minimum needs no special case (spec
    // 2026-11-24-period-cycle-design.md §10).
    let next_period = traits
        .cycle_health()
        .and_then(|_| eros_engine_core::cycle::next_period_start(&current.cycle_rows, now));
    let changes_at = [
        needs_change,
        sleep.map(|s| s.until),
        current.foreground.as_ref().map(|e| e.ends_at),
        current.background.as_ref().map(|e| e.ends_at),
        current.cycle.as_ref().map(|e| e.ends_at),
        next_period,
    ]
    .into_iter()
    .flatten()
    .min();
    Ok(Json(EffectsResponse {
        effects: effects.iter().map(EffectView::from).collect(),
        needs: needs.as_ref().map(NeedsView::from),
        sleep: sleep.map(|s| SleepView {
            asleep: s.asleep,
            until: s.until,
        }),
        event: view(&current.foreground),
        background_event: view(&current.background),
        cycle_event: current
            .cycle
            .as_ref()
            .map(crate::routes::session_events::EventView::from_cycle),
        as_of: now,
        changes_at,
        activity,
    }))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_effects))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{header, Request, StatusCode};
    use eros_engine_core::types::GivenItem;
    use serde_json::json;
    use tower::ServiceExt;

    use crate::routes::companion::test_state;
    use crate::routes::companion::testutil::{
        build_router, mint_test_jwt, seed_byoc_session, seed_persona_instance, seed_session,
    };

    async fn get(
        pool: sqlx::PgPool,
        session_id: Uuid,
        user: Uuid,
    ) -> (StatusCode, serde_json::Value) {
        get_from(test_state(pool), session_id, user).await
    }

    /// `get` with event scripts read.
    async fn get_scripted(
        pool: sqlx::PgPool,
        session_id: Uuid,
        user: Uuid,
    ) -> (StatusCode, serde_json::Value) {
        let mut state = test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                &crate::routes::companion::testutil::scriptwriter_on("temp_work"),
            )
            .unwrap(),
        );
        get_from(state, session_id, user).await
    }

    async fn get_from(
        state: AppState,
        session_id: Uuid,
        user: Uuid,
    ) -> (StatusCode, serde_json::Value) {
        let req = Request::builder()
            .method("GET")
            .uri(format!("/v2/comp/session/{session_id}/effects"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(user)),
            )
            .body(Body::empty())
            .unwrap();
        let res = build_router(state).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    async fn user_row(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        mins_ago: i32,
        metadata: serde_json::Value,
    ) -> chrono::DateTime<chrono::Utc> {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - make_interval(mins => $3)) RETURNING sent_at",
        )
        .bind(session_id)
        .bind(metadata)
        .bind(mins_ago)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn effects_409_when_session_is_a_group(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let group = crate::routes::companion::testutil::seed_group_session(&pool, owner).await;
        let (status, _) = get(pool, group, owner).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn effects_serve_a_byoc_session(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let (_, session_id) = seed_byoc_session(&pool, owner).await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(
            without_as_of(body),
            json!({"effects": [], "needs": null, "sleep": null, "event": null, "background_event": null, "cycle_event": null, "changes_at": null})
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_newest_turn_counts_as_step_one(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        user_row(&pool, session_id, 3,
            json!({"action": {"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 3, "response": "accept"}})).await;
        user_row(&pool, session_id, 2, json!({})).await;
        user_row(&pool, session_id, 1,
            json!({"action": {"type": "give", "item": "cigarette", "quantity": 1, "response": "accept"}})).await;

        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(
            without_as_of(body),
            json!({"effects": [
                {"item": "cigarette", "quantity": 1, "level": 3, "phase": "peak", "step": 1, "steps": 1},
                {"item": "alcohol", "name": "威士忌", "quantity": 3, "level": 3, "phase": "peak", "step": 3, "steps": 3},
            ], "needs": null, "sleep": null, "event": null, "background_event": null, "cycle_event": null, "changes_at": null})
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nothing_at_work_is_an_empty_list(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(
            without_as_of(body),
            json!({"effects": [], "needs": null, "sleep": null, "event": null, "background_event": null, "cycle_event": null, "changes_at": null})
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_event_under_way_is_listed(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let started = chrono::Utc::now() - chrono::Duration::minutes(30);
        let ends = started + chrono::Duration::hours(4);
        let written = eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "k1",
                    kind: eros_engine_core::events::EventKind::TempWork,
                    started_at: started,
                    ends_at: ends,
                },
                Some(&eros_engine_store::chat::ProactiveInsert {
                    id: Uuid::new_v4(),
                    content: "临时被叫去加班".into(),
                    generation_id: None,
                    metadata: json!({"proactive": "event"}),
                    llm_attempts: None,
                    gateway_errors: None,
                }),
            )
            .await
            .unwrap()
            .unwrap();
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["event"]["kind"], json!("temp_work"));
        assert_eq!(
            body["event"]["message_id"],
            json!(written.message.unwrap().id)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_background_and_the_foreground_are_listed(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let now = chrono::Utc::now();
        let repo = eros_engine_store::events::EventRepo { pool: &pool };
        for (key, kind, from, to) in [
            (
                "trip",
                EventKind::BusinessTrip,
                now - chrono::Duration::hours(2),
                now + chrono::Duration::hours(22),
            ),
            (
                "away",
                EventKind::AwayFromPhone,
                now - chrono::Duration::minutes(5),
                now + chrono::Duration::hours(1),
            ),
        ] {
            repo.insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: key,
                    kind,
                    started_at: from,
                    ends_at: to,
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        }
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["event"]["kind"], json!("away_from_phone"));
        assert_eq!(body["event"]["category"], json!("mid"));
        assert_eq!(body["event"]["message_id"], json!(null));
        assert_eq!(body["background_event"]["kind"], json!("business_trip"));
        assert_eq!(body["background_event"]["category"], json!("trip"));
        assert_eq!(body["event"]["offline"], json!(true));
        assert_eq!(body["background_event"]["offline"], json!(false));
        assert_eq!(
            body["changes_at"], body["event"]["ends_at"],
            "the foreground ends first"
        );
    }

    /// Whether she is offline in `out_shopping` depends on the persona: only
    /// a female one goes dark, so the wire flag follows the persona.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn out_shopping_is_offline_only_for_a_female_persona(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        for (art, offline) in [
            (json!({"gender": "female"}), true),
            (json!({"gender": "male"}), false),
            (json!({}), false),
        ] {
            let owner = Uuid::new_v4();
            let instance_id = seed_persona_instance(&pool, owner).await;
            sqlx::query(
                "UPDATE engine.persona_genomes SET art_metadata = $2 \
                 WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
            )
            .bind(instance_id)
            .bind(&art)
            .execute(&pool)
            .await
            .unwrap();
            let session_id = seed_session(&pool, owner, instance_id).await;
            let now = chrono::Utc::now();
            eros_engine_store::events::EventRepo { pool: &pool }
                .insert(
                    &eros_engine_store::events::NewEvent {
                        instance_id,
                        session_id,
                        event_key: "shopping",
                        kind: EventKind::OutShopping,
                        started_at: now - chrono::Duration::minutes(5),
                        ends_at: now + chrono::Duration::hours(2),
                    },
                    None,
                )
                .await
                .unwrap()
                .unwrap();
            let (s, body) = get(pool.clone(), session_id, owner).await;
            assert_eq!(s, StatusCode::OK);
            assert_eq!(body["event"]["kind"], json!("out_shopping"), "{art}");
            assert_eq!(body["event"]["offline"], json!(offline), "{art}");
        }
    }

    /// Gives the instance's persona a card, so `traits` read what the card says.
    async fn set_art(pool: &sqlx::PgPool, instance_id: Uuid, art: serde_json::Value) {
        sqlx::query(
            "UPDATE engine.persona_genomes SET art_metadata = $2 \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(instance_id)
        .bind(art)
        .execute(pool)
        .await
        .unwrap();
    }

    /// An event row spanning `from` to `to`, untold.
    async fn seed_event(
        pool: &sqlx::PgPool,
        instance_id: Uuid,
        session_id: Uuid,
        kind: eros_engine_core::events::EventKind,
        from: chrono::DateTime<chrono::Utc>,
        to: chrono::DateTime<chrono::Utc>,
    ) {
        eros_engine_store::events::EventRepo { pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: kind.as_str(),
                    kind,
                    started_at: from,
                    ends_at: to,
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
    }

    /// The clock the handler reads is its own, so rows are placed relative
    /// to an instant aligned to the microsecond the column stores.
    fn micros_now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp_micros(chrono::Utc::now().timestamp_micros()).unwrap()
    }

    /// Spec 2026-11-24-period-cycle-design.md §10: her period comes beside
    /// the background, not inside it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_effects_carry_her_period(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        set_art(
            &pool,
            instance_id,
            json!({"gender": "female", "species": "human"}),
        )
        .await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let now = micros_now();
        // Her first period began 28 days and an hour ago: the second is
        // under way and began an hour ago.
        let days = chrono::Duration::days;
        let anchor = now - days(28) - chrono::Duration::hours(1);
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::Period,
            anchor,
            anchor + days(3),
        )
        .await;
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::LongTrip,
            now - chrono::Duration::hours(2),
            now + days(5),
        )
        .await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["background_event"]["kind"], json!("long_trip"));
        let started = anchor + days(28);
        assert_eq!(
            body["cycle_event"],
            json!({
                "kind": "period",
                "category": "body",
                "offline": false,
                "started_at": started,
                "ends_at": started + days(3),
                "message_id": null,
                "text": null,
                "beats_left": 0,
            })
        );
        assert_eq!(
            body["changes_at"], body["cycle_event"]["ends_at"],
            "her period ends before the trip does"
        );
    }

    /// Spec 2026-12-29-event-scriptwriter-design.md §10.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn beats_left_counts_the_unspoken_beats(pool: sqlx::PgPool) {
        use crate::routes::companion::testutil::seed_scripted_event;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let now = micros_now();
        let hours = chrono::Duration::hours;
        let beats = ["一", "二", "三"];
        seed_scripted_event(
            &pool,
            session_id,
            "business_trip",
            (now - hours(2), now + hours(22)),
            "出差",
            &beats,
            &[],
        )
        .await;
        seed_scripted_event(
            &pool,
            session_id,
            "temp_work",
            (now - hours(1), now + hours(2)),
            "加班",
            &beats,
            &[now - chrono::Duration::minutes(10)],
        )
        .await;
        let (s, body) = get_scripted(pool.clone(), session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["event"]["beats_left"], json!(2), "{body}");
        assert_eq!(body["background_event"]["beats_left"], json!(3), "{body}");

        // A stored script does not move `changes_at`.
        sqlx::query("DELETE FROM engine.persona_event_scripts")
            .execute(&pool)
            .await
            .unwrap();
        let (_, unscripted) = get_scripted(pool, session_id, owner).await;
        assert_eq!(unscripted["event"]["beats_left"], json!(0), "{unscripted}");
        assert_eq!(body["changes_at"], unscripted["changes_at"], "{body}");
    }

    /// Spec 2026-12-29-event-scriptwriter-design.md §10.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn beats_left_is_zero_without_a_script(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        set_art(
            &pool,
            instance_id,
            json!({"gender": "female", "species": "human"}),
        )
        .await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let now = micros_now();
        let hours = chrono::Duration::hours;
        let ends = now + hours(2);
        // The second period of her cycle is under way.
        let anchor = now - chrono::Duration::days(28) - hours(1);
        for (kind, from, to) in [
            (
                EventKind::Period,
                anchor,
                anchor + chrono::Duration::days(3),
            ),
            (EventKind::LongTrip, now - hours(2), now + hours(120)),
            (EventKind::TempWork, now - hours(1), ends),
        ] {
            seed_event(&pool, instance_id, session_id, kind, from, to).await;
        }
        let (s, body) = get_scripted(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        for key in ["event", "background_event", "cycle_event"] {
            assert_eq!(body[key]["beats_left"], json!(0), "{key}: {body}");
        }
        assert_eq!(time(&body["changes_at"]), ends, "{body}");
    }

    /// Spec 2026-11-24-period-cycle-design.md §10: with nothing under way,
    /// the next period start is what changes the response.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_effects_know_when_her_period_starts(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        set_art(&pool, instance_id, json!({"gender": "female"})).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let started = micros_now() - chrono::Duration::days(10);
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::Period,
            started,
            started + chrono::Duration::days(3),
        )
        .await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["cycle_event"], json!(null));
        assert_eq!(
            body["changes_at"],
            json!(started + chrono::Duration::days(28))
        );
    }

    /// Spec 2026-11-24-period-cycle-design.md §4: a persona with no period
    /// has no cycle to report, whatever rows it holds.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_persona_with_no_period_has_no_cycle_event(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        set_art(&pool, instance_id, json!({"gender": "male"})).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let started = micros_now() - chrono::Duration::days(10);
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::Period,
            started,
            started + chrono::Duration::days(3),
        )
        .await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["cycle_event"], json!(null));
        assert_eq!(body["changes_at"], json!(null));
    }

    /// A date of the instance shows on the session's effects while it runs
    /// and once it has ended, until it is settled.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn effects_show_the_date_until_settled(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let date = crate::routes::companion::testutil::seed_date(
            &pool,
            session_id,
            owner,
            instance_id,
            chrono::Utc::now() - chrono::Duration::minutes(10),
        )
        .await;

        let (s, body) = get(pool.clone(), session_id, owner).await;
        assert_eq!(s, StatusCode::OK, "{body}");
        assert_eq!(body["activity"]["status"], json!("ongoing"), "{body}");
        assert_eq!(body["activity"]["id"], json!(date.id));
        assert_eq!(
            body["activity"]["sub_session_id"],
            json!(date.sub_session_id)
        );

        sqlx::query("UPDATE engine.persona_events SET ends_at = now() WHERE id = $1")
            .bind(date.event_id)
            .execute(&pool)
            .await
            .unwrap();
        let (_, body) = get(pool.clone(), session_id, owner).await;
        assert_eq!(body["activity"]["status"], json!("ended"), "{body}");

        sqlx::query("UPDATE engine.activities SET settled_at = now() WHERE id = $1")
            .bind(date.id)
            .execute(&pool)
            .await
            .unwrap();
        let (_, body) = get(pool, session_id, owner).await;
        assert!(body.get("activity").is_none(), "{body}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_gate_rejects_strangers_unknown_and_voice_sessions(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        assert_eq!(
            get(pool.clone(), session_id, Uuid::new_v4()).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(pool.clone(), Uuid::new_v4(), owner).await.0,
            StatusCode::NOT_FOUND
        );
        let voice: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(owner)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (s, body) = get(pool, voice, owner).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(body["code"], "wrong_channel");
    }

    async fn get_judged(
        pool: sqlx::PgPool,
        session_id: Uuid,
        user: Uuid,
    ) -> (StatusCode, serde_json::Value) {
        let mut state = test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.pde_decision]\nmodel=\"j\"\nfilter_prompt=\"Decide.\"\n",
            )
            .unwrap(),
        );
        let req = Request::builder()
            .method("GET")
            .uri(format!("/v2/comp/session/{session_id}/effects"))
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", mint_test_jwt(user)),
            )
            .body(Body::empty())
            .unwrap();
        let res = build_router(state).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    /// The route's `needs` when every feeling is at rest.
    fn calm(social: &str, indulgence: &str) -> serde_json::Value {
        json!({"social": social, "emotional": "mid", "outing": "mid", "indulgence": indulgence,
            "anxiety": "low", "dejection": "low", "irritability": "low", "fear": "low",
            "elation": "low", "play": "low"})
    }

    fn instant(body: &serde_json::Value, key: &str) -> chrono::DateTime<chrono::Utc> {
        serde_json::from_value(body[key].clone()).unwrap_or_else(|_| panic!("{key} in {body}"))
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn effects_carry_indulgence_by_habit_count(pool: sqlx::PgPool) {
        // `social` stays high throughout, so only `indulgence` can change.
        let rated = || json!({"needs": {"social": "high", "emotional": "mid"}});
        let run = |art: serde_json::Value, mins_ago: i32| {
            let pool = pool.clone();
            async move {
                let owner = Uuid::new_v4();
                let instance_id = seed_persona_instance(&pool, owner).await;
                sqlx::query(
                    "UPDATE engine.persona_genomes g SET art_metadata = $2 \
                     FROM engine.persona_instances i WHERE i.id = $1 AND g.id = i.genome_id",
                )
                .bind(instance_id)
                .bind(art)
                .execute(&pool)
                .await
                .unwrap();
                let session_id = seed_session(&pool, owner, instance_id).await;
                let rated_at = user_row(&pool, session_id, mins_ago, rated()).await;
                let (s, body) = get_judged(pool, session_id, owner).await;
                assert_eq!(s, StatusCode::OK);
                (rated_at, body)
            }
        };
        // With two habits the craving is back about eleven hours after it
        // was last at `mid`.
        let two = json!({"smoking": true, "alcoholic": true});
        let (_, body) = run(two.clone(), 13 * 60).await;
        assert_eq!(body["needs"], calm("high", "high"));
        assert_eq!(body["changes_at"], serde_json::Value::Null);
        let (rated_at, body) = run(two, 3 * 60).await;
        assert_eq!(body["needs"]["indulgence"], "mid");
        let back = instant(&body, "changes_at") - rated_at;
        assert!(
            back > chrono::Duration::minutes(10 * 60 + 45)
                && back <= chrono::Duration::minutes(11 * 60 + 30),
            "{back}"
        );
        // With none it rests at `mid` and nothing is coming.
        let (_, body) = run(json!({}), 3 * 60).await;
        assert_eq!(body["needs"]["indulgence"], "mid");
        assert_eq!(body["changes_at"], serde_json::Value::Null);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn needs_are_folded_to_now(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        // Rated five hours ago wanting to be left alone: back in the middle
        // by now, and on the way to wanting company.
        user_row(
            &pool,
            session_id,
            300,
            json!({"needs": {"social": "low", "emotional": "mid"}}),
        )
        .await;
        let (s, body) = get_judged(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["needs"], calm("mid", "mid"));
        assert!(instant(&body, "changes_at") > instant(&body, "as_of"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_since_the_snapshot_shows_in_the_levels(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        user_row(
            &pool,
            session_id,
            30,
            json!({"needs": {"social": "mid", "emotional": "mid"}}),
        )
        .await;
        let now = chrono::Utc::now();
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "k1",
                    kind: eros_engine_core::events::EventKind::WantQuarrel,
                    started_at: now - chrono::Duration::minutes(5),
                    ends_at: now + chrono::Duration::hours(1),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let (s, body) = get_judged(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["needs"]["irritability"], "mid", "{body}");
        // Something is due to change: the event ends, or the feeling fades.
        assert!(instant(&body, "changes_at") > now);
    }

    /// `as_of` is the handler's instant and differs per run: check it parses,
    /// then compare the rest.
    fn without_as_of(mut body: serde_json::Value) -> serde_json::Value {
        let as_of = body
            .as_object_mut()
            .unwrap()
            .remove("as_of")
            .expect("as_of present");
        serde_json::from_value::<chrono::DateTime<chrono::Utc>>(as_of).expect("as_of is RFC 3339");
        body
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn as_of_is_the_instant_changes_at_counts_from(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        user_row(
            &pool,
            session_id,
            300,
            json!({"needs": {"social": "low", "emotional": "mid"}}),
        )
        .await;
        let (s, body) = get_judged(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        // The next change is looked for in quarter hours from `as_of`.
        let gap = instant(&body, "changes_at") - instant(&body, "as_of");
        assert!(gap > chrono::Duration::zero(), "{gap}");
        assert_eq!(gap.num_seconds() % (15 * 60), 0, "{gap}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_need_changing_before_the_event_ends_sets_changes_at(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        // Wanting to be left alone, an hour and forty minutes ago: back at
        // `mid` within the hour.
        user_row(
            &pool,
            session_id,
            100,
            json!({"needs": {"social": "low", "emotional": "mid"}}),
        )
        .await;
        let now = chrono::Utc::now();
        eros_engine_store::events::EventRepo { pool: &pool }
            .insert(
                &eros_engine_store::events::NewEvent {
                    instance_id,
                    session_id,
                    event_key: "k1",
                    kind: eros_engine_core::events::EventKind::Reading,
                    started_at: now - chrono::Duration::minutes(5),
                    ends_at: now + chrono::Duration::hours(2),
                },
                None,
            )
            .await
            .unwrap()
            .unwrap();
        let (s, body) = get_judged(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["event"]["kind"], json!("reading"));
        assert_eq!(body["needs"]["social"], "low");
        let changes_at = instant(&body, "changes_at");
        assert!(
            changes_at > now && changes_at < now + chrono::Duration::hours(2),
            "{body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn needs_at_rest_and_no_event_change_nothing(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        user_row(
            &pool,
            session_id,
            10,
            json!({"needs": {"social": "high", "emotional": "mid"}}),
        )
        .await;
        let (s, body) = get_judged(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["needs"], calm("high", "mid"), "{body}");
        assert_eq!(
            body.get("changes_at"),
            Some(&serde_json::Value::Null),
            "{body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn needs_are_null_without_a_rating_or_without_the_judge(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let (s, body) = get_judged(pool.clone(), session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body.get("needs"), Some(&serde_json::Value::Null), "{body}");
        user_row(
            &pool,
            session_id,
            10,
            json!({"needs": {"social": "mid", "emotional": "mid"}}),
        )
        .await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(
            body.get("needs"),
            Some(&serde_json::Value::Null),
            "no judge configured: {body}"
        );
    }

    fn time(v: &serde_json::Value) -> chrono::DateTime<chrono::Utc> {
        v.as_str().expect("a time").parse().unwrap()
    }

    /// A persona whose card's clock reads `hour` o'clock now, and a session
    /// of hers.
    async fn sleeper_at(pool: &sqlx::PgPool, owner: Uuid, hour: u32) -> (Uuid, Uuid) {
        let instance_id = seed_persona_instance(pool, owner).await;
        let session_id = seed_session(pool, owner, instance_id).await;
        let zone = crate::routes::companion::testutil::zone_where_it_is(hour);
        set_art(pool, instance_id, json!({"timezone": zone})).await;
        (instance_id, session_id)
    }

    /// Spec 2026-12-20-need-system-2-0-design.md §10, §11.1: a persona whose
    /// card has no clock does not sleep.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_persona_with_no_clock_has_no_sleep(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        let (s, body) = get(pool.clone(), session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body.get("sleep"), Some(&serde_json::Value::Null), "{body}");
        set_art(&pool, instance_id, json!({"timezone": "Mars/Olympus"})).await;
        let (_, body) = get(pool, session_id, owner).await;
        assert_eq!(body.get("sleep"), Some(&serde_json::Value::Null), "{body}");
    }

    /// At three in her night with nothing said for a while she is asleep
    /// until seven, with or without a judge.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn she_is_asleep_at_night_until_her_window_ends(pool: sqlx::PgPool) {
        use chrono::Timelike;
        let owner = Uuid::new_v4();
        let (_, session_id) = sleeper_at(&pool, owner, 3).await;
        user_row(&pool, session_id, 45, json!({})).await;
        let (s, body) = get(pool, session_id, owner).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["sleep"]["asleep"], json!(true), "{body}");
        let (until, as_of) = (time(&body["sleep"]["until"]), time(&body["as_of"]));
        assert_eq!((until.minute(), until.second()), (0, 0), "{body}");
        let ahead = until - as_of;
        // Three o'clock when her zone was picked; the hour may have turned.
        assert!(
            ahead > chrono::Duration::hours(2) && ahead <= chrono::Duration::hours(4),
            "{body}"
        );
        assert_eq!(time(&body["changes_at"]), until, "{body}");
    }

    /// A message ten minutes ago keeps her up for twenty more.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_recent_message_keeps_her_up(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let (_, session_id) = sleeper_at(&pool, owner, 3).await;
        let sent_at = user_row(&pool, session_id, 10, json!({})).await;
        let (_, body) = get(pool, session_id, owner).await;
        assert_eq!(body["sleep"]["asleep"], json!(false), "{body}");
        let until = time(&body["sleep"]["until"]);
        assert_eq!(until, sent_at + chrono::Duration::minutes(30), "{body}");
        assert_eq!(time(&body["changes_at"]), until, "{body}");
    }

    /// Something she is in the middle of keeps her up until it ends.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn what_she_is_doing_keeps_her_up(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let owner = Uuid::new_v4();
        let (instance_id, session_id) = sleeper_at(&pool, owner, 3).await;
        let now = micros_now();
        let ends = now + chrono::Duration::minutes(50);
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::Reading,
            now - chrono::Duration::minutes(10),
            ends,
        )
        .await;
        let (_, body) = get(pool, session_id, owner).await;
        assert_eq!(body["sleep"]["asleep"], json!(false), "{body}");
        assert_eq!(time(&body["sleep"]["until"]), ends, "{body}");
    }

    /// Spec 2026-12-28-together-events-as-a-cooldown-design.md §5, §9: a
    /// together action in its cooldown is no `event` and no `changes_at`, and
    /// keeps her up at night as a foreground does.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_together_action_in_its_cooldown_is_no_event(pool: sqlx::PgPool) {
        use eros_engine_core::events::EventKind;
        let now = micros_now();
        let ends = now + chrono::Duration::minutes(20);
        let began = now - chrono::Duration::minutes(10);

        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = seed_session(&pool, owner, instance_id).await;
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::HikingTogether,
            began,
            ends,
        )
        .await;
        let (_, body) = get(pool.clone(), session_id, owner).await;
        assert_eq!(body["event"], json!(null), "{body}");
        assert_eq!(body["changes_at"], json!(null), "{body}");

        let owner = Uuid::new_v4();
        let (instance_id, session_id) = sleeper_at(&pool, owner, 3).await;
        seed_event(
            &pool,
            instance_id,
            session_id,
            EventKind::HikingTogether,
            began,
            ends,
        )
        .await;
        let (_, body) = get(pool, session_id, owner).await;
        assert_eq!(body["event"], json!(null), "{body}");
        assert_eq!(body["sleep"]["asleep"], json!(false), "{body}");
        assert_eq!(time(&body["sleep"]["until"]), ends, "{body}");
    }

    /// By day she is up until one tonight.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn by_day_her_sleep_is_tonight(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let (_, session_id) = sleeper_at(&pool, owner, 12).await;
        let (_, body) = get(pool, session_id, owner).await;
        assert_eq!(body["sleep"]["asleep"], json!(false), "{body}");
        let ahead = time(&body["sleep"]["until"]) - time(&body["as_of"]);
        assert!(
            ahead > chrono::Duration::hours(11) && ahead <= chrono::Duration::hours(13),
            "{body}"
        );
    }

    #[test]
    fn needs_view_matches_the_frame_shape() {
        use eros_engine_core::needs::{Feelings, Levels, NeedLevel, Needs};
        let l = Levels {
            needs: Needs {
                social: NeedLevel::Low,
                emotional: NeedLevel::High,
                outing: NeedLevel::Mid,
                indulgence: NeedLevel::Mid,
            },
            feelings: Feelings {
                fear: NeedLevel::High,
                play: NeedLevel::Mid,
                ..Feelings::default()
            },
        };
        let view = serde_json::to_value(NeedsView::from(&l)).unwrap();
        assert_eq!(view, serde_json::to_value(l).unwrap());
        assert_eq!(view.as_object().unwrap().len(), 10);
    }

    /// The route's element and the frame's element serialize identically.
    #[test]
    fn effect_view_matches_the_frame_shape() {
        let e = ActiveEffect {
            item: GivenItem::Medicine,
            name: Some("布洛芬".into()),
            quantity: 9,
            level: 4,
            phase: EffectPhase::Peak,
            step: 3,
            steps: 5,
        };
        assert_eq!(
            serde_json::to_value(EffectView::from(&e)).unwrap(),
            serde_json::to_value(&e).unwrap()
        );
    }
}
