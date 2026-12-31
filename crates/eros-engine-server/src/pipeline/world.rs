// SPDX-License-Identifier: AGPL-3.0-only
//! World Memories director sweeper (spec §2).
//!
//! Per tick: backfill state rows for new enrollments, claim due owners
//! (SKIP LOCKED, dreaming-style), and run one structured LLM round per
//! claimed owner: previous seed + active roster + extracted memory feedback
//! → new seed + per-persona digests + script fragments. A town's posts come
//! out of the same call, or, with `[tasks.world_post]`, of one more once the
//! round is stored (`world_post`). Persistence is a
//! single transaction; ANY failure releases the claim and the owner retries
//! at its next due scan. No retry queue, no partial writes.

use serde::Deserialize;
use uuid::Uuid;

use eros_engine_core::memory_domain::recall_filter;
use eros_engine_llm::model_config::ResolvedWorldDirector;
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::story::StoryRepo;
use eros_engine_store::world::{FragmentInsert, RosterEntry, WorldRepo};

use super::world_post;
use crate::state::AppState;
use crate::user_voice::UserVoice;

pub(super) const WORLD_TASK: &str = "world_director";
/// Sentinel OpenRouter `user` for world-subsystem background calls. Distinct
/// from dreaming's `...111` so OpenRouter spend is attributable per subsystem
/// (spec §2.6). Not a real auth UUID; cannot collide with a real user.
pub(crate) const WORLD_AUDIT_USER: &str = "11111111-1111-1111-1111-111111111112";
/// Max owners claimed per tick.
const WORLD_PICK_BATCH: i64 = 5;
/// Claim considered crashed after this (spec §2.2).
pub(super) const WORLD_CLAIM_STALE: std::time::Duration = std::time::Duration::from_secs(1800);
/// Roster cap per world (spec §2.3): the most recently chatted-with win, warn
/// on truncation.
const WORLD_ROSTER_CAP: usize = 8;
/// Memory-feedback rows per round (spec §2.3).
const WORLD_FEEDBACK_K: i64 = 15;
/// Defensive cap on fragments accepted per persona per round.
const WORLD_FRAGMENTS_PER_PERSONA_CAP: usize = 6;
/// Recent story events fed into the WM director per persona (spec §4).
const WM_STORY_EVENTS_PER_PERSONA: usize = 10;

/// Fixed engine-owned rules appended to every director payload. The
/// operator-owned filter_prompt carries tone/genre; these are the floor.
/// Rule 5, the world the round is set in, follows them
/// ([`worldview_sentence`]).
const WORLD_DIRECTOR_RULES: &str = "规则：\
1) 用户是场外人：可以被角色们自然提及，但绝不能编造用户做过的事或说过的话。\
2) seed 描述角色之间的关系图与剧情弧线，供下一轮延续。\
3) 每个角色输出 digest（该角色视角的世界近况摘要，1-2 句）和 script_fragments\
（当期发生的具体事件片段，每条一句、自成一体、适合单独召回）。\
4) 只使用给出的 instance_id。";

/// Rule 2 of [`WORLD_DIRECTOR_RULES`].
const WORLD_DIRECTOR_SEED_RULE: &str = "2) seed 描述角色之间的关系图与剧情弧线，供下一轮延续。";

/// Rule 2 for a roster of two or more: what they are to each other has rows
/// of its own (spec 2026-12-22-persona-relations-frith-and-philia-design.md
/// §6.1).
const WORLD_DIRECTOR_SEED_RULE_PAIRS: &str = "2) seed 只描述角色如何相遇与剧情弧线，供下一轮延续；\
角色之间的关系以 relationships 为准，不写进 seed。";

/// Rule 5 under a custom worldview.
const WORLD_DIRECTOR_WORLDVIEW_RULE: &str = "\
5) 一切设定（时代、科技、地点、职业、事件）必须符合 worldview 描述的世界观，\
不得引入与其冲突的元素。";

/// What rule 5 ends with when a character of the payload carries a `world`.
const WORLD_DIRECTOR_WORLDVIEW_CLAUSE: &str =
    "；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。";

/// Rule 5 for an owner with no custom worldview.
const WORLD_DIRECTOR_CARD_WORLD_RULE: &str = "\
5) 每个角色的设定（时代、科技、地点、职业、事件）必须符合她自己的 world，没有 world 的角色生活在现代；\
world 不同的角色如何相遇由你安排，但不得改写任何角色的 world。";

/// The sentence that ties a World system payload to its world, in one of its
/// three wordings (spec 2026-12-10-card-v1-7-composite-worlds-world-system-
/// follows-the-card-and-four-keys-design.md §3.2): `under_worldview` as it
/// is for an owner with a custom worldview whose payload carries no
/// character's `world`; with `clause` in place of its closing `。` when one
/// does; `by_card` for an owner with no custom worldview.
pub(crate) fn worldview_sentence(
    worldview: Option<&str>,
    carries_world: bool,
    under_worldview: &str,
    clause: &str,
    by_card: &str,
) -> String {
    match (worldview, carries_world) {
        (None, _) => by_card.to_string(),
        (Some(_), false) => under_worldview.to_string(),
        (Some(_), true) => format!(
            "{}{clause}",
            under_worldview
                .strip_suffix('。')
                .unwrap_or(under_worldview)
        ),
    }
}

/// Appended to WORLD_DIRECTOR_RULES, with [`Clock::post_rule`] after it, only
/// when the director writes the town's posts: for a town-enabled owner, in a
/// deployment with no `[tasks.world_post]`.
const WORLD_TOWN_POST_RULES: &str = "\
6) posts：为部分角色生成朋友圈式贴文（不是每个角色都要发；没有合适内容就输出空数组）。\
每条含 instance_id、content（贴文正文，第一人称）、publish_at。";

/// The user's time and language as a round's payloads carry them (spec
/// 2026-12-31-world-post-task-design.md §4, §5).
pub(super) struct Clock {
    /// The moment the payloads call `current_time`, in whole seconds as they
    /// write it. Posts are scheduled from it, however long the calls took.
    pub start: chrono::DateTime<chrono::Utc>,
    pub interval: chrono::Duration,
    /// `current_time` and `until`, the end of the interval, on the user's
    /// clock.
    now: String,
    until: String,
    pub zone: Option<chrono_tz::Tz>,
    language: Option<String>,
}

impl Clock {
    pub fn new(voice: UserVoice, now: chrono::DateTime<chrono::Utc>, interval_hours: u32) -> Self {
        let start = chrono::SubsecRound::trunc_subsecs(now, 0);
        let interval = chrono::Duration::hours(i64::from(interval_hours));
        Self {
            start,
            interval,
            now: voice.local(start),
            until: voice.local(start + interval),
            zone: voice.timezone,
            language: voice.language,
        }
    }

    /// Into a payload's data: the time, and what a writer of posts needs with
    /// it.
    pub fn put(&self, data: &mut serde_json::Value, posts: bool) {
        data["current_time"] = self.now.as_str().into();
        if posts {
            data["until"] = self.until.as_str().into();
            if let Some(language) = &self.language {
                data["user_language"] = language.as_str().into();
            }
        }
    }

    /// The rest of a posts rule: when, and in which language.
    pub fn post_rule(&self) -> String {
        let mut rule =
            "publish_at 是带时区偏移的 ISO-8601 时间戳，排在 current_time 与 until 之间的\
                        自然时刻，各条互相错开。"
                .to_string();
        if self.language.is_some() {
            rule.push_str("贴文一律用 user_language 指明的语言写，不管角色设定是什么语言。");
        }
        rule
    }
}

/// Appended to WORLD_DIRECTOR_RULES only when the owner is stories-active
/// (spec §4): scripts must stay consistent with each persona's recent_life;
/// persona↔user relationship states come from recent_life; the WM-layer
/// user-grounding rule is restated so the stories doorway can't erode it.
///
/// Numbered 7) — the town rule 6) (`WORLD_TOWN_POST_RULES`) is only
/// conditionally appended, so a stories-active town-disabled owner sees
/// rules 1,2,3,4,5,7 (no 6). Harmless: the numbers are cosmetic labels for
/// the model, not referenced elsewhere. Do not dynamically renumber —
/// that would alter the payload string for no behavioral gain.
const WORLD_STORIES_WM_RULES: &str = "\
7) 各角色的个人生活以其 recent_life 为准，剧本必须与之一致，不可矛盾；\
角色与用户的关系状态以 recent_life 为准，其他角色可以自然提及，\
但仍绝不编造用户的言行。";

/// Appended only when a roster persona has a background under way (spec
/// 2026-10-23-life-events-world-wiring-design.md §4). Numbered 8 like the
/// stories rule is 7: the numbers are labels.
const WORLD_BACKGROUND_RULES: &str = "\
8) 带 current_background 的角色此刻处在该状态中，剧本必须与之一致\
（例：住院中的角色不会出现在聚会现场）。";

/// Appended only when the payload carries the user's bio (spec
/// 2026-12-27-auto-bio-design.md §4). Numbered after the relations' 9 and 10.
const WORLD_BIO_RULES: &str = "\
11) user_bio 是用户的小传，只用来挑选 TA 会感兴趣、聊得起来的际遇。\
不要复述它，不要让角色知道用户没告诉过她的事，也不据此编造用户的言行。";

/// SHA-256 lowercase hex of the (already trimmed) custom worldview, and of
/// the empty string for an owner with none — stored in
/// world_states.worldview_hash; mismatch ⇒ reset round (spec §3; spec
/// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-
/// four-keys-design.md §3.3).
pub(crate) fn worldview_sha256_hex(content: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

#[derive(Debug, Deserialize)]
struct DirectorOutput {
    seed: serde_json::Value,
    personas: Vec<DirectorPersona>,
    #[serde(default)]
    posts: Vec<serde_json::Value>,
    /// The pairs that met this round, read one at a time by
    /// `world_pairs::Pairs::settle`.
    #[serde(default)]
    pairs: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct DirectorPersona {
    instance_id: Uuid,
    digest: String,
    #[serde(default)]
    script_fragments: Vec<String>,
}

impl DirectorOutput {
    /// Whether the round says anything of a character in the roster. A model
    /// can answer a schema with its empty shell, which is no round (spec
    /// 2026-12-31-world-post-task-design.md §6).
    fn tells_of(&self, roster: &std::collections::HashSet<Uuid>) -> bool {
        self.personas.iter().any(|p| {
            roster.contains(&p.instance_id)
                && (!p.digest.trim().is_empty()
                    || p.script_fragments.iter().any(|f| !f.trim().is_empty()))
        })
    }
}

/// Run forever; spawn once at boot. Inert when WORLD_DISABLED is set or
/// `[tasks.world_director]` is absent/blank.
pub async fn sweeper(state: AppState) {
    if state.config.world.disabled {
        tracing::info!("world sweeper disabled (WORLD_DISABLED)");
        return;
    }
    let Some(resolved) = state.model_config.resolve_world_director() else {
        tracing::info!("world_director not configured — world sweeper inert");
        return;
    };
    let tick_interval = state.config.world.tick;
    if tick_interval.is_zero() {
        tracing::info!("world sweeper disabled (WORLD_TICK_SECS=0)");
        return;
    }
    tracing::info!(
        ?tick_interval,
        interval_hours = resolved.interval_hours,
        retention_days = resolved.retention_days,
        "world sweeper starting"
    );
    let mut tick = tokio::time::interval(tick_interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        match run_round(&state, &resolved).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(processed = n, "world: director rounds completed"),
            Err(e) => tracing::warn!("world: round scan failed: {e}"),
        }
    }
}

/// How long after an owner's last activity their world goes on; `None`: for
/// good.
fn active_window(resolved: &ResolvedWorldDirector) -> Option<std::time::Duration> {
    resolved
        .active_window_hours
        .map(|h| std::time::Duration::from_secs(u64::from(h) * 3600))
}

/// Whether the owner's world moves on now: they are enrolled, the sweeper runs
/// director rounds, and they are inside its activity gate, when it has one.
pub(crate) async fn advancing(state: &AppState, owner: Uuid) -> Result<bool, sqlx::Error> {
    let world = &state.config.world;
    if world.disabled || world.tick.is_zero() {
        return Ok(false);
    }
    let Some(resolved) = state.model_config.resolve_world_director() else {
        return Ok(false);
    };
    WorldRepo { pool: &state.pool }
        .owner_advancing(owner, active_window(&resolved))
        .await
}

/// One tick: backfill, claim, and the claimed owners' rounds side by side. A
/// failed round releases its own owner's claim and no other.
pub(super) async fn run_round(
    state: &AppState,
    resolved: &ResolvedWorldDirector,
) -> Result<usize, sqlx::Error> {
    let repo = WorldRepo { pool: &state.pool };
    repo.ensure_states_for_enrollments().await?;
    let interval = std::time::Duration::from_secs(u64::from(resolved.interval_hours) * 3600);
    let owners = repo
        .claim_due(
            interval,
            WORLD_CLAIM_STALE,
            WORLD_PICK_BATCH,
            &worldview_sha256_hex(""),
            active_window(resolved),
        )
        .await?;
    let repo = &repo;
    let rounds = owners.into_iter().map(|(owner, token)| async move {
        let Err(e) = direct_world(state, resolved, owner, token).await else {
            return true;
        };
        tracing::warn!(%owner, "world: director round failed: {e}");
        if let Err(re) = repo.release_claim(owner, token).await {
            tracing::warn!(%owner, "world: release_claim failed: {re}");
        }
        false
    });
    let done = futures_util::future::join_all(rounds).await;
    Ok(done.into_iter().filter(|ok| *ok).count())
}

/// The request again, on the fallback model after the one that `served` it
/// (the first, when that was the primary), alone. `None` when there is none.
pub(crate) fn retry_request(req: &ChatRequest, served: Option<&str>) -> Option<ChatRequest> {
    let tried = req
        .fallback_model
        .iter()
        .position(|m| served == Some(m.as_str()))
        .map_or(0, |i| i + 1);
    let model = req.fallback_model[tried..].iter().find(|m| !m.is_empty())?;
    Some(ChatRequest {
        model: model.clone(),
        fallback_model: Vec::new(),
        ..req.clone()
    })
}

/// The calls one director round may make.
pub(super) const DIRECTOR_TRIES: u64 = 2;

/// One director's call. A reply that `parse` cannot read, or none within
/// `limit`, is tried once more on the next fallback model: `execute` walks its
/// chain only when a call itself fails. Each call that returns is recorded.
/// Comes back with the generation id of the reply that was read.
pub(crate) async fn call_director<T>(
    state: &AppState,
    task: &'static str,
    req: ChatRequest,
    limit: std::time::Duration,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<(T, Option<String>), String> {
    let mut why = String::new();
    let mut next = Some(req.clone());
    for _ in 0..DIRECTOR_TRIES {
        let Some(attempt) = next else { break };
        let call = state.openrouter.execute(attempt);
        let served = match tokio::time::timeout(limit, call).await {
            Ok(Ok(raw)) => {
                super::record_generation(
                    &state.pool,
                    super::GenerationRecord {
                        task,
                        session_id: None,
                        generation_id: raw.generation_id.as_deref(),
                        model: raw.model.as_deref(),
                        served_model: raw.model.as_deref(),
                        usage: raw.usage.as_ref(),
                        first_token_ms: None,
                        duration_ms: Some(raw.duration_ms),
                    },
                )
                .await;
                if let Some(output) = parse(&raw.reply) {
                    return Ok((output, raw.generation_id));
                }
                why = format!("{task} output did not parse");
                raw.served_hop
            }
            Ok(Err(e)) => return Err(format!("{task} LLM call failed: {e}")),
            Err(_) => {
                why = format!("{task} LLM call timed out after {limit:?}");
                None
            }
        };
        tracing::warn!(?served, "world: {why}");
        next = retry_request(&req, served.as_deref());
    }
    Err(why)
}

/// One owner's round (spec §2.3–§2.4). Any Err ⇒ caller releases the claim;
/// nothing has been written (persist_round is transactional). `token` is the
/// ownership timestamp from `claim_due`, threaded through to every write so a
/// round that outlives WORLD_CLAIM_STALE can't clobber a newer claim.
async fn direct_world(
    state: &AppState,
    resolved: &ResolvedWorldDirector,
    owner: Uuid,
    token: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let repo = WorldRepo { pool: &state.pool };

    let mut roster = repo
        .list_active_roster(owner, (WORLD_ROSTER_CAP + 1) as i64)
        .await
        .map_err(|e| format!("roster load failed: {e}"))?;
    if roster.is_empty() {
        // Nothing to simulate; stamp the run so the owner isn't re-claimed
        // every tick until the interval passes.
        return repo
            .mark_ran(owner, token)
            .await
            .map_err(|e| format!("mark_ran (empty roster) failed: {e}"));
    }
    if roster.len() > WORLD_ROSTER_CAP {
        tracing::warn!(%owner, cap = WORLD_ROSTER_CAP, "world: roster truncated");
        roster.truncate(WORLD_ROSTER_CAP);
    }

    // An owner with no custom worldview runs on the worlds its characters'
    // cards name; its hash is the empty string's, so writing, changing,
    // blanking or deleting the text each reset once (spec 2026-12-10-card-
    // v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-
    // design.md §3.3).
    let (worldview, stored_hash, worldview_updated_at) = repo
        .worldview_state(owner)
        .await
        .map_err(|e| format!("worldview load failed: {e}"))?;
    let worldview_hash = worldview_sha256_hex(worldview.as_deref().unwrap_or(""));
    let reset = stored_hash.as_deref() != Some(worldview_hash.as_str());

    let town = !state.config.world.town_disabled
        && repo
            .town_enabled(owner)
            .await
            .map_err(|e| format!("town_enabled load failed: {e}"))?;

    let stories_active = !state.config.world.stories_disabled
        && state
            .model_config
            .resolve_world_stories_director()
            .is_some()
        && repo
            .stories_enabled(owner)
            .await
            .map_err(|e| format!("stories_enabled load failed: {e}"))?;
    let recent_life = if stories_active && !reset {
        let last_run: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_run_at FROM engine.world_states WHERE owner_uid = $1")
                .bind(owner)
                .fetch_optional(&state.pool)
                .await
                .map_err(|e| format!("world last_run load failed: {e}"))?
                .flatten();
        let since = last_run.unwrap_or_else(|| chrono::Utc::now() - chrono::Duration::hours(24));
        let story_repo = StoryRepo { pool: &state.pool };
        Some(
            story_repo
                .events_since(owner, since, WM_STORY_EVENTS_PER_PERSONA)
                .await
                .map_err(|e| format!("recent_life load failed: {e}"))?,
        )
    } else {
        None
    };

    // On reset the empty seed is what flips director_user_payload into its
    // init header + "previous_seed": null branch — the old world's arc must
    // not leak into the new worldview's first round.
    let seed = if reset {
        serde_json::json!({})
    } else {
        repo.load_seed(owner)
            .await
            .map_err(|e| format!("seed load failed: {e}"))?
            .unwrap_or_else(|| serde_json::json!({}))
    };
    // The director reads the shared domains chat recalls (spec 2026-12-26-v3-3-2-
    // recall-domains-view-rotation-scan-basis-and-no-contraception-design.md §5.1).
    let only = state
        .model_config
        .recall_domains()
        .map(|d| recall_filter(&d));
    let memories = repo
        .recent_extracted_memories(owner, WORLD_FEEDBACK_K, only.as_ref())
        .await
        .map_err(|e| format!("memory feedback load failed: {e}"))?;
    // Read only where bios are kept: without the section a stored one is stale
    // (spec 2026-12-27-auto-bio-design.md §4).
    let bio = match state.model_config.bio_settings() {
        Some(_) => eros_engine_store::user_bio::UserBioRepo { pool: &state.pool }
            .bio(owner)
            .await
            .map_err(|e| format!("bio load failed: {e}"))?,
        None => None,
    };
    // A background under way reaches the director straight from the event
    // table, stories or not, reset round or not: a rule drew it.
    let now = chrono::Utc::now();
    let roster_instances: Vec<Uuid> = roster.iter().map(|r| r.instance_id).collect();
    let backgrounds: std::collections::HashMap<Uuid, String> =
        eros_engine_store::events::EventRepo { pool: &state.pool }
            .backgrounds_at(&roster_instances, now)
            .await
            .map_err(|e| format!("backgrounds load failed: {e}"))?
            .into_iter()
            .map(|(instance, e)| {
                let when = crate::prompt::event_when_text(e.started_at, e.ends_at, now);
                (
                    instance,
                    format!("{}（{when}）", crate::prompt::event_label(e.kind)),
                )
            })
            .collect();

    // What the roster's members are to each other. A round that clears an
    // earlier world starts them over.
    let fresh = reset
        && repo
            .has_world(owner)
            .await
            .map_err(|e| format!("world check failed: {e}"))?;
    let pairs = super::world_pairs::load(state, owner, &roster, fresh)
        .await
        .map_err(|e| format!("relations load failed: {e}"))?;

    let voice = UserVoice::load(&state.pool, owner)
        .await
        .map_err(|e| format!("user voice load failed: {e}"))?;
    let clock = Clock::new(voice, now, resolved.interval_hours);
    // With a task of their own the posts are not the director's to write.
    let post_task = state.model_config.resolve_world_post().filter(|_| town);
    let director_posts = town && post_task.is_none();
    let images = state.model_config.world_post_images();
    let roster_ids: std::collections::HashSet<Uuid> = roster_instances.iter().copied().collect();

    let payload = director_user_payload(
        &seed,
        &roster,
        &memories,
        &clock,
        director_posts,
        images,
        recent_life.as_ref(),
        &backgrounds,
        worldview.as_deref(),
        pairs.payload(now),
        bio.as_deref(),
    );
    let req = ChatRequest {
        model: resolved.model.clone(),
        fallback_model: resolved.fallback_model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.director_prompt.clone(),
            },
            ChatMessage {
                role: "user".into(),
                content: payload,
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(WORLD_AUDIT_USER.into()),
        response_format: resolved.structured_output.then(|| {
            world_director_response_format(director_posts, roster.len() >= 2, images.is_some())
        }),
        task: Some(WORLD_TASK.into()),
        ..Default::default()
    };
    let (output, generation_id) = call_director(
        state,
        WORLD_TASK,
        req,
        state.model_config.deadline(WORLD_TASK),
        |raw| parse_director_output(raw).filter(|o| o.tells_of(&roster_ids)),
    )
    .await?;
    // An emptied seed would start the world over at the next round.
    let next_seed = if super::says_nothing(&output.seed) {
        tracing::warn!(%owner, "world: empty seed, the previous one stays");
        &seed
    } else {
        &output.seed
    };

    // Keep only personas that exist in THIS roster; cap fragments per persona.
    let mut digests = serde_json::Map::new();
    let mut fragments: Vec<(Uuid, String)> = Vec::new();
    for p in output.personas {
        if !roster_ids.contains(&p.instance_id) {
            tracing::warn!(%owner, instance = %p.instance_id, "world: unknown instance dropped");
            continue;
        }
        if !p.digest.trim().is_empty() {
            digests.insert(
                p.instance_id.to_string(),
                serde_json::Value::String(p.digest.trim().to_string()),
            );
        }
        let mut frags: Vec<String> = p
            .script_fragments
            .into_iter()
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty())
            .collect();
        if frags.len() > WORLD_FRAGMENTS_PER_PERSONA_CAP {
            tracing::warn!(%owner, instance = %p.instance_id, "world: fragments truncated");
            frags.truncate(WORLD_FRAGMENTS_PER_PERSONA_CAP);
        }
        fragments.extend(frags.into_iter().map(|f| (p.instance_id, f)));
    }

    // What the post writer writes from, before the fragments move on.
    let mut material = std::collections::HashMap::new();
    if post_task.is_some() {
        for id in &roster_instances {
            let mut m = serde_json::Map::new();
            if let Some(digest) = digests.get(&id.to_string()) {
                m.insert("digest".into(), digest.clone());
            }
            let lived: Vec<&str> = fragments
                .iter()
                .filter(|(of, _)| of == id)
                .map(|(_, f)| f.as_str())
                .collect();
            if !lived.is_empty() {
                m.insert("script_fragments".into(), lived.into());
            }
            if let Some(events) = recent_life.as_ref().and_then(|life| life.get(id)) {
                m.insert("recent_life".into(), life_json(events));
            }
            if let Some(background) = backgrounds.get(id) {
                m.insert("current_background".into(), background.as_str().into());
            }
            if !m.is_empty() {
                material.insert(*id, serde_json::Value::Object(m));
            }
        }
    }

    // Batch-embed all fragments in one Voyage call (order-preserving).
    let texts: Vec<&str> = fragments.iter().map(|(_, f)| f.as_str()).collect();
    let embeddings = state
        .embed
        .embed_documents(&texts)
        .await
        .map_err(|e| format!("embed_documents failed: {e}"))?;
    let inserts: Vec<FragmentInsert> = fragments
        .into_iter()
        .zip(embeddings)
        .map(|((instance_id, content), embedding)| FragmentInsert {
            instance_id,
            content,
            embedding,
        })
        .collect();

    let posts = if director_posts {
        world_post::schedule(&output.posts, &roster_ids, &clock, owner, images)
    } else {
        Vec::new()
    };

    let philias = pairs.settle(&output.pairs, generation_id.as_deref(), chrono::Utc::now());

    let script_date = chrono::Utc::now().date_naive();
    repo.persist_round(
        owner,
        next_seed,
        &serde_json::Value::Object(digests),
        &inserts,
        &posts,
        &philias,
        script_date,
        resolved.retention_days,
        &worldview_hash,
        reset,
        worldview_updated_at,
        token,
    )
    .await
    .map_err(|e| format!("persist_round failed: {e}"))?;

    // The round is stored and its claim is gone: from here on only this
    // round's posts can be lost.
    if let Some(post_task) = post_task {
        let round = world_post::Round {
            owner,
            roster: &roster,
            material,
            worldview: worldview.as_deref(),
            worldview_hash: &worldview_hash,
            clock: &clock,
            images,
        };
        match world_post::run(state, &post_task, round).await {
            Ok(posts) => tracing::info!(%owner, posts, "world: posts scheduled"),
            Err(e) => tracing::warn!(%owner, "world: a round goes without posts: {e}"),
        }
    }
    Ok(())
}

/// Her recent story events as a payload lists them.
fn life_json(events: &[(String, String)]) -> serde_json::Value {
    events
        .iter()
        .map(|(cat, c)| serde_json::json!({"category": cat, "content": c}))
        .collect()
}

/// Assemble the director's user message: framing header + structured JSON of
/// previous seed / roster / memory feedback / worldview + the fixed rules.
/// The data always has the time; `posts`, whether the director writes the
/// town's posts, appends `WORLD_TOWN_POST_RULES` and adds what they need of
/// `clock`, and a round without them has no mention of posts. `images`, the
/// cap on pictures, ends those rules with [`world_post::picture_rule`].
/// `recent_life` is `Some` only for stories-active owners (World System v2,
/// spec §4): each persona's JSON entry gains a `recent_life` array and
/// `WORLD_STORIES_WM_RULES` is appended. `None` adds no `recent_life` key
/// anywhere and no stories rule — the stories dimension only.
/// `worldview` is the owner's custom text: it rides the `data` JSON's
/// `worldview` key, which an owner with none does not have. A persona whose
/// card names a world carries it as `world`, her scene line without its
/// prefix, and rule 5 takes the wording that fits ([`worldview_sentence`];
/// spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-
/// and-four-keys-design.md §3.1, §3.2).
/// `backgrounds` holds each persona's background under way, rendered; a
/// persona in it gains `current_background`, and `WORLD_BACKGROUND_RULES` is
/// appended when any roster persona is. Empty ⇒ no trace of either.
/// `bio` is the user's own (`user_bio`), with `WORLD_BIO_RULES`; `None` leaves
/// no trace of it.
#[allow(clippy::too_many_arguments)]
fn director_user_payload(
    seed: &serde_json::Value,
    roster: &[RosterEntry],
    memories: &[String],
    clock: &Clock,
    posts: bool,
    images: Option<u32>,
    recent_life: Option<&std::collections::HashMap<Uuid, Vec<(String, String)>>>,
    backgrounds: &std::collections::HashMap<Uuid, String>,
    worldview: Option<&str>,
    relationships: Option<serde_json::Value>,
    bio: Option<&str>,
) -> String {
    let is_init = seed.as_object().map(|o| o.is_empty()).unwrap_or(false);
    let mut carries_world = false;
    let personas: Vec<serde_json::Value> = roster
        .iter()
        .map(|r| {
            let mut p = serde_json::json!({
                "instance_id": r.instance_id,
                "name": r.name,
                "personality": r.tip_personality,
                "profile": r.art_metadata,
            });
            if let Some(life) = recent_life {
                p["recent_life"] = life_json(life.get(&r.instance_id).map_or(&[], Vec::as_slice));
            }
            if let Some(bg) = backgrounds.get(&r.instance_id) {
                p["current_background"] = serde_json::Value::String(bg.clone());
            }
            if let Some(world) = super::scene::world_line(&r.art_metadata) {
                p["world"] = serde_json::Value::String(world);
                carries_world = true;
            }
            p
        })
        .collect();
    let mut data = serde_json::json!({
        "previous_seed": if is_init { serde_json::Value::Null } else { seed.clone() },
        "personas": personas,
        "recent_user_memories": memories,
    });
    clock.put(&mut data, posts);
    if let Some(worldview) = worldview {
        data["worldview"] = serde_json::Value::String(worldview.to_string());
    }
    if let Some(relationships) = relationships {
        data["relationships"] = relationships;
    }
    if let Some(bio) = bio {
        data["user_bio"] = serde_json::Value::String(bio.to_string());
    }
    // Relations have rows of their own as soon as there can be one.
    let pairs = roster.len() >= 2;
    let header = match (is_init, pairs) {
        (true, true) => {
            "初始化这个世界：根据下列角色设定安排他们如何相遇（seed），并生成当期剧本。"
        }
        (true, false) => {
            "初始化这个世界：根据下列角色设定推演他们之间的初始关系（seed），并生成当期剧本。"
        }
        (false, _) => "延续这个世界：在 previous_seed 的基础上推演关系发展，并生成当期剧本。",
    };
    let mut rules = WORLD_DIRECTOR_RULES.to_string();
    if pairs {
        rules = rules.replacen(WORLD_DIRECTOR_SEED_RULE, WORLD_DIRECTOR_SEED_RULE_PAIRS, 1);
    }
    rules.push_str(&worldview_sentence(
        worldview,
        carries_world,
        WORLD_DIRECTOR_WORLDVIEW_RULE,
        WORLD_DIRECTOR_WORLDVIEW_CLAUSE,
        WORLD_DIRECTOR_CARD_WORLD_RULE,
    ));
    if posts {
        rules.push_str(WORLD_TOWN_POST_RULES);
        rules.push_str(&clock.post_rule());
        if let Some(max) = images {
            rules.push_str(&world_post::picture_rule(max));
        }
    }
    if recent_life.is_some() {
        rules.push_str(WORLD_STORIES_WM_RULES);
    }
    if roster
        .iter()
        .any(|r| backgrounds.contains_key(&r.instance_id))
    {
        rules.push_str(WORLD_BACKGROUND_RULES);
    }
    if pairs {
        rules.push_str(super::world_pairs::WORLD_PAIRS_RULES);
    }
    if bio.is_some() {
        rules.push_str(WORLD_BIO_RULES);
    }
    format!(
        "{header}\n\n{}\n\n{rules}",
        serde_json::to_string_pretty(&data).unwrap_or_default()
    )
}

/// OpenRouter `response_format` for the director round. `strict` is false —
/// `seed` is deliberately free-form (the engine stores it opaquely). `posts`
/// attaches the `posts` array (schema + required) only where the director
/// writes them — any other round gets no posts key in the schema at all.
/// `pairs` attaches the optional `pairs` array for a roster of two or more.
/// `images` lets a post ask for a picture.
fn world_director_response_format(posts: bool, pairs: bool, images: bool) -> serde_json::Value {
    let mut v = serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "world_director_round",
            "strict": false,
            "schema": {
                "type": "object",
                "required": ["seed", "personas"],
                "properties": {
                    "seed": { "type": "object" },
                    "personas": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["instance_id", "digest", "script_fragments"],
                            "properties": {
                                "instance_id": { "type": "string" },
                                "digest": { "type": "string" },
                                "script_fragments": {
                                    "type": "array",
                                    "items": { "type": "string" }
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    if posts {
        v["json_schema"]["schema"]["properties"]["posts"] = world_post::posts_schema(images);
        v["json_schema"]["schema"]["required"] = serde_json::json!(["seed", "personas", "posts"]);
    }
    if pairs {
        v["json_schema"]["schema"]["properties"]["pairs"] = super::world_pairs::schema();
    }
    v
}

/// Lenient parse: direct JSON first, then the shared balanced-brace block
/// extractor (`super::find_json_block`, in pipeline/mod.rs) for models that
/// wrap JSON in prose/fences.
fn parse_director_output(raw: &str) -> Option<DirectorOutput> {
    if let Ok(v) = serde_json::from_str::<DirectorOutput>(raw) {
        return Some(v);
    }
    let block = super::find_json_block(raw)?;
    serde_json::from_str::<DirectorOutput>(block).ok()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::pipeline::world_pairs::WORLD_PAIRS_RULES;

    /// Noon in Taipei, for a round of 24 hours and a user of no known
    /// language.
    pub(in crate::pipeline) fn clock() -> Clock {
        let voice = UserVoice {
            timezone: Some(chrono_tz::Asia::Taipei),
            language: None,
        };
        Clock::new(voice, "2026-12-31T04:00:00Z".parse().unwrap(), 24)
    }

    #[test]
    fn the_payload_has_the_time_and_posts_have_their_window_and_language() {
        let roster = roster_of(&[Uuid::new_v4()]);
        let voice = UserVoice {
            timezone: None,
            language: Some("zh-Hant".into()),
        };
        let spoken = Clock::new(voice, "2026-12-31T04:00:00Z".parse().unwrap(), 6);
        let read = |clock: &Clock, posts| {
            director_user_payload(
                &serde_json::json!({}),
                &roster,
                &[],
                clock,
                posts,
                None,
                None,
                &std::collections::HashMap::new(),
                None,
                None,
                None,
            )
        };
        let plain = read(&spoken, false);
        assert_eq!(data_of(&plain)["current_time"], "2026-12-31T04:00:00+00:00");
        for absent in ["until", "user_language", "publish_at"] {
            assert!(!plain.contains(absent), "{absent}");
        }
        let posts = read(&spoken, true);
        let d = data_of(&posts);
        assert_eq!(d["until"], "2026-12-31T10:00:00+00:00");
        assert_eq!(d["user_language"], "zh-Hant");
        assert!(posts.contains("用 user_language 指明的语言写"));

        let posts = read(&clock(), true);
        let d = data_of(&posts);
        assert_eq!(d["current_time"], "2026-12-31T12:00:00+08:00");
        assert_eq!(d["until"], "2027-01-01T12:00:00+08:00");
        assert!(
            !posts.contains("user_language"),
            "nothing known, nothing said"
        );
    }

    #[test]
    fn world_audit_user_is_distinct_from_dreaming() {
        assert_eq!(WORLD_AUDIT_USER, "11111111-1111-1111-1111-111111111112");
        assert!(WORLD_AUDIT_USER.ends_with('2'));
    }

    #[test]
    fn parse_director_output_handles_clean_and_fenced_json() {
        let id = Uuid::new_v4();
        let clean = format!(
            r#"{{"seed":{{"arc":"x"}},"personas":[{{"instance_id":"{id}","digest":"d","script_fragments":["f1","f2"]}}]}}"#
        );
        let out = parse_director_output(&clean).expect("clean parses");
        assert_eq!(out.personas.len(), 1);
        assert_eq!(out.personas[0].script_fragments, vec!["f1", "f2"]);
        assert!(
            out.posts.is_empty(),
            "clean sample has no posts key — #[serde(default)] must still parse"
        );

        let fenced = format!("好的：\n```json\n{clean}\n```");
        assert!(parse_director_output(&fenced).is_some(), "fenced parses");

        assert!(parse_director_output("no json at all").is_none());
        assert!(
            parse_director_output(r#"{"personas": []}"#).is_none(),
            "missing seed ⇒ None"
        );
    }

    #[test]
    fn director_payload_flags_init_vs_continuation() {
        let roster = vec![RosterEntry {
            instance_id: Uuid::new_v4(),
            name: "Aria".into(),
            tip_personality: Some("温柔".into()),
            art_metadata: serde_json::json!({"backstory": "咖啡店店主"}),
        }];
        let init = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(init.contains("初始化这个世界"));
        assert!(init.contains("\"previous_seed\": null"));
        assert!(init.contains("Aria"));
        assert!(init.contains("用户是场外人"), "fixed rules always present");

        let cont = director_user_payload(
            &serde_json::json!({"arc": "opening"}),
            &roster,
            &["用户喜欢旅行".into()],
            &clock(),
            false,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(cont.contains("延续这个世界"));
        assert!(cont.contains("\"arc\": \"opening\""));
        assert!(cont.contains("用户喜欢旅行"));
    }

    #[test]
    fn director_payload_recent_life_only_when_stories_active() {
        let inst = Uuid::new_v4();
        let roster = vec![RosterEntry {
            instance_id: inst,
            name: "Aria".into(),
            tip_personality: None,
            art_metadata: serde_json::json!({}),
        }];
        let v1 = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(
            !v1.contains("recent_life"),
            "v1 payload has no stories trace"
        );
        assert!(!v1.contains("个人生活"), "no stories rule for v1");

        let mut life = std::collections::HashMap::new();
        life.insert(inst, vec![("work".to_string(), "定了开业日期".to_string())]);
        let v2 = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            Some(&life),
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(v2.contains("recent_life"));
        assert!(v2.contains("定了开业日期"));
        assert!(v2.contains("各角色的个人生活"), "stories rule appended");
        assert!(
            v2.contains("绝不编造用户的言行"),
            "user-grounding kept at WM layer"
        );
    }

    #[test]
    fn world_director_response_format_shape() {
        let v = world_director_response_format(false, false, false);
        assert_eq!(v["type"], "json_schema");
        assert_eq!(v["json_schema"]["strict"], false);
        let required = v["json_schema"]["schema"]["required"].as_array().unwrap();
        assert!(required.iter().any(|r| r == "seed"));
        assert!(required.iter().any(|r| r == "personas"));
    }

    #[test]
    fn world_director_response_format_town_arm() {
        let base = world_director_response_format(false, false, false);
        assert!(base["json_schema"]["schema"]["properties"]["posts"].is_null());
        assert!(base["json_schema"]["schema"]["properties"]["pairs"].is_null());
        let pairs = &world_director_response_format(false, true, false)["json_schema"]["schema"];
        assert_eq!(pairs["properties"]["pairs"]["type"], "array");
        assert_eq!(pairs["required"], serde_json::json!(["seed", "personas"]));
        let town = world_director_response_format(true, false, false);
        assert_eq!(
            town["json_schema"]["schema"]["properties"]["posts"]["type"],
            "array"
        );
        let required = town["json_schema"]["schema"]["required"]
            .as_array()
            .unwrap();
        assert!(required.iter().any(|r| r == "posts"));
    }

    #[test]
    fn director_payload_mentions_posts_only_for_town() {
        let roster = vec![RosterEntry {
            instance_id: Uuid::new_v4(),
            name: "Aria".into(),
            tip_personality: None,
            art_metadata: serde_json::json!({}),
        }];
        let plain = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(!plain.contains("posts"), "no posts rule for memories-only");
        let town = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            true,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(
            town.contains("posts"),
            "town payload carries the posts rule"
        );
    }

    #[test]
    fn worldview_hash_is_sha256_lowercase_hex() {
        // Known vector: sha256("a").
        assert_eq!(
            worldview_sha256_hex("a"),
            "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb"
        );
        assert_eq!(worldview_sha256_hex("现代都市").len(), 64);
        assert_ne!(worldview_sha256_hex("古代"), worldview_sha256_hex("科幻"));
    }

    #[test]
    fn director_payload_carries_worldview_and_rule() {
        let roster = vec![RosterEntry {
            instance_id: Uuid::new_v4(),
            name: "Aria".into(),
            tip_personality: None,
            art_metadata: serde_json::json!({}),
        }];
        let p = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("赛博朋克近未来都市"),
            None,
            None,
        );
        assert!(
            p.contains("\"worldview\""),
            "payload data carries the worldview key"
        );
        assert!(p.contains("赛博朋克近未来都市"));
        assert!(p.contains("5) 一切设定"), "worldview rule is rule 5");

        // Renumbering lock: conditional rules follow the new rule 5.
        let town = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            true,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(town.contains("6) posts"), "town rule renumbered to 6");
        let mut life = std::collections::HashMap::new();
        life.insert(
            roster[0].instance_id,
            vec![("work".to_string(), "e".to_string())],
        );
        let stories = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            Some(&life),
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(
            stories.contains("7) 各角色的个人生活"),
            "stories rule renumbered to 7"
        );
    }

    /// The director's rules under a custom worldview for a roster of two or
    /// more, as one line; [`WORLD_PAIRS_RULES`] closes them.
    const RULES_UNDER_WORLDVIEW: &str = "规则：1) 用户是场外人：可以被角色们自然提及，但绝不能编造用户做过的事或说过的话。2) seed 只描述角色如何相遇与剧情弧线，供下一轮延续；角色之间的关系以 relationships 为准，不写进 seed。3) 每个角色输出 digest（该角色视角的世界近况摘要，1-2 句）和 script_fragments（当期发生的具体事件片段，每条一句、自成一体、适合单独召回）。4) 只使用给出的 instance_id。5) 一切设定（时代、科技、地点、职业、事件）必须符合 worldview 描述的世界观，不得引入与其冲突的元素。";

    fn entry(name: &str, art: serde_json::Value) -> RosterEntry {
        RosterEntry {
            instance_id: Uuid::new_v4(),
            name: name.into(),
            tip_personality: None,
            art_metadata: art,
        }
    }

    fn payload_of(roster: &[RosterEntry], worldview: Option<&str>) -> String {
        director_user_payload(
            &serde_json::json!({"arc": "opening"}),
            roster,
            &["用户喜欢旅行".into()],
            &clock(),
            false,
            None,
            None,
            &std::collections::HashMap::new(),
            worldview,
            None,
            None,
        )
    }

    fn data_of(payload: &str) -> serde_json::Value {
        serde_json::from_str(payload.split("\n\n").nth(1).unwrap()).unwrap()
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.2: with a custom worldview and no
    /// character carrying a `world`, the payload is what it was, to the
    /// byte, apart from what a roster of two reads about relations.
    #[test]
    fn director_payload_under_a_worldview_and_no_world_is_unchanged() {
        let roster = [
            entry("Aria", serde_json::json!({"backstory": "咖啡店店主"})),
            entry(
                "Mio",
                serde_json::json!({"setting": "nowhere", "lucky": true}),
            ),
            entry("Rin", serde_json::json!({"setting": []})),
        ];
        let personas: Vec<serde_json::Value> = roster
            .iter()
            .map(|r| {
                serde_json::json!({
                    "instance_id": r.instance_id,
                    "name": r.name,
                    "personality": r.tip_personality,
                    "profile": r.art_metadata,
                })
            })
            .collect();
        let data = serde_json::json!({
            "worldview": "现代都市",
            "current_time": "2026-12-31T12:00:00+08:00",
            "previous_seed": {"arc": "opening"},
            "personas": personas,
            "recent_user_memories": ["用户喜欢旅行"],
        });
        assert_eq!(
            payload_of(&roster, Some("现代都市")),
            format!(
                "延续这个世界：在 previous_seed 的基础上推演关系发展，并生成当期剧本。\n\n{}\n\n{RULES_UNDER_WORLDVIEW}{WORLD_PAIRS_RULES}",
                serde_json::to_string_pretty(&data).unwrap()
            )
        );
    }

    /// §3.1, §3.2: a character whose card names a known world carries it as
    /// `world`, a composite as its joined line, and rule 5 then ends with the
    /// clause that lets the worldview win.
    #[test]
    fn director_payload_under_a_worldview_carries_each_world() {
        let roster = [
            entry("Aria", serde_json::json!({})),
            entry("Mio", serde_json::json!({"setting": "modern"})),
            entry(
                "Rin",
                serde_json::json!({"setting": ["shang", "nowhere", "unclothed"]}),
            ),
        ];
        let p = payload_of(&roster, Some("现代都市"));
        let d = data_of(&p);
        assert_eq!(d["worldview"], "现代都市");
        let personas = d["personas"].as_array().unwrap();
        assert!(personas[0].get("world").is_none());
        assert_eq!(personas[1]["world"], "现代");
        assert_eq!(personas[2]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
        assert_eq!(
            personas[2]["profile"]["setting"],
            serde_json::json!(["shang", "nowhere", "unclothed"])
        );
        let rules = format!(
            "{}；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。",
            RULES_UNDER_WORLDVIEW.strip_suffix('。').unwrap()
        );
        assert!(
            p.ends_with(&format!("\n\n{rules}{WORLD_PAIRS_RULES}")),
            "{p}"
        );
        assert!(rules.ends_with(
            "5) 一切设定（时代、科技、地点、职业、事件）必须符合 worldview 描述的世界观，\
             不得引入与其冲突的元素；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。"
        ));
    }

    /// §3.2, §3.3: without a custom worldview the payload has no `worldview`
    /// key and rule 5 reads the characters' own worlds, whether or not any
    /// of them names one.
    #[test]
    fn director_payload_without_a_worldview_reads_the_cards() {
        const RULE_5: &str = "5) 每个角色的设定（时代、科技、地点、职业、事件）必须符合她自己的 world，没有 world 的角色生活在现代；world 不同的角色如何相遇由你安排，但不得改写任何角色的 world。";
        let head = RULES_UNDER_WORLDVIEW.split("5) ").next().unwrap();
        for roster in [
            vec![
                entry("Aria", serde_json::json!({})),
                entry("Mio", serde_json::json!({"setting": "fantasy"})),
                entry("Rin", serde_json::json!({"setting": ["space", "dream"]})),
            ],
            vec![entry("Aria", serde_json::json!({}))],
        ] {
            let p = payload_of(&roster, None);
            let d = data_of(&p);
            assert!(d.get("worldview").is_none(), "{p}");
            assert!(!p.contains("worldview"), "{p}");
            let rules = if roster.len() >= 2 {
                format!("{head}{RULE_5}{WORLD_PAIRS_RULES}")
            } else {
                let head = head.replace(WORLD_DIRECTOR_SEED_RULE_PAIRS, WORLD_DIRECTOR_SEED_RULE);
                format!("{head}{RULE_5}")
            };
            assert!(p.ends_with(&format!("\n\n{rules}")), "{p}");
            let personas = d["personas"].as_array().unwrap();
            assert!(personas[0].get("world").is_none());
            if let Some(mio) = personas.get(1) {
                assert_eq!(mio["world"], "奇幻");
                assert_eq!(
                    personas[2]["world"],
                    "外星人与武士同在的宇宙时代 + 梦境，什么都可能发生"
                );
            }
        }
        // The rules that follow rule 5 follow this wording too.
        let roster = [entry("Aria", serde_json::json!({}))];
        let town = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            true,
            None,
            None,
            &std::collections::HashMap::new(),
            None,
            None,
            None,
        );
        assert!(town.contains(&format!("{RULE_5}6) posts")), "{town}");
    }

    #[test]
    fn the_worldview_sentence_has_three_wordings() {
        let pick =
            |worldview, carries| worldview_sentence(worldview, carries, "甲。", "；乙。", "丙。");
        assert_eq!(pick(Some("w"), false), "甲。");
        assert_eq!(pick(Some("w"), true), "甲；乙。");
        assert_eq!(pick(None, false), "丙。");
        assert_eq!(pick(None, true), "丙。");
    }

    fn roster_of(ids: &[Uuid]) -> Vec<RosterEntry> {
        ids.iter()
            .map(|id| RosterEntry {
                instance_id: *id,
                name: "Aria".into(),
                tip_personality: None,
                art_metadata: serde_json::json!({}),
            })
            .collect()
    }

    #[test]
    fn director_payload_without_backgrounds_has_no_trace() {
        let roster = roster_of(&[Uuid::new_v4()]);
        let p = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            true,
            None,
            None,
            &std::collections::HashMap::new(),
            Some("现代都市"),
            None,
            None,
        );
        assert!(!p.contains("current_background"));
        assert!(!p.contains("带 current_background 的角色"));
    }

    #[test]
    fn director_payload_background_on_its_persona_only() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let roster = roster_of(&[a, b]);
        let mut bg = std::collections::HashMap::new();
        bg.insert(a, "住院（1 天前开始，约 3 天后结束）".to_string());
        let p = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            false,
            None,
            None,
            &bg,
            Some("现代都市"),
            None,
            None,
        );
        let d: serde_json::Value = serde_json::from_str(p.split("\n\n").nth(1).unwrap()).unwrap();
        let personas = d["personas"].as_array().unwrap();
        assert_eq!(
            personas[0]["current_background"],
            "住院（1 天前开始，约 3 天后结束）"
        );
        assert!(personas[1].get("current_background").is_none());
        assert_eq!(p.matches("带 current_background 的角色").count(), 1);
    }

    #[test]
    fn director_payload_background_with_stories_and_town() {
        let a = Uuid::new_v4();
        let roster = roster_of(&[a]);
        let mut bg = std::collections::HashMap::new();
        bg.insert(a, "出差（1 天前开始，约 2 天后结束）".to_string());
        let life = std::collections::HashMap::new();
        let p = director_user_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &clock(),
            true,
            None,
            Some(&life),
            &bg,
            Some("现代都市"),
            None,
            None,
        );
        assert_eq!(p.matches("带 current_background 的角色").count(), 1);
        assert!(
            p.find("各角色的个人生活以其 recent_life 为准").unwrap()
                < p.find("带 current_background 的角色").unwrap(),
            "the background rule follows the stories rule"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_world_persists_seed_and_digests_without_fragments(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('W','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let reply = serde_json::json!({
            "seed": {"arc": "第一幕"},
            "personas": [{
                "instance_id": instance_id,
                "digest": "W 在筹备开店",
                "script_fragments": []
            }]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-world", "model": "w/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();

        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();
        // Claim the owner so claimed_at is actually SET before direct_world
        // runs persist_round — otherwise the `assert!(claimed.is_none())`
        // below is vacuous (never-claimed rows are already NULL).
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];

        direct_world(&state, &resolved, owner, token)
            .await
            .expect("round ok");

        let (seed, digests, version, claimed): (
            serde_json::Value,
            serde_json::Value,
            i32,
            Option<chrono::DateTime<chrono::Utc>>,
        ) = sqlx::query_as(
            "SELECT seed, digests, seed_version, claimed_at \
             FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(seed["arc"], "第一幕");
        assert_eq!(digests[instance_id.to_string()], "W 在筹备开店");
        assert_eq!(version, 2);
        assert!(claimed.is_none());

        let model: Option<String> = sqlx::query_scalar(
            "SELECT model FROM engine.llm_generations WHERE task = 'world_director'",
        )
        .fetch_one(&pool)
        .await
        .expect("the sweeper must record its generation");
        assert!(model.is_some());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_world_resets_on_worldview_change(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('W','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let reply = serde_json::json!({
            "seed": {"arc": "第一幕"},
            "personas": [{
                "instance_id": instance_id,
                "digest": "W 在筹备开店",
                "script_fragments": []
            }]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-world", "model": "w/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();

        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();

        // Two extra pre-seeded rows belonging to a DIFFERENT worldview era
        // than the current '现代都市' row: an old fragment (must be purged)
        // and a stale seed (must not leak into the payload's previous_seed).
        let old_embedding = format!("[{}]", vec!["0"; 512].join(","));
        sqlx::query(
            "INSERT INTO engine.world_memories (owner_uid, instance_id, content, embedding, script_date) \
             VALUES ($1, $2, '旧世界片段', $3::vector, current_date)",
        )
        .bind(owner)
        .bind(instance_id)
        .bind(&old_embedding)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE engine.world_states SET worldview_hash = $2 WHERE owner_uid = $1")
            .bind(owner)
            .bind(worldview_sha256_hex("旧世界观"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.world_states SET seed = '{\"arc\":\"旧剧情\"}'::jsonb WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];

        direct_world(&state, &resolved, owner, token)
            .await
            .expect("round ok");

        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body = String::from_utf8_lossy(&reqs[0].body);
        assert!(
            body.contains("初始化这个世界"),
            "reset forces the init header even though world_states.seed was non-empty"
        );
        assert!(
            body.contains("现代都市"),
            "current worldview reaches the payload"
        );
        assert!(
            !body.contains("旧世界片段"),
            "old-era fragment content must not leak into the payload"
        );
        assert!(
            !body.contains("旧剧情"),
            "reset drops the stale seed — previous_seed must be null, not the old arc"
        );

        let frag_contents: Vec<String> =
            sqlx::query_scalar("SELECT content FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(
            !frag_contents.iter().any(|c| c == "旧世界片段"),
            "the pre-seeded old-era fragment must be purged on reset"
        );

        let (hash, set_at): (Option<String>, Option<chrono::DateTime<chrono::Utc>>) =
            sqlx::query_as(
                "SELECT worldview_hash, worldview_set_at FROM engine.world_states WHERE owner_uid = $1",
            )
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(hash, Some(worldview_sha256_hex("现代都市")));
        assert!(set_at.is_some(), "reset stamps the era start");
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: an enrolled owner with no worldview
    /// row is claimed and directed on the worlds its characters' cards name.
    /// Its first round is a reset that stamps the era; a card's `setting`
    /// changing and a character joining or leaving the roster reset nothing;
    /// writing the custom text, and deleting it, each bring the owner due
    /// within one tick and reset once.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_owner_without_a_worldview_runs_and_resets_only_on_its_text(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let persona = |name: &'static str, art: serde_json::Value| {
            let pool = pool.clone();
            async move {
                let genome: Uuid = sqlx::query_scalar(
                    "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
                     VALUES ($1,'p',$2) RETURNING id",
                )
                .bind(name)
                .bind(art)
                .fetch_one(&pool)
                .await
                .unwrap();
                let instance: Uuid = sqlx::query_scalar(
                    "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
                     VALUES ($1,$2) RETURNING id",
                )
                .bind(genome)
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
                (genome, instance)
            }
        };
        let (aria_genome, aria) = persona("Aria", serde_json::json!({"setting": "fantasy"})).await;
        let (_, rin) = persona("Rin", serde_json::json!({})).await;
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();

        let reply = serde_json::json!({
            "seed": {"arc": "第一幕"},
            "personas": [{"instance_id": aria, "digest": "Aria 在赶路", "script_fragments": []}]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-world", "model": "w/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(4)
            .mount(&mock)
            .await;
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();
        let stored = || async {
            sqlx::query_as::<_, (Option<String>, Option<chrono::DateTime<chrono::Utc>>)>(
                "SELECT worldview_hash, worldview_set_at FROM engine.world_states \
                 WHERE owner_uid = $1",
            )
            .bind(owner)
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let payload = |n: usize| {
            let mock = &mock;
            async move {
                let reqs = mock.received_requests().await.unwrap();
                assert_eq!(reqs.len(), n + 1);
                let body: serde_json::Value = serde_json::from_slice(&reqs[n].body).unwrap();
                body["messages"][1]["content"].as_str().unwrap().to_string()
            }
        };

        // The first round: claimed without a worldview, a reset, the era
        // stamped, the hash of no custom text stored.
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 1);
        let p = payload(0).await;
        let d = data_of(&p);
        assert!(p.starts_with("初始化这个世界"), "{p}");
        assert!(d.get("worldview").is_none(), "{p}");
        let personas = d["personas"].as_array().unwrap();
        assert_eq!(personas[0]["world"], "奇幻");
        assert!(personas[1].get("world").is_none());
        assert!(p.contains("5) 每个角色的设定"), "{p}");
        let (hash, era_1) = stored().await;
        assert_eq!(hash, Some(worldview_sha256_hex("")));
        let era_1 = era_1.expect("the first round stamps the era");
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 0);

        // A card's `setting` changes, one character leaves the roster and
        // another joins: the next round, at its interval, resets nothing.
        sqlx::query("UPDATE engine.persona_genomes SET art_metadata = $2 WHERE id = $1")
            .bind(aria_genome)
            .bind(serde_json::json!({"setting": ["shang", "unclothed"]}))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE engine.persona_instances SET status = 'archived' WHERE id = $1")
            .bind(rin)
            .execute(&pool)
            .await
            .unwrap();
        persona("Mio", serde_json::json!({"setting": "space"})).await;
        assert_eq!(
            run_round(&state, &resolved).await.unwrap(),
            0,
            "neither change makes the owner due"
        );
        sqlx::query(
            "UPDATE engine.world_states SET last_run_at = now() - interval '25 hours' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 1);
        let p = payload(1).await;
        assert!(p.starts_with("延续这个世界"), "{p}");
        let d = data_of(&p);
        assert_eq!(d["previous_seed"]["arc"], "第一幕");
        let personas = d["personas"].as_array().unwrap();
        assert_eq!(personas.len(), 2);
        assert_eq!(personas[0]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
        assert_eq!(personas[1]["world"], "外星人与武士同在的宇宙时代");
        assert_eq!(
            stored().await,
            (Some(worldview_sha256_hex("")), Some(era_1))
        );

        // Writing the custom text: due within one tick, and one reset.
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '武侠江湖')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 1);
        let p = payload(2).await;
        assert!(p.starts_with("初始化这个世界"), "{p}");
        assert_eq!(data_of(&p)["worldview"], "武侠江湖");
        assert!(
            p.contains("；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。"),
            "{p}"
        );
        let (hash, era_2) = stored().await;
        assert_eq!(hash, Some(worldview_sha256_hex("武侠江湖")));
        let era_2 = era_2.unwrap();
        assert!(era_2 > era_1, "writing the text starts a new era");
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 0);

        // Deleting it: due within one tick by the stored hash, and one reset.
        sqlx::query("DELETE FROM engine.world_worldviews WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 1);
        let p = payload(3).await;
        assert!(p.starts_with("初始化这个世界"), "{p}");
        assert!(data_of(&p).get("worldview").is_none(), "{p}");
        let (hash, era_3) = stored().await;
        assert_eq!(hash, Some(worldview_sha256_hex("")));
        assert!(era_3.unwrap() > era_2, "deleting the text starts a new era");
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 0);
    }

    /// An owner enrolled in both layers with one persona they chat with.
    pub(in crate::pipeline) async fn enrolled_persona(pool: &sqlx::PgPool) -> (Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let instance: Uuid = sqlx::query_scalar(
            "WITH g AS (INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
                        VALUES ('W', 'p', '{}') RETURNING id) \
             INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             SELECT id, $1 FROM g RETURNING id",
        )
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap();
        for sql in [
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             SELECT owner_uid, id FROM engine.persona_instances WHERE owner_uid = $1",
        ] {
            sqlx::query(sql).bind(owner).execute(pool).await.unwrap();
        }
        WorldRepo { pool }
            .ensure_states_for_enrollments()
            .await
            .unwrap();
        (owner, instance)
    }

    /// A state whose `task` runs `a/m` with `fallbacks` behind it; each of
    /// `replies` is what that model says, and it must be called exactly once.
    /// Any other model, and any second call, gets a 404.
    pub(in crate::pipeline) async fn director_state(
        pool: &sqlx::PgPool,
        task: &str,
        fallbacks: &[&str],
        replies: &[(&str, &str)],
    ) -> (AppState, wiremock::MockServer) {
        use wiremock::matchers::body_partial_json;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let mock = MockServer::start().await;
        for (model, content) in replies {
            Mock::given(body_partial_json(serde_json::json!({ "model": model })))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": format!("gen-{model}"), "model": model,
                    "choices": [{"message": {"content": content}}],
                })))
                .expect(1)
                .mount(&mock)
                .await;
        }
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.{task}]\nmodel=\"a/m\"\nfallback={fallbacks:?}\n\
                 filter_prompt=\"direct\"\n",
            ))
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        (state, mock)
    }

    /// The models `task` recorded a generation of, by name.
    pub(in crate::pipeline) async fn generations(pool: &sqlx::PgPool, task: &str) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT model FROM engine.llm_generations WHERE task = $1 ORDER BY model",
        )
        .bind(task)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// One tick, and how it left the owner: rounds done, seed, failures in a
    /// row.
    async fn tick(state: &AppState, owner: Uuid) -> (usize, serde_json::Value, i32) {
        let resolved = state.model_config.resolve_world_director().unwrap();
        let done = run_round(state, &resolved).await.unwrap();
        let (seed, failed) = sqlx::query_as(
            "SELECT seed, failed_rounds FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&state.pool)
        .await
        .unwrap();
        (done, seed, failed)
    }

    /// `good` after `DIRECTOR_DELAY` to every director call, and no JSON to one
    /// whose payload says 坏.
    pub(in crate::pipeline) async fn slow_director(
        state: &mut AppState,
        good: &str,
    ) -> wiremock::MockServer {
        use wiremock::matchers::body_string_contains;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let mock = MockServer::start().await;
        let answer = |content: &str| {
            ResponseTemplate::new(200)
                .set_delay(DIRECTOR_DELAY)
                .set_body_json(serde_json::json!({
                    "id": "g", "model": "a/m",
                    "choices": [{"message": {"content": content}}],
                }))
        };
        Mock::given(body_string_contains("坏"))
            .respond_with(answer("not json"))
            .with_priority(1)
            .mount(&mock)
            .await;
        Mock::given(wiremock::matchers::any())
            .respond_with(answer(good))
            .mount(&mock)
            .await;
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        mock
    }

    pub(in crate::pipeline) const DIRECTOR_DELAY: std::time::Duration =
        std::time::Duration::from_secs(2);

    /// Four owners claimed at once take one director's time, not four, and the
    /// one whose round fails gives back its own claim alone.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_claimed_batch_runs_side_by_side(pool: sqlx::PgPool) {
        let (mut owners, mut instances) = (Vec::new(), Vec::new());
        for _ in 0..4 {
            let (owner, instance) = enrolled_persona(&pool).await;
            owners.push(owner);
            instances.push(instance);
        }
        let failing = owners[1];
        sqlx::query("INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '坏')")
            .bind(failing)
            .execute(&pool)
            .await
            .unwrap();
        let (mut state, _unused) = director_state(&pool, WORLD_TASK, &[], &[]).await;
        let _mock = slow_director(&mut state, &good_world(&instances)).await;
        let resolved = state.model_config.resolve_world_director().unwrap();
        let started = std::time::Instant::now();
        assert_eq!(run_round(&state, &resolved).await.unwrap(), 3);
        assert!(started.elapsed() < DIRECTOR_DELAY * 2);
        let failed: Vec<(Uuid, i32)> = sqlx::query_as(
            "SELECT owner_uid, failed_rounds FROM engine.world_states \
             WHERE failed_rounds > 0 OR claimed_at IS NOT NULL OR last_run_at IS NULL",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(failed, [(failing, 1)]);
    }

    /// A round with a word on each of `instances`.
    fn good_world(instances: &[Uuid]) -> String {
        let personas: Vec<serde_json::Value> = instances
            .iter()
            .map(|i| serde_json::json!({"instance_id": i, "digest": "近况"}))
            .collect();
        serde_json::json!({"seed": {"arc": "一"}, "personas": personas}).to_string()
    }

    /// A schema's empty shell, and a round about nobody in the roster, are
    /// replies that did not parse.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_shell_goes_to_the_fallback(pool: sqlx::PgPool) {
        let (owner, instance) = enrolled_persona(&pool).await;
        let good = good_world(&[instance]);
        let (state, _mock) = director_state(
            &pool,
            WORLD_TASK,
            &["b/m"],
            &[
                ("a/m", r#"{"seed": {}, "personas": [], "posts": []}"#),
                ("b/m", &good),
            ],
        )
        .await;
        assert_eq!(
            tick(&state, owner).await,
            (1, serde_json::json!({"arc": "一"}), 0)
        );

        let (owner, _) = enrolled_persona(&pool).await;
        let stranger = good_world(&[Uuid::new_v4()]);
        let (state, _mock) = director_state(&pool, WORLD_TASK, &[], &[("a/m", &stranger)]).await;
        assert_eq!(tick(&state, owner).await, (0, serde_json::json!({}), 1));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_seed_leaves_the_previous_one(pool: sqlx::PgPool) {
        let (owner, instance) = enrolled_persona(&pool).await;
        // A world already under way: the hash of no custom worldview.
        sqlx::query(
            "UPDATE engine.world_states SET seed = '{\"arc\": \"旧\"}', worldview_hash = $2 \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .bind(worldview_sha256_hex(""))
        .execute(&pool)
        .await
        .unwrap();
        let reply = serde_json::json!({
            "seed": {},
            "personas": [{"instance_id": instance, "digest": "近况"}],
        })
        .to_string();
        let (state, _mock) = director_state(&pool, WORLD_TASK, &[], &[("a/m", &reply)]).await;
        assert_eq!(
            tick(&state, owner).await,
            (1, serde_json::json!({"arc": "旧"}), 0)
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_reply_that_does_not_parse_goes_to_the_fallback(pool: sqlx::PgPool) {
        let (owner, instance) = enrolled_persona(&pool).await;
        let good = good_world(&[instance]);
        let (state, _mock) = director_state(
            &pool,
            WORLD_TASK,
            &["b/m", "c/m"],
            &[("a/m", "not json"), ("b/m", &good)],
        )
        .await;
        assert_eq!(
            tick(&state, owner).await,
            (1, serde_json::json!({"arc": "一"}), 0)
        );
        assert_eq!(generations(&pool, WORLD_TASK).await, ["a/m", "b/m"]);
    }

    /// Two bad replies are the end of the round, and the next tick does not
    /// call again.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_round_that_fails_twice_waits(pool: sqlx::PgPool) {
        let (owner, _) = enrolled_persona(&pool).await;
        let (state, _mock) = director_state(
            &pool,
            WORLD_TASK,
            &["b/m", "c/m"],
            &[("a/m", "not json"), ("b/m", "not json")],
        )
        .await;
        for _ in 0..2 {
            assert_eq!(tick(&state, owner).await, (0, serde_json::json!({}), 1));
        }
        assert_eq!(generations(&pool, WORLD_TASK).await, ["a/m", "b/m"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn without_a_fallback_a_bad_reply_costs_one_call(pool: sqlx::PgPool) {
        let (owner, _) = enrolled_persona(&pool).await;
        let (state, _mock) = director_state(&pool, WORLD_TASK, &[], &[("a/m", "not json")]).await;
        assert_eq!(tick(&state, owner).await, (0, serde_json::json!({}), 1));
        assert_eq!(generations(&pool, WORLD_TASK).await, ["a/m"]);
    }

    /// What a call for a number comes to when each model of `slow` answers
    /// after 5 seconds, `b/m` at once unless it is slow too, and the limit is
    /// 200 ms.
    async fn call_with_slow(pool: sqlx::PgPool, slow: &[&str]) -> Result<i32, String> {
        use wiremock::matchers::body_partial_json;
        use wiremock::{Mock, ResponseTemplate};

        let (state, mock) = director_state(&pool, WORLD_TASK, &["b/m"], &[]).await;
        for model in ["a/m", "b/m"] {
            let delay = if slow.contains(&model) { 5 } else { 0 };
            Mock::given(body_partial_json(serde_json::json!({ "model": model })))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_delay(std::time::Duration::from_secs(delay))
                        .set_body_json(serde_json::json!({
                            "id": "gen", "model": model,
                            "choices": [{"message": {"content": "7"}}],
                        })),
                )
                .expect(1)
                .mount(&mock)
                .await;
        }
        let req = ChatRequest {
            model: "a/m".into(),
            fallback_model: vec!["b/m".into()],
            ..Default::default()
        };
        let limit = std::time::Duration::from_millis(200);
        call_director(&state, WORLD_TASK, req, limit, |r| r.parse().ok())
            .await
            .map(|(n, _)| n)
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_hung_director_call_goes_to_the_fallback(pool: sqlx::PgPool) {
        assert_eq!(call_with_slow(pool, &["a/m"]).await, Ok(7));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_hung_director_call_fails_the_round(pool: sqlx::PgPool) {
        let err = call_with_slow(pool, &["a/m", "b/m"]).await.unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }

    #[test]
    fn a_bio_rides_with_its_rule_and_leaves_no_trace_without_one() {
        let payload = |bio| {
            director_user_payload(
                &serde_json::json!({}),
                &[],
                &[],
                &clock(),
                false,
                None,
                None,
                &std::collections::HashMap::new(),
                None,
                None,
                bio,
            )
        };
        let with = payload(Some("这位用户爱安静。"));
        assert_eq!(data_of(&with)["user_bio"], "这位用户爱安静。");
        assert!(with.ends_with(WORLD_BIO_RULES));
        assert!(!payload(None).contains("user_bio"));
    }

    #[test]
    fn a_roster_of_two_reads_relations_apart_from_the_seed() {
        let member = |name: &str| RosterEntry {
            instance_id: Uuid::new_v4(),
            name: name.into(),
            tip_personality: None,
            art_metadata: serde_json::json!({}),
        };
        let text = |seed: &serde_json::Value, roster: &[RosterEntry], relationships| {
            director_user_payload(
                seed,
                roster,
                &[],
                &clock(),
                false,
                None,
                None,
                &std::collections::HashMap::new(),
                None,
                relationships,
                None,
            )
        };
        let (fresh, later) = (serde_json::json!({}), serde_json::json!({"arc": "一"}));
        let two = [member("云"), member("岚")];
        let p = text(&fresh, &two, None);
        assert!(p.starts_with(
            "初始化这个世界：根据下列角色设定安排他们如何相遇（seed），并生成当期剧本。"
        ));
        assert!(p.contains(
            "2) seed 只描述角色如何相遇与剧情弧线，供下一轮延续；\
             角色之间的关系以 relationships 为准，不写进 seed。3) "
        ));
        assert!(p.contains("9) relationships 里的 frith 是既定事实"));
        assert!(!p.contains("\"relationships\""), "no relation, no key");
        let p = text(&later, &two, Some(serde_json::json!([{"frith": "姐妹"}])));
        let data: serde_json::Value =
            serde_json::from_str(p.split("\n\n").nth(1).unwrap()).unwrap();
        assert_eq!(data["relationships"][0]["frith"], "姐妹");

        let p = text(&fresh, &two[..1], None);
        assert!(p.contains("推演他们之间的初始关系（seed）"));
        assert!(p.contains(WORLD_DIRECTOR_SEED_RULE));
        assert!(!p.contains("pairs"));
    }

    /// A broken entry costs itself alone, and her chemistry toward another
    /// persona does not rise while she is dating the user.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_round_moves_the_pairs_that_met(pool: sqlx::PgPool) {
        let (owner, first) = enrolled_persona(&pool).await;
        let second = crate::routes::companion::testutil::seed_persona_instance(&pool, owner).await;
        sqlx::query(
            "INSERT INTO engine.companion_affinity \
                 (session_id, user_id, instance_id, relationship_status) \
             SELECT id, user_id, instance_id, 'dating' FROM engine.chat_sessions \
             WHERE instance_id = $1",
        )
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();
        let reply = serde_json::json!({
            "seed": {"arc": "一"},
            "personas": [{"instance_id": first, "digest": "近况", "script_fragments": []}],
            "pairs": [
                {"a": first, "b": "someone", "content": "x"},
                {"a": first, "b": second, "content": "一起喝茶",
                 "a_to_b": {"trust": 1, "tension": 2}, "b_to_a": {"trust": 1, "tension": 2}},
            ],
        });
        let (state, _mock) = director_state(
            &pool,
            WORLD_TASK,
            &["b/m"],
            &[("a/m", "not json"), ("b/m", &reply.to_string())],
        )
        .await;
        assert_eq!(tick(&state, owner).await.0, 1);

        let rows = eros_engine_store::relations::RelationRepo { pool: &pool }
            .of(first, true, 8)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let philia = rows[0].philia.as_ref().unwrap();
        assert_eq!(philia.recent[0].1, "一起喝茶");
        let (hers, others) = if rows[0].a == first {
            (philia.philia.ab, philia.philia.ba)
        } else {
            (philia.philia.ba, philia.philia.ab)
        };
        assert!(hers.trust > 0.0 && others.trust > 0.0);
        assert_eq!(hers.tension, 0.0, "she is dating the user");
        assert!(others.tension > 0.0, "the other may still fall for her");
        let generation: String =
            sqlx::query_scalar("SELECT generation_id FROM engine.persona_philia_events")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(generation, "gen-b/m", "the reply that was read");
    }

    #[test]
    fn the_retry_takes_the_model_after_the_one_that_served() {
        let req = ChatRequest {
            model: "a".into(),
            fallback_model: vec!["b".into(), "".into(), "c".into()],
            temperature: 0.5,
            ..Default::default()
        };
        let next = |served: Option<&str>| {
            retry_request(&req, served).map(|r| {
                assert!(r.fallback_model.is_empty(), "one call, no chain");
                assert_eq!(r.temperature, 0.5);
                r.model
            })
        };
        assert_eq!(next(Some("a")).as_deref(), Some("b"));
        assert_eq!(next(None).as_deref(), Some("b"));
        assert_eq!(next(Some("b")).as_deref(), Some("c"));
        assert_eq!(next(Some("c")), None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_world_parse_failure_writes_nothing(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('X','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO engine.persona_instances (genome_id, owner_uid) VALUES ($1,$2)")
            .bind(genome_id)
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-bad", "model": "w/m",
                "choices": [{"message": {"content": "这不是 JSON"}}],
            })))
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();
        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];

        let err = direct_world(&state, &resolved, owner, token)
            .await
            .unwrap_err();
        assert!(err.contains("did not parse"));

        // Nothing persisted: version still 1, seed still {}, no memories.
        let (seed, version): (serde_json::Value, i32) = sqlx::query_as(
            "SELECT seed, seed_version FROM engine.world_states WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(seed, serde_json::json!({}));
        assert_eq!(version, 1);
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.world_memories WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_world_skips_posts_when_town_disabled(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('W','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Owner is town-enrolled at the DB level — the kill-switch must win
        // over this, not just gate on it.
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, town_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let reply = serde_json::json!({
            "seed": {"arc": "第一幕"},
            "personas": [{
                "instance_id": instance_id,
                "digest": "W 在筹备开店",
                "script_fragments": []
            }],
            "posts": [{
                "instance_id": instance_id,
                "content": "开业啦",
                "publish_at": chrono::Utc::now().to_rfc3339()
            }]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-world", "model": "w/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.config.world.town_disabled = true;
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();

        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];

        direct_world(&state, &resolved, owner, token)
            .await
            .expect("round ok");

        let posts: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.world_posts WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            posts, 0,
            "town_disabled must suppress posts even when town_enabled=true"
        );

        let (seed, digests): (serde_json::Value, serde_json::Value) =
            sqlx::query_as("SELECT seed, digests FROM engine.world_states WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(seed["arc"], "第一幕");
        assert_eq!(digests[instance_id.to_string()], "W 在筹备开店");
    }

    /// End-to-end wiring proof for the DB-driven `stories_active` branch
    /// (spec §4): a real `persona_story_events` row for a stories-enabled
    /// owner must reach the director's actual OpenRouter payload via
    /// `StoryRepo::events_since` + `director_user_payload`, not just the
    /// pure-layer unit test's hand-built HashMap.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_world_injects_recent_life_when_stories_active(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('W','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        // last_run_at stays NULL for this never-run owner — direct_world's
        // `since` fallback (now() - 24h) is what must pick up this event.
        sqlx::query(
            "INSERT INTO engine.persona_story_events \
             (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'work', '刚拿到新工作的offer', current_date)",
        )
        .bind(owner)
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();

        let reply = serde_json::json!({
            "seed": {"arc": "第一幕"},
            "personas": [{
                "instance_id": instance_id,
                "digest": "W 在筹备开店",
                "script_fragments": []
            }]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-world", "model": "w/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n\
                 [tasks.world_stories_director]\nmodel=\"w/s\"\nfilter_prompt=\"live\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();
        assert!(
            state
                .model_config
                .resolve_world_stories_director()
                .is_some(),
            "world_stories_director must resolve for stories_active to be true"
        );

        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();
        // First-sight-of-worldview is a reset, which suppresses recent_life;
        // this test exercises the normal continuation path — pre-stamp the
        // hash the round will compute so it is NOT a reset.
        sqlx::query("UPDATE engine.world_states SET worldview_hash = $2 WHERE owner_uid = $1")
            .bind(owner)
            .bind(worldview_sha256_hex("现代都市"))
            .execute(&pool)
            .await
            .unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (owner_claimed, token) = claimed[0];
        assert_eq!(owner_claimed, owner);

        direct_world(&state, &resolved, owner, token)
            .await
            .expect("round ok");

        // The key assertion: the real DB-driven recent_life glue must have
        // put the story event's content into the actual LLM request body —
        // not just a hand-built HashMap in the pure-layer unit test.
        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body = String::from_utf8_lossy(&reqs[0].body);
        assert!(
            body.contains("recent_life"),
            "payload must carry the recent_life key when stories-active"
        );
        assert!(
            body.contains("刚拿到新工作的offer"),
            "the story event content must reach the director payload"
        );

        // And the round completed successfully end-to-end.
        let (seed, digests): (serde_json::Value, serde_json::Value) =
            sqlx::query_as("SELECT seed, digests FROM engine.world_states WHERE owner_uid = $1")
                .bind(owner)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(seed["arc"], "第一幕");
        assert_eq!(digests[instance_id.to_string()], "W 在筹备开店");
    }

    /// spec §7 coverage gap: `recent_life` must be suppressed on a reset
    /// round even when stories are active and a real `persona_story_events`
    /// row exists — `direct_world`'s `stories_active && !reset` guard, not
    /// just the pure-layer unit test's hand-built HashMap. The reset purges
    /// story data in the same transaction (spec §2 reset inventory), so
    /// feeding the pre-reset event into this round's payload would leak
    /// old-era content into the new world.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn direct_world_reset_suppresses_recent_life(pool: sqlx::PgPool) {
        use wiremock::matchers::{method, path as wm_path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('W','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, stories_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.persona_story_events \
             (owner_uid, instance_id, category, content, story_date) \
             VALUES ($1, $2, 'work', '刚拿到新工作的offer', current_date)",
        )
        .bind(owner)
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();

        let reply = serde_json::json!({
            "seed": {"arc": "第一幕"},
            "personas": [{
                "instance_id": instance_id,
                "digest": "W 在筹备开店",
                "script_fragments": []
            }]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-world", "model": "w/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n\
                 [tasks.world_stories_director]\nmodel=\"w/s\"\nfilter_prompt=\"live\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        let resolved = state.model_config.resolve_world_director().unwrap();
        assert!(
            state
                .model_config
                .resolve_world_stories_director()
                .is_some(),
            "world_stories_director must resolve for stories_active to be true"
        );

        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        repo.ensure_states_for_enrollments().await.unwrap();
        // Stamp a DIFFERENT worldview hash than the current content's — this
        // round must compute a mismatch and take the reset path.
        sqlx::query("UPDATE engine.world_states SET worldview_hash = $2 WHERE owner_uid = $1")
            .bind(owner)
            .bind(worldview_sha256_hex("旧世界观"))
            .execute(&pool)
            .await
            .unwrap();
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (owner_claimed, token) = claimed[0];
        assert_eq!(owner_claimed, owner);

        direct_world(&state, &resolved, owner, token)
            .await
            .expect("round ok");

        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body = String::from_utf8_lossy(&reqs[0].body);
        assert!(
            body.contains("初始化这个世界"),
            "reset forces the init header"
        );
        assert!(
            !body.contains("recent_life"),
            "reset must suppress recent_life even though stories are active \
             and a persona_story_events row exists"
        );
        assert!(
            !body.contains("刚拿到新工作的offer"),
            "the suppressed pre-reset event's content must not leak into the payload"
        );
    }
}
