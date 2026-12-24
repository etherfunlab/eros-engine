// SPDX-License-Identifier: AGPL-3.0-only

use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub auth: Arc<dyn crate::auth::AuthValidator>,
    pub config: ServerConfig,
    pub openrouter: Arc<eros_engine_llm::openrouter::OpenRouterClient>,
    pub embed: Arc<eros_engine_llm::embedding::EmbeddingRouter>,
    pub model_config: Arc<eros_engine_llm::model_config::ModelConfig>,
    /// Compiled `[tasks.chat_companion].output_regex` rules, built once at boot
    /// (fail-fast). Empty when none configured. Read by `drive_chat_burst`.
    pub output_regex: Arc<Vec<eros_engine_llm::model_config::CompiledRegexRule>>,
    pub stream_slots: Arc<StreamSlots>,
    /// Whether `[tasks.world_director]` resolves to `Some` (a usable
    /// filter_prompt is present), computed once at boot. Gates
    /// `fetch_world_context` so a deployment with the section absent never
    /// pays the `world_states`/`world_enrollments` JOIN on the reply path —
    /// distinct from `config.world.disabled` / `prompt_disabled`, which are
    /// operator env-var kill switches for a subsystem that IS configured.
    pub world_configured: bool,
    /// Whether `[tasks.world_stories_director]` resolves to `Some` (a usable
    /// filter_prompt is present), computed once at boot. Mirrors
    /// `world_configured` but for the world-stories subsystem — distinct from
    /// `config.world.stories_disabled` / `stories_prompt_disabled`, which are
    /// operator env-var kill switches for a subsystem that IS configured.
    /// Read by `fetch_stories_context`'s gating.
    pub stories_configured: bool,
    /// Wake-up for the chat-queue worker: the async endpoint nudges it after a
    /// successful enqueue so single sends start generating immediately instead
    /// of waiting out a poll tick (spec §6 Wake-up).
    pub chat_queue_notify: Arc<tokio::sync::Notify>,
    /// Bring-your-own-key runtime: guarded client and round-robin cursors.
    pub byok: crate::byok::ByokRuntime,
}

/// Parse `OPENROUTER_USAGE_HIDDEN_KEYS` into a `HashSet<String>`.
/// Comma-separated; whitespace trimmed around each entry; empty
/// entries skipped. `None` or blank input → empty set (pass-through).
/// Extracted as a free function so tests don't have to mutate process
/// env to exercise edge cases.
pub(crate) fn parse_usage_hidden_keys(raw: Option<&str>) -> HashSet<String> {
    raw.unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Knobs for the human_insights_snapshot sweeper. Defaults: daily
/// 23:00 SGT, enabled. The cron string is stored raw and validated by
/// the sweeper at task start (so an invalid expression fails the sweeper
/// task only, not the whole server boot).
#[derive(Clone, Debug)]
pub struct SnapshotConfig {
    pub disabled: bool,
    pub cron: String,
    pub tz: chrono_tz::Tz,
}

/// Pure parser for the three env vars. Mirrors `parse_usage_hidden_keys`
/// in that tests can exercise edge cases without touching process env.
///
/// - `SNAPSHOT_DISABLED=1` → disabled
/// - `SNAPSHOT_CRON` raw 6-field cron string (default `"0 0 23 * * *"`)
/// - `SNAPSHOT_TZ` IANA zone (default `"Asia/Singapore"`; falls back on parse failure)
pub(crate) fn parse_snapshot_config(
    disabled_raw: Option<&str>,
    cron_raw: Option<&str>,
    tz_raw: Option<&str>,
) -> SnapshotConfig {
    let disabled = disabled_raw.map(|v| v == "1").unwrap_or(false);
    let cron = cron_raw
        .map(str::to_owned)
        .unwrap_or_else(|| "0 0 23 * * *".to_string());
    let tz = tz_raw
        .and_then(|s| s.parse::<chrono_tz::Tz>().ok())
        .unwrap_or(chrono_tz::Asia::Singapore);
    SnapshotConfig { disabled, cron, tz }
}

/// Parse `PROMPT_LOG_DIR`. Empty or unset ⇒ `None` (logging disabled).
/// Any non-empty value is the destination directory for raw prompt logs.
pub(crate) fn parse_prompt_log_dir(raw: Option<&str>) -> Option<std::path::PathBuf> {
    raw.filter(|s| !s.is_empty()).map(std::path::PathBuf::from)
}

/// Pure boolean-env parser. Accepts exactly `"1"` / `"true"`; everything
/// else (including unset) is `false` — the `DREAMING_DISABLED` convention.
pub(crate) fn parse_bool_flag(raw: Option<&str>) -> bool {
    raw.map(|v| v == "1" || v == "true").unwrap_or(false)
}

/// Affinity 3.0 tuning from `AFFINITY_*` env vars, falling back per-knob to
/// the core defaults (which reproduce the 2.0 effective envelope).
pub(crate) fn affinity_tuning_from_env() -> eros_engine_core::affinity::AffinityTuning {
    affinity_tuning_from(|name| std::env::var(name).ok())
}

/// Testable core of `affinity_tuning_from_env`. Every knob is domain-checked;
/// an out-of-domain or non-finite value keeps the default and warns — an env
/// typo must degrade to defaults, never reach the pipeline (a penalty start of
/// 1 divides by zero, and NaN survives the axis clamp into stored state).
pub(crate) fn affinity_tuning_from(
    get: impl Fn(&str) -> Option<String>,
) -> eros_engine_core::affinity::AffinityTuning {
    let mut t = eros_engine_core::affinity::AffinityTuning::default();
    {
        let knob = |name: &str, slot: &mut f64, ok: fn(f64) -> bool| {
            let Some(raw) = get(name) else { return };
            match raw.trim().parse::<f64>() {
                Ok(v) if v.is_finite() && ok(v) => *slot = v,
                _ => tracing::warn!("invalid {name}={raw:?}; keeping default {}", *slot),
            }
        };
        knob("AFFINITY_GRADE_UNIT_BOND", &mut t.grade_unit_bond, |v| {
            v >= 0.0
        });
        knob("AFFINITY_GRADE_UNIT_CHEM", &mut t.grade_unit_chem, |v| {
            v >= 0.0
        });
        knob("AFFINITY_NEG_FACTOR", &mut t.neg_factor, |v| v >= 0.0);
        knob(
            "AFFINITY_CROSS_PENALTY_RATIO",
            &mut t.cross_penalty_ratio,
            |v| v >= 0.0,
        );
        knob(
            "AFFINITY_CROSS_PENALTY_START",
            &mut t.cross_penalty_start,
            |v| (0.0..1.0).contains(&v),
        );
        knob("AFFINITY_DELTA_THRESHOLD", &mut t.delta_threshold, |v| {
            v >= 0.0
        });
        knob("AFFINITY_DEMO_BOOST", &mut t.demo_boost, |v| v >= 0.0);
        // ≤ 0.24 keeps the floor strictly below level 2's minimum
        // (1/3·B(0) ≈ 0.2436), so it can never override a non-cold verdict.
        knob("AFFINITY_FLOOR_RATIO", &mut t.floor_ratio, |v| {
            (0.0..=0.24).contains(&v)
        });
        knob("AFFINITY_TIME_DECAY_RATE", &mut t.time_decay_rate, |v| {
            v >= 0.0
        });
        knob("AFFINITY_TIME_DECAY_FLOOR", &mut t.time_decay_floor, |v| {
            (0.0..=1.0).contains(&v)
        });
        knob(
            "AFFINITY_ACTIVITY_TURN_SHARE",
            &mut t.activity_turn_share,
            |v| v >= 0.0,
        );
    }
    {
        let cap = |name: &str, slot: &mut u32| {
            let Some(raw) = get(name) else { return };
            match raw.trim().parse::<u32>() {
                Ok(v) => *slot = v,
                Err(_) => tracing::warn!("invalid {name}={raw:?}; keeping default {}", *slot),
            }
        };
        cap(
            "AFFINITY_ACTIVITY_TURN_CAP_SHORT",
            &mut t.activity_turn_cap_short,
        );
        cap(
            "AFFINITY_ACTIVITY_TURN_CAP_MID",
            &mut t.activity_turn_cap_mid,
        );
    }
    if let Some(raw) = get("AFFINITY_TIER_DECAY") {
        match parse_tier_decay(&raw) {
            Some(table) => t.tier_decay = table,
            None => {
                tracing::warn!("invalid AFFINITY_TIER_DECAY={raw:?}; keeping default table")
            }
        }
    }
    t
}

/// Exactly five comma-separated finite non-negative values — anything else
/// rejects the whole table. Positional by design: silently dropping a bad
/// entry would shift every later tier's factor. No upper bound: factors above
/// 1 amplify a tier and are a legitimate tuning direction, not poison.
pub(crate) fn parse_tier_decay(raw: &str) -> Option<[f64; 5]> {
    let fields: Vec<&str> = raw.split(',').collect();
    if fields.len() != 5 {
        return None;
    }
    let mut out = [0.0f64; 5];
    for (slot, field) in out.iter_mut().zip(&fields) {
        let v = field.trim().parse::<f64>().ok()?;
        if !v.is_finite() || v < 0.0 {
            return None;
        }
        *slot = v;
    }
    Some(out)
}

/// Knobs for the world-memories subsystem. Defaults: disabled off, prompt
/// injection off, town disabled off, stories disabled off, stories-prompt
/// injection off, 300-second sweep cadence.
#[derive(Clone, Debug)]
pub struct WorldConfig {
    pub disabled: bool,         // WORLD_DISABLED — master switch
    pub prompt_disabled: bool,  // WORLD_PROMPT_DISABLED — injection-only valve
    pub town_disabled: bool,    // WORLD_TOWN_DISABLED — town sweeper switch
    pub stories_disabled: bool, // WORLD_STORIES_DISABLED — stories rounds + injection off
    // Read by `fetch_stories_context`'s prompt-injection gating.
    pub stories_prompt_disabled: bool, // WORLD_STORIES_PROMPT_DISABLED — injection-only valve
    pub tick: Duration,                // WORLD_TICK_SECS, default 300
}

/// Pure parser for the six world-memories env vars (spec §3.1).
/// Booleans accept "1"/"true" — the DREAMING_DISABLED convention.
pub(crate) fn parse_world_config(
    disabled_raw: Option<&str>,
    prompt_disabled_raw: Option<&str>,
    town_disabled_raw: Option<&str>,
    stories_disabled_raw: Option<&str>,
    stories_prompt_disabled_raw: Option<&str>,
    tick_raw: Option<&str>,
) -> WorldConfig {
    let flag = |raw: Option<&str>| raw.map(|v| v == "1" || v == "true").unwrap_or(false);
    WorldConfig {
        disabled: flag(disabled_raw),
        prompt_disabled: flag(prompt_disabled_raw),
        town_disabled: flag(town_disabled_raw),
        stories_disabled: flag(stories_disabled_raw),
        stories_prompt_disabled: flag(stories_prompt_disabled_raw),
        tick: Duration::from_secs(tick_raw.and_then(|v| v.parse().ok()).unwrap_or(300)),
    }
}

/// Knobs for the async chat-turn queue worker (spec
/// docs/superpowers/specs/2026-08-20-async-chat-endpoint-design.md §6).
/// Defaults: enabled, 5s poll tick, 4-way concurrency, 300s stale-claim
/// threshold, 3 max attempts before a turn goes terminally `failed`, a
/// 20-deep per-session pending cap, and a 300s per-turn generation timeout.
/// `pending_cap` is read by the v2 async endpoint's depth check; the rest
/// are consumed by `pipeline::chat_queue::worker`.
#[derive(Clone, Debug)]
pub struct ChatQueueConfig {
    pub disabled: bool,
    pub tick: Duration,
    pub concurrency: usize,
    pub claim_stale: Duration,
    pub max_attempts: i32,
    pub pending_cap: i64,
    pub generation_timeout: Duration,
}

/// Pure parser for the seven `CHAT_QUEUE_*` env vars. Mirrors
/// `parse_world_config`'s style: the boolean accepts "1"/"true", and every
/// numeric knob falls back to its default on a missing or unparsable value —
/// a garbage env var must degrade to the default, never poison the field.
pub(crate) fn parse_chat_queue_config(
    disabled_raw: Option<&str>,
    tick_raw: Option<&str>,
    concurrency_raw: Option<&str>,
    claim_stale_raw: Option<&str>,
    max_attempts_raw: Option<&str>,
    pending_cap_raw: Option<&str>,
    generation_timeout_raw: Option<&str>,
) -> ChatQueueConfig {
    let flag = |raw: Option<&str>| raw.map(|v| v == "1" || v == "true").unwrap_or(false);
    // Zero/negative values fall back to defaults, like unparseable ones:
    // tick=0 panics tokio's interval, max_attempts<=0 makes the first failure
    // terminal, pending_cap<=0 rejects every enqueue, and a zero timeout or
    // stale window flails. Concurrency 0 stays meaningful (claim nothing —
    // the reap-only kill switch).
    let secs = |raw: Option<&str>, default: u64| {
        Duration::from_secs(
            raw.and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v >= 1)
                .unwrap_or(default),
        )
    };
    ChatQueueConfig {
        disabled: flag(disabled_raw),
        tick: secs(tick_raw, 5),
        concurrency: concurrency_raw.and_then(|v| v.parse().ok()).unwrap_or(4),
        claim_stale: secs(claim_stale_raw, 300),
        max_attempts: max_attempts_raw
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|&v| v >= 1)
            .unwrap_or(3),
        pending_cap: pending_cap_raw
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|&v| v >= 1)
            .unwrap_or(20),
        generation_timeout: secs(generation_timeout_raw, 300),
    }
}

/// Knobs for the views reader's idle sweeper.
#[derive(Clone, Debug)]
pub struct ViewExtractionConfig {
    /// Sweep interval; `Duration::ZERO` keeps the sweeper from starting.
    pub tick: Duration,
    /// Users claimed per tick.
    pub batch: i64,
}

/// Pure parser for the `VIEW_EXTRACTION_*` env vars; unparseable values keep
/// their defaults. A truthy `VIEW_EXTRACTION_DISABLED` (or a zero tick)
/// disables the sweeper; `batch` is clamped to at least 1.
pub(crate) fn parse_view_extraction_config(
    disabled: Option<&str>,
    tick_secs: Option<&str>,
    batch: Option<&str>,
) -> ViewExtractionConfig {
    ViewExtractionConfig {
        tick: if parse_bool_flag(disabled) {
            Duration::ZERO
        } else {
            Duration::from_secs(tick_secs.and_then(|v| v.parse().ok()).unwrap_or(300))
        },
        batch: batch
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(20)
            .max(1),
    }
}

/// Knobs for the profile-rebuild sweeper, which flushes users whose ledger
/// facts have sat unrebuilt for `idle`.
#[derive(Clone, Debug)]
pub struct ProfileRebuildConfig {
    /// Sweep interval; `Duration::ZERO` keeps the sweeper from starting.
    pub tick: Duration,
    /// How long a user's last new fact must have sat before the sweeper rebuilds.
    pub idle: Duration,
    /// Age after which a rebuild claim is taken as a dead worker's and re-claimed.
    pub claim_stale: Duration,
    /// Users rebuilt per tick.
    pub batch: i64,
}

/// Pure parser for the `PROFILE_REBUILD_*` env vars; unparseable values keep
/// their defaults. A truthy `PROFILE_REBUILD_DISABLED` (or a zero tick) disables
/// the sweeper; `batch` is clamped to at least 1 so a tick always makes progress.
pub(crate) fn parse_profile_rebuild_config(
    disabled: Option<&str>,
    tick_secs: Option<&str>,
    idle_secs: Option<&str>,
    batch: Option<&str>,
) -> ProfileRebuildConfig {
    let secs = |raw: Option<&str>, default: u64| {
        Duration::from_secs(raw.and_then(|v| v.parse().ok()).unwrap_or(default))
    };
    ProfileRebuildConfig {
        tick: if parse_bool_flag(disabled) {
            Duration::ZERO
        } else {
            secs(tick_secs, 300)
        },
        idle: secs(idle_secs, 3600),
        claim_stale: Duration::from_secs(600),
        batch: batch
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(20)
            .max(1),
    }
}

/// Knobs for the fact-group sweeper, which places new ledger facts into
/// groups by embedding similarity (spec 2026-11-25-fact-groups §5.3).
#[derive(Clone, Debug)]
pub struct FactGroupingConfig {
    /// Sweep interval; `Duration::ZERO` keeps the sweeper from starting.
    pub tick: Duration,
    /// Rows per batch, and per embedding call.
    pub batch: i64,
    /// Cosine similarity a fact needs to its group's first fact to join it.
    pub threshold: f64,
}

/// Pure parser for the `FACT_GROUPING_*` env vars; unparseable values keep
/// their defaults. A truthy `FACT_GROUPING_DISABLED` or a zero tick disables
/// the sweeper; `batch` is clamped to 1..=1000; a threshold outside (0, 1]
/// keeps the default. `0.96` is the measured bar for voyage-4-lite, the
/// default write model; `0.94` is the one for voyage-4-large.
pub(crate) fn parse_fact_grouping_config(
    disabled: Option<&str>,
    tick_secs: Option<&str>,
    batch: Option<&str>,
    threshold: Option<&str>,
) -> FactGroupingConfig {
    FactGroupingConfig {
        tick: if parse_bool_flag(disabled) {
            Duration::ZERO
        } else {
            Duration::from_secs(tick_secs.and_then(|v| v.parse().ok()).unwrap_or(60))
        },
        batch: batch
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(500)
            .clamp(1, 1000),
        threshold: threshold
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|t| *t > 0.0 && *t <= 1.0)
            .unwrap_or(0.96),
    }
}

/// Per-user in-flight SSE stream counter. Used by the
/// `send_message_stream` handler to enforce spec §1.9 (≤3 concurrent
/// active streams per user, returning HTTP 429 over the cap).
///
/// Lock contention is negligible: each handler hits the map twice — once
/// to acquire, once to release — and the map is small (one entry per
/// active user). A Mutex<HashMap> beats taking on a `dashmap` dependency
/// for a hot path that runs at chat cadence.
#[derive(Debug, Default)]
pub struct StreamSlots {
    inner: Mutex<HashMap<Uuid, u32>>,
}

impl StreamSlots {
    /// Attempt to acquire a stream slot for `user_id`.
    ///
    /// Returns `Some(StreamSlotGuard)` if the current count is below `cap`,
    /// or `None` if the cap is already reached. The guard is `'static` (it
    /// holds an `Arc<StreamSlots>`) so it can be moved into SSE stream bodies
    /// without lifetime trouble.
    pub fn try_acquire(self: &Arc<Self>, user_id: Uuid, cap: u32) -> Option<StreamSlotGuard> {
        let mut guard = self.inner.lock().expect("StreamSlots mutex poisoned");
        let entry = guard.entry(user_id).or_insert(0);
        if *entry >= cap {
            return None;
        }
        *entry += 1;
        Some(StreamSlotGuard {
            slots: Arc::clone(self),
            user_id,
        })
    }
}

/// An RAII guard that decrements the per-user stream count when dropped.
///
/// Holds an `Arc<StreamSlots>` so it is `'static` and can be moved into
/// long-lived futures / SSE stream bodies.
pub struct StreamSlotGuard {
    slots: Arc<StreamSlots>,
    user_id: Uuid,
}

impl Drop for StreamSlotGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.slots.inner.lock() {
            if let Some(count) = guard.get_mut(&self.user_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    guard.remove(&self.user_id);
                }
            }
        }
    }
}

/// Bring-your-own-key settings (spec 2026-10-08-byok-chat §5, §7.2).
#[derive(Clone, Default)]
pub struct ByokConfig {
    /// `BYOK_CALLER_SECRET`. `None` leaves the feature to the master keys: off when neither is set.
    pub caller_secret: Option<String>,
    /// `BYOK_ALLOW_PRIVATE_NETWORK`: lifts the address guard and allows
    /// `http` endpoints, for self-hosted networks and tests.
    pub allow_private_network: bool,
}

impl std::fmt::Debug for ByokConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByokConfig")
            .field(
                "caller_secret",
                &self.caller_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("allow_private_network", &self.allow_private_network)
            .finish()
    }
}

/// Shortest `BYOK_CALLER_SECRET` the engine boots with.
pub const MIN_BYOK_CALLER_SECRET_LEN: usize = 32;

/// Parse the two BYOK env vars. A blank secret means off; a short one
/// refuses boot.
pub fn parse_byok_config(
    caller_secret: Option<&str>,
    allow_private_network: Option<&str>,
) -> Result<ByokConfig, String> {
    let caller_secret = match caller_secret.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) if s.len() < MIN_BYOK_CALLER_SECRET_LEN => {
            return Err(format!(
                "BYOK_CALLER_SECRET must be at least {MIN_BYOK_CALLER_SECRET_LEN} bytes"
            ))
        }
        Some(s) => Some(s.to_string()),
    };
    Ok(ByokConfig {
        caller_secret,
        allow_private_network: parse_bool_flag(allow_private_network),
    })
}

/// Bring-your-own-character settings (spec 2026-10-16-byoc-design §4).
#[derive(Clone, Default)]
pub struct ByocConfig {
    /// `BYOC_CALLER_SECRET`. `None` leaves the feature to the master keys: off when neither is set.
    pub caller_secret: Option<String>,
}

impl std::fmt::Debug for ByocConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByocConfig")
            .field(
                "caller_secret",
                &self.caller_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// Shortest `BYOC_CALLER_SECRET` the engine boots with.
pub const MIN_BYOC_CALLER_SECRET_LEN: usize = 32;

/// Parse `BYOC_CALLER_SECRET`. A blank secret means off; a short one refuses
/// boot.
pub fn parse_byoc_config(caller_secret: Option<&str>) -> Result<ByocConfig, String> {
    let caller_secret = match caller_secret.map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) if s.len() < MIN_BYOC_CALLER_SECRET_LEN => {
            return Err(format!(
                "BYOC_CALLER_SECRET must be at least {MIN_BYOC_CALLER_SECRET_LEN} bytes"
            ))
        }
        Some(s) => Some(s.to_string()),
    };
    Ok(ByocConfig { caller_secret })
}

/// Shortest secret the engine boots with. The `/svc/v1/*` sub-trees (insights,
/// facts, user erase) each take their own, so a consumer holds only the
/// credential for the streams it reads.
pub const MIN_SVC_SECRET_LEN: usize = 32;

/// A blank secret means off; a short one refuses boot with an error naming
/// `env`.
fn parse_svc_secret(env: &str, secret: Option<&str>) -> Result<Option<String>, String> {
    match secret.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) if s.len() < MIN_SVC_SECRET_LEN => {
            Err(format!("{env} must be at least {MIN_SVC_SECRET_LEN} bytes"))
        }
        Some(s) => Ok(Some(s.to_string())),
    }
}

/// Caller-secret gate on the authenticated tree. Several keys let a
/// deployment rotate without downtime; any one admits.
#[derive(Clone, Default)]
pub struct CallerSecretConfig {
    /// `CALLER_SECRET`, comma-separated. Empty leaves the gate off.
    pub secrets: Vec<String>,
}

impl std::fmt::Debug for CallerSecretConfig {
    /// The secrets never reach a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallerSecretConfig")
            .field(
                "secrets",
                &format_args!("<{} redacted>", self.secrets.len()),
            )
            .finish()
    }
}

/// The raw `CALLER_SECRET` lookup. Unlike the feature secrets, reading this
/// one as unset turns a gate off, so a value that is not UTF-8 refuses boot
/// instead.
fn caller_secret_env(v: Result<String, std::env::VarError>) -> Result<Option<String>, String> {
    match v {
        Ok(s) => Ok(Some(s)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err("CALLER_SECRET is not valid UTF-8".into()),
    }
}

/// A blank value means off. Entries are trimmed and empty ones skipped; a
/// value with no entry left, or any entry shorter than
/// [`MIN_SVC_SECRET_LEN`], refuses boot.
pub fn parse_caller_secret_config(raw: Option<&str>) -> Result<CallerSecretConfig, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(CallerSecretConfig::default());
    };
    let secrets: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if secrets.is_empty() {
        return Err("CALLER_SECRET is set but holds no secret".into());
    }
    if secrets.iter().any(|s| s.len() < MIN_SVC_SECRET_LEN) {
        return Err(format!(
            "CALLER_SECRET entries must each be at least {MIN_SVC_SECRET_LEN} bytes"
        ));
    }
    Ok(CallerSecretConfig { secrets })
}

/// Export admission for the insights sub-tree (`insights/changes`,
/// `memories/changes`, `insights/deletions`).
#[derive(Clone, Default)]
pub struct InsightsExportConfig {
    /// `INSIGHTS_EXPORT_SECRET`. `None` leaves the routes to the master keys: unmounted when none covers them.
    pub secret: Option<String>,
}

impl std::fmt::Debug for InsightsExportConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InsightsExportConfig")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A blank secret means off; a short one refuses boot.
pub fn parse_insights_export_config(secret: Option<&str>) -> Result<InsightsExportConfig, String> {
    Ok(InsightsExportConfig {
        secret: parse_svc_secret("INSIGHTS_EXPORT_SECRET", secret)?,
    })
}

/// Export admission for the facts sub-tree (`facts/changes`,
/// `facts/deletions`).
#[derive(Clone, Default)]
pub struct FactsExportConfig {
    /// `FACTS_EXPORT_SECRET`. `None` leaves the routes to the master keys: unmounted when none covers them.
    pub secret: Option<String>,
}

impl std::fmt::Debug for FactsExportConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FactsExportConfig")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A blank secret means off; a short one refuses boot.
pub fn parse_facts_export_config(secret: Option<&str>) -> Result<FactsExportConfig, String> {
    Ok(FactsExportConfig {
        secret: parse_svc_secret("FACTS_EXPORT_SECRET", secret)?,
    })
}

/// Export admission for the views sub-tree (`views/changes`,
/// `views/deletions`).
#[derive(Clone, Default)]
pub struct ViewsExportConfig {
    /// `VIEWS_EXPORT_SECRET`. `None` leaves the routes to the master keys: unmounted when none covers them.
    pub secret: Option<String>,
}

impl std::fmt::Debug for ViewsExportConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewsExportConfig")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A blank secret means off; a short one refuses boot.
pub fn parse_views_export_config(secret: Option<&str>) -> Result<ViewsExportConfig, String> {
    Ok(ViewsExportConfig {
        secret: parse_svc_secret("VIEWS_EXPORT_SECRET", secret)?,
    })
}

/// Admission for the user-erase sub-tree.
#[derive(Clone, Default)]
pub struct UserEraseConfig {
    /// `USER_ERASE_SECRET`. `None` leaves the routes to the master keys: unmounted when none covers them.
    pub secret: Option<String>,
}

impl std::fmt::Debug for UserEraseConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserEraseConfig")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A blank secret means off; a short one refuses boot.
pub fn parse_user_erase_config(secret: Option<&str>) -> Result<UserEraseConfig, String> {
    Ok(UserEraseConfig {
        secret: parse_svc_secret("USER_ERASE_SECRET", secret)?,
    })
}

/// Admission for the genome-write sub-tree.
#[derive(Clone, Default)]
pub struct GenomeWriteConfig {
    /// `GENOME_WRITE_SECRET`. `None` leaves the routes to the master keys: unmounted when none covers them.
    pub secret: Option<String>,
}

impl std::fmt::Debug for GenomeWriteConfig {
    /// The secret never reaches a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenomeWriteConfig")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// A blank secret means off; a short one refuses boot.
pub fn parse_genome_write_config(secret: Option<&str>) -> Result<GenomeWriteConfig, String> {
    Ok(GenomeWriteConfig {
        secret: parse_svc_secret("GENOME_WRITE_SECRET", secret)?,
    })
}

/// The two keys that stand in for the feature secrets. A master key is sent
/// in the feature's own header, in place of its secret, and turns the feature
/// on by itself.
#[derive(Clone, Default)]
pub struct MasterSecrets {
    /// `SUPER_SECRET`: accepted at every [`Gate`].
    pub super_secret: Option<String>,
    /// `ADMIN_SECRET`: accepted at every gate except [`Gate::UserErase`].
    pub admin_secret: Option<String>,
}

impl std::fmt::Debug for MasterSecrets {
    /// The secrets never reach a log line through `ServerConfig`'s `{:?}`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasterSecrets")
            .field(
                "super_secret",
                &self.super_secret.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "admin_secret",
                &self.admin_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// A blank value means unset; a short one refuses boot. `ADMIN_SECRET` must
/// not open the erase route by another name, so it refuses boot when it
/// equals `SUPER_SECRET` or `user_erase_secret` (the raw `USER_ERASE_SECRET`).
pub fn parse_master_secrets(
    super_secret: Option<&str>,
    admin_secret: Option<&str>,
    user_erase_secret: Option<&str>,
) -> Result<MasterSecrets, String> {
    let super_secret = parse_svc_secret("SUPER_SECRET", super_secret)?;
    let admin_secret = parse_svc_secret("ADMIN_SECRET", admin_secret)?;
    if let Some(admin) = admin_secret.as_deref() {
        if super_secret.as_deref() == Some(admin) {
            return Err("ADMIN_SECRET must differ from SUPER_SECRET".into());
        }
        if user_erase_secret.map(str::trim) == Some(admin) {
            return Err("ADMIN_SECRET must differ from USER_ERASE_SECRET".into());
        }
    }
    Ok(MasterSecrets {
        super_secret,
        admin_secret,
    })
}

/// A place a secret admits a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// The caller-secret gate on the authenticated tree (`CALLER_SECRET`).
    Caller,
    /// `BYOK_CALLER_SECRET`.
    Byok,
    /// `BYOC_CALLER_SECRET`.
    Byoc,
    /// `INSIGHTS_EXPORT_SECRET`.
    InsightsExport,
    /// `FACTS_EXPORT_SECRET`.
    FactsExport,
    /// `VIEWS_EXPORT_SECRET`.
    ViewsExport,
    /// `USER_ERASE_SECRET`.
    UserErase,
    /// `GENOME_WRITE_SECRET`.
    GenomeWrite,
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// Affinity 3.0 pipeline knobs (`AFFINITY_*` env vars). Defaults reproduce
    /// the 2.0 effective single-turn envelope; see
    /// `eros_engine_core::affinity::AffinityTuning`.
    pub affinity_tuning: eros_engine_core::affinity::AffinityTuning,
    pub bind_addr: String,
    /// How often the dreaming sweeper wakes up to embed pending journal rows
    /// and scan idle relationships. Set to `Duration::ZERO` (env
    /// `DREAMING_DISABLED=1`) to skip spawning the sweeper entirely and keep
    /// the `SCAN_K` path from scanning inline, so no dreaming call is made —
    /// useful for unit-test runs.
    pub dreaming_tick: Duration,
    /// How long a relationship must have been idle since its last counted
    /// turn before the sweeper scans its pending turns (`DREAMING_IDLE_SECS`,
    /// default 3600).
    pub dreaming_idle_threshold: Duration,
    /// How long a relationship's scan claim is considered fresh. Older than
    /// this and a worker treats it as crashed and re-claims the row. Should
    /// comfortably exceed the worst-case scan: the scan call and its one
    /// embedding call. A live scan releases its claim before the arc rewrite
    /// it may start; a backfill segment still holds its claim through one.
    pub dreaming_claim_stale_threshold: Duration,
    /// Opt out of voice memory ingestion (`DREAMING_VOICE_DISABLED`). Default
    /// `false` ⇒ voice turns count toward their relationship's scan and the
    /// scan reads voice rows. Set to `1`/`true` and voice rows leave the scan
    /// transcript and voice turns stop counting. Exists because this is a
    /// privacy-relevant behavior — deployments keep a zero-code way back.
    pub dreaming_voice_disabled: bool,
    /// Top-level keys removed from the `usage` object before it leaves the
    /// engine — both `CompanionReplyResponse.usage` (sync) and the SSE
    /// streaming `done` frame. Empty = pass-through. The DB persists the full
    /// unfiltered usage and tracing is unaffected, so operator observability
    /// stays intact. Populated from `OPENROUTER_USAGE_HIDDEN_KEYS`
    /// (comma-separated).
    pub openrouter_usage_hidden_keys: HashSet<String>,
    /// Cron-scheduled human_insights_snapshot sweeper config. See
    /// `pipeline::snapshot` for the sweep loop.
    pub snapshot: SnapshotConfig,
    /// Destination directory for raw assembled main-reply prompts. `None`
    /// (env `PROMPT_LOG_DIR` unset or empty) disables prompt logging. When
    /// `Some`, each reply turn writes one human-readable file here. Contains
    /// raw chat content — operator-only; point it at a volume you control.
    pub prompt_log_dir: Option<std::path::PathBuf>,
    /// Operator opt-out for echo cancellation on the text turn
    /// (`CHAT_ECHO_CANCELLATION_DISABLED`). Default `false`: byte-identical
    /// duplicates are dropped from the history a turn injects, so the engine
    /// does not feed model repetition back into its own context. A permanent
    /// flag, not a rollout switch.
    pub chat_echo_cancellation_disabled: bool,
    /// Operator opt-out for the noise-cancellation half of the text turn
    /// (`CHAT_NOISE_CANCELLATION_DISABLED`). Default `false`: injected
    /// assistant rows lose their leading sentence, the window is
    /// `[tasks.chat_companion] history_rows`, and `[character_state]` is
    /// injected from `character_insights`. Setting it restores the fixed 20-row, unstripped
    /// injection with `[character_state]` omitted — the full pre-change
    /// prompt shape. Independent of `CHAT_ECHO_CANCELLATION_DISABLED`, which
    /// governs duplicate dropping.
    pub chat_noise_cancellation_disabled: bool,
    /// World memories subsystem configuration.
    pub world: WorldConfig,
    /// Async chat-turn queue worker configuration (`CHAT_QUEUE_*` env vars).
    pub chat_queue: ChatQueueConfig,
    /// The emoji users may react with (`CHAT_REACTION_EMOJI`); `None` = every
    /// standard emoji. Parsed at boot; an unresolvable entry refuses boot.
    pub reaction_emoji: Option<crate::reaction::ReactionAllowlist>,
    /// Bring-your-own-key admission and transport settings.
    pub byok: ByokConfig,
    /// Bring-your-own-character admission.
    pub byoc: ByocConfig,
    /// Caller-secret gate on the authenticated tree (`CALLER_SECRET`).
    pub caller_secret: CallerSecretConfig,
    /// Insights export admission (`INSIGHTS_EXPORT_SECRET`).
    pub insights_export: InsightsExportConfig,
    /// Facts export admission (`FACTS_EXPORT_SECRET`).
    pub facts_export: FactsExportConfig,
    /// Views export admission (`VIEWS_EXPORT_SECRET`).
    pub views_export: ViewsExportConfig,
    /// User-erase admission (`USER_ERASE_SECRET`).
    pub user_erase: UserEraseConfig,
    /// Genome-write admission (`GENOME_WRITE_SECRET`).
    pub genome_write: GenomeWriteConfig,
    /// `SUPER_SECRET` and `ADMIN_SECRET`.
    pub masters: MasterSecrets,
    /// Profile-rebuild idle-flush sweeper (`PROFILE_REBUILD_*` env vars).
    pub profile_rebuild: ProfileRebuildConfig,
    /// Fact-group sweeper (`FACT_GROUPING_*` env vars).
    pub fact_grouping: FactGroupingConfig,
    /// Views-reader idle sweeper (`VIEW_EXTRACTION_*` env vars).
    pub view_extraction: ViewExtractionConfig,
}

impl ServerConfig {
    /// The keys `gate` admits: its own secret first, then the master keys that
    /// cover it. Empty means the feature is off.
    ///
    /// The caller gate is the exception: it restricts, so it is on only when
    /// `CALLER_SECRET` is set, and a master key passes it once it is.
    pub fn keys(&self, gate: Gate) -> Vec<&str> {
        let mut keys: Vec<&str> = match gate {
            Gate::Caller => self
                .caller_secret
                .secrets
                .iter()
                .map(String::as_str)
                .collect(),
            Gate::Byok => self.byok.caller_secret.as_deref().into_iter().collect(),
            Gate::Byoc => self.byoc.caller_secret.as_deref().into_iter().collect(),
            Gate::InsightsExport => self.insights_export.secret.as_deref().into_iter().collect(),
            Gate::FactsExport => self.facts_export.secret.as_deref().into_iter().collect(),
            Gate::ViewsExport => self.views_export.secret.as_deref().into_iter().collect(),
            Gate::UserErase => self.user_erase.secret.as_deref().into_iter().collect(),
            Gate::GenomeWrite => self.genome_write.secret.as_deref().into_iter().collect(),
        };
        if gate == Gate::Caller && keys.is_empty() {
            return keys;
        }
        keys.extend(self.masters.super_secret.as_deref());
        if gate != Gate::UserErase {
            keys.extend(self.masters.admin_secret.as_deref());
        }
        keys
    }

    pub fn from_env() -> Result<Self, String> {
        let dreaming_disabled = parse_bool_flag(std::env::var("DREAMING_DISABLED").ok().as_deref());
        let dreaming_voice_disabled =
            parse_bool_flag(std::env::var("DREAMING_VOICE_DISABLED").ok().as_deref());
        let dreaming_tick = if dreaming_disabled {
            Duration::ZERO
        } else {
            Duration::from_secs(
                std::env::var("DREAMING_TICK_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(300),
            )
        };
        let dreaming_idle_threshold = Duration::from_secs(
            std::env::var("DREAMING_IDLE_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(3600),
        );
        let dreaming_claim_stale_threshold = Duration::from_secs(
            std::env::var("DREAMING_CLAIM_STALE_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(600),
        );
        let snapshot = parse_snapshot_config(
            std::env::var("SNAPSHOT_DISABLED").ok().as_deref(),
            std::env::var("SNAPSHOT_CRON").ok().as_deref(),
            std::env::var("SNAPSHOT_TZ").ok().as_deref(),
        );
        Ok(Self {
            affinity_tuning: affinity_tuning_from_env(),
            bind_addr: std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            dreaming_tick,
            dreaming_idle_threshold,
            dreaming_claim_stale_threshold,
            dreaming_voice_disabled,
            openrouter_usage_hidden_keys: parse_usage_hidden_keys(
                std::env::var("OPENROUTER_USAGE_HIDDEN_KEYS")
                    .ok()
                    .as_deref(),
            ),
            snapshot,
            prompt_log_dir: parse_prompt_log_dir(std::env::var("PROMPT_LOG_DIR").ok().as_deref()),
            chat_echo_cancellation_disabled: parse_bool_flag(
                std::env::var("CHAT_ECHO_CANCELLATION_DISABLED")
                    .ok()
                    .as_deref(),
            ),
            chat_noise_cancellation_disabled: parse_bool_flag(
                std::env::var("CHAT_NOISE_CANCELLATION_DISABLED")
                    .ok()
                    .as_deref(),
            ),
            world: parse_world_config(
                std::env::var("WORLD_DISABLED").ok().as_deref(),
                std::env::var("WORLD_PROMPT_DISABLED").ok().as_deref(),
                std::env::var("WORLD_TOWN_DISABLED").ok().as_deref(),
                std::env::var("WORLD_STORIES_DISABLED").ok().as_deref(),
                std::env::var("WORLD_STORIES_PROMPT_DISABLED")
                    .ok()
                    .as_deref(),
                std::env::var("WORLD_TICK_SECS").ok().as_deref(),
            ),
            chat_queue: parse_chat_queue_config(
                std::env::var("CHAT_QUEUE_DISABLED").ok().as_deref(),
                std::env::var("CHAT_QUEUE_TICK_SECS").ok().as_deref(),
                std::env::var("CHAT_QUEUE_CONCURRENCY").ok().as_deref(),
                std::env::var("CHAT_QUEUE_CLAIM_STALE_SECS").ok().as_deref(),
                std::env::var("CHAT_QUEUE_MAX_ATTEMPTS").ok().as_deref(),
                std::env::var("CHAT_QUEUE_PENDING_CAP").ok().as_deref(),
                std::env::var("CHAT_QUEUE_GEN_TIMEOUT_SECS").ok().as_deref(),
            ),
            reaction_emoji: crate::reaction::ReactionAllowlist::parse(
                std::env::var("CHAT_REACTION_EMOJI").ok().as_deref(),
            )?,
            byok: parse_byok_config(
                std::env::var("BYOK_CALLER_SECRET").ok().as_deref(),
                std::env::var("BYOK_ALLOW_PRIVATE_NETWORK").ok().as_deref(),
            )?,
            byoc: parse_byoc_config(std::env::var("BYOC_CALLER_SECRET").ok().as_deref())?,
            caller_secret: parse_caller_secret_config(
                caller_secret_env(std::env::var("CALLER_SECRET"))?.as_deref(),
            )?,
            insights_export: parse_insights_export_config(
                std::env::var("INSIGHTS_EXPORT_SECRET").ok().as_deref(),
            )?,
            facts_export: parse_facts_export_config(
                std::env::var("FACTS_EXPORT_SECRET").ok().as_deref(),
            )?,
            views_export: parse_views_export_config(
                std::env::var("VIEWS_EXPORT_SECRET").ok().as_deref(),
            )?,
            user_erase: parse_user_erase_config(
                std::env::var("USER_ERASE_SECRET").ok().as_deref(),
            )?,
            genome_write: parse_genome_write_config(
                std::env::var("GENOME_WRITE_SECRET").ok().as_deref(),
            )?,
            masters: parse_master_secrets(
                std::env::var("SUPER_SECRET").ok().as_deref(),
                std::env::var("ADMIN_SECRET").ok().as_deref(),
                std::env::var("USER_ERASE_SECRET").ok().as_deref(),
            )?,
            profile_rebuild: parse_profile_rebuild_config(
                std::env::var("PROFILE_REBUILD_DISABLED").ok().as_deref(),
                std::env::var("PROFILE_REBUILD_TICK_SECS").ok().as_deref(),
                std::env::var("PROFILE_REBUILD_IDLE_SECS").ok().as_deref(),
                std::env::var("PROFILE_REBUILD_BATCH").ok().as_deref(),
            ),
            fact_grouping: parse_fact_grouping_config(
                std::env::var("FACT_GROUPING_DISABLED").ok().as_deref(),
                std::env::var("FACT_GROUPING_TICK_SECS").ok().as_deref(),
                std::env::var("FACT_GROUPING_BATCH").ok().as_deref(),
                std::env::var("FACT_GROUPING_THRESHOLD").ok().as_deref(),
            ),
            view_extraction: parse_view_extraction_config(
                std::env::var("VIEW_EXTRACTION_DISABLED").ok().as_deref(),
                std::env::var("VIEW_EXTRACTION_TICK_SECS").ok().as_deref(),
                std::env::var("VIEW_EXTRACTION_BATCH").ok().as_deref(),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuning_with(pairs: &[(&str, &str)]) -> eros_engine_core::affinity::AffinityTuning {
        affinity_tuning_from(|name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn affinity_tuning_valid_values_apply() {
        let t = tuning_with(&[
            ("AFFINITY_GRADE_UNIT_BOND", "0.09"),
            ("AFFINITY_GRADE_UNIT_CHEM", "0.03"),
            ("AFFINITY_NEG_FACTOR", "2.0"),
            ("AFFINITY_CROSS_PENALTY_RATIO", "1.0"),
            ("AFFINITY_CROSS_PENALTY_START", "0.5"),
            ("AFFINITY_DELTA_THRESHOLD", "0.05"),
            ("AFFINITY_DEMO_BOOST", "1.2"),
            ("AFFINITY_FLOOR_RATIO", "0.15"),
            ("AFFINITY_TIME_DECAY_RATE", "0.05"),
            ("AFFINITY_TIME_DECAY_FLOOR", "0.4"),
            ("AFFINITY_TIER_DECAY", "1.0, 0.8, 0.6, 0.4, 0.2"),
        ]);
        assert_eq!(t.grade_unit_bond, 0.09);
        assert_eq!(t.grade_unit_chem, 0.03);
        assert_eq!(t.neg_factor, 2.0);
        assert_eq!(t.cross_penalty_ratio, 1.0);
        assert_eq!(t.cross_penalty_start, 0.5);
        assert_eq!(t.delta_threshold, 0.05);
        assert_eq!(t.demo_boost, 1.2);
        assert_eq!(t.floor_ratio, 0.15);
        assert_eq!(t.time_decay_rate, 0.05);
        assert_eq!(t.time_decay_floor, 0.4);
        assert_eq!(t.tier_decay, [1.0, 0.8, 0.6, 0.4, 0.2]);
    }

    #[test]
    fn affinity_tuning_activity_knobs_apply_and_default() {
        let t = tuning_with(&[
            ("AFFINITY_ACTIVITY_TURN_SHARE", "0.5"),
            ("AFFINITY_ACTIVITY_TURN_CAP_SHORT", "6"),
            ("AFFINITY_ACTIVITY_TURN_CAP_MID", "20"),
        ]);
        assert_eq!(t.activity_turn_share, 0.5);
        assert_eq!(t.activity_turn_cap_short, 6);
        assert_eq!(t.activity_turn_cap_mid, 20);

        let d = tuning_with(&[]);
        assert_eq!(d.activity_turn_share, 0.25);
        assert_eq!(d.activity_turn_cap_short, 12);
        assert_eq!(d.activity_turn_cap_mid, 32);

        // Each knob stands alone: setting one leaves the others at default.
        let one = tuning_with(&[("AFFINITY_ACTIVITY_TURN_CAP_MID", "0")]);
        assert_eq!(
            one.activity_turn_cap_mid, 0,
            "0 turns = a date moves nothing"
        );
        assert_eq!(one.activity_turn_share, 0.25);
        assert_eq!(one.activity_turn_cap_short, 12);
    }

    /// The one-typo NaN factory: κ start = 1 makes the penalty ramp divide by
    /// zero, and NaN survives the axis clamp into stored state. Out-of-domain
    /// or non-finite values must keep the default, never apply.
    #[test]
    fn affinity_tuning_rejects_out_of_domain_scalars() {
        let d = eros_engine_core::affinity::AffinityTuning::default();
        for (name, bad) in [
            ("AFFINITY_CROSS_PENALTY_START", "1"),
            ("AFFINITY_CROSS_PENALTY_START", "1.5"),
            ("AFFINITY_CROSS_PENALTY_START", "NaN"),
            ("AFFINITY_CROSS_PENALTY_START", "-0.1"),
            ("AFFINITY_GRADE_UNIT_BOND", "-0.05"),
            ("AFFINITY_GRADE_UNIT_CHEM", "inf"),
            ("AFFINITY_GRADE_UNIT_BOND", "abc"),
            ("AFFINITY_NEG_FACTOR", "-1"),
            ("AFFINITY_CROSS_PENALTY_RATIO", "-0.05"),
            ("AFFINITY_DELTA_THRESHOLD", "-0.5"),
            ("AFFINITY_DELTA_THRESHOLD", "NaN"),
            ("AFFINITY_DEMO_BOOST", "-2"),
            // floor_ratio past 0.24 could override a level-2 verdict
            ("AFFINITY_FLOOR_RATIO", "0.3"),
            ("AFFINITY_FLOOR_RATIO", "-0.1"),
            ("AFFINITY_TIME_DECAY_RATE", "-0.02"),
            ("AFFINITY_TIME_DECAY_FLOOR", "1.5"),
            ("AFFINITY_ACTIVITY_TURN_SHARE", "-0.25"),
            ("AFFINITY_ACTIVITY_TURN_SHARE", "NaN"),
            ("AFFINITY_ACTIVITY_TURN_SHARE", "abc"),
            ("AFFINITY_ACTIVITY_TURN_CAP_SHORT", "-1"),
            ("AFFINITY_ACTIVITY_TURN_CAP_SHORT", "1.5"),
            ("AFFINITY_ACTIVITY_TURN_CAP_MID", "abc"),
            ("AFFINITY_ACTIVITY_TURN_CAP_MID", "4294967296"),
        ] {
            let t = tuning_with(&[(name, bad)]);
            assert_eq!(t, d, "{name}={bad} must keep every default");
        }
    }

    /// The validator guards against poison (NaN, negatives, a start of 1),
    /// never against tuning direction: amplifying decay factors (> 1), a zero
    /// unit (judge channel off) and a zero decay entry (frozen tier) are all
    /// legitimate operator choices, not errors.
    #[test]
    fn affinity_tuning_permits_unusual_but_sound_values() {
        let t = tuning_with(&[
            ("AFFINITY_GRADE_UNIT_BOND", "0"),
            ("AFFINITY_TIER_DECAY", "1.5,1.0,0.45,0.0,0.10"),
        ]);
        assert_eq!(t.grade_unit_bond, 0.0, "unit 0 = judge channel disabled");
        assert_eq!(
            t.tier_decay,
            [1.5, 1.0, 0.45, 0.0, 0.10],
            "amplification and frozen tiers are policy, not poison"
        );
    }

    /// Positional table: a dropped bad entry must not shift later tiers, and a
    /// wrong field count must not half-apply.
    #[test]
    fn tier_decay_rejects_malformed_tables_wholesale() {
        for bad in [
            "1,bad,0.70,0.45,0.25,0.10",    // 6 fields, one bad — NOT five-after-drop
            "1.0,0.70,0.45,0.25",           // 4 fields
            "1.0,0.70,0.45,0.25,0.10,0.05", // 6 valid fields
            "1.0,0.70,NaN,0.25,0.10",
            "1.0,0.70,-0.1,0.25,0.10",
            "",
        ] {
            assert_eq!(parse_tier_decay(bad), None, "must reject: {bad:?}");
        }
        assert_eq!(
            parse_tier_decay("1.0, 0.70, 0.45, 0.25, 0.10"),
            Some([1.0, 0.70, 0.45, 0.25, 0.10])
        );
    }

    #[test]
    fn usage_hidden_keys_from_env_parses_comma_separated() {
        let out = parse_usage_hidden_keys(Some("cost,cost_details"));
        assert!(out.contains("cost"));
        assert!(out.contains("cost_details"));
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn usage_hidden_keys_from_env_trims_whitespace() {
        let out = parse_usage_hidden_keys(Some(" cost , cost_details "));
        assert!(out.contains("cost"));
        assert!(out.contains("cost_details"));
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn usage_hidden_keys_from_env_skips_empty_entries() {
        let out = parse_usage_hidden_keys(Some("cost,,cost_details,"));
        assert!(out.contains("cost"));
        assert!(out.contains("cost_details"));
        assert_eq!(
            out.len(),
            2,
            "empty entries from extra commas must be skipped"
        );
    }

    #[test]
    fn usage_hidden_keys_from_env_empty_when_unset() {
        let out = parse_usage_hidden_keys(None);
        assert!(out.is_empty());
    }

    #[test]
    fn usage_hidden_keys_from_env_empty_when_blank() {
        let out = parse_usage_hidden_keys(Some(""));
        assert!(out.is_empty());
    }

    #[test]
    fn stream_slots_acquire_until_cap_then_blocks() {
        let slots = Arc::new(StreamSlots::default());
        let uid = Uuid::new_v4();

        let g1 = slots.try_acquire(uid, 2).expect("1st acquire under cap");
        let g2 = slots.try_acquire(uid, 2).expect("2nd acquire at cap-1");
        assert!(slots.try_acquire(uid, 2).is_none(), "3rd at cap rejected");
        drop(g1);
        let _g3 = slots.try_acquire(uid, 2).expect("acquire after drop ok");
        drop(g2);
    }

    #[test]
    fn snapshot_config_defaults_when_env_unset() {
        let cfg = parse_snapshot_config(None, None, None);
        assert!(!cfg.disabled);
        assert_eq!(cfg.cron, "0 0 23 * * *");
        assert_eq!(cfg.tz, chrono_tz::Asia::Singapore);
    }

    #[test]
    fn snapshot_config_disabled_when_env_says_one() {
        let cfg = parse_snapshot_config(Some("1"), None, None);
        assert!(cfg.disabled);
        let cfg = parse_snapshot_config(Some("0"), None, None);
        assert!(!cfg.disabled, "any value other than 1 leaves it enabled");
    }

    #[test]
    fn snapshot_config_honours_env_overrides() {
        let cfg = parse_snapshot_config(None, Some("0 */5 * * * *"), Some("UTC"));
        assert_eq!(cfg.cron, "0 */5 * * * *");
        assert_eq!(cfg.tz, chrono_tz::UTC);
    }

    #[test]
    fn snapshot_config_falls_back_on_bad_tz() {
        // Misspelled tz → default + (caller will warn-log; we just verify fallback)
        let cfg = parse_snapshot_config(None, None, Some("Not/A_Real_Zone"));
        assert_eq!(cfg.tz, chrono_tz::Asia::Singapore);
    }

    #[test]
    fn prompt_log_dir_unset_or_empty_is_none() {
        assert_eq!(parse_prompt_log_dir(None), None);
        assert_eq!(parse_prompt_log_dir(Some("")), None);
    }

    #[test]
    fn prompt_log_dir_set_is_some_path() {
        assert_eq!(
            parse_prompt_log_dir(Some("/data/prompt-logs")),
            Some(std::path::PathBuf::from("/data/prompt-logs")),
        );
    }

    #[test]
    fn world_config_defaults_when_env_unset() {
        let cfg = parse_world_config(None, None, None, None, None, None);
        assert!(!cfg.disabled);
        assert!(!cfg.prompt_disabled);
        assert!(!cfg.town_disabled);
        assert_eq!(cfg.tick, Duration::from_secs(300));
    }

    #[test]
    fn world_config_accepts_true_and_one() {
        for v in ["1", "true"] {
            let cfg = parse_world_config(Some(v), Some(v), None, None, None, None);
            assert!(cfg.disabled, "{v} must disable");
            assert!(cfg.prompt_disabled, "{v} must disable injection");
        }
        let cfg = parse_world_config(Some("false"), Some("0"), None, None, None, None);
        assert!(!cfg.disabled);
        assert!(!cfg.prompt_disabled);
    }

    #[test]
    fn world_config_parses_tick_and_falls_back_on_garbage() {
        assert_eq!(
            parse_world_config(None, None, None, None, None, Some("60")).tick,
            Duration::from_secs(60)
        );
        assert_eq!(
            parse_world_config(None, None, None, None, None, Some("not-a-number")).tick,
            Duration::from_secs(300)
        );
        // "0" parses fine here — Duration::ZERO is a legitimate value from the
        // parser's point of view. It's the sweeper (pipeline::world::sweeper)
        // that treats a zero tick as "disabled" and returns before building a
        // tokio::time::interval (which would panic on Duration::ZERO).
        assert_eq!(
            parse_world_config(None, None, None, None, None, Some("0")).tick,
            Duration::from_secs(0)
        );
    }

    #[test]
    fn parse_world_config_town_disabled_flag() {
        let c = parse_world_config(None, None, None, None, None, None);
        assert!(!c.town_disabled, "default off");
        let c = parse_world_config(None, None, Some("true"), None, None, None);
        assert!(c.town_disabled);
        let c = parse_world_config(None, None, Some("1"), None, None, None);
        assert!(c.town_disabled);
        let c = parse_world_config(None, None, Some("0"), None, None, None);
        assert!(!c.town_disabled);
    }

    #[test]
    fn parse_world_config_stories_flags() {
        let c = parse_world_config(None, None, None, None, None, None);
        assert!(!c.stories_disabled, "default off");
        assert!(!c.stories_prompt_disabled, "default: inject");
        let c = parse_world_config(None, None, None, Some("1"), Some("true"), None);
        assert!(c.stories_disabled);
        assert!(c.stories_prompt_disabled);
        let c = parse_world_config(None, None, None, Some("yes"), Some("0"), None);
        assert!(!c.stories_disabled, "only 1/true count");
        assert!(!c.stories_prompt_disabled);
    }

    #[test]
    fn chat_queue_config_defaults_when_env_unset() {
        let c = parse_chat_queue_config(None, None, None, None, None, None, None);
        assert!(!c.disabled);
        assert_eq!(c.tick, Duration::from_secs(5));
        assert_eq!(c.concurrency, 4);
        assert_eq!(c.claim_stale, Duration::from_secs(300));
        assert_eq!(c.max_attempts, 3);
        assert_eq!(c.pending_cap, 20);
        assert_eq!(c.generation_timeout, Duration::from_secs(300));
    }

    #[test]
    fn chat_queue_config_honours_overrides_and_rejects_garbage() {
        let c = parse_chat_queue_config(
            Some("1"),
            Some("30"),
            Some("8"),
            Some("600"),
            Some("5"),
            Some("50"),
            Some("120"),
        );
        assert!(c.disabled);
        assert_eq!(c.tick, Duration::from_secs(30));
        assert_eq!(c.concurrency, 8);
        assert_eq!(c.claim_stale, Duration::from_secs(600));
        assert_eq!(c.max_attempts, 5);
        assert_eq!(c.pending_cap, 50);
        assert_eq!(c.generation_timeout, Duration::from_secs(120));
        let g = parse_chat_queue_config(
            None,
            Some("abc"),
            Some("-1"),
            Some(""),
            Some("zero"),
            Some("x"),
            Some("y"),
        );
        assert_eq!(g.tick, Duration::from_secs(5), "garbage keeps default");
        assert_eq!(g.concurrency, 4);
        assert_eq!(g.claim_stale, Duration::from_secs(300));
        assert_eq!(g.max_attempts, 3);
        assert_eq!(g.pending_cap, 20);
        assert_eq!(g.generation_timeout, Duration::from_secs(300));
    }

    #[test]
    fn chat_queue_config_zero_and_negative_fall_back_except_concurrency() {
        // tick=0 would panic tokio's interval; max_attempts/pending_cap <= 0
        // would make the first failure terminal / reject every enqueue.
        let z = parse_chat_queue_config(
            None,
            Some("0"),
            Some("0"),
            Some("0"),
            Some("-1"),
            Some("0"),
            Some("0"),
        );
        assert_eq!(z.tick, Duration::from_secs(5));
        assert_eq!(z.concurrency, 0, "0 = claim nothing, the reap-only switch");
        assert_eq!(z.claim_stale, Duration::from_secs(300));
        assert_eq!(z.max_attempts, 3);
        assert_eq!(z.pending_cap, 20);
        assert_eq!(z.generation_timeout, Duration::from_secs(300));
    }

    #[test]
    fn bool_flag_accepts_one_and_true() {
        assert!(parse_bool_flag(Some("1")));
        assert!(parse_bool_flag(Some("true")));
    }

    #[test]
    fn bool_flag_is_false_when_unset_or_other() {
        assert!(!parse_bool_flag(None), "unset ⇒ off (voice ingestion ON)");
        assert!(!parse_bool_flag(Some("false")));
        assert!(!parse_bool_flag(Some("0")));
        assert!(
            !parse_bool_flag(Some("yes")),
            "only 1/true, per DREAMING_DISABLED convention"
        );
        assert!(
            !parse_bool_flag(Some("TRUE")),
            "case-sensitive, like the existing flags"
        );
    }

    #[test]
    fn byok_config_is_off_without_a_secret() {
        let cfg = parse_byok_config(None, None).unwrap();
        assert!(cfg.caller_secret.is_none() && !cfg.allow_private_network);
        assert!(parse_byok_config(Some("   "), None)
            .unwrap()
            .caller_secret
            .is_none());
    }

    #[test]
    fn byok_config_refuses_a_short_secret() {
        let err = parse_byok_config(Some(&"s".repeat(31)), None).unwrap_err();
        assert!(err.contains("BYOK_CALLER_SECRET"), "{err}");
        let ok = parse_byok_config(Some(&"s".repeat(32)), Some("true")).unwrap();
        assert_eq!(ok.caller_secret.as_deref(), Some("s".repeat(32).as_str()));
        assert!(ok.allow_private_network);
    }

    #[test]
    fn byok_config_debug_hides_the_secret() {
        let cfg = parse_byok_config(Some("THE-SECRET-VALUE-0123456789-abcdef"), None).unwrap();
        assert!(!format!("{cfg:?}").contains("THE-SECRET-VALUE"));
    }

    #[test]
    fn parse_profile_rebuild_config_defaults_and_disabled() {
        let d = parse_profile_rebuild_config(None, None, None, None);
        assert_eq!(d.tick, Duration::from_secs(300));
        assert_eq!(d.idle, Duration::from_secs(3600));
        assert_eq!(d.claim_stale, Duration::from_secs(600));
        assert_eq!(d.batch, 20);

        for flag in ["1", "true"] {
            let off = parse_profile_rebuild_config(Some(flag), Some("60"), None, None);
            assert!(off.tick.is_zero(), "{flag} disables the sweeper");
        }
        let on = parse_profile_rebuild_config(Some("0"), Some("60"), None, None);
        assert_eq!(on.tick, Duration::from_secs(60), "only 1/true disable");

        let o = parse_profile_rebuild_config(None, Some("30"), Some("900"), Some("5"));
        assert_eq!(
            (o.tick, o.idle, o.batch),
            (Duration::from_secs(30), Duration::from_secs(900), 5)
        );
        assert_eq!(o.claim_stale, Duration::from_secs(600), "not configurable");

        let g = parse_profile_rebuild_config(None, Some("abc"), Some("-1"), Some("x"));
        assert_eq!(
            (g.tick, g.idle, g.batch),
            (Duration::from_secs(300), Duration::from_secs(3600), 20),
            "garbage keeps the defaults"
        );
        for raw in ["0", "-3"] {
            let c = parse_profile_rebuild_config(None, None, None, Some(raw));
            assert_eq!(c.batch, 1, "batch {raw} clamps to 1");
        }
    }

    #[test]
    fn parse_fact_grouping_config_defaults_clamps_and_disabled() {
        let d = parse_fact_grouping_config(None, None, None, None);
        assert_eq!(
            (d.tick, d.batch, d.threshold),
            (Duration::from_secs(60), 500, 0.96)
        );
        for flag in ["1", "true"] {
            let off = parse_fact_grouping_config(Some(flag), Some("30"), None, None);
            assert!(off.tick.is_zero(), "{flag} disables the sweeper");
        }
        assert!(parse_fact_grouping_config(None, Some("0"), None, None)
            .tick
            .is_zero());
        assert_eq!(
            parse_fact_grouping_config(None, Some("abc"), None, None).tick,
            Duration::from_secs(60)
        );
        assert_eq!(
            parse_fact_grouping_config(None, None, Some("5000"), None).batch,
            1000
        );
        assert_eq!(
            parse_fact_grouping_config(None, None, Some("0"), None).batch,
            1
        );
        assert_eq!(
            parse_fact_grouping_config(None, None, Some("x"), None).batch,
            500
        );
        assert_eq!(
            parse_fact_grouping_config(None, None, None, Some("0.94")).threshold,
            0.94
        );
        assert_eq!(
            parse_fact_grouping_config(None, None, None, Some("1")).threshold,
            1.0
        );
        for bad in ["0", "1.5", "-0.2", "x", "NaN"] {
            assert_eq!(
                parse_fact_grouping_config(None, None, None, Some(bad)).threshold,
                0.96,
                "{bad} keeps the default"
            );
        }
    }

    #[test]
    fn insights_export_config_debug_hides_the_secret() {
        let secret = "THE-EXPORT-SECRET-0123456789-abcdef";
        let cfg = parse_insights_export_config(Some(secret)).unwrap();
        let shown = format!("{cfg:?}");
        assert!(shown.contains("<redacted>"));
        assert!(!shown.contains(secret));
    }

    #[test]
    fn insights_export_secret_blank_is_off() {
        assert!(parse_insights_export_config(None).unwrap().secret.is_none());
        assert!(parse_insights_export_config(Some("   "))
            .unwrap()
            .secret
            .is_none());
    }

    #[test]
    fn insights_export_secret_short_refuses_boot() {
        let err = parse_insights_export_config(Some("too-short")).unwrap_err();
        assert!(err.contains("INSIGHTS_EXPORT_SECRET"));
        assert!(parse_insights_export_config(Some(&"s".repeat(31))).is_err());
        assert!(parse_insights_export_config(Some(&"s".repeat(32)))
            .unwrap()
            .secret
            .is_some());
    }

    #[test]
    fn facts_export_secret_too_short_refuses_boot() {
        let err = parse_facts_export_config(Some("too-short")).unwrap_err();
        assert!(err.contains("FACTS_EXPORT_SECRET"));
        assert!(parse_facts_export_config(Some(&"s".repeat(31))).is_err());
        assert!(parse_facts_export_config(Some(&"s".repeat(32)))
            .unwrap()
            .secret
            .is_some());
    }

    #[test]
    fn facts_export_secret_blank_is_off() {
        assert!(parse_facts_export_config(None).unwrap().secret.is_none());
        assert!(parse_facts_export_config(Some("   "))
            .unwrap()
            .secret
            .is_none());
    }

    #[test]
    fn views_export_secret_blank_is_off_and_short_refuses_boot() {
        for blank in [None, Some("   ")] {
            assert!(parse_views_export_config(blank).unwrap().secret.is_none());
        }
        let err = parse_views_export_config(Some("too-short")).unwrap_err();
        assert!(err.contains("VIEWS_EXPORT_SECRET"), "{err}");
        assert!(parse_views_export_config(Some(&"s".repeat(31))).is_err());
        assert!(parse_views_export_config(Some(&"s".repeat(32)))
            .unwrap()
            .secret
            .is_some());
        let secret = "THE-SVC-SECRET-0123456789-abcdefghij";
        let shown = format!("{:?}", parse_views_export_config(Some(secret)).unwrap());
        assert!(shown.contains("<redacted>"));
        assert!(!shown.contains(secret));
    }

    #[test]
    fn user_erase_secret_too_short_refuses_boot() {
        let err = parse_user_erase_config(Some("too-short")).unwrap_err();
        assert!(err.contains("USER_ERASE_SECRET"));
        assert!(parse_user_erase_config(Some(&"s".repeat(31))).is_err());
        assert!(parse_user_erase_config(Some(&"s".repeat(32)))
            .unwrap()
            .secret
            .is_some());
    }

    #[test]
    fn user_erase_secret_blank_is_off() {
        assert!(parse_user_erase_config(None).unwrap().secret.is_none());
        assert!(parse_user_erase_config(Some("   "))
            .unwrap()
            .secret
            .is_none());
    }

    #[test]
    fn facts_export_and_user_erase_config_debug_hide_the_secret() {
        let secret = "THE-SVC-SECRET-0123456789-abcdefghij";
        let facts = format!("{:?}", parse_facts_export_config(Some(secret)).unwrap());
        let erase = format!("{:?}", parse_user_erase_config(Some(secret)).unwrap());
        for shown in [facts, erase] {
            assert!(shown.contains("<redacted>"));
            assert!(!shown.contains(secret));
        }
    }

    #[test]
    fn genome_write_secret_too_short_refuses_boot() {
        let err = parse_genome_write_config(Some("too-short")).unwrap_err();
        assert!(err.contains("GENOME_WRITE_SECRET"));
        assert!(parse_genome_write_config(Some(&"s".repeat(31))).is_err());
        assert!(parse_genome_write_config(Some(&"s".repeat(32)))
            .unwrap()
            .secret
            .is_some());
    }

    #[test]
    fn genome_write_secret_blank_is_off() {
        assert!(parse_genome_write_config(None).unwrap().secret.is_none());
        assert!(parse_genome_write_config(Some("   "))
            .unwrap()
            .secret
            .is_none());
    }

    #[test]
    fn genome_write_config_debug_hides_the_secret() {
        let secret = "THE-GENOME-SECRET-0123456789-abcdef";
        let shown = format!("{:?}", parse_genome_write_config(Some(secret)).unwrap());
        assert!(shown.contains("<redacted>"));
        assert!(!shown.contains(secret));
    }

    const KEY_A: &str = "0123456789abcdef0123456789abcdef";
    const KEY_B: &str = "fedcba9876543210fedcba9876543210";

    #[test]
    fn caller_secret_unset_or_blank_is_off() {
        assert!(parse_caller_secret_config(None).unwrap().secrets.is_empty());
        assert!(parse_caller_secret_config(Some("   "))
            .unwrap()
            .secrets
            .is_empty());
    }

    #[test]
    fn caller_secret_parses_trimmed_list_skipping_empty_entries() {
        let raw = format!(" {KEY_A} , ,{KEY_B},");
        let cfg = parse_caller_secret_config(Some(&raw)).unwrap();
        assert_eq!(cfg.secrets, [KEY_A, KEY_B]);
    }

    #[test]
    fn caller_secret_short_entry_refuses_boot() {
        let err = parse_caller_secret_config(Some("short")).unwrap_err();
        assert!(err.contains("CALLER_SECRET") && err.contains("32"), "{err}");
        let err = parse_caller_secret_config(Some(&format!("{KEY_A},short"))).unwrap_err();
        assert!(err.contains("CALLER_SECRET"), "{err}");
        assert!(!err.contains(KEY_A), "error never quotes a secret: {err}");
    }

    #[test]
    fn caller_secret_with_no_entries_refuses_boot() {
        let err = parse_caller_secret_config(Some(" , ")).unwrap_err();
        assert!(err.contains("CALLER_SECRET"), "{err}");
    }

    /// `std::env::var(..).ok()` would read a non-UTF-8 value as unset and
    /// leave the gate silently off.
    #[test]
    fn caller_secret_non_unicode_refuses_boot() {
        let err = caller_secret_env(Err(std::env::VarError::NotUnicode("x".into()))).unwrap_err();
        assert!(err.contains("CALLER_SECRET"), "{err}");
        assert_eq!(
            caller_secret_env(Err(std::env::VarError::NotPresent)).unwrap(),
            None
        );
        assert_eq!(
            caller_secret_env(Ok(KEY_A.into())).unwrap().as_deref(),
            Some(KEY_A)
        );
    }

    #[test]
    fn caller_secret_debug_is_redacted() {
        let cfg = parse_caller_secret_config(Some(&format!("{KEY_A},{KEY_B}"))).unwrap();
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains(KEY_A) && !dbg.contains(KEY_B), "{dbg}");
    }

    // ── SUPER_SECRET / ADMIN_SECRET ──

    #[test]
    fn master_secrets_blank_is_unset_and_short_refuses_boot() {
        let m = parse_master_secrets(Some("   "), None, None).unwrap();
        assert!(m.super_secret.is_none() && m.admin_secret.is_none());
        let err = parse_master_secrets(Some("short"), None, None).unwrap_err();
        assert!(err.contains("SUPER_SECRET") && err.contains("32"), "{err}");
        let err = parse_master_secrets(None, Some("short"), None).unwrap_err();
        assert!(err.contains("ADMIN_SECRET") && err.contains("32"), "{err}");
    }

    #[test]
    fn admin_secret_must_differ_from_super_and_from_user_erase() {
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        let err = parse_master_secrets(Some(&a), Some(&a), None).unwrap_err();
        assert!(
            err.contains("ADMIN_SECRET") && err.contains("SUPER_SECRET"),
            "{err}"
        );
        let err = parse_master_secrets(None, Some(&a), Some(&a)).unwrap_err();
        assert!(
            err.contains("ADMIN_SECRET") && err.contains("USER_ERASE_SECRET"),
            "{err}"
        );
        // The erase secret is compared as it is stored: trimmed.
        let padded = format!("  {a} ");
        assert!(parse_master_secrets(None, Some(&a), Some(&padded)).is_err());
        let m = parse_master_secrets(Some(&a), Some(&b), None).unwrap();
        assert_eq!(m.super_secret.as_deref(), Some(a.as_str()));
        assert_eq!(m.admin_secret.as_deref(), Some(b.as_str()));
    }

    #[test]
    fn keys_resolve_own_secret_then_covering_masters() {
        use Gate::*;
        let (sup, adm, own) = ("s".repeat(32), "a".repeat(32), "o".repeat(32));
        let mut c = crate::routes::companion::test_config();
        let all = [
            Caller,
            Byok,
            Byoc,
            InsightsExport,
            FactsExport,
            ViewsExport,
            UserErase,
            GenomeWrite,
        ];
        for g in all {
            assert!(c.keys(g).is_empty(), "{g:?} is off with nothing set");
        }
        c.masters.super_secret = Some(sup.clone());
        c.masters.admin_secret = Some(adm.clone());
        for g in [
            Byok,
            Byoc,
            InsightsExport,
            FactsExport,
            ViewsExport,
            GenomeWrite,
        ] {
            assert_eq!(c.keys(g), vec![sup.as_str(), adm.as_str()], "{g:?}");
        }
        assert_eq!(c.keys(UserErase), vec![sup.as_str()]);
        assert!(
            c.keys(Caller).is_empty(),
            "a master never switches the caller gate on"
        );
        c.caller_secret.secrets = vec![own.clone()];
        assert_eq!(
            c.keys(Caller),
            vec![own.as_str(), sup.as_str(), adm.as_str()]
        );
        c.user_erase.secret = Some(own.clone());
        assert_eq!(c.keys(UserErase), vec![own.as_str(), sup.as_str()]);
        // Each feature's own secret leads its own gate and no other.
        c.byok.caller_secret = Some("k".repeat(32));
        c.byoc.caller_secret = Some("c".repeat(32));
        c.insights_export.secret = Some("i".repeat(32));
        c.facts_export.secret = Some("f".repeat(32));
        c.genome_write.secret = Some("g".repeat(32));
        c.views_export.secret = Some("v".repeat(32));
        for (g, first) in [
            (Byok, "k"),
            (Byoc, "c"),
            (InsightsExport, "i"),
            (FactsExport, "f"),
            (ViewsExport, "v"),
            (GenomeWrite, "g"),
        ] {
            assert_eq!(
                c.keys(g),
                vec![first.repeat(32).as_str(), sup.as_str(), adm.as_str()],
                "{g:?}"
            );
        }
    }

    #[test]
    fn master_secrets_debug_is_redacted() {
        let m = MasterSecrets {
            super_secret: Some("s".repeat(32)),
            admin_secret: Some("a".repeat(32)),
        };
        let dbg = format!("{m:?}");
        assert!(
            !dbg.contains(&"s".repeat(32)) && !dbg.contains(&"a".repeat(32)),
            "{dbg}"
        );
    }

    #[test]
    fn parse_view_extraction_config_defaults_and_disabled() {
        let d = parse_view_extraction_config(None, None, None);
        assert_eq!((d.tick, d.batch), (Duration::from_secs(300), 20));
        for flag in ["1", "true"] {
            let off = parse_view_extraction_config(Some(flag), Some("60"), None);
            assert_eq!(off.tick, Duration::ZERO, "{flag}");
        }
        let on = parse_view_extraction_config(Some("0"), Some("60"), None);
        assert_eq!(on.tick, Duration::from_secs(60));
        let zero = parse_view_extraction_config(None, Some("0"), None);
        assert_eq!(zero.tick, Duration::ZERO);
        let o = parse_view_extraction_config(None, Some("30"), Some("5"));
        assert_eq!((o.tick, o.batch), (Duration::from_secs(30), 5));
        let g = parse_view_extraction_config(None, Some("abc"), Some("x"));
        assert_eq!((g.tick, g.batch), (Duration::from_secs(300), 20));
        for raw in ["0", "-3"] {
            let c = parse_view_extraction_config(None, None, Some(raw));
            assert_eq!(c.batch, 1, "{raw}");
        }
    }
}
