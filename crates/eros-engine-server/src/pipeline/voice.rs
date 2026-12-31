// SPDX-License-Identifier: AGPL-3.0-only
//! Voice channel — thin per-turn generator and prompt.
//!
//! Spec: docs/superpowers/specs/2026-07-07-voice-call-parts-design.md

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use ulid::Ulid;
use uuid::Uuid;

use eros_engine_core::affinity::{Affinity, BondLabel, ChemistryLabel};
use eros_engine_core::chance::{BOND_RUNGS, CHEM_RUNGS};
use eros_engine_core::persona::PersonaGenome;
use eros_engine_core::scope::{AffinityScope, InsightMode, MemoryScope, RecallGate};
use eros_engine_core::views::Category;
use eros_engine_llm::model_config::{ResolvedVoice, ViewInjection, ViewSettings};
use eros_engine_llm::openrouter::{ChatMessage as WireMessage, ChatRequest, UsageBlock};
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::arc::ArcRepo;
use eros_engine_store::chat::{ChatMessageSlim, ChatRepo};
use eros_engine_store::persona::PersonaRepo;
use eros_engine_store::user_metadata::UserMetadataRepo;
use rand::Rng;

use crate::memory_hygiene::{line_chars, prune_recalled, RawLines, MIN_LINE_CHARS};
use crate::pipeline::handlers::{recall_memory, RecallTier};
use crate::pipeline::stream::{
    error_frame_fields_from_last, split_failures, ulid_string, ProtocolFrame, StreamErrorCode,
};
use crate::prompt::{render_recall_sections, VIEWS_HEADER};
use crate::state::AppState;
use crate::view_context::{
    chosen_lines, gated_lines, load_view_lines, roll_lines, Reader, ViewLine,
};

/// `chat_sessions.metadata` key holding a voice session's frozen bootstrap
/// snapshot (write-once — see `ChatRepo::set_voice_bootstrap`).
const VOICE_BOOTSTRAP_KEY: &str = "voice_bootstrap";

/// Backchannel floor for per-turn recall: an utterance carrying fewer than
/// this many alphanumeric characters (see `line_chars` — whitespace
/// and punctuation, ASCII *and* CJK, don't count) skips recall entirely, with
/// no embedding round trip and no query. Calls are full of 嗯 / 好啊 / 哈哈;
/// embedding them buys nothing but latency and garbage nearest neighbours.
/// The bootstrap snapshot and the in-session history still carry the turn.
const VOICE_RECALL_MIN_QUERY_CHARS: usize = MIN_LINE_CHARS;

/// Wall-clock budget for the WHOLE per-turn recall leg (embed round trip +
/// pgvector searches). Blowing it degrades to "no recall block" with a warn —
/// a memory problem must never delay or fail a voice reply. It wraps only the
/// recall future; persona / affinity / history / bootstrap keep their own
/// behaviour.
///
/// Unit tests run with a looser budget: a fresh `sqlx::test` database plus a
/// wiremock embed round trip on a loaded machine can outlast 300 ms, and the
/// tests that assert a populated recall block are not testing the budget.
const VOICE_RECALL_BUDGET: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_millis(300)
};

/// Voice K tier — deliberately far below the text path's (2 or 6 / 3): a spoken
/// turn can absorb a couple of recalled lines, not a wall of them, and every
/// row is prompt latency. Spec §5.
pub(crate) const VOICE_RECALL_TIER: RecallTier = RecallTier {
    grouped_k: 1,
    ranked_k: 3,
    relationship_k: 2,
};

/// Turn one turn's recall results into the trailing prompt block: prune →
/// render → label. A section that rendered empty is OMITTED — the text path's
/// Chinese placeholders (`（刚认识，还不了解他）` / `（还没有专属记忆，慢慢来）`)
/// never appear on voice, and a turn that recalled nothing costs the prompt
/// nothing (`None` ⇒ byte-identical to a no-recall turn). `views` are this
/// turn's view lines, which the bootstrap block already carries: they enter the
/// pruning first, so a recalled line equal to one is dropped, and are not
/// rendered here.
fn render_recall_block(
    views: Vec<String>,
    mut profile_groups: Vec<(String, Vec<String>)>,
    relationship_facts: Vec<String>,
) -> Option<String> {
    profile_groups.insert(0, (VIEWS_HEADER.into(), views));
    let (mut profile_groups, relationship_facts) =
        prune_recalled(profile_groups, relationship_facts);
    profile_groups.remove(0);
    let (profile_sec, rel_sec) = render_recall_sections(&profile_groups, &relationship_facts);
    let mut parts: Vec<String> = Vec::with_capacity(2);
    if let Some(p) = profile_sec {
        parts.push(format!("[user_profile]\n{p}"));
    }
    if let Some(r) = rel_sec {
        parts.push(format!("[relationship_memories]\n{r}"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

/// Assemble the thin voice system prompt: persona + voice directive +
/// the (already rendered) bootstrap block + one optional relationship line
/// (bond/chemistry-derived, gated by `affinity_scope`) + this turn's
/// (already rendered) recall block. Deliberately excludes traits, scopes, and
/// every heavy block the text path's `build_prompt` composes.
///
/// Order matters: persona → directive → bootstrap → relationship line →
/// recall. The bootstrap block is frozen for the whole call, so everything up
/// to (and including) it is byte-stable across the call's turns — provider-side
/// prefix caching keeps working, and the one genuinely per-turn block sits
/// last where it disturbs the least.
pub fn build_voice_prompt(
    genome: &PersonaGenome,
    directive: &str,
    bootstrap: Option<&str>,
    affinity: Option<&Affinity>,
    affinity_scope: AffinityScope,
    recall: Option<&str>,
) -> String {
    let mut s = String::with_capacity(genome.system_prompt.len() + directive.len() + 384);
    s.push_str(&genome.system_prompt);
    s.push_str("\n\n");
    s.push_str(directive);
    if let Some(block) = bootstrap {
        s.push_str("\n\n");
        s.push_str(block);
    }
    if let Some(line) = affinity.and_then(|a| relationship_line(a, affinity_scope)) {
        s.push_str("\n\n");
        s.push_str(&line);
    }
    if let Some(block) = recall {
        s.push_str("\n\n");
        s.push_str(block);
    }
    s
}

/// A voice call's frozen bootstrap context, stored under
/// `chat_sessions.metadata.voice_bootstrap` on the session's first turn and
/// re-injected verbatim on every later turn (OpenRouter is stateless — there
/// is no such thing as "injected once at session start").
///
/// Everything here is stored **rendered**: the lines and the transcript are
/// the exact strings that go into the prompt, never re-derived from live rows,
/// even as the rows behind them change. Which of the frozen `views` a turn
/// sends is decided by its recall gate, so the prefix stays byte-stable while
/// the pair's tiers hold.
///
/// A marker frozen before v3.3 may carry an `insights` key, which is ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceBootstrap {
    /// Previous voice call's tail, rendered as a plain transcript.
    #[serde(default)]
    pub prev_call: Option<String>,
    /// The sibling voice session the transcript came from (audit only).
    #[serde(default)]
    pub prev_session_id: Option<Uuid>,
    /// The pair's text-session lingering effects at the call's first turn
    /// (spec 2026-10-12-given-item-lingering-effects-design.md §8). Stored
    /// structured, unlike the parts above, because the `body_state` frame
    /// needs them so; `body_state` renders them purely, so the prefix stays
    /// byte-stable for the call.
    #[serde(default)]
    pub effects: Vec<eros_engine_core::effects::ActiveEffect>,
    /// The persona's needs and feelings as they read at the call's first
    /// turn (spec 2026-10-13-persona-needs-design.md §8). `None` before her
    /// first judged turn or when the deployment runs no LLM judge. A marker
    /// frozen before there were feelings reads them as `low`.
    #[serde(default)]
    pub needs: Option<eros_engine_core::needs::Levels>,
    /// The relationship's opening and arc at the call's first turn (spec
    /// 2026-10-28-memory-2-dreaming-plus-design.md §6.3), `\n`-joined. `None`
    /// with no arc yet or with the relationship layer off. Constant text, so
    /// it is stored rendered like the parts above.
    #[serde(default)]
    pub story: Option<String>,
    /// What the user told this persona about their situation at the call's
    /// first turn, as the rendered lines. Empty with the relationship layer
    /// off.
    #[serde(default)]
    pub situation: Vec<String>,
    /// The limits the user stated, as the rendered lines at the call's first
    /// turn, whatever its `memory_scope`.
    #[serde(default)]
    pub limits: Vec<String>,
    /// The user's injectable views at the call's first turn, in order, those
    /// that turn's scope admits; with `[tasks.view_extraction.injection]`,
    /// only the lines that won that turn's roll. Each turn gates them by
    /// category, under its own scope and affinity.
    #[serde(default)]
    pub(crate) views: Vec<ViewLine>,
    /// The characters the views a turn sends are cut to.
    #[serde(default)]
    pub views_chars: usize,
    /// How many views were eligible when the snapshot was assembled, for the
    /// log of its roll. Not stored.
    #[serde(skip)]
    views_eligible: usize,
    pub created_at: DateTime<Utc>,
}

/// What this turn should do about the bootstrap snapshot, decided purely from
/// the session `metadata` the route already loaded — no query.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // one short-lived value per turn
enum BootstrapPlan {
    /// Marker present and well-formed: inject it, touch nothing.
    Frozen(VoiceBootstrap),
    /// Marker present but unreadable: inject nothing and NEVER rewrite — the
    /// snapshot is write-once, and clobbering it would be worse than degrading.
    Malformed,
    /// Marker absent: assemble a snapshot this turn (the only path that reads).
    Assemble,
}

fn plan_bootstrap(session_metadata: &serde_json::Value) -> BootstrapPlan {
    match session_metadata.get(VOICE_BOOTSTRAP_KEY) {
        None => BootstrapPlan::Assemble,
        Some(v) => match serde_json::from_value::<VoiceBootstrap>(v.clone()) {
            Ok(b) => BootstrapPlan::Frozen(b),
            Err(_) => BootstrapPlan::Malformed,
        },
    }
}

/// The frozen views this turn's `mode` and `gate` admit, within the snapshot's
/// budget.
fn turn_views(b: &VoiceBootstrap, mode: InsightMode, gate: RecallGate) -> Vec<String> {
    gated_lines(&b.views, mode, gate, b.views_chars)
}

/// Render the bootstrap block: `[关于他]` (the views group), the
/// `[他告诉过你的事]` lines, the `[你们的故事]` arc, the
/// `[上次通话]` transcript, the `[身体状态]` lines (effects, then needs), then
/// the `[limits]` block. Each sub-block is omitted when its part is empty;
/// `None` when all are — the caller then emits no block at all (no stray blank
/// lines). `mode` and `gate` are this turn's. `habits` word a craving, picked
/// by the snapshot's `created_at` so the block stays byte-stable for the call.
fn render_bootstrap(
    b: &VoiceBootstrap,
    mode: InsightMode,
    gate: RecallGate,
    habits: eros_engine_core::needs::Habits,
) -> Option<String> {
    let pick = f64::from(b.created_at.timestamp_subsec_micros()) / 1_000_000.0;
    let mut views = turn_views(b, mode, gate);
    views.retain(|v| !v.trim().is_empty());
    let story = b.story.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let prev = b
        .prev_call
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let body: Vec<String> = crate::prompt::body_state(&b.effects)
        .into_iter()
        .chain(
            b.needs
                .as_ref()
                .and_then(|l| crate::prompt::needs_line(&l.needs, habits, pick))
                .map(|l| format!("此刻的需要：{l}")),
        )
        .collect();
    if views.is_empty()
        && b.situation.is_empty()
        && story.is_none()
        && prev.is_none()
        && body.is_empty()
        && b.limits.is_empty()
    {
        return None;
    }
    let mut s = String::new();
    if !views.is_empty() {
        s.push_str("[关于他]\n");
        s.push_str(VIEWS_HEADER);
        for v in &views {
            s.push_str("\n- ");
            s.push_str(v);
        }
    }
    if !b.situation.is_empty() {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str("[他告诉过你的事]\n");
        s.push_str(&b.situation.join("\n"));
    }
    if let Some(t) = story {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str("[你们的故事]\n");
        s.push_str(t);
    }
    if let Some(t) = prev {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str("[上次通话]\n");
        s.push_str(t);
    }
    if !body.is_empty() {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str("[身体状态]\n");
        s.push_str(&body.join("\n"));
    }
    if let Some(block) = crate::prompt::limits_block(&b.limits) {
        if !s.is_empty() {
            s.push_str("\n\n");
        }
        s.push_str(&block);
    }
    Some(s)
}

/// Render a sibling voice session's tail as a plain transcript, one line per
/// message. Empty-content rows are skipped (a caption-less image turn would
/// otherwise render as a bare speaker prefix) and so is any role outside the
/// user/assistant pair.
fn render_prev_call(rows: &[ChatMessageSlim]) -> Option<String> {
    let mut lines: Vec<String> = Vec::with_capacity(rows.len());
    for m in rows {
        let content = m.content.trim();
        if content.is_empty() {
            continue;
        }
        let speaker = match m.role.as_str() {
            "user" => "用户",
            "assistant" => "她",
            _ => continue,
        };
        lines.push(format!("{speaker}：{content}"));
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Rolls the views a first turn is about to freeze (spec
/// 2026-12-26-injection-by-chance-and-view-sources-design.md §5.4): of the
/// lines that turn would send, those that win are the call's.
fn roll_bootstrap_views(
    b: &mut VoiceBootstrap,
    injection: ViewInjection,
    mode: InsightMode,
    gate: RecallGate,
    affinity: Option<&Affinity>,
) {
    // A pair with no affinity is on rung 1.
    let (chem_tier, goodwill) = affinity.map_or((1, 0.0), |a| (a.chem_tier_signed(), a.goodwill));
    let probability = injection.chance.at(&CHEM_RUNGS, chem_tier, goodwill);
    let lines: Vec<ViewLine> = chosen_lines(&b.views, mode, gate, b.views_chars)
        .into_iter()
        .cloned()
        .collect();
    let chosen = lines.len();
    b.views = roll_lines(lines, probability, || rand::thread_rng().gen::<f64>());
    tracing::info!(
        eligible = b.views_eligible,
        chosen,
        kept = b.views.len(),
        probability,
        "views rolled for the call"
    );
}

/// The views for the snapshot, those `mode` admits with every tier open, the
/// budget they are cut to and how many views were eligible. With views off or
/// `mode` `Off` nothing is read.
/// With `[tasks.view_extraction.injection]` they are those eligible for the
/// call's persona (spec
/// 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3).
async fn load_bootstrap_views(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
    mode: InsightMode,
    settings: Option<&ViewSettings>,
) -> Result<(Vec<ViewLine>, usize, usize), sqlx::Error> {
    let Some(settings) = settings.filter(|_| mode != InsightMode::Off) else {
        return Ok((Vec::new(), 0, 0));
    };
    let reader = Reader {
        instance_id,
        group_session: None,
    };
    let sources = settings.injection.map(|i| (reader, i.min_sources));
    let (mut views, eligible) = load_view_lines(pool, user_id, &settings.rule, sources).await?;
    views.retain(|v| {
        Category::parse(&v.category).is_some_and(|c| RecallGate::OPEN.allows_view(c, mode))
    });
    Ok((views, settings.prompt_chars as usize, eligible))
}

/// The previous call's tail: the latest sibling voice session for this
/// user × instance (never this session, never a text session) and its last
/// `VOICE_HISTORY_WINDOW` messages. No sibling ⇒ an empty part, still a
/// success (first-ever call).
async fn load_bootstrap_prev_call(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
    session_id: Uuid,
) -> Result<(Option<String>, Option<Uuid>), sqlx::Error> {
    let repo = ChatRepo { pool };
    let Some(sibling) = repo
        .latest_sibling_voice_session(user_id, instance_id, session_id)
        .await?
    else {
        return Ok((None, None));
    };
    // Same 8-message unit as the in-session window (spec §3). `history_slim`
    // is the narrow, channel-blind projection — the sibling is already
    // channel-scoped by the lookup.
    let rows = repo
        .history_slim(sibling.id, VOICE_HISTORY_WINDOW, 0)
        .await?;
    Ok((render_prev_call(&rows), Some(sibling.id)))
}

/// The lingering effects of the pair's text session: the session of the
/// affinity row this call reads its relationship line from. No such row ⇒
/// none, still a success.
async fn load_bootstrap_effects(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
) -> Result<Vec<eros_engine_core::effects::ActiveEffect>, sqlx::Error> {
    let Some(affinity) = (AffinityRepo { pool })
        .load_latest_for_pair(user_id, instance_id)
        .await?
    else {
        return Ok(Vec::new());
    };
    crate::pipeline::handlers::load_effects(pool, affinity.session_id, None).await
}

/// The persona's needs and feelings as they read now. With no LLM judge
/// there is nothing to read and no query runs; no snapshot is an empty part,
/// still a success.
async fn load_bootstrap_needs(
    pool: &PgPool,
    instance_id: Uuid,
    enabled: bool,
) -> Result<Option<eros_engine_core::needs::Levels>, sqlx::Error> {
    if !enabled {
        return Ok(None);
    }
    let (habits, sleeper) = crate::pipeline::handlers::load_bearing(pool, instance_id).await?;
    crate::pipeline::handlers::load_needs(pool, instance_id, None, Utc::now(), habits, sleeper)
        .await
}

/// `opening` and `arc` joined by `\n`, blank parts omitted; `None` when both
/// are blank.
fn story_from_arc(opening: &str, arc: &str) -> Option<String> {
    let parts: Vec<&str> = [opening, arc]
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// The relationship's story for the snapshot: its arc row, if any. With the
/// relationship layer off (`memory_scope`'s Y flag) nothing is read — an empty
/// part, still a success. No arc yet is an empty part too.
async fn load_bootstrap_story(
    pool: &PgPool,
    instance_id: Uuid,
    relationship_on: bool,
) -> Result<Option<String>, sqlx::Error> {
    if !relationship_on {
        return Ok(None);
    }
    Ok((ArcRepo { pool })
        .load(instance_id)
        .await?
        .and_then(|row| story_from_arc(&row.opening, &row.arc)))
}

/// The situation lines for the snapshot. With the relationship layer off
/// nothing is read.
async fn load_bootstrap_situation(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
    relationship_on: bool,
) -> Result<Vec<String>, sqlx::Error> {
    if !relationship_on {
        return Ok(Vec::new());
    }
    crate::relationship_context::situation_lines(pool, user_id, instance_id).await
}

/// The limit lines for the snapshot, read in every `memory_scope` (spec
/// 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
/// §5.2).
async fn load_bootstrap_limits(pool: &PgPool, user_id: Uuid) -> Result<Vec<String>, sqlx::Error> {
    crate::relationship_context::limit_lines(pool, user_id).await
}

/// Assemble a first-turn snapshot. The seven parts degrade independently; the
/// returned flag is `true` only when every part succeeded — a partial snapshot is
/// injected in memory for this turn but must not be frozen, so the next turn
/// retries.
#[allow(clippy::too_many_arguments)]
async fn assemble_bootstrap(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
    session_id: Uuid,
    insight_mode: InsightMode,
    needs_enabled: bool,
    relationship_on: bool,
    views: Option<&ViewSettings>,
) -> (VoiceBootstrap, bool) {
    let (views_res, prev_res, effects_res, needs_res, story_res, situation_res, limits_res) = tokio::join!(
        load_bootstrap_views(pool, user_id, instance_id, insight_mode, views),
        load_bootstrap_prev_call(pool, user_id, instance_id, session_id),
        load_bootstrap_effects(pool, user_id, instance_id),
        load_bootstrap_needs(pool, instance_id, needs_enabled),
        load_bootstrap_story(pool, instance_id, relationship_on),
        load_bootstrap_situation(pool, user_id, instance_id, relationship_on),
        load_bootstrap_limits(pool, user_id),
    );
    let mut complete = true;
    let (views, views_chars, views_eligible) = match views_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap views read failed");
            complete = false;
            (Vec::new(), 0, 0)
        }
    };
    let (prev_call, prev_session_id) = match prev_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap prev-call read failed");
            complete = false;
            (None, None)
        }
    };
    let effects = match effects_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap effects read failed");
            complete = false;
            Vec::new()
        }
    };
    let needs = match needs_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap needs read failed");
            complete = false;
            None
        }
    };
    let story = match story_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap story read failed");
            complete = false;
            None
        }
    };
    let situation = match situation_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap situation read failed");
            complete = false;
            Vec::new()
        }
    };
    let limits = match limits_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "voice: bootstrap limits read failed");
            complete = false;
            Vec::new()
        }
    };
    (
        VoiceBootstrap {
            prev_call,
            prev_session_id,
            effects,
            needs,
            story,
            situation,
            limits,
            views,
            views_chars,
            views_eligible,
            created_at: Utc::now(),
        },
        complete,
    )
}

/// Reload the stored snapshot after `set_voice_bootstrap` stored nothing
/// (`rows_affected == 0`): re-read the session row and pull
/// `metadata.voice_bootstrap` back out. `None` on ANY failure in that chain
/// (query error; key missing, as for an erased user; malformed) — the caller then falls back to its own locally-assembled
/// copy, which is always safe to inject, just possibly not what actually got
/// frozen.
async fn reload_bootstrap_winner(
    chat_repo: &ChatRepo<'_>,
    session_id: Uuid,
) -> Option<VoiceBootstrap> {
    let session = match chat_repo.get_session(session_id).await {
        Ok(Some(s)) => s,
        Ok(None) => {
            tracing::warn!(
                session_id = %session_id,
                "voice: bootstrap reload — session vanished; falling back to in-memory copy",
            );
            return None;
        }
        Err(e) => {
            tracing::warn!(
                session_id = %session_id, error = %e,
                "voice: bootstrap reload — session query failed; falling back to in-memory copy",
            );
            return None;
        }
    };
    let Some(marker) = session.metadata.get(VOICE_BOOTSTRAP_KEY) else {
        tracing::warn!(
            session_id = %session_id,
            "voice: bootstrap reload — no stored marker; falling back to in-memory copy",
        );
        return None;
    };
    match serde_json::from_value::<VoiceBootstrap>(marker.clone()) {
        Ok(b) => Some(b),
        Err(e) => {
            tracing::warn!(
                session_id = %session_id, error = %e,
                "voice: bootstrap reload — stored snapshot unreadable; falling back to in-memory copy",
            );
            None
        }
    }
}

/// One relationship-tone line, derived at read time from the affinity row's
/// bond/chemistry tiers. The voice path runs no per-turn affinity eval, so
/// anything cached rather than derived would sit stale forever here.
/// The resolved `AffinityScope` flattens to the two halves this line can
/// inject: any bond axis ⇒ the bond half, any chemistry axis ⇒ the
/// chemistry half.
pub(crate) fn relationship_line(affinity: &Affinity, scope: AffinityScope) -> Option<String> {
    let base = || {
        match affinity.bond_label() {
        BondLabel::Hatred => {
            "You two harbor deep hostility toward each other; speak with cold contempt, a cutting edge, and no patience for niceties."
        }
        BondLabel::Dislike => {
            "You two do not get along; keep your tone cool, curt, and noticeably short on patience."
        }
        BondLabel::Acquaintance => {
            "You two are still getting to know each other; keep it light and natural."
        }
        BondLabel::Friend => "You two are friends; be warm, easy, and natural.",
        BondLabel::CloseFriend => "You two are close friends; be warm, familiar, and comfortable.",
        BondLabel::Confidant => {
            "You two trust each other deeply; speak openly, at ease, and with quiet closeness."
        }
        BondLabel::Soulmate => {
            "You two know each other inside out; total comfort, familiarity, and unspoken understanding."
        }
    }
    };
    let clause = || {
        match affinity.chemistry_label() {
        ChemistryLabel::Resentment => {
            "Whatever romantic feeling once existed between you has turned sour, leaving an unsettled knot. Speak with a cool, faintly bitter undertone — prickly around tenderness, yet restrained rather than explosive."
        }
        ChemistryLabel::Spark | ChemistryLabel::Flirtation => {
            "A faint, unspoken spark exists between you. Keep it subtle — light teasing is allowed, but do not lean into romance or seduction yet."
        }
        ChemistryLabel::Crush => {
            "There's a clear and growing attraction between you. Let soft flirtation and quiet allure color your words. Be teasing, a little magnetic, but still restrained."
        }
        ChemistryLabel::Lover => {
            "You share a romantic and physical bond. Be affectionate, intimate, and gently alluring. Your voice and manner should feel warm, close, and quietly seductive."
        }
        ChemistryLabel::Beloved => {
            "You two are deeply in love and highly attuned to each other. Be openly affectionate, sensual, and alluring. Speak with natural intimacy, quiet desire, and magnetic ease — as if the other person is already yours."
        }
    }
    };
    match (scope.any_bond_axis(), scope.any_chemistry_axis()) {
        (false, false) => None,
        (true, false) => Some(base().to_string()),
        (false, true) => Some(clause().to_string()),
        (true, true) => Some(format!("{} {}", base(), clause())),
    }
}

/// Inputs for one voice turn. The user utterance is already persisted (by the
/// route) as the latest history row, so the wire messages come from history —
/// `content` is carried separately only because the per-turn recall needs it
/// as the embedding query BEFORE the history read has returned.
pub struct VoiceTurn {
    pub session_id: Uuid,
    pub instance_id: Uuid,
    pub user_id: Uuid,
    pub user_message_id: Uuid,
    /// This turn's utterance verbatim — the per-turn recall query text (voice
    /// has no input-filter rewrite).
    pub content: String,
    pub affinity_scope: AffinityScope,
    /// This turn's memory scope. Its resolved `InsightMode` gates the views
    /// this turn sends; on the FIRST turn it also picks which categories the
    /// bootstrap snapshot holds — frozen for the whole call from then on.
    pub memory_scope: MemoryScope,
    /// `chat_sessions.metadata` as the route already loaded it. Carries the
    /// `voice_bootstrap` marker, so the common path (marker present) costs no
    /// extra query at all.
    pub session_metadata: serde_json::Value,
}

/// Recent turns fed to the model on a voice turn — 8 messages (4 exchanges).
/// Shorter than the text path to keep latency/tokens down; the bootstrap
/// snapshot and per-turn recall carry the longer memory. Doubles as the tail
/// length quoted from the previous call into the bootstrap snapshot.
pub const VOICE_HISTORY_WINDOW: i64 = 8;

/// Drive one voice turn: load persona + (optional) affinity + recent history
/// (+ the bootstrap snapshot on a session's first turn), assemble the thin
/// prompt, stream a single-model completion (walking the outage fallback chain
/// ourselves, since `execute_stream` is single-model), emit `delta`* then
/// `done`, and persist the assistant turn. `error` only when no candidate
/// produced anything — never for a memory problem, which always degrades to a
/// warn.
pub fn run_voice_turn(
    state: Arc<AppState>,
    turn: VoiceTurn,
    resolved: ResolvedVoice,
) -> impl futures_util::Stream<Item = ProtocolFrame> + Send + 'static {
    async_stream::stream! {
        let chat_repo = ChatRepo { pool: &state.pool };
        let persona_repo = PersonaRepo { pool: &state.pool };
        let affinity_repo = AffinityRepo { pool: &state.pool };

        // Decided from the session row the route already loaded: after the
        // first turn this is `Frozen` and the whole bootstrap costs ZERO
        // queries.
        let plan = plan_bootstrap(&turn.session_metadata);
        if matches!(plan, BootstrapPlan::Malformed) {
            tracing::warn!(
                session_id = %turn.session_id,
                "voice: unreadable voice_bootstrap metadata — injecting nothing, never rewriting",
            );
        }
        let assemble_bootstrap_now = matches!(plan, BootstrapPlan::Assemble);
        // The FIRST turn's scope decides the snapshot's view categories and
        // whether it carries the relationship's story (`y_on`); later turns
        // can't change what it holds (the snapshot is frozen). Both are also
        // per-turn: `insight_mode` gates the views this turn sends, and
        // `x_on`/`y_on` drive the recall gate below.
        let (insight_mode, x_on, y_on) = turn.memory_scope.resolve();

        // Recall gate — settled BEFORE any embedding work, in this order:
        //   1. the deployment kill-switch beats any per-request scope;
        //   2. both memory layers off ⇒ nothing to search;
        //   3. a backchannel utterance isn't worth a round trip.
        // A skipped turn constructs no recall future at all.
        let recall_on = resolved.recall
            && (x_on || y_on)
            && line_chars(&turn.content) >= VOICE_RECALL_MIN_QUERY_CHARS;

        let view_settings = state.model_config.view_settings();

        // Shared rows are shown by chance when the deployment sets one, lifted
        // by the user's fame (spec 2026-12-26-injection-by-chance-and-view-
        // sources-design.md §5.2).
        let chance = state
            .model_config
            .recall_chance()
            .filter(|_| recall_on && x_on);

        // All independent reads in one round trip's worth of wall clock. The
        // bootstrap, recall and fame futures are inert unless their gate opened.
        let (persona_res, affinity_res, history_res, assembled, recalled, fame) = tokio::join!(
            persona_repo.load_companion(turn.instance_id),
            // Resolve affinity by user × persona-instance, not by session:
            // `companion_affinity` is populated only by the text pipeline, so a
            // voice-channel session's own `session_id` never has a row — this
            // read-only lookup takes the freshest row across every session for
            // the same pair (e.g. a prior text session) instead. Never creates a
            // row on the voice path.
            affinity_repo.load_latest_for_pair(turn.user_id, turn.instance_id),
            // Chronological history anchored at the just-persisted user turn,
            // so it is the newest wire message even when another row lands
            // between persist and fetch. An anchor missing from the session
            // degrades to the newest-N fetch — the pre-anchor behavior.
            async {
                match chat_repo
                    .history_up_to(turn.session_id, turn.user_message_id, VOICE_HISTORY_WINDOW)
                    .await
                {
                    Ok(rows) if rows.is_empty() => {
                        chat_repo.history(turn.session_id, VOICE_HISTORY_WINDOW, 0).await
                    }
                    r => r,
                }
            },
            async {
                if assemble_bootstrap_now {
                    Some(assemble_bootstrap(
                        &state.pool,
                        turn.user_id,
                        turn.instance_id,
                        turn.session_id,
                        insight_mode,
                        state.model_config.pde_enabled(),
                        y_on,
                        view_settings.as_ref(),
                    ).await)
                } else {
                    None
                }
            },
            // Per-turn vector recall: READ-ONLY (no embed_document, no memory
            // insert, no post-process). The budget wraps this arm alone.
            async {
                if recall_on {
                    Some(tokio::time::timeout(
                        VOICE_RECALL_BUDGET,
                        recall_memory(
                            &state,
                            turn.user_id,
                            turn.instance_id,
                            &turn.content,
                            x_on,
                            y_on,
                            VOICE_RECALL_TIER,
                            // Known only after this join: the gate applies in
                            // `render`, to what came back.
                            None,
                        ),
                    ).await)
                } else {
                    None
                }
            },
            async {
                if chance.is_none() {
                    return 0.0;
                }
                UserMetadataRepo { pool: &state.pool }
                    .fame(turn.user_id)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!(error = %e, "voice: fame read failed; recall rolls without it");
                        0.0
                    })
            },
        );

        let persona = match persona_res {
            Ok(Some(p)) => p,
            _ => {
                yield ProtocolFrame::Error {
                    code: StreamErrorCode::Internal,
                    retryable: false,
                    message: "persona instance not found".into(),
                    user_message: "服务出现问题，请稍后再试".into(),
                    upstream_status: None,
                    provider_code: None,
                };
                return;
            }
        };

        // Decayed once, as the text and group paths do, so the relationship
        // line and the recall gate below read the same tiers text would.
        let affinity = affinity_res.unwrap_or(None).map(|mut a| {
            a.apply_time_decay();
            a.refresh_endpoints(&state.config.affinity_tuning);
            a
        });
        // No pair row ⇒ a stranger to the recall gate (spec
        // 2026-10-27-affinity-gated-profile-recall §2.3).
        let gate = affinity
            .as_ref()
            .map_or(RecallGate::STRANGER, RecallGate::from_affinity);

        let history = match history_res {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!(error = %e, "voice: history read failed");
                yield ProtocolFrame::Error {
                    code: StreamErrorCode::Internal,
                    retryable: true,
                    message: "history read failed".into(),
                    user_message: "服务出现问题，请稍后再试".into(),
                    upstream_status: None,
                    provider_code: None,
                };
                return;
            }
        };

        // Freeze the snapshot on the first turn, then inject it (this turn from
        // the in-memory copy, later turns from `metadata`). Every failure here
        // is a warn: a memory problem never costs the caller a reply.
        let bootstrap = match plan {
            BootstrapPlan::Frozen(b) => Some(b),
            BootstrapPlan::Malformed => None,
            BootstrapPlan::Assemble => match assembled {
                Some((mut snapshot, complete)) => {
                    if let Some(injection) = view_settings.as_ref().and_then(|s| s.injection) {
                        roll_bootstrap_views(
                            &mut snapshot,
                            injection,
                            insight_mode,
                            gate,
                            affinity.as_ref(),
                        );
                    }
                    if complete {
                        match serde_json::to_value(&snapshot) {
                            Ok(v) => match chat_repo.set_voice_bootstrap(turn.session_id, &v).await {
                                // rows_affected 0 = the user is erased, or the
                                // key was already there: a concurrent first
                                // turn won the race. That winner's stored snapshot can differ
                                // from ours (e.g. a different `memory_scope`
                                // on the two requests ⇒ different views), so
                                // injecting our own would violate the
                                // frozen-single-snapshot-per-call invariant
                                // for THIS turn. Reload and use the
                                // winner's instead; any failure in that
                                // reload falls back to our in-memory copy, as
                                // it does for an erased user, who has no
                                // stored snapshot.
                                Ok(0) => {
                                    tracing::debug!(
                                        session_id = %turn.session_id,
                                        "voice: bootstrap not stored — reloading the stored snapshot",
                                    );
                                    if let Some(winner) =
                                        reload_bootstrap_winner(&chat_repo, turn.session_id).await
                                    {
                                        snapshot = winner;
                                    }
                                }
                                // This turn's write won: the in-memory copy
                                // IS the frozen one.
                                Ok(_) => {}
                                Err(e) => tracing::warn!(error = %e, "voice: bootstrap snapshot write failed; using in-memory copy"),
                            },
                            Err(e) => tracing::warn!(error = %e, "voice: bootstrap snapshot serialize failed"),
                        }
                    } else {
                        tracing::warn!(
                            session_id = %turn.session_id,
                            "voice: bootstrap assembly incomplete — injecting what loaded, marker left unwritten (next turn retries)",
                        );
                    }
                    Some(snapshot)
                }
                None => None,
            },
        };
        let habits = crate::prompt::persona_habits(&persona);
        let bootstrap_block = bootstrap
            .as_ref()
            .and_then(|b| render_bootstrap(b, insight_mode, gate, habits));
        let views = bootstrap
            .as_ref()
            .map_or_else(Vec::new, |b| turn_views(b, insight_mode, gate));

        // The call's frozen state for the caller (spec 2026-10-12-given-item-
        // lingering-effects-design.md §9.1), before the first `delta`.
        if let Some(frame) = bootstrap.as_ref().and_then(|b| {
            crate::pipeline::stream::body_state_frame(turn.user_message_id, &b.effects, b.needs)
        }) {
            yield frame;
        }

        // Recall degrades silently in every direction: the gate closed, the
        // budget blew, or `recall_memory` swallowed an embed/search failure
        // into empty results. None of them is worth an `error` frame — the
        // persona just sounds slightly less "with it" for this turn.
        let recall_block = match recalled {
            None => None,
            Some(Err(_elapsed)) => {
                tracing::warn!(
                    session_id = %turn.session_id,
                    budget_ms = VOICE_RECALL_BUDGET.as_millis(),
                    "voice: per-turn recall exceeded its budget — no recall block this turn",
                );
                None
            }
            // The query embedding is deliberately DISCARDED: the voice path has
            // no world-fragment recall to reuse it for. Recall ran alongside
            // the affinity read, so the gate applies here, after both landed.
            Some(Ok((recalled, _embedding))) => {
                // A voice session writes no raw row, so none can be in its
                // own window.
                let lines = RawLines::new(&turn.content, HashMap::new());
                let mut rendered = recalled.render(gate, lines);
                if let Some(chance) = chance {
                    // A pair with no affinity is on rung 1.
                    let bond_tier = affinity.as_ref().map_or(1, Affinity::bond_tier_signed);
                    let probability = chance.at(&BOND_RUNGS, bond_tier, fame);
                    let (chosen, kept) =
                        rendered.roll_profile(probability, || rand::thread_rng().gen::<f64>());
                    tracing::info!(chosen, kept, probability, "shared memories rolled");
                }
                render_recall_block(views, rendered.profile_groups, rendered.relationship)
            }
        };

        let system_prompt = build_voice_prompt(
            &persona.genome,
            &resolved.directive,
            bootstrap_block.as_deref(),
            affinity.as_ref(),
            turn.affinity_scope,
            recall_block.as_deref(),
        );

        let mut messages = Vec::with_capacity(history.len() + 1);
        messages.push(WireMessage { role: "system".into(), content: system_prompt });
        for m in history {
            if m.content.is_empty() {
                continue; // defensive: never emit an empty-content wire message
                          // (e.g. a caption-less image turn from a mixed session) —
                          // some providers reject empty messages.
            }
            let role = match m.role.as_str() {
                "assistant" => "assistant",
                "user" => "user",
                _ => continue,
            };
            messages.push(WireMessage { role: role.into(), content: m.content });
        }

        // Candidate chain: primary + outage fallbacks (single-model each).
        let mut candidates = Vec::with_capacity(1 + resolved.fallback_model.len());
        candidates.push(resolved.model.clone());
        candidates.extend(resolved.fallback_model.iter().cloned());

        let mid = Ulid::new();
        let message_id = ulid_string(mid);
        let assistant_uuid: Uuid = mid.into();

        let mut acc = String::new();
        let mut last_usage: Option<UsageBlock> = None;
        let mut last_gen_id: Option<String> = None;
        let mut served_model: Option<String> = None;
        let mut truncated = false;

        // Chain-shared request: `execute_stream_as` borrows it and sends each
        // candidate's model id, so the prompt is never cloned per attempt
        // (issue #188 — parity with the text pipeline's loops). `model` here
        // is a placeholder `execute_stream_as` ignores.
        let req = ChatRequest {
            model: String::new(),
            messages,
            temperature: resolved.temperature as f32,
            max_tokens: resolved.max_tokens,
            sampling: resolved.sampling,
            task: Some("chat_voice".into()),
            ..Default::default()
        };

        // Every genuine transport/status failure this chain walked over —
        // mirrors the text pipeline's `chain_failures` (stream.rs). It feeds
        // the empty-chain Error frame's `code` / `retryable` /
        // `upstream_status` / `provider_code`, and — spec §3 lists
        // `chat_voice` as a `chat_messages` call site — the persisted row's
        // two audit columns, so a chain that RECOVERED still reports what the
        // earlier candidate said.
        let mut chain_failures: Vec<eros_engine_llm::failure::AttemptFailure> = Vec::new();
        let mut attempt_started = std::time::Instant::now();
        let mut first_token_ms: Option<u64> = None;

        'candidates: for model_id in candidates {
            // The PREVIOUS candidate answered, was billed, and the chain moved
            // on. Record it before the reset below erases it: no child row will
            // ever point at it, but the spend is real and this table is its only
            // trace (design spec §4.5). Returns `None` on the first iteration
            // and does nothing.
            if let Some(id) = last_gen_id.take() {
                let abandoned_usage = last_usage.as_ref().and_then(|u| serde_json::to_value(u).ok());
                let _ = crate::pipeline::record_generation(
                    &state.pool,
                    crate::pipeline::GenerationRecord {
                        task: "chat_voice",
                        session_id: Some(turn.session_id),
                        generation_id: Some(&id),
                        model: served_model.as_deref(),
                        served_model: served_model.as_deref(),
                        usage: abandoned_usage.as_ref(),
                        first_token_ms,
                        duration_ms: Some(crate::pipeline::elapsed_ms(attempt_started)),
                    },
                ).await;
            }
            // Per-attempt metadata: reset so an abandoned candidate's usage / gen_id /
            // model / truncated never leaks onto a later fallback's reply.
            last_usage = None;
            last_gen_id = None;
            served_model = None;
            truncated = false;
            first_token_ms = None;
            // Bound the open: a provider that accepts the socket but never
            // sends response headers must not hold the turn (issue #188 —
            // the same caps as the text pipeline).
            attempt_started = std::time::Instant::now();
            let stream = match tokio::time::timeout(
                state.model_config.open_timeout(),
                state.openrouter.execute_stream_as(&req, &model_id),
            ).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    tracing::warn!(model = %model_id, error = %e, "voice: open stream failed");
                    chain_failures.push(eros_engine_llm::failure::AttemptFailure::from_llm_error(
                        "chat_voice",
                        &model_id,
                        &e,
                    ));
                    if acc.is_empty() { continue 'candidates; }
                    truncated = true;
                    break 'candidates;
                }
                Err(_) => {
                    tracing::warn!(
                        model = %model_id,
                        "voice: open timeout ({}s)",
                        state.model_config.open_timeout().as_secs()
                    );
                    chain_failures.push(eros_engine_llm::failure::AttemptFailure::Gateway(
                        eros_engine_llm::failure::GatewayError {
                            task: "chat_voice".into(),
                            model: Some(model_id.clone()),
                            kind: eros_engine_llm::failure::GatewayKind::OpenTimeout,
                            message: format!(
                                "voice open timeout after {}s",
                                state.model_config.open_timeout().as_secs()
                            ),
                        },
                    ));
                    if acc.is_empty() { continue 'candidates; }
                    truncated = true;
                    break 'candidates;
                }
            };
            futures_util::pin_mut!(stream);
            // Hard per-attempt cap: byte-level idle liveness is bounded in the
            // llm client; this caps a stream that keeps trickling forever.
            let total_cap = state.model_config.deadline("chat_voice");
            let deadline = tokio::time::Instant::now() + total_cap;
            loop {
                let item = match tokio::time::timeout_at(
                    deadline,
                    futures_util::StreamExt::next(&mut stream),
                )
                .await
                {
                    Ok(item) => item,
                    Err(_) => {
                        tracing::warn!(
                            model = %model_id,
                            "voice: total timeout ({}s)",
                            total_cap.as_secs()
                        );
                        chain_failures.push(eros_engine_llm::failure::AttemptFailure::Gateway(
                            eros_engine_llm::failure::GatewayError {
                                task: "chat_voice".into(),
                                model: Some(model_id.clone()),
                                kind: eros_engine_llm::failure::GatewayKind::TotalTimeout,
                                message: format!(
                                    "voice total timeout after {}s",
                                    total_cap.as_secs()
                                ),
                            },
                        ));
                        if acc.is_empty() { continue 'candidates; }
                        truncated = true;
                        break 'candidates;
                    }
                };
                match item {
                    Some(Ok(chunk)) => {
                        if chunk.usage.is_some() { last_usage = chunk.usage.clone(); }
                        if chunk.generation_id.is_some() { last_gen_id = chunk.generation_id.clone(); }
                        if chunk.model.is_some() { served_model = chunk.model.clone(); }
                        if let Some(text) = chunk.content {
                            first_token_ms.get_or_insert_with(|| {
                                crate::pipeline::elapsed_ms(attempt_started)
                            });
                            acc.push_str(&text);
                            yield ProtocolFrame::Delta { message_id: message_id.clone(), content: text };
                        }
                        // "content_filter" = mid-generation safety cut: the
                        // text is incomplete, so it carries the same
                        // truncation signal as "length" (issue #188 — parity
                        // with the text pipeline's gates).
                        if matches!(
                            chunk.finish_reason.as_deref(),
                            Some("length") | Some("content_filter")
                        ) {
                            truncated = true;
                        }
                    }
                    Some(Err(e)) => {
                        tracing::warn!(model = %model_id, error = %e, "voice: mid-stream error");
                        chain_failures.push(eros_engine_llm::failure::AttemptFailure::from_llm_error(
                            "chat_voice",
                            &model_id,
                            &e,
                        ));
                        if acc.is_empty() { continue 'candidates; }
                        truncated = true;
                        break 'candidates;
                    }
                    None => {
                        // Clean stream end. If this candidate streamed nothing, treat it as an
                        // empty/failed candidate and try the next one (fallbacks apply to empty
                        // completions too); otherwise we have a reply — stop.
                        if acc.is_empty() {
                            continue 'candidates;
                        }
                        break 'candidates;
                    }
                }
            }
        }

        // Parent row BEFORE anything reads `last_gen_id`, and — the reason this
        // sits ABOVE the empty-accumulation return rather than after it — before
        // the only branch that leaves this function without recording. A last
        // candidate that streamed metadata and then died was billed just like a
        // superseded one (design spec §4.5). The DB always gets the FULL
        // unfiltered usage; the wire `Done` frame below gets a separate,
        // hidden-keys-filtered copy (mirrors the text/replay paths).
        let usage_full = last_usage.as_ref().and_then(|u| serde_json::to_value(u).ok());
        // Guarded on `is_some()`, and the guard is not an optimisation:
        // `record_generation` emits `openrouter: call completed` BEFORE it
        // short-circuits on a missing id. The old position was only reachable
        // once a candidate had answered; this one is reachable when the whole
        // chain failed without any provider ever responding, and an unguarded
        // call would log a completed call that never happened. The assignment is
        // a no-op in that case anyway — `record_generation(None)` returns `None`.
        if last_gen_id.is_some() {
            last_gen_id = crate::pipeline::record_generation(
                &state.pool,
                crate::pipeline::GenerationRecord {
                    task: "chat_voice",
                    session_id: Some(turn.session_id),
                    generation_id: last_gen_id.as_deref(),
                    model: served_model.as_deref(),
                    served_model: served_model.as_deref(),
                    usage: usage_full.as_ref(),
                    first_token_ms,
                    duration_ms: Some(crate::pipeline::elapsed_ms(attempt_started)),
                },
            )
            .await;
        }

        // Any empty accumulation — no successful open, or a stream that sent
        // only metadata (id/model) and then errored or ended without content
        // — is an upstream failure. Never emit an empty `done`.
        if acc.is_empty() {
            let (code, retryable, upstream_status, provider_code) =
                error_frame_fields_from_last(&chain_failures);
            yield ProtocolFrame::Error {
                code,
                retryable,
                message: "voice generation failed on all candidates".into(),
                user_message: "对方暂时说不出话，请稍后再试".into(),
                upstream_status,
                provider_code,
            };
            return;
        }

        // Symmetric with the chat stream's assistant row: the resolved 6-bool
        // scope, not a back-projected label (spec 2026-08-14; the legacy
        // `relationship_scope` key shipped for one release in v1.2.0).
        let scope_metadata = serde_json::json!({
            "affinity_scope": turn.affinity_scope,
            "memory_scope": turn.memory_scope,
        });
        let (voice_attempts, voice_gateways) = split_failures(&chain_failures);
        if !acc.is_empty() {
            if let Err(e) = chat_repo
                .insert_voice_assistant_message(
                    turn.session_id,
                    turn.user_message_id,
                    assistant_uuid,
                    &acc,
                    last_gen_id.as_deref(),
                    truncated,
                    Some(&scope_metadata),
                    voice_attempts.as_ref(),
                    voice_gateways.as_ref(),
                )
                .await
            {
                // `error!`, not `warn!`: this is not a benign retry-later
                // condition. Migration 0041's `ON CONFLICT ... WHERE ...`
                // clause requires the partial unique index it creates; on a
                // database where that migration has not run, EVERY voice
                // reply's persist raises Postgres 42P10 here and is silently
                // dropped while the SSE stream still looks healthy to the
                // client (the text already streamed as `delta` frames before
                // this point). A `warn!` would bury that under normal log
                // noise instead of paging someone.
                tracing::error!(error = %e, "voice: assistant persist failed — reply not saved");
            }
        }

        let mut usage_wire = usage_full;
        crate::routes::companion::filter_usage_keys(
            &mut usage_wire,
            &state.config.openrouter_usage_hidden_keys,
        );

        yield ProtocolFrame::Done {
            message_id,
            truncated,
            usage: usage_wire,
            generation_id: last_gen_id,
            ghost_fallback: false,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eros_engine_core::needs::Habits;

    /// Every line at its top tier: the recall gate withholds nothing.
    const OPEN_GATE: RecallGate = RecallGate {
        bond_tier: 5,
        chem_tier: 5,
    };
    use crate::pipeline::view_extraction::tests::views_toml;
    use crate::prompt::VIEWS_HEADER;
    use crate::view_context::tests::{seed_view, views_state};
    use chrono::{TimeZone, Utc};
    use eros_engine_core::views::Level;
    use uuid::Uuid;

    fn genome() -> PersonaGenome {
        PersonaGenome {
            id: Some(Uuid::new_v4()),
            name: "Mia".into(),
            system_prompt: "You are Mia.".into(),
            tip_personality: None,
            art_metadata: serde_json::json!({}),
            phases: Vec::new(),
        }
    }

    /// Affinity row landing on chosen tiers via raw axis values.
    fn affinity_at(
        warmth: f64,
        trust: f64,
        intrigue: f64,
        intimacy: f64,
        tension: f64,
    ) -> Affinity {
        let now = Utc::now();
        Affinity {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            instance_id: Uuid::new_v4(),
            warmth,
            trust,
            intrigue,
            intimacy,
            patience: 0.5,
            tension,
            warmth_grade: 2,
            patience_grade: 2,
            ghost_streak: 0,
            last_ghost_at: None,
            total_ghosts: 0,
            feeling_clause: None,
            feeling_clause_at: None,
            created_at: now,
            updated_at: now,
            relationship: Default::default(),
            goodwill: 0.0,
        }
    }

    /// A frozen snapshot with both parts populated, its views of category
    /// `values`.
    fn snapshot(views: &[&str], prev_call: Option<&str>) -> VoiceBootstrap {
        VoiceBootstrap {
            prev_call: prev_call.map(str::to_string),
            prev_session_id: None,
            effects: Vec::new(),
            needs: None,
            situation: Vec::new(),
            limits: Vec::new(),
            views: views
                .iter()
                .map(|line| ViewLine {
                    category: "values".into(),
                    line: (*line).into(),
                })
                .collect(),
            views_chars: 600,
            views_eligible: 0,
            story: None,
            created_at: Utc::now(),
        }
    }

    fn with_views(mut s: VoiceBootstrap, chars: usize, views: &[(&str, &str)]) -> VoiceBootstrap {
        s.views = views
            .iter()
            .map(|(category, line)| ViewLine {
                category: (*category).into(),
                line: (*line).into(),
            })
            .collect();
        s.views_chars = chars;
        s
    }

    fn gate(bond_tier: u8, chem_tier: u8) -> RecallGate {
        RecallGate {
            bond_tier,
            chem_tier,
        }
    }

    #[test]
    fn bootstrap_renders_the_views_group_about_him() {
        let h = VIEWS_HEADER;
        let views = [
            ("values", "用户甲"),
            ("love", "似乎：用户乙"),
            ("kink", "用户丙"),
        ];
        let mut s = with_views(snapshot(&[], None), 600, &views);
        let render = |s: &VoiceBootstrap, g| {
            render_bootstrap(s, InsightMode::Full, g, Habits::default()).unwrap_or_default()
        };
        assert_eq!(
            render(&s, RecallGate::STRANGER),
            format!("[关于他]\n{h}\n- 用户甲")
        );
        assert_eq!(
            render(&s, gate(1, 2)),
            format!("[关于他]\n{h}\n- 用户甲\n- 似乎：用户乙")
        );
        assert_eq!(
            render(&s, gate(1, 4)),
            format!("[关于他]\n{h}\n- 用户甲\n- 似乎：用户乙\n- 用户丙")
        );
        s.story = Some("开场。".into());
        assert_eq!(
            render(&s, RecallGate::STRANGER),
            format!("[关于他]\n{h}\n- 用户甲\n\n[你们的故事]\n开场。")
        );
    }

    #[test]
    fn the_frozen_views_are_cut_after_each_turns_gate() {
        let h = VIEWS_HEADER;
        let views = [("kink", "甲甲甲甲甲甲甲甲"), ("values", "乙乙乙乙乙乙乙乙")];
        let s = with_views(snapshot(&[], None), 10, &views);
        let render =
            |s: &VoiceBootstrap, g| render_bootstrap(s, InsightMode::Full, g, Habits::default());
        assert_eq!(
            render(&s, RecallGate::STRANGER),
            Some(format!("[关于他]\n{h}\n- 乙乙乙乙乙乙乙乙"))
        );
        assert_eq!(
            render(&s, gate(1, 4)),
            Some(format!("[关于他]\n{h}\n- 甲甲甲甲甲甲甲甲"))
        );
        let none = with_views(snapshot(&[], None), 0, &views);
        assert_eq!(render(&none, gate(1, 4)), None);
    }

    #[test]
    fn a_recalled_line_equal_to_a_view_is_dropped_from_the_recall_block() {
        let recalled = || vec![("客观事实".to_string(), vec!["用户甲".to_string()])];
        assert_eq!(
            render_recall_block(vec!["用户甲".into()], recalled(), vec!["用户甲".into()]),
            None
        );
        assert_eq!(
            render_recall_block(vec!["用户乙".into()], recalled(), vec![]).as_deref(),
            Some("[user_profile]\n[客观事实]\n- 用户甲")
        );
    }

    fn slim(role: &str, content: &str) -> ChatMessageSlim {
        ChatMessageSlim {
            id: Uuid::new_v4(),
            role: role.into(),
            content: content.into(),
            sent_at: Utc::now(),
            client_msg_id: None,
            channel: None,
            read_at: None,
            image: false,
            image_withheld: false,
            reply_to_message_id: None,
            action: None,
            proactive: None,
            user_message_id: None,
            speaker_session_id: None,
            joined: None,
            reaction: None,
            reacted_at: None,
            sources: None,
        }
    }

    #[test]
    fn includes_persona_and_directive_without_affinity() {
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            None,
            AffinityScope::full(),
            None,
        );
        assert_eq!(p, "You are Mia.\n\nDIRECTIVE");
    }

    // ─── bootstrap block rendering ──────────────────────────────────────

    /// The whole block, byte-pinned: label, bullet prefix, sub-block order,
    /// and the `\n\n` joining discipline the prompt already uses.
    #[test]
    fn bootstrap_block_rendering_is_pinned() {
        let s = snapshot(
            &["城市：上海", "职业：设计师"],
            Some("用户：你好\n她：嗨呀"),
        );
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            None,
            AffinityScope::none(),
            None,
        );
        assert_eq!(
            p,
            format!(
                "You are Mia.\n\nDIRECTIVE\n\n\
             [关于他]\n{VIEWS_HEADER}\n- 城市：上海\n- 职业：设计师\n\n\
             [上次通话]\n用户：你好\n她：嗨呀"
            )
        );
    }

    const STORY: &str = "我们在一个夏夜的聊天里认识。\n后来他搬来了上海，常常深夜还在聊。";

    #[test]
    fn bootstrap_renders_story_section_when_arc_exists() {
        let mut s = snapshot(&["城市：上海"], Some("用户：你好"));
        s.story = Some(STORY.into());
        s.effects = vec![cigarette()];
        assert_eq!(
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some(
                format!(
                    "[关于他]\n{VIEWS_HEADER}\n- 城市：上海\n\n\
                 [你们的故事]\n我们在一个夏夜的聊天里认识。\n后来他搬来了上海，常常深夜还在聊。\n\n\
                 [上次通话]\n用户：你好\n\n\
                 [身体状态]\n1 支烟，烟劲很足，正在劲头上"
                )
                .as_str()
            )
        );

        let mut alone = snapshot(&[], None);
        alone.story = Some(STORY.into());
        assert_eq!(
            render_bootstrap(&alone, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some("[你们的故事]\n我们在一个夏夜的聊天里认识。\n后来他搬来了上海，常常深夜还在聊。")
        );

        // The whole prompt: the story sits between the profile and the last call.
        let mut s = snapshot(&["城市：上海"], Some("用户：你好\n她：嗨呀"));
        s.story = Some("开场。\n弧线。".into());
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            None,
            AffinityScope::none(),
            None,
        );
        assert_eq!(
            p,
            format!(
                "You are Mia.\n\nDIRECTIVE\n\n\
             [关于他]\n{VIEWS_HEADER}\n- 城市：上海\n\n\
             [你们的故事]\n开场。\n弧线。\n\n\
             [上次通话]\n用户：你好\n她：嗨呀"
            )
        );
    }

    #[test]
    fn bootstrap_renders_the_situation_before_the_story() {
        let mut s = snapshot(&["城市：上海"], Some("用户：你好"));
        s.situation = vec!["- 在医院上夜班".into()];
        s.story = Some("开场。\n弧线。".into());
        assert_eq!(
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some(
                format!(
                    "[关于他]\n{VIEWS_HEADER}\n- 城市：上海\n\n\
                 [他告诉过你的事]\n- 在医院上夜班\n\n\
                 [你们的故事]\n开场。\n弧线。\n\n\
                 [上次通话]\n用户：你好"
                )
                .as_str()
            )
        );

        let mut alone = snapshot(&[], None);
        alone.situation = vec!["- 在医院上夜班".into()];
        assert_eq!(
            render_bootstrap(
                &alone,
                InsightMode::Full,
                RecallGate::STRANGER,
                Habits::default()
            )
            .as_deref(),
            Some("[他告诉过你的事]\n- 在医院上夜班")
        );
    }

    #[test]
    fn bootstrap_renders_the_limits_last() {
        let block = "[limits]\n他说过的界限（照着做，不要主动提起）：\n- 不要叫他宝宝";
        let mut s = snapshot(&["城市：上海"], Some("用户：你好"));
        s.effects = vec![cigarette()];
        s.limits = vec!["- 不要叫他宝宝".into()];
        let rendered =
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).unwrap();
        assert!(rendered.contains("\n\n[身体状态]\n"), "{rendered}");
        assert!(rendered.ends_with(&format!("\n\n{block}")), "{rendered}");

        let mut alone = snapshot(&[], None);
        alone.limits = vec!["- 不要叫他宝宝".into()];
        assert_eq!(
            render_bootstrap(
                &alone,
                InsightMode::Full,
                RecallGate::STRANGER,
                Habits::default()
            )
            .as_deref(),
            Some(block)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn assemble_bootstrap_reads_the_limits(pool: sqlx::PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let voice = seed_session(&pool, user_id, instance_id, "voice").await;
        let metadata = serde_json::json!({ "domain": "limit" });
        eros_engine_store::memory::MemoryRepo { pool: &pool }
            .upsert(
                eros_engine_store::memory::MemoryLayer::Profile,
                voice,
                user_id,
                None,
                "不要叫他宝宝",
                &[0.5_f32; 512],
                Some("preference"),
                Some(&metadata),
            )
            .await
            .unwrap();

        let (snapshot, complete) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            true,
            true,
            None,
        )
        .await;
        assert!(complete);
        assert_eq!(snapshot.limits, vec!["- 不要叫他宝宝"]);
    }

    /// Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
    /// §5.2.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn every_scope_reads_the_limits(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let mut sessions = Vec::new();
        for _ in 0..6 {
            sessions.push(seed_session(&pool, user_id, instance_id, "voice").await);
        }
        let metadata = serde_json::json!({ "domain": "limit" });
        eros_engine_store::memory::MemoryRepo { pool: &pool }
            .upsert(
                eros_engine_store::memory::MemoryLayer::Profile,
                sessions[0],
                user_id,
                None,
                "不要叫他宝宝",
                &[0.5_f32; 512],
                Some("preference"),
                Some(&metadata),
            )
            .await
            .unwrap();

        for (session_id, scope) in sessions.into_iter().zip([
            MemoryScope::Full,
            MemoryScope::NeutralAndRelationship,
            MemoryScope::RelationshipOnly,
            MemoryScope::NeutralOnly,
            MemoryScope::InsightsOnly,
            MemoryScope::None,
        ]) {
            let frames = run_bootstrap_turn(
                &pool,
                &mock,
                session_id,
                instance_id,
                user_id,
                "01J9BOOT0000000000000001",
                scope,
            )
            .await;
            assert_no_error_frame(&frames);
            let marker = read_marker(&pool, session_id)
                .await
                .expect("the first turn freezes a snapshot");
            assert_eq!(
                marker["limits"],
                serde_json::json!(["- 不要叫他宝宝"]),
                "{scope:?}"
            );
            let sys = system_prompt_of(&last_request_body(&mock).await);
            assert!(sys.contains("[limits]"), "{scope:?}: {sys}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_later_voice_turn_with_the_shared_layer_off_still_sends_limits(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        let metadata = serde_json::json!({ "domain": "limit" });
        eros_engine_store::memory::MemoryRepo { pool: &pool }
            .upsert(
                eros_engine_store::memory::MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                "不要叫他宝宝",
                &[0.5_f32; 512],
                Some("preference"),
                Some(&metadata),
            )
            .await
            .unwrap();

        for (client_msg_id, scope) in [
            ("01J9BOOT0000000000000001", MemoryScope::Full),
            ("01J9BOOT0000000000000002", MemoryScope::RelationshipOnly),
            ("01J9BOOT0000000000000003", MemoryScope::Full),
        ] {
            let frames = run_bootstrap_turn(
                &pool,
                &mock,
                session_id,
                instance_id,
                user_id,
                client_msg_id,
                scope,
            )
            .await;
            assert_no_error_frame(&frames);
            let sys = system_prompt_of(&last_request_body(&mock).await);
            assert!(sys.contains("[limits]"), "{scope:?}: {sys}");
        }
    }

    #[test]
    fn bootstrap_without_arc_is_byte_identical() {
        let pinned = format!("[关于他]\n{VIEWS_HEADER}\n- 城市：上海\n- 职业：设计师\n\n[上次通话]\n用户：你好\n她：嗨呀");
        let base = snapshot(
            &["城市：上海", "职业：设计师"],
            Some("用户：你好\n她：嗨呀"),
        );
        assert_eq!(base.story, None);
        assert_eq!(
            render_bootstrap(&base, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some(pinned.as_str())
        );
        for blank in ["", "  \n "] {
            let mut s = base.clone();
            s.story = Some(blank.into());
            assert_eq!(
                render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
                Some(pinned.as_str()),
                "a blank story adds nothing: {blank:?}"
            );
        }
        // A blank story is not a part: with nothing else there is no block.
        let mut only = snapshot(&[], None);
        only.story = Some(" \n".into());
        assert_eq!(
            render_bootstrap(&only, InsightMode::Full, OPEN_GATE, Habits::default()),
            None
        );
    }

    #[test]
    fn frozen_bootstrap_without_story_field_deserializes() {
        let meta = serde_json::json!({
            VOICE_BOOTSTRAP_KEY: {
                "insights": ["职业：设计师"],
                "prev_call": "用户：你好",
                "created_at": "2026-10-01T00:00:00Z",
            }
        });
        match plan_bootstrap(&meta) {
            BootstrapPlan::Frozen(b) => {
                assert_eq!(b.story, None);
                assert!(b.situation.is_empty());
                assert!(b.views.is_empty());
                assert_eq!(b.views_chars, 0);
            }
            other => panic!("a pre-story snapshot stays Frozen, got {other:?}"),
        }
    }

    #[test]
    fn a_bootstrap_frozen_with_profile_bullets_reads_without_them() {
        let meta = serde_json::json!({
            VOICE_BOOTSTRAP_KEY: {
                "insights": ["职业：设计师", "性癖：束缚"],
                "prev_call": "用户：你好",
                "created_at": "2026-10-01T00:00:00Z",
            }
        });
        let BootstrapPlan::Frozen(b) = plan_bootstrap(&meta) else {
            panic!("a marker with profile bullets stays Frozen");
        };
        assert_eq!(
            render_bootstrap(&b, InsightMode::Full, RecallGate::OPEN, Habits::default()).as_deref(),
            Some("[上次通话]\n用户：你好")
        );
        let written = serde_json::to_value(&b).unwrap();
        assert!(written.get("insights").is_none(), "{written}");
    }

    #[test]
    fn the_story_is_opening_then_arc_without_blank_parts() {
        assert_eq!(
            story_from_arc("开场。", "弧线。").as_deref(),
            Some("开场。\n弧线。")
        );
        assert_eq!(story_from_arc("开场。", " ").as_deref(), Some("开场。"));
        assert_eq!(story_from_arc("", "弧线。").as_deref(), Some("弧线。"));
        assert_eq!(story_from_arc("", "  \n"), None);
    }

    fn cigarette() -> eros_engine_core::effects::ActiveEffect {
        eros_engine_core::effects::ActiveEffect {
            item: eros_engine_core::types::GivenItem::Cigarette,
            name: None,
            quantity: 1,
            level: 3,
            phase: eros_engine_core::effects::EffectPhase::Peak,
            step: 1,
            steps: 1,
        }
    }

    #[test]
    fn bootstrap_block_renders_the_body_state_last() {
        let mut s = snapshot(&["城市：上海"], Some("用户：你好"));
        s.effects = vec![cigarette()];
        assert_eq!(
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some(format!("[关于他]\n{VIEWS_HEADER}\n- 城市：上海\n\n[上次通话]\n用户：你好\n\n[身体状态]\n1 支烟，烟劲很足，正在劲头上").as_str())
        );
        let mut alone = snapshot(&[], None);
        alone.effects = vec![cigarette()];
        assert_eq!(
            render_bootstrap(&alone, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some("[身体状态]\n1 支烟，烟劲很足，正在劲头上")
        );
    }

    #[test]
    fn a_marker_frozen_without_effects_reads_as_none() {
        let b: VoiceBootstrap = serde_json::from_value(serde_json::json!({
            "insights": [], "created_at": "2026-10-01T00:00:00Z"
        }))
        .unwrap();
        assert!(b.effects.is_empty());
    }

    fn wanting() -> eros_engine_core::needs::Levels {
        use eros_engine_core::needs::{Feelings, Levels, NeedLevel, Needs};
        Levels {
            needs: Needs {
                social: NeedLevel::High,
                emotional: NeedLevel::High,
                outing: NeedLevel::Mid,
                indulgence: NeedLevel::Mid,
            },
            feelings: Feelings::default(),
        }
    }

    #[test]
    fn bootstrap_block_renders_the_needs_after_the_effects() {
        let mut s = snapshot(&[], None);
        s.effects = vec![cigarette()];
        s.needs = Some(wanting());
        assert_eq!(
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some("[身体状态]\n1 支烟，烟劲很足，正在劲头上\n此刻的需要：想找人说说话；很想被在乎")
        );
        let mut alone = snapshot(&[], None);
        alone.needs = Some(wanting());
        assert_eq!(
            render_bootstrap(&alone, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some("[身体状态]\n此刻的需要：想找人说说话；很想被在乎")
        );
    }

    #[test]
    fn the_voice_craving_holds_for_the_call() {
        use eros_engine_core::needs::NeedLevel;
        let all = Habits {
            smoking: Some(true),
            alcoholic: Some(true),
            drug: Some(true),
            coffee: None,
            gluttony: None,
            ..Default::default()
        };
        let at_micros = |micros: i64| {
            let mut s = snapshot(&[], None);
            s.needs = Some(eros_engine_core::needs::Levels {
                needs: eros_engine_core::needs::Needs {
                    social: NeedLevel::Mid,
                    emotional: NeedLevel::Mid,
                    outing: NeedLevel::Mid,
                    indulgence: NeedLevel::High,
                },
                feelings: Default::default(),
            });
            s.created_at = chrono::DateTime::from_timestamp_micros(1_790_000_000_000_000 + micros)
                .expect("a valid instant");
            s
        };
        let early = at_micros(100_000);
        let first = render_bootstrap(&early, InsightMode::Full, OPEN_GATE, all);
        assert_eq!(
            first,
            render_bootstrap(&early, InsightMode::Full, OPEN_GATE, all)
        );
        assert_eq!(first.as_deref(), Some("[身体状态]\n此刻的需要：很想抽根烟"));
        assert_eq!(
            render_bootstrap(&at_micros(900_000), InsightMode::Full, OPEN_GATE, all).as_deref(),
            Some("[身体状态]\n此刻的需要：很想抽口大麻")
        );
    }

    #[test]
    fn an_old_snapshot_renders_as_before() {
        let b: VoiceBootstrap = serde_json::from_value(serde_json::json!({
            "insights": [], "created_at": "2026-10-01T00:00:00Z",
            "needs": {"hunger": "high", "social": "high", "stamina": "low", "emotional": "high"}
        }))
        .unwrap();
        let all = Habits {
            smoking: Some(true),
            alcoholic: Some(true),
            drug: Some(true),
            coffee: Some(true),
            gluttony: None,
            ..Default::default()
        };
        assert_eq!(
            render_bootstrap(&b, InsightMode::Full, OPEN_GATE, all).as_deref(),
            Some("[身体状态]\n此刻的需要：想找人说说话；很想被在乎")
        );
    }

    #[test]
    fn a_marker_frozen_without_needs_reads_as_none() {
        let b: VoiceBootstrap = serde_json::from_value(serde_json::json!({
            "insights": [], "created_at": "2026-10-01T00:00:00Z"
        }))
        .unwrap();
        assert_eq!(b.needs, None);
    }

    /// Order: persona → directive → bootstrap → relationship line.
    #[test]
    fn bootstrap_block_sits_between_directive_and_relationship_line() {
        let a = affinity_at(0.0, 0.0, 0.0, 0.0, 0.0);
        let s = snapshot(&["城市：上海"], Some("用户：你好"));
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some(&a),
            AffinityScope::full(),
            None,
        );
        let directive = p.find("DIRECTIVE").expect("directive present");
        let about = p.find("[关于他]").expect("insights sub-block present");
        let prev = p.find("[上次通话]").expect("prev-call sub-block present");
        let line = p
            .find("still getting to know each other")
            .expect("relationship line present");
        assert!(
            directive < about && about < prev && prev < line,
            "expected persona → directive → bootstrap → relationship line; got {p}"
        );
    }

    #[test]
    fn bootstrap_without_views_omits_the_about_sub_block() {
        let s = snapshot(&[], Some("用户：你好"));
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            None,
            AffinityScope::none(),
            None,
        );
        assert_eq!(p, "You are Mia.\n\nDIRECTIVE\n\n[上次通话]\n用户：你好");
        assert!(!p.contains("[关于他]"));
    }

    #[test]
    fn bootstrap_missing_prev_call_omits_the_prev_call_sub_block() {
        let s = snapshot(&["城市：上海"], None);
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            None,
            AffinityScope::none(),
            None,
        );
        assert_eq!(
            p,
            format!("You are Mia.\n\nDIRECTIVE\n\n[关于他]\n{VIEWS_HEADER}\n- 城市：上海")
        );
        assert!(!p.contains("[上次通话]"));
    }

    /// Both parts empty ⇒ no block at all, and no stray blank lines: the
    /// prompt must be byte-identical to the no-bootstrap prompt.
    #[test]
    fn bootstrap_both_parts_empty_emits_no_block() {
        let empty = snapshot(&[], None);
        assert!(
            render_bootstrap(&empty, InsightMode::Full, OPEN_GATE, Habits::default()).is_none()
        );
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&empty, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            None,
            AffinityScope::none(),
            None,
        );
        assert_eq!(p, "You are Mia.\n\nDIRECTIVE");
        // A whitespace-only prev_call is empty too.
        let blank = snapshot(&["  "], Some("   \n "));
        assert!(
            render_bootstrap(&blank, InsightMode::Full, OPEN_GATE, Habits::default()).is_none()
        );
    }

    // ─── per-turn recall block ──────────────────────────────────────────

    /// The backchannel counter keeps only alphanumerics (CJK ideographs
    /// included) — ASCII *and* CJK punctuation and every kind of whitespace
    /// are stripped before the threshold is applied.
    #[test]
    fn line_chars_counts_only_alphanumerics() {
        for (content, expected) in [
            ("嗯", 1usize),
            ("好啊", 2),
            ("哈哈", 2),
            ("哈哈哈哈", 4),
            ("ok", 2),
            ("嗯嗯，好～", 3),
            ("带我去东京吧", 6),
            ("想你", 2),
            ("", 0),
        ] {
            assert_eq!(line_chars(content), expected, "line_chars({content:?})");
        }
    }

    /// Only the table's ≥ 4 entries may pass the gate.
    #[test]
    fn recall_backchannel_threshold_skips_short_utterances() {
        for skipped in ["嗯", "好啊", "哈哈", "ok", "嗯嗯，好～", "想你", ""] {
            assert!(
                line_chars(skipped) < VOICE_RECALL_MIN_QUERY_CHARS,
                "{skipped:?} must be treated as a backchannel"
            );
        }
        for kept in ["哈哈哈哈", "带我去东京吧"] {
            assert!(
                line_chars(kept) >= VOICE_RECALL_MIN_QUERY_CHARS,
                "{kept:?} must NOT be treated as a backchannel"
            );
        }
    }

    #[test]
    fn recall_block_rendering_is_pinned() {
        let block = render_recall_block(
            vec![],
            vec![("客观事实".to_string(), vec!["住在上海".to_string()])],
            vec!["一起看过电影".to_string()],
        )
        .expect("both sections present");
        assert_eq!(
            block,
            "[user_profile]\n[客观事实]\n- 住在上海\n\n[relationship_memories]\n- 一起看过电影"
        );
    }

    /// Dynamic content last: the recall block sits AFTER the relationship
    /// line, which itself sits after the frozen bootstrap.
    #[test]
    fn recall_block_is_the_last_prompt_segment() {
        let a = affinity_at(0.0, 0.0, 0.0, 0.0, 0.0);
        let s = snapshot(&["城市：上海"], Some("用户：你好"));
        let block = render_recall_block(
            vec![],
            vec![("偏好".to_string(), vec!["喜欢猫".to_string()])],
            vec!["聊到深夜".to_string()],
        );
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default()).as_deref(),
            Some(&a),
            AffinityScope::full(),
            block.as_deref(),
        );
        assert_eq!(
            p,
            format!(
                "You are Mia.\n\nDIRECTIVE\n\n\
             [关于他]\n{VIEWS_HEADER}\n- 城市：上海\n\n[上次通话]\n用户：你好\n\n\
             You two are still getting to know each other; keep it light and natural. \
             A faint, unspoken spark exists between you. Keep it subtle — light teasing \
             is allowed, but do not lean into romance or seduction yet.\n\n\
             [user_profile]\n[偏好]\n- 喜欢猫\n\n[relationship_memories]\n- 聊到深夜"
            )
        );
        assert!(
            p.ends_with("[relationship_memories]\n- 聊到深夜"),
            "the recall block must be the final segment: {p}"
        );
    }

    /// One empty section is omitted entirely — never a placeholder, never a
    /// dangling label.
    #[test]
    fn recall_block_omits_the_empty_section() {
        let only_profile = render_recall_block(
            vec![],
            vec![("偏好".to_string(), vec!["喜欢猫".to_string()])],
            vec![],
        )
        .expect("profile only");
        assert_eq!(only_profile, "[user_profile]\n[偏好]\n- 喜欢猫");
        let only_rel =
            render_recall_block(vec![], vec![], vec!["聊到深夜".to_string()]).expect("rel only");
        assert_eq!(only_rel, "[relationship_memories]\n- 聊到深夜");
    }

    /// Both sections empty ⇒ no block at all, and the prompt is BYTE-identical
    /// to the same turn without recall.
    #[test]
    fn recall_both_sections_empty_emits_no_block() {
        assert!(render_recall_block(vec![], vec![], vec![]).is_none());
        // A group whose items all pruned away is empty too.
        assert!(render_recall_block(
            vec![],
            vec![("偏好".to_string(), vec!["   ".to_string()])],
            vec![]
        )
        .is_none());
        let a = affinity_at(0.0, 0.0, 0.0, 0.0, 0.0);
        let with_none = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::bond(),
            None,
        );
        let with_empty = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::bond(),
            render_recall_block(vec![], vec![], vec![]).as_deref(),
        );
        assert_eq!(with_none, with_empty);
        assert_eq!(
            with_none,
            "You are Mia.\n\nDIRECTIVE\n\n\
             You two are still getting to know each other; keep it light and natural."
        );
    }

    /// The text path substitutes Chinese placeholders for empty recall
    /// sections. The voice prompt must NEVER carry them — a call that recalled
    /// nothing simply says nothing about it.
    #[test]
    fn voice_prompt_never_renders_the_text_path_placeholders() {
        const PLACEHOLDERS: [&str; 2] = ["（刚认识，还不了解他）", "（还没有专属记忆，慢慢来）"];
        let a = affinity_at(0.9, 0.2, 0.2, 0.9, 0.9);
        let s = snapshot(&["城市：上海"], Some("用户：你好"));
        for groups in [
            vec![],
            vec![("偏好".to_string(), vec!["喜欢猫".to_string()])],
        ] {
            for facts in [vec![], vec!["聊到深夜".to_string()]] {
                let p = build_voice_prompt(
                    &genome(),
                    "DIRECTIVE",
                    render_bootstrap(&s, InsightMode::Full, OPEN_GATE, Habits::default())
                        .as_deref(),
                    Some(&a),
                    AffinityScope::full(),
                    render_recall_block(vec![], groups.clone(), facts.clone()).as_deref(),
                );
                for ph in PLACEHOLDERS {
                    assert!(
                        !p.contains(ph),
                        "placeholder {ph} leaked into a voice prompt: {p}"
                    );
                }
            }
        }
    }

    /// The card 1.5 keys reach the text prompt's identity sentence only (spec
    /// 2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md
    /// §2.1): the voice prompt carries the authored prose and reads no card key.
    #[test]
    fn voice_prompt_reads_no_card_1_5_key() {
        let mut g = genome();
        g.art_metadata = serde_json::json!({
            "reading": "love", "bet": "love", "traditional": true,
            "loves_family": true, "loves_money": true, "fear_cold": true,
            "fear_heat": true, "narcissistic": true, "decorum": "love",
            "politics": "left",
        });
        let a = affinity_at(0.9, 0.2, 0.2, 0.9, 0.9);
        let with = build_voice_prompt(&g, "DIRECTIVE", None, Some(&a), AffinityScope::full(), None);
        for sentence in ["你怕冷", "你怕热", "你爱看书", "你很爱钱", "政治立场"] {
            assert!(
                !with.contains(sentence),
                "{sentence} in a voice prompt: {with}"
            );
        }
        let without = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::full(),
            None,
        );
        assert_eq!(with, without);
    }

    /// Spec 2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-
    /// four-give-items-and-two-life-events-design.md §4.3, §9: the nature
    /// class's sentence does not reach the voice prompt.
    #[test]
    fn voice_prompt_carries_no_nature_sentence() {
        let a = affinity_at(0.9, 0.2, 0.2, 0.9, 0.9);
        let build = |setting: serde_json::Value| {
            let mut g = genome();
            g.art_metadata["setting"] = setting;
            build_voice_prompt(&g, "DIRECTIVE", None, Some(&a), AffinityScope::full(), None)
        };
        let nature = build(serde_json::json!("nature"));
        assert!(!nature.contains("你靠土地和时令过日子"), "{nature}");
        assert_eq!(nature, build(serde_json::json!("modern")));
        assert_eq!(
            build(serde_json::json!(["fantasy", "seaside"])),
            build(serde_json::json!("fantasy"))
        );
    }

    /// Deduplication runs before rendering: a fact present in both layers is
    /// kept in the profile section and dropped from `[relationship_memories]`.
    #[test]
    fn recall_block_prunes_cross_layer_duplicates() {
        let block = render_recall_block(
            vec![],
            vec![("偏好".to_string(), vec!["喜欢猫".to_string()])],
            vec!["喜欢猫".to_string(), "聊到深夜".to_string()],
        )
        .expect("a block");
        assert_eq!(
            block,
            "[user_profile]\n[偏好]\n- 喜欢猫\n\n[relationship_memories]\n- 聊到深夜"
        );
    }

    // ─── prev-call transcript rendering ─────────────────────────────────

    #[test]
    fn prev_call_transcript_maps_roles_and_skips_noise() {
        let rows = vec![
            slim("user", "你好"),
            slim("assistant", "嗨呀"),
            slim("assistant", "   "), // empty-content row: skipped
            slim("user", "（打赏 $5）"),
            slim("system", "ignored"), // unknown role: skipped
            slim("user", "晚安"),
        ];
        assert_eq!(
            render_prev_call(&rows).unwrap(),
            "用户：你好\n她：嗨呀\n用户：（打赏 $5）\n用户：晚安"
        );
    }

    #[test]
    fn prev_call_transcript_none_when_nothing_renders() {
        assert!(render_prev_call(&[]).is_none());
        assert!(render_prev_call(&[slim("assistant", ""), slim("tool", "x")]).is_none());
    }

    // ─── bootstrap marker plan ──────────────────────────────────────────

    #[test]
    fn plan_is_assemble_when_marker_absent() {
        assert!(matches!(
            plan_bootstrap(&serde_json::json!({})),
            BootstrapPlan::Assemble
        ));
        assert!(matches!(
            plan_bootstrap(&serde_json::json!({ "is_demo": true })),
            BootstrapPlan::Assemble
        ));
    }

    #[test]
    fn plan_is_frozen_when_marker_well_formed() {
        let s = snapshot(&["城市：上海"], Some("用户：你好"));
        let meta = serde_json::json!({ "voice_bootstrap": serde_json::to_value(&s).unwrap() });
        match plan_bootstrap(&meta) {
            BootstrapPlan::Frozen(b) => {
                assert_eq!(b.views, s.views);
                assert_eq!(b.prev_call.as_deref(), Some("用户：你好"));
            }
            other => panic!("expected Frozen, got {other:?}"),
        }
    }

    /// Malformed marker ⇒ inject nothing AND never rewrite (a distinct plan
    /// from `Assemble`, which would write).
    #[test]
    fn plan_is_malformed_on_garbage_marker() {
        for v in [
            serde_json::json!({ "voice_bootstrap": "not-an-object" }),
            serde_json::json!({ "voice_bootstrap": null }),
            serde_json::json!({ "voice_bootstrap": { "insights": "not-a-list" } }),
            serde_json::json!({ "voice_bootstrap": { "insights": [] } }), // no created_at
        ] {
            assert!(
                matches!(plan_bootstrap(&v), BootstrapPlan::Malformed),
                "expected Malformed for {v}"
            );
        }
    }

    #[test]
    fn fresh_affinity_gets_acquaintance_and_spark_line() {
        // bond 0 ⇒ tier 1 Acquaintance; chemistry 0 ⇒ tier 1 Spark.
        let a = affinity_at(0.0, 0.0, 0.0, 0.0, 0.0);
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::full(),
            None,
        );
        assert!(p.contains("still getting to know each other"));
        assert!(p.contains("faint, unspoken spark"));
    }

    #[test]
    fn high_bond_low_chemistry_keeps_romance_restrained() {
        // bond (0.9+0.9)/2 = 0.9 ⇒ tier 5 Soulmate;
        // chemistry 0 ⇒ tier 1 Spark.
        let a = affinity_at(0.9, 0.9, 0.9, 0.0, 0.0);
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::full(),
            None,
        );
        assert!(p.contains("know each other inside out"));
        assert!(p.contains("do not lean into romance or seduction yet"));
        assert!(!p.contains("growing attraction"));
        assert!(!p.contains("quietly seductive"));
        assert!(!p.contains("deeply in love"));
    }

    #[test]
    fn high_chemistry_appends_affectionate_clause() {
        // bond (0.5+0.5)/2 = 0.5 ⇒ tier 3 CloseFriend;
        // chemistry (0.9+0.9)/2 = 0.9 ⇒ tier 5 Beloved.
        let a = affinity_at(0.9, 0.5, 0.5, 0.9, 0.9);
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::full(),
            None,
        );
        assert!(p.contains("close friends"));
        assert!(p.contains("deeply in love"));
    }

    #[test]
    fn chemistry_boundary_switches_clause_at_crush() {
        // (0.34+0.32)/2 = 0.33 ⇒ tier 2: still the subtle clause.
        let low = affinity_at(0.0, 0.0, 0.0, 0.34, 0.32);
        let p_low = build_voice_prompt(
            &genome(),
            "D",
            None,
            Some(&low),
            AffinityScope::full(),
            None,
        );
        assert!(p_low.contains("faint, unspoken spark"));
        assert!(!p_low.contains("growing attraction"));
        // (0.54+0.54)/2 = 0.54 ⇒ tier 3: switches to the Crush clause.
        let high = affinity_at(0.0, 0.0, 0.0, 0.54, 0.54);
        let p_high = build_voice_prompt(
            &genome(),
            "D",
            None,
            Some(&high),
            AffinityScope::full(),
            None,
        );
        assert!(p_high.contains("growing attraction"));
        assert!(!p_high.contains("faint, unspoken spark"));
    }

    #[test]
    fn scope_none_suppresses_line() {
        let a = affinity_at(0.9, 0.2, 0.2, 0.9, 0.9);
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::none(),
            None,
        );
        assert_eq!(p, "You are Mia.\n\nDIRECTIVE");
    }

    #[test]
    fn scope_bond_emits_base_only() {
        let a = affinity_at(0.9, 0.5, 0.5, 0.9, 0.9); // CloseFriend / Beloved
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::bond(),
            None,
        );
        assert!(p.contains("close friends"));
        assert!(!p.contains("deeply in love"));
    }

    #[test]
    fn scope_chemistry_emits_clause_only() {
        let a = affinity_at(0.9, 0.2, 0.2, 0.9, 0.9);
        let p = build_voice_prompt(
            &genome(),
            "DIRECTIVE",
            None,
            Some(&a),
            AffinityScope::chemistry(),
            None,
        );
        assert!(!p.contains("close friends"));
        assert!(p.contains("deeply in love"));
    }

    #[test]
    fn relationship_line_flattens_axis_subsets_to_halves() {
        let a = affinity_at(0.0, 0.0, 0.0, 0.0, 0.0); // the file's existing fixture; any tiers work — the two half-lines always differ
        let warmth_only =
            AffinityScope::from_axes(&[eros_engine_core::scope::AffinityAxis::Warmth]);
        let trust_only = AffinityScope::from_axes(&[eros_engine_core::scope::AffinityAxis::Trust]);
        let bond_line = relationship_line(&a, AffinityScope::bond()).unwrap();
        let chem_line = relationship_line(&a, AffinityScope::chemistry()).unwrap();
        // One active axis injects exactly its half's full line.
        assert_eq!(relationship_line(&a, warmth_only).unwrap(), bond_line);
        assert_eq!(relationship_line(&a, trust_only).unwrap(), chem_line);
        // Mixed halves ⇒ the full two-half line.
        let mixed = AffinityScope::from_axes(&[
            eros_engine_core::scope::AffinityAxis::Warmth,
            eros_engine_core::scope::AffinityAxis::Trust,
        ]);
        assert_eq!(
            relationship_line(&a, mixed).unwrap(),
            relationship_line(&a, AffinityScope::full()).unwrap()
        );
    }

    #[test]
    fn relationship_line_names_the_negative_labels() {
        let hated = affinity_at(0.3, -0.5, -0.5, 0.0, 0.0);
        assert_eq!(
            relationship_line(&hated, AffinityScope::bond()).unwrap(),
            "You two harbor deep hostility toward each other; speak with cold contempt, a cutting edge, and no patience for niceties."
        );
        let disliked = affinity_at(0.3, -0.2, -0.2, 0.0, 0.0);
        assert_eq!(
            relationship_line(&disliked, AffinityScope::bond()).unwrap(),
            "You two do not get along; keep your tone cool, curt, and noticeably short on patience."
        );
        let resented = affinity_at(0.3, 0.0, 0.0, -0.3, -0.3);
        assert_eq!(
            relationship_line(&resented, AffinityScope::chemistry()).unwrap(),
            "Whatever romantic feeling once existed between you has turned sour, leaving an unsettled knot. Speak with a cool, faintly bitter undertone — prickly around tenderness, yet restrained rather than explosive."
        );
        // Tier −1 is nameless: it speaks as tier 1.
        assert_eq!(
            relationship_line(
                &affinity_at(0.3, -0.05, -0.05, -0.05, -0.05),
                AffinityScope::full()
            ),
            relationship_line(&affinity_at(0.3, 0.0, 0.0, 0.0, 0.0), AffinityScope::full())
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_streams_delta_then_done_and_persists(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3},\"id\":\"gen-v\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOICE", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task + mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        // delta(s) carry the text; terminal frame is Done; no Error.
        let text: String = frames
            .iter()
            .filter_map(|f| match f {
                ProtocolFrame::Delta { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "hi there");
        assert!(matches!(frames.last(), Some(ProtocolFrame::Done { .. })));
        assert!(!frames
            .iter()
            .any(|f| matches!(f, ProtocolFrame::Error { .. })));

        // Assistant row persisted on the voice channel.
        let (content, channel): (String, Option<String>) = sqlx::query_as(
            "SELECT content, channel FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(content, "hi there");
        assert_eq!(channel.as_deref(), Some("voice"));

        // Resolved scope audited on the assistant row.
        let scope_meta: serde_json::Value = sqlx::query_scalar(
            "SELECT metadata->'affinity_scope' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            scope_meta,
            serde_json::json!({
                "warmth": true, "trust": true, "intrigue": true,
                "intimacy": true, "patience": true, "tension": true
            })
        );

        let ms: Option<String> = sqlx::query_scalar(
            "SELECT metadata->>'memory_scope' FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            ms.as_deref(),
            Some("neutral_and_relationship"),
            "voice assistant rows now audit the resolved memory_scope"
        );
    }

    /// The voice reply's generation lands in the parent table under the
    /// turn's own session, and `chat_messages.generation_id` points at that
    /// same row. Voice rebinds `last_gen_id` after the candidate loop rather
    /// than inside it (the bespoke-arm pattern spec §4.3 calls out), so this
    /// checks the rebind actually wires up both halves of the link.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_voice_generation_is_recorded_and_linked(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        // The terminal chunk must carry an `id` — without one, record_generation
        // short-circuits on `generation_id: None` and there is nothing to assert.
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3},\"id\":\"gen-voice-1\",\"model\":\"primary\"}\n\ndata: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC2", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task + mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        assert!(
            !frames
                .iter()
                .any(|f| matches!(f, ProtocolFrame::Error { .. })),
            "unexpected error frame: {frames:?}"
        );

        let (task, sid): (String, Option<Uuid>) = sqlx::query_as(
            "SELECT task, session_id FROM engine.llm_generations \
             WHERE generation_id = 'gen-voice-1'",
        )
        .fetch_one(&pool)
        .await
        .expect("the voice reply must record its generation");
        assert_eq!(task, "chat_voice");
        assert_eq!(sid, Some(session_id), "the voice turn's session, not NULL");

        let stored: Option<String> = sqlx::query_scalar(
            "SELECT generation_id FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored.as_deref(), Some("gen-voice-1"));
    }

    /// Task 0 (affinity dead-row fix): `companion_affinity` is session-keyed
    /// and populated only by the text pipeline, so a voice-channel session's
    /// own `session_id` never has a row. The turn here runs on a voice
    /// session that has none of its own, while an earlier TEXT session for
    /// the same user × instance pair does — proving the relationship line
    /// resolves via the pair, not the (affinity-less) voice session_id.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_renders_relationship_line_from_text_session_affinity(
        pool: sqlx::PgPool,
    ) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"id\":\"gen-v\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();

        // A prior TEXT session for this pair, with its own affinity row —
        // fresh-seed defaults land on Acquaintance/Spark (bond ≈ chemistry ≈
        // 0.033, same tiers `fresh_affinity_gets_acquaintance_and_spark_line`
        // asserts on for those exact phrases).
        let text_session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'text') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        AffinityRepo { pool: &pool }
            .load_or_create(text_session_id, user_id, instance_id)
            .await
            .unwrap();

        // The voice session this turn actually runs on — no affinity row of
        // its own.
        let voice_session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, 'voice') RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(
                voice_session_id,
                "hello",
                "01J9000000000000000000VOIC7",
                None,
            )
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task + mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id: voice_session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        assert!(matches!(frames.last(), Some(ProtocolFrame::Done { .. })));
        assert!(!frames
            .iter()
            .any(|f| matches!(f, ProtocolFrame::Error { .. })));

        // The outbound system prompt must carry the relationship line
        // derived from the TEXT session's affinity row — proof the voice
        // path resolved it by pair, not by its own (nonexistent) row.
        let received = mock
            .received_requests()
            .await
            .expect("recording enabled by default");
        assert_eq!(received.len(), 1);
        let req_body = String::from_utf8_lossy(&received[0].body);
        assert!(
            req_body.contains("still getting to know each other"),
            "expected the bond relationship line in the outbound request; body={req_body}"
        );
        assert!(
            req_body.contains("faint, unspoken spark"),
            "expected the chemistry relationship line in the outbound request; body={req_body}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_empty_completion_is_error(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        // Metadata-only frame (no content delta) then a clean [DONE] — the
        // stream ends without ever producing text.
        let body = "\
data: {\"choices\":[{\"delta\":{}}],\"usage\":{\"prompt_tokens\":13,\"completion_tokens\":0,\"total_tokens\":13},\"id\":\"gen-e\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC3", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task + mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        // An empty completion must yield an Error frame, never a Done.
        assert!(
            frames
                .iter()
                .any(|f| matches!(f, ProtocolFrame::Error { .. })),
            "expected an Error frame, got {frames:?}"
        );
        assert!(
            !frames
                .iter()
                .any(|f| matches!(f, ProtocolFrame::Done { .. })),
            "must not emit Done on an empty completion; got {frames:?}"
        );

        // No assistant row persisted.
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            n, 0,
            "no assistant row should be persisted on empty completion"
        );

        // Design spec §4.5, Loss 2: the provider answered — it sent an id, a
        // model and usage — so the call was billed even though it produced no
        // content and this arm returns without persisting anything. The audit
        // row is the ONLY record of that spend, which is why `record_generation`
        // sits above the empty-accumulation return rather than after it.
        //
        // `usage` is asserted, not just the row's existence: the fix moves a
        // `let` as well as a call, and a move that leaves `usage_full` behind
        // still compiles and still writes a row — just an empty one.
        let (task, sid, usage): (String, Option<Uuid>, Option<serde_json::Value>) = sqlx::query_as(
            "SELECT task, session_id, usage FROM engine.llm_generations \
             WHERE generation_id = 'gen-e'",
        )
        .fetch_one(&pool)
        .await
        .expect("a metadata-only candidate was still billed and must record a row");
        assert_eq!(task, "chat_voice");
        assert_eq!(sid, Some(session_id));
        assert_eq!(
            usage
                .as_ref()
                .and_then(|u| u.get("prompt_tokens"))
                .and_then(|v| v.as_u64()),
            Some(13),
            "the usage must travel with the call, not be left behind by the move"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_falls_back_to_content_on_empty_primary(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;

        // First request (PRIMARY) — metadata-only + clean [DONE]: an empty
        // completion. Limited to one match so the SECOND request (the
        // fallback candidate) falls through to the content mock below.
        let empty_body = "\
data: {\"choices\":[{\"delta\":{}}],\"id\":\"gen-empty\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(empty_body, "text/event-stream"),
            )
            .up_to_n_times(1)
            .mount(&mock)
            .await;

        // Second request onward (the fallback candidate) — normal content.
        let content_body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3},\"id\":\"gen-backup\",\"model\":\"backup\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(content_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC4", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task configured with a fallback model, +
        // mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nfallback = [\"backup\"]\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        assert_eq!(resolved.fallback_model, vec!["backup".to_string()]);
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        // The empty PRIMARY must not surface as an error — the fallback
        // candidate's content wins: a Delta carrying "recovered", a terminal
        // Done, and no Error frame.
        let text: String = frames
            .iter()
            .filter_map(|f| match f {
                ProtocolFrame::Delta { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "recovered");
        assert!(matches!(frames.last(), Some(ProtocolFrame::Done { .. })));
        assert!(!frames
            .iter()
            .any(|f| matches!(f, ProtocolFrame::Error { .. })));

        // Assistant row persisted with the fallback's content.
        let (content, channel): (String, Option<String>) = sqlx::query_as(
            "SELECT content, channel FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(content, "recovered");
        assert_eq!(channel.as_deref(), Some("voice"));

        // Sanity: both candidates were actually hit (one empty, one content).
        let received = mock
            .received_requests()
            .await
            .expect("recording enabled by default");
        assert_eq!(received.len(), 2, "expected primary + fallback requests");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_skips_empty_content_history_rows(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3},\"id\":\"gen-v\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // A stray empty-content assistant row (e.g. a caption-less image turn
        // from a mixed session) landing BEFORE the voice user turn. It must be
        // skipped in the wire-message mapping, never sent upstream.
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'assistant', '')",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC2", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task + mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        // Stream still completes cleanly: delta(s) carry the text, terminal
        // frame is Done, no Error — the empty history row must not break the
        // turn.
        let text: String = frames
            .iter()
            .filter_map(|f| match f {
                ProtocolFrame::Delta { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "hi there");
        assert!(matches!(frames.last(), Some(ProtocolFrame::Done { .. })));
        assert!(!frames
            .iter()
            .any(|f| matches!(f, ProtocolFrame::Error { .. })));

        // The outgoing request body must NOT contain the empty-content row —
        // proof the skip guard actually dropped it from the wire mapping.
        let received = mock
            .received_requests()
            .await
            .expect("recording enabled by default");
        assert!(
            !received.is_empty(),
            "expected at least one upstream request"
        );
        for req in &received {
            let req_body = String::from_utf8_lossy(&req.body);
            assert!(
                !req_body.contains("\"content\":\"\""),
                "request body must not contain an empty-content message; body={req_body}",
            );
        }
    }

    /// Codex P2 (r5): the `Done` frame's usage must have deployment-hidden keys
    /// (e.g. `cost`) stripped, while the persisted assistant row keeps the FULL
    /// unfiltered usage — mirrors the text/replay paths' `filter_usage_keys` use.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_done_filters_hidden_usage_keys(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3,\"cost\":0.01},\"id\":\"gen-v\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC5", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task + mock OpenRouter, and `cost` configured
        // as a deployment-hidden usage key.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        state.config.openrouter_usage_hidden_keys =
            std::collections::HashSet::from(["cost".to_string()]);

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        let usage = frames
            .iter()
            .find_map(|f| match f {
                ProtocolFrame::Done { usage, .. } => Some(usage.clone()),
                _ => None,
            })
            .expect("a Done frame")
            .expect("usage present");
        assert!(
            usage.get("cost").is_none(),
            "cost must be stripped from the wire Done frame; got {usage}"
        );
        assert_eq!(usage["prompt_tokens"], 1);
        assert_eq!(usage["total_tokens"], 3);

        // The persisted audit keeps the FULL unfiltered usage, incl. `cost`.
        // Since B1 that lives in engine.llm_generations, reached from the
        // assistant row's generation_id — `openrouter_usage_hidden_keys`
        // filters the WIRE copy only, and this is what proves it.
        let persisted_usage: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT g.usage FROM engine.chat_messages m \
             JOIN engine.llm_generations g ON g.generation_id = m.generation_id \
             WHERE m.session_id = $1 AND m.role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let persisted_usage = persisted_usage.expect("usage persisted");
        assert_eq!(
            persisted_usage["cost"], 0.01,
            "DB row must keep the FULL unfiltered usage; got {persisted_usage}"
        );
    }

    /// Issue #188 item 1: `content_filter` is a mid-generation safety cut —
    /// the text is incomplete, so the voice path must mark the turn truncated
    /// exactly like `length` (parity with the text pipeline's handling).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_content_filter_finish_marks_truncated(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"cut short\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"content_filter\"}],\"id\":\"gen-cf\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC8", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        let truncated = frames
            .iter()
            .find_map(|f| match f {
                ProtocolFrame::Done { truncated, .. } => Some(*truncated),
                _ => None,
            })
            .expect("a Done frame");
        assert!(
            truncated,
            "content_filter finish must mark the voice turn truncated; frames={frames:?}"
        );
    }

    /// Codex P2 (r5): when a primary candidate emits terminal metadata (usage /
    /// generation_id / a `length` finish) but NO content and the loop falls
    /// through to a fallback, that abandoned metadata must never leak onto the
    /// fallback's successful reply.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_fallback_does_not_inherit_primary_metadata(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;

        // First request (PRIMARY) — metadata-only, a `length` finish, usage +
        // generation_id, but NO content: an empty completion that also happens
        // to carry terminal metadata. Limited to one match so the SECOND
        // request (the fallback candidate) falls through to the content mock.
        let primary_body = "\
data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":0,\"total_tokens\":9},\"id\":\"gen-primary\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(primary_body, "text/event-stream"),
            )
            .up_to_n_times(1)
            .mount(&mock)
            .await;

        // Second request onward (the fallback candidate) — plain content, no
        // usage/id/model of its own.
        let fallback_body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}]}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(fallback_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        // Seed persona + instance + session.
        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // Persist the user turn as the route would.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC6", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // State with a chat_voice task configured with a fallback model, +
        // mock OpenRouter.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nfallback = [\"backup\"]\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        assert_eq!(resolved.fallback_model, vec!["backup".to_string()]);
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        let text: String = frames
            .iter()
            .filter_map(|f| match f {
                ProtocolFrame::Delta { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "recovered");

        let done = frames
            .iter()
            .find_map(|f| match f {
                ProtocolFrame::Done {
                    truncated,
                    generation_id,
                    ..
                } => Some((*truncated, generation_id.clone())),
                _ => None,
            })
            .expect("a Done frame");
        assert!(
            !done.0,
            "truncated must not inherit the abandoned primary's `length` finish"
        );
        assert_ne!(
            done.1,
            Some("gen-primary".to_string()),
            "generation_id must not inherit the abandoned primary's id"
        );
        assert_eq!(
            done.1, None,
            "the successful fallback carried no generation_id of its own"
        );

        // The persisted row carries the fallback's content — proof the earlier
        // primary's abandoned metadata never reached persistence either.
        let content: String = sqlx::query_scalar(
            "SELECT content FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(content, "recovered");

        // Design spec §4.5, Loss 1: the abandoned primary streamed usage AND an
        // id, so it was billed. The drain at the top of the candidate loop gives
        // it a row of its own — nothing points at that row, and that is the
        // point: this table is the only trace the spend has.
        let (task, sid): (String, Option<Uuid>) = sqlx::query_as(
            "SELECT task, session_id FROM engine.llm_generations \
             WHERE generation_id = 'gen-primary'",
        )
        .fetch_one(&pool)
        .await
        .expect("the superseded primary candidate must still record its generation");
        assert_eq!(task, "chat_voice");
        assert_eq!(sid, Some(session_id));

        // ...and the served fallback must not have borrowed it. It carried no
        // id of its own, so the persisted row stores NULL.
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT generation_id FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            stored, None,
            "recording the abandoned candidate must not attribute it to the served reply"
        );
    }

    /// Spec §3 lists `chat_voice` as a `chat_messages` call site, and the
    /// migration guide tells consumers voice failures land there under
    /// `task: "chat_voice"`. The voice stream has no `final` frame, so the row
    /// is the ONLY home a recovered voice hop has.
    ///
    /// `524` is used by no other test in the suite; a `.bind()` swap between
    /// the two columns would put it on the gateway side and fail here.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_persists_the_hop_the_fallback_recovered_from(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;
        use wiremock::matchers::{body_string_contains, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;

        // Primary: the provider spoke. An llm_attempts entry, and the chain
        // then RECOVERS — nothing in the engine broke, so gateway_errors must
        // stay empty (spec §2.2's recovered-turn contrast).
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("voice-down"))
            .respond_with(
                ResponseTemplate::new(524)
                    .set_body_string(r#"{"error":{"code":524,"message":"a timeout occurred"}}"#),
            )
            .mount(&mock)
            .await;
        let ok_body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}],\"id\":\"gen-voice\",\"model\":\"voice-up\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .and(body_string_contains("voice-up"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(ok_body, "text/event-stream"),
            )
            .mount(&mock)
            .await;

        let user_id = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id).bind(user_id).fetch_one(&pool).await.unwrap();
        let session_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9000000000000000000VOIC7", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"voice-down\"\nfallback = [\"voice-up\"]\nmax_tokens = 100\nrecall = false\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );

        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::full(),
                memory_scope: MemoryScope::default(),
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;

        let text: String = frames
            .iter()
            .filter_map(|f| match f {
                ProtocolFrame::Delta { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "recovered", "the turn is served normally: {frames:?}");

        let (content, attempts, gateways): (
            String,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
        ) = sqlx::query_as(
            "SELECT content, llm_attempts, gateway_errors FROM engine.chat_messages \
             WHERE session_id = $1 AND role = 'assistant'",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(content, "recovered");
        let attempts = attempts.expect("the 524 hop must reach the row");
        assert_eq!(attempts[0]["http_status"], 524);
        assert_eq!(attempts[0]["task"], "chat_voice");
        assert_eq!(attempts[0]["model"], "voice-down");
        assert!(
            gateways.is_none(),
            "the chain did its job — nothing in the engine broke: {gateways:?}"
        );
    }

    // ─── bootstrap snapshot, end to end ─────────────────────────────────
    //
    // Shared scaffolding for the bootstrap e2e tests: one always-succeeding
    // mock, and a `run_bootstrap_turn` that mirrors the route (load the
    // session row → persist the user turn → drive the pipeline with that
    // row's metadata), so "the marker written by turn 1 is what turn 2 sees"
    // is exercised the way production reaches it.

    async fn bootstrap_mock() -> wiremock::MockServer {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        let body = "\
data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"id\":\"gen-b\",\"model\":\"primary\"}\n\n\
data: [DONE]\n\n";
        Mock::given(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_raw(body, "text/event-stream"),
            )
            .mount(&mock)
            .await;
        mock
    }

    async fn seed_instance(pool: &sqlx::PgPool, user_id: Uuid) -> Uuid {
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('V', 'You are V.', '{}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1, $2) RETURNING id",
        )
        .bind(genome_id)
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The pair's affinity, on a text session of its own: bond stays at tier
    /// 1, chemistry lands where `intimacy` / `tension` put it, last touched
    /// `days_ago` days back (so the read path's time decay applies).
    async fn seed_pair_affinity(
        pool: &sqlx::PgPool,
        user_id: Uuid,
        instance_id: Uuid,
        intimacy: f64,
        tension: f64,
        days_ago: i32,
    ) {
        let text_session = seed_session(pool, user_id, instance_id, "text").await;
        AffinityRepo { pool }
            .load_or_create(text_session, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.companion_affinity \
             SET intimacy = $2, tension = $3, updated_at = now() - make_interval(days => $4) \
             WHERE session_id = $1",
        )
        .bind(text_session)
        .bind(intimacy)
        .bind(tension)
        .bind(days_ago)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn seed_session(pool: &sqlx::PgPool, user_id: Uuid, instance_id: Uuid, ch: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, channel) \
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .bind(ch)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// A message `mins_ago` minutes old, so ordering is deterministic.
    async fn seed_message(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        mins_ago: i32,
    ) {
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, channel, sent_at) \
             VALUES ($1, $2, $3, 'voice', now() - make_interval(mins => $4))",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(mins_ago)
        .execute(pool)
        .await
        .unwrap();
    }

    /// A view of `user` read at `high`, its evidence dated `2026-12-{day}`.
    async fn seed_high(pool: &sqlx::PgPool, user_id: Uuid, category: &str, line: &str, day: u32) {
        let newest = Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap();
        seed_view(pool, user_id, category, line, Level::High, newest).await;
    }

    /// The views group of `lines` as it opens `[关于他]`.
    fn about_him(lines: &[&str]) -> String {
        let bullets: String = lines.iter().map(|l| format!("\n- {l}")).collect();
        format!("[关于他]\n{VIEWS_HEADER}{bullets}")
    }

    /// `metadata->'voice_bootstrap'`; `None` when the marker is absent.
    async fn read_marker(pool: &sqlx::PgPool, session_id: Uuid) -> Option<serde_json::Value> {
        sqlx::query_scalar(
            "SELECT metadata->'voice_bootstrap' FROM engine.chat_sessions WHERE id = $1",
        )
        .bind(session_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn last_request_body(mock: &wiremock::MockServer) -> serde_json::Value {
        let received = mock
            .received_requests()
            .await
            .expect("recording enabled by default");
        let last = received.last().expect("at least one upstream request");
        serde_json::from_slice(&last.body).expect("JSON request body")
    }

    fn system_prompt_of(body: &serde_json::Value) -> String {
        let m = &body["messages"][0];
        assert_eq!(
            m["role"], "system",
            "first wire message must be the system prompt"
        );
        m["content"].as_str().expect("system content").to_string()
    }

    fn bootstrap_state(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        sections: &str,
    ) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = false\n{sections}"
            ))
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        state
    }

    /// One turn, exactly as the route drives it, with `sections` beside the
    /// `chat_voice` block of the config.
    #[allow(clippy::too_many_arguments)]
    async fn run_configured_turn(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        session_id: Uuid,
        instance_id: Uuid,
        user_id: Uuid,
        client_msg_id: &str,
        memory_scope: MemoryScope,
        sections: &str,
    ) -> Vec<ProtocolFrame> {
        use futures_util::StreamExt;

        let repo = ChatRepo { pool };
        // The route loads the full session row (metadata included) BEFORE the
        // user insert and hands `metadata` to the pipeline — mirror that.
        let session = repo
            .get_session(session_id)
            .await
            .unwrap()
            .expect("session exists");
        let umid = match repo
            .insert_voice_user_message(session_id, "hello", client_msg_id, None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        let state = bootstrap_state(pool, mock, sections);
        let resolved = state.model_config.resolve_voice().unwrap();
        run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::none(),
                memory_scope,
                session_metadata: session.metadata,
            },
            resolved,
        )
        .collect()
        .await
    }

    /// A turn of a deployment with `[tasks.view_extraction]`.
    async fn run_bootstrap_turn(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        session_id: Uuid,
        instance_id: Uuid,
        user_id: Uuid,
        client_msg_id: &str,
        memory_scope: MemoryScope,
    ) -> Vec<ProtocolFrame> {
        run_configured_turn(
            pool,
            mock,
            session_id,
            instance_id,
            user_id,
            client_msg_id,
            memory_scope,
            &views_toml(""),
        )
        .await
    }

    /// The same turn on the `chat_voice` block alone.
    async fn run_bootstrap_turn_without_views(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        session_id: Uuid,
        instance_id: Uuid,
        user_id: Uuid,
        client_msg_id: &str,
        memory_scope: MemoryScope,
    ) -> Vec<ProtocolFrame> {
        run_configured_turn(
            pool,
            mock,
            session_id,
            instance_id,
            user_id,
            client_msg_id,
            memory_scope,
            "",
        )
        .await
    }

    fn assert_no_error_frame(frames: &[ProtocolFrame]) {
        assert!(
            !frames
                .iter()
                .any(|f| matches!(f, ProtocolFrame::Error { .. })),
            "a memory path must never emit an error frame; got {frames:?}"
        );
    }

    /// The call carries the text session's state at its first turn and
    /// re-sends the same state on later turns: a call does not advance it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_freezes_the_text_sessions_effects(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let text = seed_session(&pool, user_id, instance_id, "text").await;
        AffinityRepo { pool: &pool }
            .load_or_create(text, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - make_interval(mins => 5))",
        )
        .bind(text)
        .bind(serde_json::json!({"action": {"type": "give", "item": "cigarette", "quantity": 1, "response": "accept"}}))
        .execute(&pool)
        .await
        .unwrap();
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        for client_msg_id in ["01J9BODY0000000000000001", "01J9BODY0000000000000002"] {
            let frames = run_bootstrap_turn(
                &pool,
                &mock,
                session_id,
                instance_id,
                user_id,
                client_msg_id,
                MemoryScope::default(),
            )
            .await;
            assert_no_error_frame(&frames);
            let bs = frames
                .iter()
                .position(|f| matches!(f, ProtocolFrame::BodyState { .. }))
                .unwrap_or_else(|| panic!("{client_msg_id}: no body_state: {frames:?}"));
            let first_delta = frames
                .iter()
                .position(|f| matches!(f, ProtocolFrame::Delta { .. }))
                .expect("the reply streams");
            assert!(bs < first_delta);
            let ProtocolFrame::BodyState { effects, .. } = &frames[bs] else {
                unreachable!()
            };
            assert_eq!(effects, &vec![cigarette()], "{client_msg_id}");
        }

        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert_eq!(marker["effects"][0]["item"], "cigarette");
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            sys.contains("[身体状态]\n1 支烟，烟劲很足，正在劲头上"),
            "{sys}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_without_a_text_session_freezes_no_effects(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BODY0000000000000003",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        assert!(!frames
            .iter()
            .any(|f| matches!(f, ProtocolFrame::BodyState { .. })));
        let marker = read_marker(&pool, session_id)
            .await
            .expect("snapshot still freezes");
        assert_eq!(marker["effects"], serde_json::json!([]));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_bootstrap_freezes_carried_needs_only_with_the_judge(pool: sqlx::PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let text = seed_session(&pool, user_id, instance_id, "text").await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - make_interval(mins => 5))",
        )
        .bind(text)
        .bind(serde_json::json!({"needs": {"hunger": "high", "social": "high", "stamina": "low", "emotional": "high"}}))
        .execute(&pool)
        .await
        .unwrap();
        let voice = seed_session(&pool, user_id, instance_id, "voice").await;
        let (on, complete) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            true,
            true,
            None,
        )
        .await;
        assert!(complete);
        assert_eq!(on.needs, Some(wanting()));
        let (off, _) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            false,
            true,
            None,
        )
        .await;
        assert_eq!(off.needs, None);
    }

    async fn seed_arc(pool: &sqlx::PgPool, instance_id: Uuid, opening: &str, arc: &str) {
        sqlx::query(
            "INSERT INTO engine.relationship_arcs (instance_id, opening, arc, folded_through) \
             VALUES ($1, $2, $3, now())",
        )
        .bind(instance_id)
        .bind(opening)
        .bind(arc)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_bootstrap_carries_the_arc_only_with_the_relationship_layer(pool: sqlx::PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let voice = seed_session(&pool, user_id, instance_id, "voice").await;

        let (none_yet, complete) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            true,
            false,
            None,
        )
        .await;
        assert!(complete);
        assert_eq!(none_yet.story, None, "no arc row ⇒ no story");
        let (none_yet, _) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            true,
            true,
            None,
        )
        .await;
        assert_eq!(none_yet.story, None, "no arc row ⇒ no story");

        seed_arc(&pool, instance_id, "开场。", "弧线。").await;
        let (on, complete) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            true,
            true,
            None,
        )
        .await;
        assert!(complete);
        assert_eq!(on.story.as_deref(), Some("开场。\n弧线。"));
        let (off, complete) = assemble_bootstrap(
            &pool,
            user_id,
            instance_id,
            voice,
            InsightMode::Off,
            true,
            false,
            None,
        )
        .await;
        assert!(complete, "a skipped layer is still a success");
        assert_eq!(off.story, None, "relationship layer off ⇒ no story");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn assemble_bootstrap_reads_the_situation_with_the_relationship_layer_on(
        pool: sqlx::PgPool,
    ) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let voice = seed_session(&pool, user_id, instance_id, "voice").await;
        eros_engine_store::memory::MemoryRepo { pool: &pool }
            .upsert(
                eros_engine_store::memory::MemoryLayer::Relationship,
                voice,
                user_id,
                Some(instance_id),
                "在医院上夜班",
                &[0.5_f32; 512],
                Some("fact"),
                None,
            )
            .await
            .unwrap();

        for (relationship_on, expected) in [(true, vec!["- 在医院上夜班"]), (false, vec![])] {
            let (snapshot, complete) = assemble_bootstrap(
                &pool,
                user_id,
                instance_id,
                voice,
                InsightMode::Off,
                true,
                relationship_on,
                None,
            )
            .await;
            assert!(complete);
            assert_eq!(snapshot.situation, expected);
        }
    }

    /// The story freezes into the session marker on the first turn and reaches
    /// the prompt; a call whose first turn runs with the relationship layer off
    /// carries none.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_freezes_the_story_with_the_first_turn(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_arc(&pool, instance_id, "开场。", "弧线。").await;

        let with = seed_session(&pool, user_id, instance_id, "voice").await;
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            with,
            instance_id,
            user_id,
            "01J9STORY000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        let marker = read_marker(&pool, with).await.expect("marker written");
        assert_eq!(marker["story"], serde_json::json!("开场。\n弧线。"));
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains("[你们的故事]\n开场。\n弧线。"), "{sys}");

        // The arc moves on; the next turn of the same call still sends the
        // frozen text.
        sqlx::query(
            "UPDATE engine.relationship_arcs SET arc = '新的弧线。' WHERE instance_id = $1",
        )
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            with,
            instance_id,
            user_id,
            "01J9STORY000000000000002",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains("[你们的故事]\n开场。\n弧线。"), "{sys}");
        assert!(!sys.contains("新的弧线"), "{sys}");

        let without = seed_session(&pool, user_id, instance_id, "voice").await;
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            without,
            instance_id,
            user_id,
            "01J9STORY000000000000003",
            MemoryScope::NeutralOnly,
        )
        .await;
        assert_no_error_frame(&frames);
        let marker = read_marker(&pool, without).await.expect("marker written");
        assert_eq!(marker["story"], serde_json::Value::Null);
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(!sys.contains("[你们的故事]"), "{sys}");
    }

    /// First turn freezes the snapshot into `metadata.voice_bootstrap` and
    /// injects it: views at the default (Neutral) tier + the previous
    /// call's tail.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_first_turn_freezes_and_injects_bootstrap(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;

        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        seed_high(&pool, user_id, "love", "用户在感情里先说出口", 6).await;

        // A previous call (sibling voice session) with a two-message tail.
        let sibling = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_message(&pool, sibling, "user", "你好", 20).await;
        seed_message(&pool, sibling, "assistant", "嗨呀", 19).await;

        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        // Frozen in the session row, RENDERED.
        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert!(
            marker.get("insights").is_none(),
            "no profile bullet is frozen; got {marker}"
        );
        assert_eq!(
            marker["views"],
            serde_json::json!([{"category": "values", "line": "用户看重说到做到"}]),
            "default scope ⇒ Neutral tier (no love view); got {marker}"
        );
        assert_eq!(marker["views_chars"], serde_json::json!(600));
        assert_eq!(
            marker["prev_call"],
            serde_json::json!("用户：你好\n她：嗨呀")
        );
        assert_eq!(marker["prev_session_id"], serde_json::json!(sibling));
        assert!(
            marker["created_at"].is_string(),
            "created_at recorded: {marker}"
        );

        // …and injected into this very turn's system prompt.
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            sys.contains(&about_him(&["用户看重说到做到"])),
            "views group missing: {sys}"
        );
        assert!(
            sys.contains("[上次通话]\n用户：你好\n她：嗨呀"),
            "prev-call sub-block missing: {sys}"
        );
        assert!(
            !sys.contains("先说出口"),
            "Neutral tier must not leak a love view: {sys}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_voice_turn_of_an_erased_user_replies_and_stores_no_bootstrap(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        eros_engine_store::erasure::ErasureRepo { pool: &pool }
            .erase_user(user_id)
            .await
            .unwrap();

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOTERASED0000000001",
            MemoryScope::default(),
        )
        .await;

        assert_no_error_frame(&frames);
        assert!(
            frames
                .iter()
                .any(|f| matches!(f, ProtocolFrame::Delta { .. })),
            "{frames:?}"
        );
        assert_eq!(read_marker(&pool, session_id).await, None);
    }

    /// Freeze a marker holding a `values` view and a `kink` view into the
    /// session's `metadata`, and return it.
    async fn freeze_intimate_marker(pool: &sqlx::PgPool, session_id: Uuid) -> serde_json::Value {
        let views = [("values", "用户甲"), ("kink", "用户丙")];
        let marker = serde_json::to_value(with_views(snapshot(&[], None), 600, &views)).unwrap();
        ChatRepo { pool }
            .set_voice_bootstrap(session_id, &marker)
            .await
            .unwrap();
        marker
    }

    /// Voice gates on the decayed affinity, as text does: a pair at chemistry
    /// tier 4 on its stored row, idle for a month, has dropped to tier 3.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_gate_reads_decayed_affinity(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        freeze_intimate_marker(&pool, session_id).await;
        // Stored chemistry (0.6 + 0.7) / 2 = 0.65 → tier 4; thirty days of
        // tension decay (0.005/day) leave (0.6 + 0.55) / 2 = 0.575 → tier 3.
        seed_pair_affinity(&pool, user_id, instance_id, 0.6, 0.7, 30).await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9GATE00000000000000003",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains("用户甲"), "{sys}");
        assert!(!sys.contains("用户丙"), "{sys}");
    }

    /// The snapshot is frozen: a later turn re-injects the stored strings and
    /// never re-reads (or rewrites) live insight data.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_second_turn_reuses_frozen_snapshot(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        let first = read_marker(&pool, session_id)
            .await
            .expect("marker written");

        // Live data moves on mid-call — and must NOT reach the prompt.
        seed_high(&pool, user_id, "values", "用户后来才说的话", 6).await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000002",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);

        let second = read_marker(&pool, session_id)
            .await
            .expect("marker still there");
        assert_eq!(second, first, "the snapshot must never be rewritten");

        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            sys.contains(&about_him(&["用户看重说到做到"])),
            "frozen view missing: {sys}"
        );
        assert!(
            !sys.contains("用户后来才说的话"),
            "a later view must not reach a later turn: {sys}"
        );
    }

    /// The `rows_affected == 0` branch of `set_voice_bootstrap`: this turn
    /// lost the write race to a concurrent first turn. Simulated
    /// deterministically — the "winner's" snapshot is written directly
    /// (distinguishable content) BEFORE the turn runs, and the turn is driven
    /// with a STALE `session_metadata: {}` (exactly what a race loser
    /// observed before the winner's write landed), so `plan_bootstrap` still
    /// decides `Assemble` and this turn builds its OWN (different, from live
    /// `user_views`) snapshot before losing the write. The loser must
    /// reload and inject the WINNER's stored snapshot, not its own.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_race_loser_injects_winners_stored_snapshot(pool: sqlx::PgPool) {
        use futures_util::StreamExt;

        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;

        // What this turn's OWN live assembly would produce, had it not lost
        // the race — must NOT reach the wire prompt.
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;

        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        // The concurrent winner's already-frozen snapshot, written directly.
        let winner_snapshot = serde_json::json!({
            "views": [{"category": "values", "line": "来自DB胜者的观念"}],
            "views_chars": 600,
            "prev_call": null,
            "prev_session_id": null,
            "created_at": Utc::now(),
        });
        let repo = ChatRepo { pool: &pool };
        let rows = repo
            .set_voice_bootstrap(session_id, &winner_snapshot)
            .await
            .unwrap();
        assert_eq!(rows, 1, "the winner's own write must succeed");

        let umid = match repo
            .insert_voice_user_message(session_id, "hello", "01J9BOOTRACE0000000001", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        let state = bootstrap_state(&pool, &mock, &views_toml(""));
        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: "hello".into(),
                affinity_scope: AffinityScope::none(),
                memory_scope: MemoryScope::default(),
                // The stale read a race loser actually saw: the marker isn't
                // in it yet, even though the winner already wrote it to the
                // DB by the time THIS turn's write races and loses.
                session_metadata: serde_json::json!({}),
            },
            resolved,
        )
        .collect()
        .await;
        assert_no_error_frame(&frames);

        // (a) wire prompt carries the DB winner's content, never the loser's
        // own locally-assembled views.
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            sys.contains(&about_him(&["来自DB胜者的观念"])),
            "winner's stored snapshot missing from wire prompt: {sys}"
        );
        assert!(
            !sys.contains("用户看重说到做到"),
            "loser's own locally-assembled snapshot leaked into the wire prompt: {sys}"
        );

        // (b) the DB marker is unchanged after the turn — the loser's write
        // was a no-op, and the reload path never rewrites it either.
        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker present");
        assert_eq!(
            marker, winner_snapshot,
            "the winner's snapshot must survive the loser's turn untouched"
        );
    }

    /// No previous call ⇒ views-only snapshot, no `[上次通话]` label.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_bootstrap_without_sibling_is_views_only(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert!(marker.get("insights").is_none());
        assert_eq!(marker["prev_call"], serde_json::Value::Null);
        assert_eq!(marker["prev_session_id"], serde_json::Value::Null);

        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains(&about_him(&["用户看重说到做到"])), "{sys}");
        assert!(!sys.contains("[上次通话]"), "no sibling ⇒ no tail: {sys}");
    }

    /// Sibling selection: never this session, never a text session.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_bootstrap_sibling_skips_current_and_text_sessions(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;

        // The real previous call — oldest of the three, so "most recently
        // active" alone would NOT pick it.
        let voice_sibling = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_message(&pool, voice_sibling, "user", "语音上次内容", 30).await;

        // A text session for the same pair, more recently active.
        let text_session = seed_session(&pool, user_id, instance_id, "text").await;
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '文字会话内容', now() - interval '5 minutes')",
        )
        .bind(text_session)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE engine.chat_sessions SET last_active_at = now() WHERE id = $1")
            .bind(text_session)
            .execute(&pool)
            .await
            .unwrap();

        // The session being bootstrapped, with prior content of its own.
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_message(&pool, session_id, "user", "当前会话内容", 1).await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert_eq!(marker["prev_session_id"], serde_json::json!(voice_sibling));
        let prev = marker["prev_call"].as_str().expect("a transcript");
        assert_eq!(prev, "用户：语音上次内容");
        assert!(
            !prev.contains("文字会话内容"),
            "text session leaked: {prev}"
        );
        assert!(!prev.contains("当前会话内容"), "self quoted: {prev}");
    }

    /// `memory_scope: "none"` on the FIRST turn ⇒ no views part, frozen for
    /// the whole call (a later turn asking for `full` still gets none).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_memory_scope_none_freezes_snapshot_without_views(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let sibling = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_message(&pool, sibling, "user", "你好", 20).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::None,
        )
        .await;
        assert_no_error_frame(&frames);

        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert_eq!(
            marker["views"],
            serde_json::json!([]),
            "InsightMode::Off ⇒ empty part, still a written marker; got {marker}"
        );
        assert_eq!(marker["prev_call"], serde_json::json!("用户：你好"));
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            !sys.contains("[关于他]"),
            "scope none injected views: {sys}"
        );
        assert!(
            sys.contains("[上次通话]"),
            "prev call still injected: {sys}"
        );

        // Turn 2 asks for Full — the frozen snapshot still wins.
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000002",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            !sys.contains("用户看重说到做到"),
            "the first turn's scope decides the whole call: {sys}"
        );
    }

    /// The in-session window is 8 messages — asserted on the wire request.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_history_window_is_eight(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        // 10 prior messages, oldest first; the turn's own user row makes 11.
        for i in 0..10i32 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            seed_message(&pool, session_id, role, &format!("m{i}"), 20 - i).await;
        }

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        let body = last_request_body(&mock).await;
        let msgs = body["messages"].as_array().expect("messages array");
        assert_eq!(
            msgs.len(),
            9,
            "system + VOICE_HISTORY_WINDOW(8) messages; got {}",
            serde_json::to_string(&body["messages"]).unwrap()
        );
        assert_eq!(msgs[0]["role"], "system");
        let wire: Vec<&str> = msgs[1..]
            .iter()
            .map(|m| m["content"].as_str().unwrap())
            .collect();
        assert_eq!(
            wire,
            vec!["m3", "m4", "m5", "m6", "m7", "m8", "m9", "hello"]
        );
    }

    /// The wire history must be anchored at the turn's own user row: a row
    /// landing between persist and fetch (here seeded with a future
    /// timestamp) must not trail the driving row in the prompt — the model
    /// answers whatever comes last.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_anchors_history_at_the_driving_row(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        seed_message(&pool, session_id, "user", "m0", 20).await;
        seed_message(&pool, session_id, "assistant", "m1", 19).await;
        // Newer than the driving row run_bootstrap_turn is about to persist.
        seed_message(&pool, session_id, "user", "插队消息", -1).await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000002",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        let body = last_request_body(&mock).await;
        let msgs = body["messages"].as_array().expect("messages array");
        let wire: Vec<&str> = msgs[1..]
            .iter()
            .map(|m| m["content"].as_str().unwrap())
            .collect();
        assert_eq!(
            wire.last().copied(),
            Some("hello"),
            "the turn's own user row must be the newest wire message: {wire:?}"
        );
        assert!(
            !wire.contains(&"插队消息"),
            "rows newer than the driving row must not enter the wire history: {wire:?}"
        );
    }

    /// A marker that is present but unreadable: inject nothing, degrade with a
    /// warn, and NEVER overwrite it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_malformed_bootstrap_marker_is_never_rewritten(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let sibling = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_message(&pool, sibling, "user", "你好", 20).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        sqlx::query(
            "UPDATE engine.chat_sessions \
             SET metadata = '{\"voice_bootstrap\": \"garbage\"}'::jsonb WHERE id = $1",
        )
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        assert_eq!(
            read_marker(&pool, session_id).await,
            Some(serde_json::json!("garbage")),
            "a write-once snapshot must never be clobbered, not even when unreadable"
        );
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(!sys.contains("[关于他]"), "{sys}");
        assert!(!sys.contains("[上次通话]"), "{sys}");
    }

    /// A failed part leaves the marker unwritten so the NEXT turn retries.
    /// The views read is broken by renaming its table out from under the
    /// query (each `sqlx::test` gets its own database), then restored.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_failed_bootstrap_part_retries_next_turn(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let sibling = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_message(&pool, sibling, "user", "你好", 20).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        sqlx::query("ALTER TABLE engine.user_views RENAME TO user_views_broken")
            .execute(&pool)
            .await
            .unwrap();
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        assert_eq!(
            read_marker(&pool, session_id).await,
            None,
            "a partial assembly must not freeze the snapshot"
        );
        // The part that DID load is still injected this turn.
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains("[上次通话]\n用户：你好"), "{sys}");
        assert!(!sys.contains("[关于他]"), "{sys}");

        sqlx::query("ALTER TABLE engine.user_views_broken RENAME TO user_views")
            .execute(&pool)
            .await
            .unwrap();
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000002",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);

        let marker = read_marker(&pool, session_id)
            .await
            .expect("the retry wrote the marker");
        assert_eq!(
            marker["views"],
            serde_json::json!([{"category": "values", "line": "用户看重说到做到"}])
        );
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains(&about_him(&["用户看重说到做到"])), "{sys}");
    }

    /// A failed effects read leaves the marker unwritten so the NEXT turn
    /// retries (spec 2026-10-12-given-item-lingering-effects-design.md §8).
    /// Only the effects part is broken: it reads `companion_affinity` through
    /// `load_latest_for_pair`, while the turn's own affinity read degrades to
    /// `None` without failing the turn.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_failed_effects_read_leaves_the_marker_unwritten(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let text = seed_session(&pool, user_id, instance_id, "text").await;
        AffinityRepo { pool: &pool }
            .load_or_create(text, user_id, instance_id)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, now() - make_interval(mins => 5))",
        )
        .bind(text)
        .bind(serde_json::json!({"action": {"type": "give", "item": "cigarette", "quantity": 1, "response": "accept"}}))
        .execute(&pool)
        .await
        .unwrap();
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        sqlx::query("ALTER TABLE engine.companion_affinity RENAME TO companion_affinity_hidden")
            .execute(&pool)
            .await
            .unwrap();
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BODY0000000000000004",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        assert_eq!(
            read_marker(&pool, session_id).await,
            None,
            "a failed effects read must not freeze the snapshot"
        );

        sqlx::query("ALTER TABLE engine.companion_affinity_hidden RENAME TO companion_affinity")
            .execute(&pool)
            .await
            .unwrap();
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BODY0000000000000005",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        let marker = read_marker(&pool, session_id)
            .await
            .expect("the retry wrote the marker");
        assert_eq!(marker["effects"][0]["item"], "cigarette");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_bootstrap_freezes_the_views_the_scope_admits(pool: sqlx::PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let voice = seed_session(&pool, user_id, instance_id, "voice").await;
        for (category, line, level, day) in [
            ("values", "用户甲", Level::High, 5),
            ("kink", "用户丙", Level::High, 4),
            ("love", "用户乙", Level::Mid, 6),
            ("life", "用户丁", Level::Low, 7),
        ] {
            let newest = Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap();
            seed_view(&pool, user_id, category, line, level, newest).await;
        }
        let settings = views_state(pool.clone())
            .model_config
            .view_settings()
            .unwrap();

        let full: &[(&str, &str)] = &[
            ("values", "用户甲"),
            ("kink", "用户丙"),
            ("love", "似乎：用户乙"),
        ];
        for (mode, expected) in [
            (InsightMode::Neutral, &full[..1]),
            (InsightMode::Full, full),
            (InsightMode::Off, &[]),
        ] {
            for section in [Some(&settings), None] {
                let (snapshot, complete) = assemble_bootstrap(
                    &pool,
                    user_id,
                    instance_id,
                    voice,
                    mode,
                    false,
                    false,
                    section,
                )
                .await;
                assert!(complete);
                let frozen: Vec<(&str, &str)> = snapshot
                    .views
                    .iter()
                    .map(|v| (v.category.as_str(), v.line.as_str()))
                    .collect();
                let read = section.is_some() && mode != InsightMode::Off;
                assert_eq!(frozen, if read { expected } else { &[] }, "{mode:?}");
                assert_eq!(snapshot.views_chars, if read { 600 } else { 0 }, "{mode:?}");
            }
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_call_without_the_section_freezes_no_view(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        let frames = run_bootstrap_turn_without_views(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9VIEW0000000000000001",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);
        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert_eq!(marker["views"], serde_json::json!([]));
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(!sys.contains("[关于他]"), "{sys}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_kink_view_enters_the_call_when_chemistry_reaches_tier_four(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "kink", "用户丙", 5).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_pair_affinity(&pool, user_id, instance_id, 0.1, 0.1, 0).await;

        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9VIEW0000000000000002",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);
        let marker = read_marker(&pool, session_id)
            .await
            .expect("marker written");
        assert_eq!(
            marker["views"],
            serde_json::json!([{"category": "kink", "line": "用户丙"}])
        );
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(!sys.contains("用户丙"), "{sys}");

        sqlx::query(
            "UPDATE engine.companion_affinity SET intimacy = 0.7, tension = 0.7 \
             WHERE instance_id = $1",
        )
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9VIEW0000000000000003",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);
        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains(&about_him(&["用户丙"])), "{sys}");
    }

    // ─── per-turn recall, end to end ────────────────────────────────────
    //
    // The embedding leg is mocked by pointing `[tasks.embedding]` at a custom
    // `[providers.<name>]` OpenAI-compatible endpoint served by a SECOND
    // wiremock server — exactly how a deployment wires a self-hosted embedding
    // provider, and the same wire `EmbedHttpClient` speaks in production.
    // Every test below installs that router, so nothing here can reach the
    // real Voyage endpoint; a "zero embedding calls" assertion is then a
    // genuine request count on a live mock, not an absence of configuration.
    //
    // The pre-existing voice e2e tests above stay network-free a different
    // way: their `[tasks.chat_voice]` config carries `recall = false`, so the
    // gate closes before `state.embed` (a Voyage router) is ever touched.

    /// 512-dim unit vector — a query embedded at the same seed is the exact
    /// nearest neighbour of a row stored at it.
    fn unit_embedding(seed: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; 512];
        v[seed % 512] = 1.0;
        v
    }

    /// A wiremock server standing in for the embeddings provider.
    async fn embed_mock(status: u16, delay: Option<Duration>) -> wiremock::MockServer {
        use wiremock::matchers::path as wm_path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let mut tpl = ResponseTemplate::new(status);
        if status == 200 {
            tpl = tpl.set_body_json(
                serde_json::json!({ "data": [ { "embedding": unit_embedding(1) } ] }),
            );
        }
        if let Some(d) = delay {
            tpl = tpl.set_delay(d);
        }
        Mock::given(wm_path("/v1/embeddings"))
            .respond_with(tpl)
            .mount(&server)
            .await;
        server
    }

    /// An `EmbeddingRouter` whose read backend is `embed_mock`, built through
    /// the production `from_config_with` path (custom provider + its
    /// `<NAME>_API_KEY`).
    fn embed_router(uri: &str) -> eros_engine_llm::embedding::EmbeddingRouter {
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{uri}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n"
        ))
        .expect("embedding provider config parses");
        eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&cfg, |k| {
            (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
        })
        .expect("mock embedding router builds")
    }

    async fn embed_hits(embed: &wiremock::MockServer) -> usize {
        embed
            .received_requests()
            .await
            .expect("recording enabled by default")
            .len()
    }

    /// [`seed_recallable_memory_rows`] plus a pair affinity at chemistry tier
    /// 2, high enough for the recall gate to let one profile row per category
    /// through while every relationship line still reads as just-met.
    async fn seed_recallable_memories(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
    ) {
        seed_recallable_memory_rows(pool, session_id, user_id, instance_id).await;
        seed_pair_affinity(pool, user_id, instance_id, 0.2, 0.2, 0).await;
    }

    /// One categorised profile row + one relationship row, both stored at
    /// `unit_embedding(1)` — the vector `embed_mock` hands back.
    async fn seed_recallable_memory_rows(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
    ) {
        use eros_engine_store::memory::{MemoryLayer, MemoryRepo};
        let repo = MemoryRepo { pool };
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "喜欢在东京散步",
            &unit_embedding(1),
            Some("preference"),
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "上次约好一起去东京",
            &unit_embedding(1),
            None,
            None,
        )
        .await
        .unwrap();
    }

    /// Knobs for one recall e2e turn.
    struct RecallTurnOpts<'a> {
        client_msg_id: &'a str,
        /// The utterance — also the recall query text.
        content: &'a str,
        memory_scope: MemoryScope,
        affinity_scope: AffinityScope,
        /// `[tasks.chat_voice] recall = …`
        recall: bool,
        /// Appended to the turn's model config.
        extra_toml: &'a str,
    }

    impl Default for RecallTurnOpts<'_> {
        fn default() -> Self {
            Self {
                client_msg_id: "01J9RECALL000000000000001",
                // 6 alphanumeric chars — comfortably past the backchannel floor.
                content: "带我去东京吧",
                memory_scope: MemoryScope::default(),
                affinity_scope: AffinityScope::none(),
                recall: true,
                extra_toml: "",
            }
        }
    }

    /// One voice turn, driven the way the route drives it, with BOTH the chat
    /// and the embedding provider mocked.
    async fn run_recall_turn(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        embed: &wiremock::MockServer,
        session_id: Uuid,
        instance_id: Uuid,
        user_id: Uuid,
        opts: RecallTurnOpts<'_>,
    ) -> Vec<ProtocolFrame> {
        use eros_engine_llm::model_config::ModelConfig;
        use futures_util::StreamExt;

        let repo = ChatRepo { pool };
        let session = repo
            .get_session(session_id)
            .await
            .unwrap()
            .expect("session exists");
        let umid = match repo
            .insert_voice_user_message(session_id, opts.content, opts.client_msg_id, None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(&format!(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = {}\n{}",
                opts.recall, opts.extra_toml
            ))
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        state.embed = Arc::new(embed_router(&embed.uri()));

        let resolved = state.model_config.resolve_voice().unwrap();
        run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: opts.content.to_string(),
                affinity_scope: opts.affinity_scope,
                memory_scope: opts.memory_scope,
                session_metadata: session.metadata,
            },
            resolved,
        )
        .collect()
        .await
    }

    fn assert_streamed_hi(frames: &[ProtocolFrame]) {
        let text: String = frames
            .iter()
            .filter_map(|f| match f {
                ProtocolFrame::Delta { content, .. } => Some(content.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "hi", "the reply must still stream; got {frames:?}");
        assert!(matches!(frames.last(), Some(ProtocolFrame::Done { .. })));
        assert_no_error_frame(frames);
    }

    fn assert_no_recall_block(sys: &str) {
        assert!(
            !sys.contains("[user_profile]"),
            "recall block present: {sys}"
        );
        assert!(
            !sys.contains("[relationship_memories]"),
            "recall block present: {sys}"
        );
        // …and never the text path's placeholders in its place.
        assert!(!sys.contains("（刚认识，还不了解他）"), "{sys}");
        assert!(!sys.contains("（还没有专属记忆，慢慢来）"), "{sys}");
    }

    /// A call frozen in the full scope by a pair at chemistry tier 4, with one
    /// ungated view and one `kink` view: the session and the pair it is for.
    async fn freeze_full_scope_views(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
    ) -> (Uuid, Uuid, Uuid) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(pool, user_id).await;
        seed_high(pool, user_id, "values", "用户看重说到做到", 6).await;
        seed_high(pool, user_id, "kink", "用户喜欢被命令", 5).await;
        seed_pair_affinity(pool, user_id, instance_id, 0.7, 0.7, 0).await;
        let session_id = seed_session(pool, user_id, instance_id, "voice").await;
        let frames = run_bootstrap_turn(
            pool,
            mock,
            session_id,
            instance_id,
            user_id,
            "01J9SCOPE0000000000000001",
            MemoryScope::Full,
        )
        .await;
        assert_no_error_frame(&frames);
        let sys = system_prompt_of(&last_request_body(mock).await);
        assert!(
            sys.contains(&about_him(&["用户看重说到做到", "用户喜欢被命令"])),
            "{sys}"
        );
        (session_id, instance_id, user_id)
    }

    /// The prompt of a second turn of the call, in `memory_scope`.
    async fn later_turn_prompt(
        pool: &sqlx::PgPool,
        mock: &wiremock::MockServer,
        (session_id, instance_id, user_id): (Uuid, Uuid, Uuid),
        memory_scope: MemoryScope,
    ) -> String {
        let frames = run_bootstrap_turn(
            pool,
            mock,
            session_id,
            instance_id,
            user_id,
            "01J9SCOPE0000000000000002",
            memory_scope,
        )
        .await;
        assert_no_error_frame(&frames);
        system_prompt_of(&last_request_body(mock).await)
    }

    /// `views_toml` with `[tasks.view_extraction.injection]`, `lift_max` 0.
    fn injection_toml(base_max: f64, min_sources: u32) -> String {
        views_toml(&format!(
            "[tasks.view_extraction.injection]\nbase_max = {base_max:?}\n\
             lift_max = 0.0\nmin_sources = {min_sources}\n"
        ))
    }

    /// Both chemistry axes of the pair: 1.0 is the top rung, -0.3 the lowest.
    async fn set_chemistry(pool: &sqlx::PgPool, user_id: Uuid, value: f64) {
        sqlx::query(
            "UPDATE engine.companion_affinity SET intimacy = $2, tension = $2 \
             WHERE user_id = $1",
        )
        .bind(user_id)
        .bind(value)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3,
    /// §5.4: the call freezes what its persona may read and what wins its one
    /// roll, and every turn sends that.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_call_rolls_its_eligible_views_once_at_the_freeze(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        for (first_chem, later_chem, min_sources, sent) in [
            (1.0, -0.3, 2, true),
            (-0.3, 1.0, 2, false),
            // Held by two personas, neither of them the call's.
            (1.0, 1.0, 3, false),
        ] {
            let user_id = Uuid::new_v4();
            let instance_id = seed_instance(&pool, user_id).await;
            seed_high(&pool, user_id, "values", "用户看重说到做到", 6).await;
            seed_pair_affinity(&pool, user_id, instance_id, first_chem, first_chem, 0).await;
            let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
            let case = format!("{first_chem} {min_sources}");
            let mut first: Option<(String, serde_json::Value)> = None;
            for (chem, client_msg_id) in [
                (first_chem, "01J9CHANCE000000000000001"),
                (later_chem, "01J9CHANCE000000000000002"),
            ] {
                set_chemistry(&pool, user_id, chem).await;
                let frames = run_configured_turn(
                    &pool,
                    &mock,
                    session_id,
                    instance_id,
                    user_id,
                    client_msg_id,
                    MemoryScope::Full,
                    &injection_toml(1.0, min_sources),
                )
                .await;
                assert_no_error_frame(&frames);
                let sys = system_prompt_of(&last_request_body(&mock).await);
                let marker = read_marker(&pool, session_id).await.expect("frozen");
                assert_eq!(
                    sys.contains(&about_him(&["用户看重说到做到"])),
                    sent,
                    "{case}: {sys}"
                );
                assert_eq!(sys.contains("[关于他]"), sent, "{case}: {sys}");
                assert_eq!(
                    marker["views"].as_array().unwrap().len(),
                    usize::from(sent),
                    "{case}"
                );
                match &first {
                    // No affinity line and no recall here: the whole prompt
                    // is the prefix.
                    Some(first) => assert_eq!((&sys, &marker), (&first.0, &first.1), "{case}"),
                    None => first = Some((sys, marker)),
                }
            }
        }
    }

    /// The roll is over the lines the first turn would send: one the budget
    /// leaves out is not frozen.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_call_freezes_only_lines_its_first_turn_chose(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        // Either line fits the smallest budget the section takes; not both.
        let (newer, older) = ("甲".repeat(40), "乙".repeat(40));
        seed_high(&pool, user_id, "values", &newer, 6).await;
        seed_high(&pool, user_id, "values", &older, 5).await;
        seed_pair_affinity(&pool, user_id, instance_id, 1.0, 1.0, 0).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        let frames = run_configured_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9CHANCE000000000000001",
            MemoryScope::Full,
            &injection_toml(1.0, 2).replace("prompt_chars = 600", "prompt_chars = 65"),
        )
        .await;
        assert_no_error_frame(&frames);
        let marker = read_marker(&pool, session_id).await.expect("frozen");
        assert_eq!(
            marker["views"],
            serde_json::json!([{ "category": "values", "line": newer }])
        );
    }

    /// A snapshot frozen with no injection table is sent as it is: no roll, no
    /// source rule.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_snapshot_frozen_without_the_table_is_sent_unrolled(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 6).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        for (toml, client_msg_id) in [
            (views_toml(""), "01J9CHANCE000000000000001"),
            (injection_toml(0.0, 9), "01J9CHANCE000000000000002"),
        ] {
            let frames = run_configured_turn(
                &pool,
                &mock,
                session_id,
                instance_id,
                user_id,
                client_msg_id,
                MemoryScope::Full,
                &toml,
            )
            .await;
            assert_no_error_frame(&frames);
            let sys = system_prompt_of(&last_request_body(&mock).await);
            assert!(sys.contains(&about_him(&["用户看重说到做到"])), "{sys}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_frozen_kink_view_does_not_render_in_a_neutral_turn(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let call = freeze_full_scope_views(&pool, &mock).await;
        let sys = later_turn_prompt(&pool, &mock, call, MemoryScope::NeutralAndRelationship).await;
        assert!(sys.contains(&about_him(&["用户看重说到做到"])), "{sys}");
        assert!(!sys.contains("用户喜欢被命令"), "{sys}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_with_the_profile_off_renders_no_views(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let call = freeze_full_scope_views(&pool, &mock).await;
        let sys = later_turn_prompt(&pool, &mock, call, MemoryScope::None).await;
        assert!(!sys.contains(VIEWS_HEADER), "{sys}");
        assert!(!sys.contains("[关于他]"), "{sys}");
        assert!(!sys.contains("用户看重说到做到"), "{sys}");
    }

    /// A frozen view and a recalled profile row with the same words: the turn
    /// sends it once, in the views group.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_recalled_line_equal_to_a_frozen_view_is_dropped_on_a_voice_turn(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;
        let marker = serde_json::to_value(with_views(
            snapshot(&[], None),
            600,
            &[("values", "喜欢在东京散步")],
        ))
        .unwrap();
        ChatRepo { pool: &pool }
            .set_voice_bootstrap(session_id, &marker)
            .await
            .unwrap();

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts::default(),
        )
        .await;
        assert_streamed_hi(&frames);

        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains(&about_him(&["喜欢在东京散步"])), "{sys}");
        assert_eq!(sys.matches("喜欢在东京散步").count(), 1, "{sys}");
        assert!(
            sys.contains("[relationship_memories]\n- 上次约好一起去东京"),
            "{sys}"
        );
    }

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.2: a
    /// voice turn rolls the shared rows its recall chose, never the raw lines.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_voice_turn_shows_a_shared_row_by_chance(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        for (lift_max, fame, shown) in [(0.0, None, false), (1.0, Some(1.0), true)] {
            let user_id = Uuid::new_v4();
            let instance_id = seed_instance(&pool, user_id).await;
            let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
            seed_recallable_memories(&pool, session_id, user_id, instance_id).await;
            if let Some(fame) = fame {
                sqlx::query("INSERT INTO engine.user_metadata (user_id, fame) VALUES ($1, $2)")
                    .bind(user_id)
                    .bind(fame)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            let extra_toml = format!(
                "[tasks.embedding.recall_chance]\nbase_max = 0.0\nlift_max = {lift_max:?}\n"
            );
            let client_msg_id = format!("01J9CHANCE0000000000000{}", u8::from(shown));

            let frames = run_recall_turn(
                &pool,
                &mock,
                &embed,
                session_id,
                instance_id,
                user_id,
                RecallTurnOpts {
                    client_msg_id: &client_msg_id,
                    extra_toml: &extra_toml,
                    ..Default::default()
                },
            )
            .await;
            assert_streamed_hi(&frames);

            let sys = system_prompt_of(&last_request_body(&mock).await);
            assert_eq!(sys.contains("喜欢在东京散步"), shown, "{sys}");
            assert!(sys.contains("上次约好一起去东京"), "{sys}");
        }
    }

    /// The roll reads the signed bond tier. With `base_max = 1.0` and no lift,
    /// bond tier 5 shows every chosen row and bond tier -3 none; the chemistry
    /// line sits at the other end each time.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_voice_turn_rolls_shared_rows_by_the_signed_bond_tier(pool: sqlx::PgPool) {
        use eros_engine_store::memory::{MemoryLayer, MemoryRepo};
        // One row per category: enough that a probability strictly between 0
        // and 1 cannot show all of them, or none.
        const ROWS: usize = 20;
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        for (bond_axes, chem_axes, shown, client_msg_id) in [
            (1.0, 0.0, ROWS, "01J9BONDTIER0000000000001"),
            (-0.5, 1.0, 0, "01J9BONDTIER0000000000002"),
        ] {
            let user_id = Uuid::new_v4();
            let instance_id = seed_instance(&pool, user_id).await;
            let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
            for i in 0..ROWS {
                MemoryRepo { pool: &pool }
                    .upsert(
                        MemoryLayer::Profile,
                        session_id,
                        user_id,
                        None,
                        &format!("第{i}号记忆"),
                        &unit_embedding(1),
                        Some(&format!("category-{i}")),
                        None,
                    )
                    .await
                    .unwrap();
            }
            seed_pair_affinity(&pool, user_id, instance_id, chem_axes, chem_axes, 0).await;
            sqlx::query(
                "UPDATE engine.companion_affinity SET trust = $2, intrigue = $2 \
                 WHERE user_id = $1",
            )
            .bind(user_id)
            .bind(bond_axes)
            .execute(&pool)
            .await
            .unwrap();

            let frames = run_recall_turn(
                &pool,
                &mock,
                &embed,
                session_id,
                instance_id,
                user_id,
                RecallTurnOpts {
                    client_msg_id,
                    extra_toml: "[tasks.embedding.recall_chance]\nbase_max = 1.0\nlift_max = 0.0\n",
                    ..Default::default()
                },
            )
            .await;
            assert_streamed_hi(&frames);

            let sys = system_prompt_of(&last_request_body(&mock).await);
            assert_eq!(sys.matches("号记忆").count(), shown, "{bond_axes} {sys}");
        }
    }

    /// The happy path: this turn's utterance is embedded, the pgvector hits are
    /// rendered under `[user_profile]` / `[relationship_memories]`, and the block is
    /// the LAST thing in the system prompt — after the relationship line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_recall_snippets_appear_in_wire_prompt(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        // Also seeds the pair's affinity row, so a relationship line exists
        // for the recall block to sit after (Acquaintance / Flirtation).
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts {
                affinity_scope: AffinityScope::full(),
                ..Default::default()
            },
        )
        .await;
        assert_streamed_hi(&frames);
        assert_eq!(embed_hits(&embed).await, 1, "exactly one embedding call");

        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            sys.contains("[user_profile]\n[偏好]\n- 喜欢在东京散步"),
            "profile section missing: {sys}"
        );
        assert!(
            sys.contains("[relationship_memories]\n- 上次约好一起去东京"),
            "relationship section missing: {sys}"
        );
        // Dynamic content last: after the relationship line, and at the very
        // end of the prompt.
        let line = sys
            .find("still getting to know each other")
            .expect("relationship line present");
        let block = sys.find("[user_profile]").expect("recall block present");
        assert!(
            line < block,
            "the recall block must follow the relationship line: {sys}"
        );
        assert!(
            sys.ends_with("[relationship_memories]\n- 上次约好一起去东京"),
            "the recall block must be the final segment: {sys}"
        );
    }

    /// A pair with no affinity row is a stranger to the recall gate: what the
    /// user said to this persona still comes back, the cross-persona profile
    /// layer does not — even under a `full` scope.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_without_affinity_gets_the_stranger_gate(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memory_rows(&pool, session_id, user_id, instance_id).await;

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts {
                memory_scope: MemoryScope::Full,
                ..Default::default()
            },
        )
        .await;
        assert_streamed_hi(&frames);

        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(
            sys.contains("[relationship_memories]\n- 上次约好一起去东京"),
            "relationship memory missing: {sys}"
        );
        assert!(!sys.contains("[user_profile]"), "{sys}");
        assert!(!sys.contains("喜欢在东京散步"), "{sys}");
    }

    /// The embedding provider fails: the reply still streams, no recall block,
    /// and no `error` frame — the failure is swallowed inside `recall_memory`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_embed_failure_degrades_to_no_block(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(500, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts::default(),
        )
        .await;
        assert_streamed_hi(&frames);
        assert_eq!(
            embed_hits(&embed).await,
            1,
            "the embedding WAS attempted — it just failed"
        );
        assert_no_recall_block(&system_prompt_of(&last_request_body(&mock).await));
    }

    /// The embedding provider hangs past `VOICE_RECALL_BUDGET`: the turn stops
    /// waiting, streams its reply with no recall block, and emits no `error`
    /// frame. The wall-clock bound is deliberately loose — it only has to prove
    /// the turn did NOT sit out the provider's full delay.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_embed_timeout_degrades_to_no_block(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, Some(VOICE_RECALL_BUDGET * 10)).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;

        let started = std::time::Instant::now();
        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts::default(),
        )
        .await;
        let elapsed = started.elapsed();
        assert_streamed_hi(&frames);
        assert!(
            elapsed < VOICE_RECALL_BUDGET * 5,
            "the turn must not wait out the provider's delay; took {elapsed:?}"
        );
        assert_no_recall_block(&system_prompt_of(&last_request_body(&mock).await));
    }

    /// `memory_scope: "none"` resolves both layers off ⇒ the gate closes before
    /// any embedding work: zero calls on the embedding mock.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_memory_scope_none_issues_no_embedding_call(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts {
                memory_scope: MemoryScope::None,
                ..Default::default()
            },
        )
        .await;
        assert_streamed_hi(&frames);
        assert_eq!(
            embed_hits(&embed).await,
            0,
            "both layers off ⇒ no embedding round trip"
        );
        assert_no_recall_block(&system_prompt_of(&last_request_body(&mock).await));
    }

    /// The deployment kill-switch wins over the request: `recall = false` with
    /// the most permissive `memory_scope` still issues no embedding call.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_config_recall_false_beats_request(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts {
                recall: false,
                memory_scope: MemoryScope::Full,
                ..Default::default()
            },
        )
        .await;
        assert_streamed_hi(&frames);
        assert_eq!(
            embed_hits(&embed).await,
            0,
            "config recall = false must beat memory_scope: full"
        );
        assert_no_recall_block(&system_prompt_of(&last_request_body(&mock).await));
    }

    /// A backchannel turn (嗯嗯 — 2 alphanumerics after punctuation stripping)
    /// skips recall entirely: no embedding call, reply unaffected.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn run_voice_turn_backchannel_turn_skips_embedding_call(pool: sqlx::PgPool) {
        let mock = bootstrap_mock().await;
        let embed = embed_mock(200, None).await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        seed_recallable_memories(&pool, session_id, user_id, instance_id).await;

        let frames = run_recall_turn(
            &pool,
            &mock,
            &embed,
            session_id,
            instance_id,
            user_id,
            RecallTurnOpts {
                content: "嗯嗯",
                ..Default::default()
            },
        )
        .await;
        assert_streamed_hi(&frames);
        assert_eq!(
            embed_hits(&embed).await,
            0,
            "a backchannel utterance must not cost an embedding round trip"
        );
        assert_no_recall_block(&system_prompt_of(&last_request_body(&mock).await));
    }

    // ─── duplicate-gate repair: content authority + bootstrap reuse ────
    //
    // The route's repair path (Task 5) reads `voice_turn_repair_state` and
    // hands the PERSISTED content — never the retry body's — to `VoiceTurn`.
    // These two tests drive `run_voice_turn` the way that repair does: persist
    // the (orphaned) user row on its own, THEN construct `VoiceTurn` from the
    // repair state, mirroring the route instead of the single-shot
    // `run_bootstrap_turn` / `run_recall_turn` helpers above.

    /// The per-turn recall embeds `turn.content` as its query text, so a
    /// repair that used the retry body's copy would search on the wrong
    /// query. Proven end to end: the embed mock answers ONLY the PERSISTED
    /// utterance's exact text (any other query 404s, degrading recall to
    /// nothing), and the one memory row it can find carries a marker no other
    /// part of the prompt does — so a populated recall block IS the proof the
    /// persisted text, not the retry's, drove the search.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn repair_uses_persisted_content_not_the_retry_body(pool: sqlx::PgPool) {
        use eros_engine_llm::model_config::ModelConfig;
        use eros_engine_store::memory::{MemoryLayer, MemoryRepo};
        use futures_util::StreamExt;
        use wiremock::matchers::{body_partial_json, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;
        // Chemistry tier 2: the recall gate lets the profile-layer marker row
        // through.
        seed_pair_affinity(&pool, user_id, instance_id, 0.2, 0.2, 0).await;

        let persisted_text = "persisted words";
        let retry_text = "different words";

        // Abnormal disconnect: the FIRST attempt's utterance landed, nothing
        // else — no reply, no marker.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(
                session_id,
                persisted_text,
                "01J9CONTENT00000000000001",
                None,
            )
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };

        // The embed mock answers ONLY a query built from the persisted text.
        // A query built from `retry_text` (or anything else) gets no match —
        // wiremock 404s it, `embed_query` fails, and recall degrades to no
        // block at all.
        let embed = MockServer::start().await;
        Mock::given(wm_path("/v1/embeddings"))
            .and(body_partial_json(
                serde_json::json!({ "input": [persisted_text] }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                serde_json::json!({ "data": [ { "embedding": unit_embedding(7) } ] }),
            ))
            .mount(&embed)
            .await;

        // One memory row, findable only by the persisted-text query's vector.
        MemoryRepo { pool: &pool }
            .upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                "TOKYO_MARKER_SNIPPET",
                &unit_embedding(7),
                Some("preference"),
                None,
            )
            .await
            .unwrap();

        // The repair leg: reload the session row and the persisted repair
        // state — exactly what the fixed route reads on the retry — and use
        // ITS content, never `retry_text`.
        let session = repo
            .get_session(session_id)
            .await
            .unwrap()
            .expect("session exists");
        let repair = repo
            .voice_turn_repair_state(umid)
            .await
            .unwrap()
            .expect("insert_voice_user_message produces an actual voice user turn");
        assert_eq!(
            repair.content, persisted_text,
            "sanity: repair state reads the persisted row, not a retry"
        );
        assert!(
            !repair.has_reply && !repair.interrupted,
            "must be the repairable shape"
        );

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = Arc::new(
            ModelConfig::from_toml_str(
                "[tasks.chat_voice]\nmodel = \"primary\"\nmax_tokens = 100\nrecall = true\n",
            )
            .unwrap(),
        );
        state.openrouter = Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "test-key".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        state.embed = Arc::new(embed_router(&embed.uri()));
        let resolved = state.model_config.resolve_voice().unwrap();

        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                // The load-bearing line: the repair state's content, not
                // `retry_text`.
                content: repair.content,
                affinity_scope: AffinityScope::none(),
                memory_scope: MemoryScope::default(),
                session_metadata: session.metadata,
            },
            resolved,
        )
        .collect()
        .await;
        assert_no_error_frame(&frames);

        // The recall block (system message) proves the QUERY was the
        // persisted text; the full wire body (system + history messages)
        // proves the TRANSCRIPT is too, and that the retry's copy never
        // leaks in anywhere.
        let body = last_request_body(&mock).await;
        let sys = system_prompt_of(&body);
        assert!(
            sys.contains("TOKYO_MARKER_SNIPPET"),
            "recall must have used the PERSISTED text as its query — a wrong \
             query would 404 the embed mock and leave no recall block: {sys}"
        );
        let wire = body.to_string();
        assert!(
            wire.contains(persisted_text),
            "the persisted utterance must reach the wire prompt: {wire}"
        );
        assert!(
            !wire.contains(retry_text),
            "the retry body's text must never reach the wire prompt: {wire}"
        );
    }

    /// `set_voice_bootstrap` is write-once: the marker a completed first turn
    /// freezes is what a LATER repair injects, even though the repaired
    /// turn's own user row was persisted (orphaned, no reply) before this
    /// repair drove it — the two-step shape a duplicate-gate repair takes.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn repair_of_first_turn_reuses_frozen_bootstrap(pool: sqlx::PgPool) {
        use futures_util::StreamExt;

        let mock = bootstrap_mock().await;
        let user_id = Uuid::new_v4();
        let instance_id = seed_instance(&pool, user_id).await;
        seed_high(&pool, user_id, "values", "用户看重说到做到", 5).await;
        let session_id = seed_session(&pool, user_id, instance_id, "voice").await;

        // Turn 1 completes normally and freezes the bootstrap snapshot.
        let frames = run_bootstrap_turn(
            &pool,
            &mock,
            session_id,
            instance_id,
            user_id,
            "01J9BOOT0000000000000001",
            MemoryScope::default(),
        )
        .await;
        assert_no_error_frame(&frames);
        let first = read_marker(&pool, session_id)
            .await
            .expect("marker written");

        seed_high(&pool, user_id, "values", "用户后来才说的话", 6).await;

        // Turn 2: an abnormal disconnect — the user row lands, nothing else —
        // then gets repaired. The persist step happens on its own, exactly
        // the shape the (fixed) route's duplicate-gate repair takes.
        let repo = ChatRepo { pool: &pool };
        let umid = match repo
            .insert_voice_user_message(session_id, "still there?", "01J9BOOT0000000000000002", None)
            .await
            .unwrap()
        {
            eros_engine_store::chat::VoiceUserInsert::Inserted(id) => id,
            other => panic!("expected Inserted, got {other:?}"),
        };
        let repair = repo
            .voice_turn_repair_state(umid)
            .await
            .unwrap()
            .expect("insert_voice_user_message produces an actual voice user turn");
        assert!(
            !repair.has_reply && !repair.interrupted,
            "must be the repairable shape"
        );

        // Reload the session row the way the route re-loads it on the retry
        // — metadata now carries turn 1's frozen marker.
        let session = repo
            .get_session(session_id)
            .await
            .unwrap()
            .expect("session exists");

        let state = bootstrap_state(&pool, &mock, &views_toml(""));
        let resolved = state.model_config.resolve_voice().unwrap();
        let frames: Vec<ProtocolFrame> = run_voice_turn(
            Arc::new(state),
            VoiceTurn {
                session_id,
                instance_id,
                user_id,
                user_message_id: umid,
                content: repair.content,
                affinity_scope: AffinityScope::none(),
                // Deliberately different from turn 1's scope — the frozen
                // snapshot must not budge even if a retry's scope would have
                // picked a different insight tier on a first turn.
                memory_scope: MemoryScope::Full,
                session_metadata: session.metadata,
            },
            resolved,
        )
        .collect()
        .await;
        assert_no_error_frame(&frames);

        let sys = system_prompt_of(&last_request_body(&mock).await);
        assert!(sys.contains(&about_him(&["用户看重说到做到"])), "{sys}");
        assert!(!sys.contains("用户后来才说的话"), "{sys}");

        let second = read_marker(&pool, session_id)
            .await
            .expect("marker still there");
        assert_eq!(
            second, first,
            "a repair must never reassemble the frozen bootstrap"
        );
    }
}
