// SPDX-License-Identifier: AGPL-3.0-only
//! Chat request builders — assemble an `eros_engine_llm::openrouter::ChatRequest`
//! for the streaming pipeline based on the PDE's `ActionPlan`.
//!
//! OSS specifics: all DB I/O goes through `eros_engine_store` repos, and the
//! model / fallback / allow_traits are resolved via `state.model_config`
//! (task + per-request tier).

use sqlx::PgPool;
use uuid::Uuid;

use eros_engine_core::chance::{shows, BOND_RUNGS};
use eros_engine_core::memory_domain::{recall_filter, RecallFilter};
use eros_engine_core::phase::{self, Matched, Standing};
use eros_engine_core::scope::{AffinityScope, MemoryScope, RecallGate};
use eros_engine_core::types::{ActionPlan, DecisionInput, Event, LlmAudit, PromptTrait};
use eros_engine_llm::model_config::RecallFloors;
use eros_engine_llm::model_config::{style_preset, ResolvedModel, StyleKey};
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::memory::{MemoryRepo, MemoryRow};
use eros_engine_store::user_metadata::UserMetadataRepo;
use rand::Rng;

use crate::memory_hygiene::{RawLines, Skip};

use crate::error::AppError;
use crate::pipeline::turn::{with_image, TurnFacts, UserImage};
use crate::prompt::{build_prompt, VIEWS_HEADER};
use crate::state::AppState;
use crate::view_context::{chat_view_lines, Reader};

/// Memory recall fan-out size — mirrors the gateway's Mem0 era default
/// (`relationship=3`). Tunable later if recall quality drifts.
const RELATIONSHIP_RECALL_K: i32 = 3;
/// Per-category top-K for the categorised profile rows the dreaming scan
/// writes. Five categories × 2 = at most 10 lines of grouped profile context;
/// kept small so the prompt doesn't bloat once the scan fills them in.
const K_PER_CATEGORY: i32 = 2;
/// Cap on the categorised profile rows when they are ranked together (spec
/// 2026-12-22-memory-recall-cleanup-design.md §4).
const RANKED_RECALL_K: i32 = 6;
/// How many rows a search returns for the rules of `Recalled::render` to
/// choose from. The per-category search is not one of them.
const RECALL_CANDIDATES: i32 = 30;

/// Recall fan-out sizes for one call site of `recall_memory` /
/// `recall_memory_with_embedding`. Parameterised so callers other than the
/// text-chat path (e.g. voice) can reuse the same search + grouping logic
/// with a smaller tier without touching the constants below.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RecallTier {
    /// Categorised profile rows per category, without recall floors.
    pub grouped_k: i32,
    /// Categorised profile rows in all, with recall floors configured.
    pub ranked_k: i32,
    pub relationship_k: i32,
}

/// Text-chat recall tier — same values as the historical unparameterised
/// constants, now passed explicitly.
pub(crate) const TEXT_RECALL_TIER: RecallTier = RecallTier {
    grouped_k: K_PER_CATEGORY,
    ranked_k: RANKED_RECALL_K,
    relationship_k: RELATIONSHIP_RECALL_K,
};

/// World-memories fragment recall size (spec §3.2).
const WORLD_RECALL_K: i32 = 3;
/// World-stories episode recall size (stories spec §5.3).
const STORY_RECALL_K: i32 = 3;

/// Task key used by all chat handlers. Matches the gateway's task router.
pub(crate) const CHAT_TASK: &str = "chat_companion";

/// A group turn's history fetch, the fetch of a 1:1 turn with noise
/// cancellation off, and the least a 1:1 turn fetches.
pub(crate) const HISTORY_WINDOW: i64 = 20;

/// Rows a 1:1 reply fetches, for `history_window` to select from when `strip`.
/// Never below [`HISTORY_WINDOW`], so that a long previous exchange fits.
/// `history_rows` is the size of the window, but the current row, the previous
/// exchange as far as the fetch holds it, and at least two prior rows are kept
/// whatever the number, so more rows than `history_rows` can be sent. Below
/// [`HISTORY_WINDOW`] the fetch holds spare rows, which can replace an
/// assistant row the leading-sentence strip emptied; from there up the fetch
/// equals the window, such a row has no replacement and fewer can be sent.
pub(crate) fn reply_fetch_rows(history_rows: usize, strip: bool) -> i64 {
    if strip {
        HISTORY_WINDOW.max(history_rows as i64)
    } else {
        HISTORY_WINDOW
    }
}

/// Partition caller traits by a tier's resolved allow-list.
/// - `allow == None` → no gating: all kept, none dropped.
/// - `allow == Some(set)` → keep only traits whose `tag` ∈ `set`; the rest
///   are dropped and their tags returned for logging (text is never logged).
fn filter_traits(
    traits: &[PromptTrait],
    allow: Option<&[String]>,
) -> (Vec<PromptTrait>, Vec<String>) {
    match allow {
        None => (traits.to_vec(), Vec::new()),
        Some(set) => {
            let mut kept = Vec::new();
            let mut dropped = Vec::new();
            for t in traits {
                if set.iter().any(|a| a == &t.tag) {
                    kept.push(t.clone());
                } else {
                    dropped.push(t.tag.clone());
                }
            }
            (kept, dropped)
        }
    }
}

/// Extract the caller-supplied OpenRouter audit passthrough off the
/// `Event` driving this turn. Returns `None` for non-`UserMessage` events
/// (gift / proactive paths cannot supply audit today — out of scope for
/// the v1 audit feature).
pub(in crate::pipeline) fn audit_from_event(event: &Event) -> Option<&LlmAudit> {
    match event {
        Event::UserMessage { audit, .. } => audit.as_ref(),
        _ => None,
    }
}

/// Effective model-facing text for a user-side history row: the input-filter
/// rewrite (`pre_filter_content`) when present and non-blank, else the original
/// `content`. Assistant rows must NOT use this (their `pre_filter_content` is
/// the pre-OUTPUT-filter original); `model_facing_history` routes assistant
/// rows to `content` directly.
pub(crate) fn effective_user_text(msg: &eros_engine_store::chat::ChatMessage) -> &str {
    match msg.pre_filter_content.as_deref() {
        Some(s) if !s.trim().is_empty() => s,
        _ => &msg.content,
    }
}

/// Model-facing text for an assistant history row: the stored `content`, with a
/// `[你的照片：{caption}]` marker appended when `metadata.image` is present.
/// Used by `model_facing_history` so the model knows it previously sent an
/// image in that turn. The marker is a possessive noun phrase, not a sentence
/// about sending: a verb here reads as an example of the persona doing it, and
/// models take it as one.
///
/// `strip` applies the leading-sentence strip (spec §4.3) and then the
/// action-block strip (audit 54: parenthesized stage directions in history
/// are the contagion carrier) to the **prose**, before the marker is folded
/// in. Neither must ever run over the marker: the marker rarely carries a
/// `SENTENCE_DELIMS` character, so stripping the folded string erases a
/// caption-less photo row outright, and a caption containing `！` or `~` (or
/// parentheses) leaves a fragment like `夕阳下的海边]`. Ordering it this way
/// makes a pure-image row (`content` empty) strip to nothing and then take the
/// marker as its whole text — preserved intact, exactly what
/// `model_config.rs`'s caption contract ("read back into the conversation
/// history") promises. The leading-sentence strip runs first so §4.3 keeps
/// operating on the original reply — this is also the shape audit 54's replay
/// measured. Callers rendering the persisted transcript pass `false`.
pub(crate) fn model_facing_assistant_text(
    msg: &eros_engine_store::chat::ChatMessage,
    strip: bool,
) -> String {
    let mut text = if strip {
        crate::repetition::strip_action_blocks(&crate::repetition::strip_leading_sentence(
            &msg.content,
        ))
    } else {
        msg.content.clone()
    };
    if let Some(img) = msg.metadata.as_ref().and_then(|md| md.get("image")) {
        let caption = img
            .get("caption")
            .and_then(|p| p.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // Caption, never `prompt`: the prompt is the image-generation string
        // (style boilerplate + appearance + subject) and injecting it here put
        // long English prompt text into a Chinese roleplay history, which
        // models then echoed. No caption ⇒ bare marker, no fallback.
        let marker = match caption {
            Some(c) => format!("[你的照片：{c}]"),
            None => "[你的照片]".to_string(),
        };
        if text.trim().is_empty() {
            text = marker;
        } else {
            text.push_str("\n\n");
            text.push_str(&marker);
        }
    }
    text
}

/// The text a `[reactions]` quote is cut from: the message as injected history
/// shows it (leading sentence and action blocks stripped when `strip`), or the
/// raw `content` when stripping would leave nothing of a non-blank message.
pub(crate) fn reaction_quote_source(content: &str, strip: bool) -> String {
    if !strip {
        return content.to_string();
    }
    let stripped =
        crate::repetition::strip_action_blocks(&crate::repetition::strip_leading_sentence(content));
    if stripped.trim().is_empty() && !content.trim().is_empty() {
        content.to_string()
    } else {
        stripped
    }
}

/// Build the `[用户发送了一张图片]` preamble from a stored `metadata.vision`
/// object. Returns `None` when `description` is absent/blank (not a usable
/// describe). Blank optional fields are omitted line-by-line.
pub(crate) fn build_image_preamble(vision: &serde_json::Value) -> Option<String> {
    let field = |k: &str| {
        vision
            .get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let description = field("description")?;
    let mut lines = vec![
        "[用户发送了一张图片]".to_string(),
        format!("画面：{description}"),
    ];
    if let Some(t) = field("ocr_text") {
        lines.push(format!("文字：{t}"));
    }
    if let Some(p) = field("people") {
        lines.push(format!("人物：{p}"));
    }
    if let Some(s) = field("scene") {
        lines.push(format!("场景：{s}"));
    }
    Some(lines.join("\n"))
}

/// What the MAIN chat model should see for a user row: an optional image
/// preamble (from `metadata.vision`, or a placeholder when an image was sent
/// but not described) folded onto `effective_user_text(msg)`. A plain text
/// turn (no `vision`, no `image_url`) returns the effective text unchanged.
/// An action turn's marker (spec 2026-10-05 §5.3) sits in front of the text,
/// after any image preamble, worded with the `fkk` stored on the row's action
/// and the turn's `romance_compatible` (spec 2026-12-05-fkk-and-thrill-moves-
/// design.md §6).
pub(crate) fn model_facing_user_text(
    msg: &eros_engine_store::chat::ChatMessage,
    romance_compatible: bool,
) -> String {
    let meta = msg.metadata.as_ref();
    // An action turn reads with its marker in front (spec 2026-10-05 §5.3).
    let base = crate::prompt::stored_user_text(meta, effective_user_text(msg), romance_compatible);
    let image = meta
        .and_then(|m| m.get("vision"))
        .filter(|v| build_image_preamble(v).is_some())
        .map(|v| UserImage::Described(v.clone()))
        // Not described: a picture handed to the reply model itself reads
        // as sent (spec 2026-12-20-no-earlier-scene-on-a-together-start-
        // reply-model-vision-and-inline-softening-design.md §6.5); any other
        // one as a picture that could not be recognised.
        .or_else(|| {
            let seen =
                meta.and_then(|m| m.get("image_seen")) == Some(&serde_json::Value::Bool(true));
            meta.and_then(|m| m.get("image_url")).map(|_| {
                if seen {
                    UserImage::Seen
                } else {
                    UserImage::Undescribed
                }
            })
        });
    with_image(image.as_ref(), &base)
}

/// Recall query text for a user row: the caption (`effective_user_text`) when
/// non-blank, else the vision `description` for an image-only turn so memory
/// recall can match the photo's content instead of running on empty text. Used
/// ONLY for the recall/embedding query — the prompt path uses
/// `model_facing_user_text` (which folds the full preamble).
pub(crate) fn recall_query_text(msg: &eros_engine_store::chat::ChatMessage) -> String {
    let caption = effective_user_text(msg);
    if !caption.trim().is_empty() {
        return caption.to_string();
    }
    msg.metadata
        .as_ref()
        .and_then(|m| m.get("vision"))
        .and_then(|v| v.get("description"))
        .and_then(|d| d.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_default()
}

/// Map chronological history rows to what will actually reach the model.
///
/// Channel-marked rows (voice / product_qa) are out of companion context —
/// they must never re-enter the model's own conversation history, even though
/// `history()` itself stays unfiltered for the client route and the voice
/// window. Unknown roles are skipped. A tip is a `user` row like any other,
/// its action rendered as a marker by `model_facing_user_text`. Assistant rows feed `content` (their `pre_filter_content`
/// is the pre-output-filter original and must never re-enter the prompt),
/// then, when `strip` is true, have their leading sentence stripped (spec
/// §4.3 — the noise carrier, e.g. `唔`/`啊`) and their parenthesized action
/// blocks removed (audit 54 — the contagion carrier, e.g. `（凑近）`) by
/// `model_facing_assistant_text`, which strips the prose only and folds any
/// photo marker in afterwards; a row with nothing left after stripping — no
/// prose AND no marker — is omitted rather than injected as empty content,
/// which some providers reject. User rows are never stripped. `strip = false`
/// is the operator opt-out (`CHAT_NOISE_CANCELLATION_DISABLED`): assistant
/// rows are injected whole.
///
/// Split out of `assemble_chat_request` so echo cancellation can key on the
/// exact string the provider receives — no other layer can compute it.
/// `romance_compatible` is the turn's, for the user rows' stored `fkk`.
pub(crate) fn model_facing_history(
    history: Vec<eros_engine_store::chat::ChatMessage>,
    strip: bool,
    romance_compatible: bool,
) -> Vec<crate::repetition::Injected> {
    let mut out = Vec::with_capacity(history.len());
    for msg in history {
        if msg.channel.is_some() {
            continue;
        }
        let (role, text) = match msg.role.as_str() {
            "user" => ("user", model_facing_user_text(&msg, romance_compatible)),
            "assistant" => {
                // Spec §4.3: the leading sentence is the noise carrier, and
                // `model_facing_assistant_text` removes it from the prose
                // before folding in the photo marker — so a photo row keeps
                // its marker whole. A row with nothing left at all is dropped
                // rather than injected as empty content, which some providers
                // reject.
                let text = model_facing_assistant_text(&msg, strip);
                if strip && text.trim().is_empty() {
                    continue;
                }
                ("assistant", text)
            }
            _ => continue,
        };
        out.push(crate::repetition::Injected {
            id: msg.id,
            role: role.to_string(),
            text,
        });
    }
    out
}

/// Apply echo cancellation to a turn's injected history unless the operator
/// disabled it, logging one line when anything was dropped. `session_id` is
/// carried for that log line only.
///
/// No content and no content hash is logged: production sessions are real
/// conversations.
fn apply_echo_cancellation(
    injected: Vec<crate::repetition::Injected>,
    current_id: Uuid,
    disabled: bool,
    session_id: Uuid,
) -> Vec<crate::repetition::Injected> {
    if disabled {
        return injected;
    }
    let (kept, stats) = crate::repetition::cancel_echo(injected, current_id);
    if stats.dropped > 0 {
        tracing::info!(
            dropped = stats.dropped,
            kept = stats.kept,
            groups = stats.groups,
            max_occ = stats.max_occ,
            session_id = %session_id,
            "echo cancellation: duplicate history messages dropped"
        );
    }
    kept
}

/// Materialise a ChatRequest from a pre-resolved model + system prompt +
/// already-materialised history (see `model_facing_history`). `audit` carries
/// the caller's OpenRouter passthrough when the driving event was a
/// `UserMessage`; gift / proactive pass `None`.
fn assemble_chat_request(
    resolved: ResolvedModel,
    system_prompt: String,
    injected: Vec<crate::repetition::Injected>,
    audit: Option<&LlmAudit>,
) -> ChatRequest {
    let mut messages = Vec::with_capacity(injected.len() + 1);
    messages.push(ChatMessage {
        role: "system".to_string(),
        content: system_prompt,
    });
    for m in injected {
        messages.push(ChatMessage {
            role: m.role,
            content: m.text,
        });
    }

    let (audit_user, audit_session, audit_metadata) = audit
        .map(|a| (a.user.clone(), a.session_id.clone(), a.metadata.clone()))
        .unwrap_or_default();

    ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages,
        temperature: resolved.temperature as f32,
        sampling: resolved.sampling,
        max_tokens: resolved.max_tokens,
        user: audit_user,
        session_id: audit_session,
        metadata: audit_metadata,
        task: Some(CHAT_TASK.into()),
        ..Default::default()
    }
}

/// Compose the final image-gen prompt: style preset + optional persona
/// appearance + subject. `style` is `None` when the subject was written to a
/// style in the user's own words, which the preset would contradict (spec
/// 2026-12-29-image-style-text-design.md §4). Pure.
pub(crate) fn compose_image_prompt(
    style: Option<StyleKey>,
    persona: &eros_engine_core::persona::CompanionPersona,
    subject: &str,
) -> String {
    let mut parts: Vec<String> = style
        .map(|s| style_preset(s).to_string())
        .into_iter()
        .collect();
    if let Some(a) = crate::prompt::meta_str(persona, "appearance")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(a.to_string());
    }
    let subject = subject.trim();
    if !subject.is_empty() {
        parts.push(subject.to_string());
    }
    parts.join("\n")
}

// ─── Memory recall + insight injection helpers ────────────────────

/// What one recall search looks for and how much of it may be kept.
#[derive(Debug, Clone)]
pub(crate) struct RecallPlan {
    pub tier: RecallTier,
    /// `Some` ⇒ the categorised profile rows are ranked together and every row
    /// answers to its pairing's floor (spec 2026-12-22-memory-recall-cleanup-
    /// design.md §4, §5).
    pub floors: Option<RecallFloors>,
    /// The domains the recall gate withholds, when the site knows its gate
    /// before it searches: such rows then take none of the candidates.
    pub withheld_domains: Vec<&'static str>,
    /// `Some` ⇒ the shared layer holds only the rows this filter admits (spec
    /// 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-
    /// contraception-design.md §5.1).
    pub only: Option<RecallFilter>,
}

/// What one turn's memory recall fetched, before the recall gate. The
/// searches run at the site's full `tier`; [`Recalled::render`] applies the
/// gate afterwards, so a site that loads its affinity alongside recall (voice)
/// never has to wait for it before searching (spec
/// 2026-10-27-affinity-gated-profile-recall §2.9).
pub(crate) struct Recalled {
    tier: RecallTier,
    floors: Option<RecallFloors>,
    /// A search ran. Without one there is nothing to report.
    searched: bool,
    categorised: Vec<MemoryRow>,
    relationship: Vec<MemoryRow>,
    /// The shared search found no row under the plan's domain filter, and the
    /// user has rows outside it (spec 2026-12-26-v3-3-2-recall-domains-view-
    /// rotation-scan-basis-and-no-contraception-design.md §5.1).
    unlisted: bool,
}

/// A recall shaped for the prompt.
#[derive(Debug, Default)]
pub(crate) struct Rendered {
    /// `(label, bullets)`: the categorised rows grouped by `category`.
    pub profile_groups: Vec<(String, Vec<String>)>,
    pub relationship: Vec<String>,
    /// The layer's search found rows, kept or not, or its domain filter
    /// left out every row the user has. An empty result then says that
    /// nothing fits this line, not that nothing is known.
    pub profile_found: bool,
    pub relationship_found: bool,
}

impl Rendered {
    /// Rolls every row of `profile_groups` once against `probability`; a row
    /// that loses is removed and a group left empty goes with it.
    /// `profile_found` is not changed. Returns (chosen, kept) (spec
    /// 2026-12-26-injection-by-chance-and-view-sources-design.md §5.2).
    pub(crate) fn roll_profile(
        &mut self,
        probability: f64,
        mut roll: impl FnMut() -> f64,
    ) -> (usize, usize) {
        let (mut chosen, mut kept) = (0, 0);
        self.profile_groups.retain_mut(|(_, items)| {
            chosen += items.len();
            items.retain(|_| shows(probability, roll()));
            kept += items.len();
            !items.is_empty()
        });
        (chosen, kept)
    }
}

/// What became of the rows of one search, for the recall's log line.
#[derive(Default)]
struct Tally {
    found: usize,
    in_window: usize,
    short: usize,
    same_line: usize,
    withheld: usize,
    below_floor: usize,
    kept: usize,
    best: Option<f64>,
}

impl std::fmt::Display for Tally {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Tally {
            found,
            in_window,
            short,
            same_line,
            withheld,
            below_floor,
            kept,
            best,
        } = self;
        write!(
            f,
            "found={found} in_window={in_window} short={short} same_line={same_line} \
             withheld={withheld} below_floor={below_floor} kept={kept} best={:.3}",
            best.unwrap_or(f64::NAN)
        )
    }
}

impl Tally {
    fn of(rows: &[MemoryRow]) -> Self {
        Tally {
            found: rows.len(),
            best: rows.iter().map(|r| r.similarity).reduce(f64::max),
            ..Tally::default()
        }
    }

    /// Whether `row` reaches the floor, counting it when it does not.
    fn reaches(&mut self, row: &MemoryRow, floor: Option<f64>) -> bool {
        let reaches = floor.is_none_or(|f| row.similarity >= f);
        self.below_floor += usize::from(!reaches);
        reaches
    }
}

/// The first `k` of `rows` that add something to the prompt and reach the
/// floor. Fewer is a valid result, and so is none.
fn keep_raw(
    rows: Vec<MemoryRow>,
    k: i32,
    floor: Option<f64>,
    lines: &mut RawLines,
    tally: &mut Tally,
) -> Vec<MemoryRow> {
    let mut kept = Vec::new();
    for row in rows {
        if kept.len() >= k as usize {
            break;
        }
        match lines.skips(&row) {
            Some(Skip::InWindow) => tally.in_window += 1,
            Some(Skip::Short) => tally.short += 1,
            Some(Skip::SameLine) => tally.same_line += 1,
            None if tally.reaches(&row, floor) => {
                lines.take(&row);
                kept.push(row);
            }
            None => {}
        }
    }
    tally.kept = kept.len();
    kept
}

impl Recalled {
    fn empty(plan: &RecallPlan) -> Self {
        Self {
            tier: plan.tier,
            floors: plan.floors,
            searched: false,
            categorised: vec![],
            relationship: vec![],
            unlisted: false,
        }
    }

    /// Gate the fetched rows and shape them for the prompt:
    /// - profile: the categorised rows, less those whose `domain` the gate
    ///   withholds. Without floors each category keeps
    ///   `gate.profile_k(grouped_k)`; with them the nearest
    ///   `gate.profile_k(ranked_k)` that reach the floor are kept, whatever
    ///   their category.
    /// - relationship: at most `gate.relationship_k(relationship_k)` — never
    ///   domain-filtered: it is what the user said to this persona.
    ///
    /// The relationship's raw lines also answer to `lines`.
    pub(crate) fn render(self, gate: RecallGate, mut lines: RawLines) -> Rendered {
        let grouped_k = gate.profile_k(self.tier.grouped_k);
        let ranked_k = gate.profile_k(self.tier.ranked_k);
        let relationship_k = gate.relationship_k(self.tier.relationship_k);
        let allowed = |row: &MemoryRow| gate.allows_memory_domain(memory_domain(row));

        let mut categorised = Tally::of(&self.categorised);
        let mut relationship = Tally::of(&self.relationship);
        let profile_found = categorised.found > 0 || self.unlisted;

        let rows: Vec<MemoryRow> = self
            .categorised
            .into_iter()
            .filter(|r| allowed(r))
            .collect();
        categorised.withheld = categorised.found - rows.len();
        let mut kept: Vec<MemoryRow> = Vec::new();
        match self.floors {
            Some(f) => {
                kept.extend(
                    rows.into_iter()
                        .filter(|r| categorised.reaches(r, Some(f.profile)))
                        .take(ranked_k as usize),
                );
                // The order the per-category search returns: by category,
                // nearest first inside one.
                kept.sort_by(|a, b| a.category.cmp(&b.category));
            }
            None => {
                let mut taken = 0;
                for row in rows {
                    if kept.last().is_none_or(|k| k.category != row.category) {
                        taken = 0;
                    }
                    if taken < grouped_k {
                        kept.push(row);
                        taken += 1;
                    }
                }
            }
        }
        categorised.kept = kept.len();
        let profile_groups = build_profile_groups(kept);
        let relationship_rows = keep_raw(
            self.relationship,
            relationship_k,
            self.floors.map(|f| f.relationship),
            &mut lines,
            &mut relationship,
        );

        if self.searched {
            tracing::info!(
                floors = self.floors.is_some(),
                bond_tier = gate.bond_tier,
                chem_tier = gate.chem_tier,
                %categorised,
                %relationship,
                "memory recall"
            );
        }
        Rendered {
            profile_groups,
            relationship: relationship_rows.into_iter().map(|r| r.content).collect(),
            profile_found,
            relationship_found: relationship.found > 0,
        }
    }
}

/// A profile-layer row's `metadata.domain`, when it is a string.
fn memory_domain(row: &MemoryRow) -> Option<&str> {
    row.metadata.as_ref()?.get("domain")?.as_str()
}

/// Embed `query_text` once, then delegate to `recall_memory_with_embedding`,
/// with the deployment's recall floors and recall domains. `gate` is the turn's
/// recall gate when the caller already knows it.
/// Returns an empty [`Recalled`] and `None` without hitting Voyage when both
/// layers are off or the query is blank. Voyage failure also degrades
/// silently to empty — recall failure must never block a chat reply (the
/// persona just looks slightly less "with it" for that turn). The second
/// element is the computed query embedding (`Some` only on success), reused
/// by `fetch_world_context` so world-fragment recall doesn't pay a second
/// Voyage call.
#[allow(clippy::too_many_arguments)] // each arg is a distinct concern
pub(crate) async fn recall_memory(
    state: &AppState,
    user_id: Uuid,
    instance_id: Uuid,
    query_text: &str,
    x_on: bool,
    y_on: bool,
    tier: RecallTier,
    gate: Option<RecallGate>,
) -> (Recalled, Option<Vec<f32>>) {
    let plan = RecallPlan {
        tier,
        floors: state.model_config.recall_floors(),
        withheld_domains: gate.map_or(vec![], RecallGate::withheld_memory_domains),
        only: state
            .model_config
            .recall_domains()
            .map(|d| recall_filter(&d)),
    };
    if (!x_on && !y_on) || query_text.trim().is_empty() {
        return (Recalled::empty(&plan), None);
    }
    let embedding = match state.embed.embed_query(query_text).await {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!("embed_query failed: {e}");
            return (Recalled::empty(&plan), None);
        }
    };
    tracing::debug!(
        user_id = %user_id,
        query_len = query_text.chars().count(),
        embedding_dim = embedding.len(),
        x_on,
        y_on,
        "recall_memory: embedded query, dispatching pgvector search"
    );
    let recalled = recall_memory_with_embedding(
        &state.pool,
        user_id,
        instance_id,
        &embedding,
        x_on,
        y_on,
        &plan,
    )
    .await;
    (recalled, Some(embedding))
}

/// What a reply recalls for `query_text`: both layers as `memory_scope` opens
/// them, narrowed by the affinity's recall gate, the shared rows rolled once
/// each when the deployment sets a chance. `window` holds, per session, when
/// the oldest user message the prompt carries was sent
/// (`history_window::injected_since`). The second element is the query's
/// embedding, as [`recall_memory`] returns it.
pub(crate) async fn recall_for_reply(
    state: &AppState,
    user_id: Uuid,
    instance_id: Uuid,
    query_text: &str,
    memory_scope: MemoryScope,
    affinity: &eros_engine_core::affinity::Affinity,
    window: std::collections::HashMap<Uuid, chrono::DateTime<chrono::Utc>>,
) -> (Rendered, Option<Vec<f32>>) {
    let gate = RecallGate::from_affinity(affinity);
    let (_, x_on, y_on) = memory_scope.resolve();
    // Tier 1 recalls no profile-layer row, so it doesn't search that layer.
    let x_on = x_on && gate.recalls_profile_layer();
    // Shared rows are shown by chance when the deployment sets one, lifted by
    // the user's fame (spec 2026-12-26-injection-by-chance-and-view-sources-
    // design.md §5.2).
    // A blank query searches nothing, so there is nothing to roll.
    let chance = state
        .model_config
        .recall_chance()
        .filter(|_| x_on && !query_text.trim().is_empty());
    let ((recalled, query_embedding), fame) = tokio::join!(
        recall_memory(
            state,
            user_id,
            instance_id,
            query_text,
            x_on,
            y_on,
            TEXT_RECALL_TIER,
            Some(gate),
        ),
        async {
            if chance.is_none() {
                return 0.0;
            }
            UserMetadataRepo { pool: &state.pool }
                .fame(user_id)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "fame read failed; recall rolls without it");
                    0.0
                })
        },
    );
    let mut rendered = recalled.render(gate, RawLines::new(query_text, window));
    if let Some(chance) = chance {
        let probability = chance.at(&BOND_RUNGS, affinity.bond_tier_signed(), fame);
        let (chosen, kept) = rendered.roll_profile(probability, || rand::thread_rng().gen::<f64>());
        tracing::info!(chosen, kept, probability, "shared memories rolled");
    }
    (rendered, query_embedding)
}

/// Pure-DB inner half of memory recall. Takes a pre-computed embedding and
/// layer-enable flags and returns the rows found, ungated: the profile
/// layer's categorised search (empty when `x_on` is false) and the
/// relationship layer's (empty when `y_on` is false). The relationship search
/// returns the user's raw lines only; her categorised rows are read whole.
///
/// The enabled searches run in parallel, one per layer. A search that fails
/// is logged and reads as empty.
pub(crate) async fn recall_memory_with_embedding(
    pool: &PgPool,
    user_id: Uuid,
    instance_id: Uuid,
    embedding: &[f32],
    x_on: bool,
    y_on: bool,
    plan: &RecallPlan,
) -> Recalled {
    let repo = MemoryRepo { pool };
    let or_none = |layer: &str, res: Result<Vec<MemoryRow>, sqlx::Error>| {
        res.unwrap_or_else(|e| {
            tracing::warn!("{layer} memory search failed: {e}");
            vec![]
        })
    };
    let categorised = async {
        if !x_on {
            return vec![];
        }
        let res = if plan.floors.is_some() {
            repo.search_profile_ranked(
                user_id,
                embedding,
                &plan.withheld_domains,
                RECALL_CANDIDATES,
                plan.only.as_ref(),
            )
            .await
        } else {
            repo.search_profile_grouped(user_id, embedding, plan.tier.grouped_k, plan.only.as_ref())
                .await
        };
        or_none("profile-layer categorised", res)
    };
    let relationship = async {
        if !y_on {
            return vec![];
        }
        let res = repo
            .search(user_id, instance_id, embedding, RECALL_CANDIDATES)
            .await;
        or_none("relationship-layer", res)
    };
    let (categorised, relationship) = tokio::join!(categorised, relationship);
    let unlisted = x_on
        && plan.only.is_some()
        && categorised.is_empty()
        && repo.has_profile_rows(user_id).await.unwrap_or_else(|e| {
            tracing::warn!("profile-layer row check failed: {e}");
            false
        });
    Recalled {
        searched: x_on || y_on,
        categorised,
        relationship,
        unlisted,
        ..Recalled::empty(plan)
    }
}

/// Map a raw category tag (`fact` / `preference` / ...) to its Chinese
/// section label as it should appear in the prompt. Unknown tags fall
/// back to "其他" — the dreaming scan already normalises categories to a
/// fixed vocabulary, so this branch should be unreachable in practice.
fn category_label(category: &str) -> &'static str {
    match category {
        "fact" => "客观事实",
        "preference" => "偏好",
        "event" => "最近发生",
        "emotion" => "情绪倾向",
        "relation" => "人际关系",
        _ => "其他",
    }
}

/// Turn the categorised rows into the grouped shape `build_prompt` expects:
/// grouped by category, in the order given (by category, then nearest first
/// inside one).
fn build_profile_groups(rows: Vec<MemoryRow>) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for row in rows {
        let cat = row.category.clone().unwrap_or_default();
        let label = category_label(&cat).to_string();
        match out.last_mut() {
            Some((existing, items)) if existing == &label => items.push(row.content),
            _ => out.push((label, vec![row.content])),
        }
    }
    out
}

/// The lingering effects of accepted gives on the session's last turns
/// before `before`, or on its newest turns when `None` (spec
/// 2026-10-12-given-item-lingering-effects-design.md §5).
pub(crate) async fn load_effects(
    pool: &PgPool,
    session_id: Uuid,
    before: Option<Uuid>,
) -> Result<Vec<eros_engine_core::effects::ActiveEffect>, sqlx::Error> {
    let rows = ChatRepo { pool }
        .user_action_metadata(
            session_id,
            before,
            eros_engine_core::effects::MAX_STEPS as i64,
        )
        .await?;
    Ok(crate::prompt::effects_from_metadata(&rows))
}

/// Her state as a reader finds it: the newest stored state, what happened
/// to her since, and the fold of both to the reader's moment.
pub(crate) struct Folded {
    /// The state as it reads at `at`.
    pub state: eros_engine_core::drives::State,
    /// The state as stored, before the fold.
    pub stored: eros_engine_core::drives::State,
    /// When it was stored: the `sent_at` of the row that holds it.
    pub stored_at: chrono::DateTime<chrono::Utc>,
    /// The moment `state` is folded to.
    pub at: chrono::DateTime<chrono::Utc>,
    /// The events between the two that move her state.
    pub inputs: Vec<eros_engine_core::drives::Timed>,
    /// What the stored state carries beside itself: how often the reply
    /// has said each need, and when she was last woken.
    pub marks: eros_engine_core::needs::Marks,
    /// The stretches she is asleep, from the stored state to three days
    /// past the read; empty for a persona who does not sleep.
    pub asleep: Vec<eros_engine_core::drives::Span>,
}

/// Her state folded to the reader's moment (spec
/// 2026-12-20-need-system-2-0-design.md §8.3): the newest snapshot strictly
/// before `before`, folded to that row's `sent_at`; with `None`, the newest
/// snapshot folded to `now`. A rating from before there was a state seeds
/// one. `habits` set how `indulgence` returns; a `sleeper` is asleep in her
/// window from half an hour after the stored message, less the incidents
/// (§11.2). `Ok(None)` with no snapshot.
pub(crate) async fn load_state(
    pool: &PgPool,
    instance_id: Uuid,
    before: Option<Uuid>,
    now: chrono::DateTime<chrono::Utc>,
    habits: eros_engine_core::needs::Habits,
    sleeper: Option<crate::prompt::Sleeper>,
) -> Result<Option<Folded>, sqlx::Error> {
    let Some(r) = (ChatRepo { pool })
        .latest_needs(instance_id, before)
        .await?
    else {
        return Ok(None);
    };
    let at = r.anchor_at.unwrap_or(now);
    fold_rating(pool, instance_id, r, at, habits, sleeper)
        .await
        .map(Some)
}

/// [`load_state`] from the newest snapshot at or before `through` (the
/// row's own when it carries one), folded to `now`.
pub(crate) async fn load_state_through(
    pool: &PgPool,
    instance_id: Uuid,
    through: Uuid,
    now: chrono::DateTime<chrono::Utc>,
    habits: eros_engine_core::needs::Habits,
    sleeper: Option<crate::prompt::Sleeper>,
) -> Result<Option<Folded>, sqlx::Error> {
    let Some(r) = (ChatRepo { pool })
        .latest_needs_through(instance_id, through)
        .await?
    else {
        return Ok(None);
    };
    fold_rating(pool, instance_id, r, now, habits, sleeper)
        .await
        .map(Some)
}

/// The stored state `r` folded to `at`; see [`load_state`].
async fn fold_rating(
    pool: &PgPool,
    instance_id: Uuid,
    r: eros_engine_store::chat::NeedsRating,
    at: chrono::DateTime<chrono::Utc>,
    habits: eros_engine_core::needs::Habits,
    sleeper: Option<crate::prompt::Sleeper>,
) -> Result<Folded, sqlx::Error> {
    use eros_engine_core::needs::{self, Stored};
    use eros_engine_core::sleep;
    let (stored, marks) = match r.stored {
        Stored::State(state, marks) => (state, marks),
        Stored::Levels(rated) => (needs::seeded(&rated, habits), needs::Marks::default()),
    };
    let inputs: Vec<eros_engine_core::drives::Timed> =
        (eros_engine_store::events::EventRepo { pool })
            .started_between(instance_id, r.rated_at, at)
            .await?
            .into_iter()
            .map(|(kind, at, unprotected)| {
                let mut deltas = needs::event_deltas(kind);
                if unprotected {
                    deltas.extend_from_slice(needs::UNPROTECTED_SEX);
                }
                eros_engine_core::drives::Timed { at, deltas }
            })
            .filter(|input| !input.deltas.is_empty())
            .collect();
    // Her nights from the stored state on, past the read as far as the next
    // change of a level is looked for.
    let nights = sleeper
        .map(|s| {
            sleep::windows(
                &s.tz,
                s.chronotype,
                r.rated_at,
                at + chrono::Duration::hours(needs::CHANGE_HORIZON_HOURS),
            )
        })
        .unwrap_or_default();
    let asleep = match (nights.first(), nights.last()) {
        (Some(first), Some(last)) => {
            let incidents: Vec<sleep::Span> = (eros_engine_store::events::EventRepo { pool })
                .incidents_between(instance_id, first.from, last.to)
                .await?
                .into_iter()
                .map(|(from, to)| sleep::Span { from, to })
                .collect();
            sleep::asleep_spans(
                &nights,
                r.rated_at + chrono::Duration::minutes(sleep::QUIET_MINUTES),
                &incidents,
            )
        }
        _ => Vec::new(),
    };
    let state = eros_engine_core::drives::advance(
        &stored,
        r.rated_at,
        at,
        &inputs,
        &asleep,
        habits.count_true(),
    );
    Ok(Folded {
        state,
        stored,
        stored_at: r.rated_at,
        at,
        inputs,
        marks,
        asleep,
    })
}

/// The levels her state reads as at the reader's moment; see [`load_state`].
pub(crate) async fn load_needs(
    pool: &PgPool,
    instance_id: Uuid,
    before: Option<Uuid>,
    now: chrono::DateTime<chrono::Utc>,
    habits: eros_engine_core::needs::Habits,
    sleeper: Option<crate::prompt::Sleeper>,
) -> Result<Option<eros_engine_core::needs::Levels>, sqlx::Error> {
    Ok(load_state(pool, instance_id, before, now, habits, sleeper)
        .await?
        .map(|f| eros_engine_core::needs::levels(&f.state)))
}

/// What of the instance's persona her state's fold bears on, for a reader
/// that has not loaded the persona: her habits and how she sleeps. No
/// habits and no sleep for an instance without one.
pub(crate) async fn load_bearing(
    pool: &PgPool,
    instance_id: Uuid,
) -> Result<
    (
        eros_engine_core::needs::Habits,
        Option<crate::prompt::Sleeper>,
    ),
    sqlx::Error,
> {
    let persona = eros_engine_store::persona::PersonaRepo { pool }
        .load_companion(instance_id)
        .await?;
    Ok(persona
        .as_ref()
        .map(|p| {
            (
                crate::prompt::persona_habits(p),
                crate::prompt::persona_sleeper(p),
            )
        })
        .unwrap_or_default())
}

/// Whom she knows, whatever the World flags say, and the world-memories
/// chat-time fetch (spec §3.2). Returns `None` — and the prompt stays
/// byte-identical — when both are empty. World memories are when the subsystem
/// or injection is disabled, the owner isn't enrolled, or this persona has no
/// digest yet. A `group` speaker reads her relations on the member lines
/// instead (spec 2026-12-22-persona-relations-frith-and-philia-design.md §8).
/// Fragment recall REUSES the query embedding computed by the standard
/// memory recall; when that path was skipped, world degrades to digest-only
/// rather than paying a second Voyage call. Any DB error degrades to `None`
/// with a warn — world data must never block a chat reply.
async fn fetch_world_context(
    state: &AppState,
    user_id: Uuid,
    instance_id: Uuid,
    query_embedding: Option<&[f32]>,
    group: bool,
) -> Option<crate::prompt::WorldContext> {
    let (acquaintances, memories) = tokio::join!(
        async {
            if group {
                Vec::new()
            } else {
                let philia = crate::relations::philia_readable(state, user_id).await;
                crate::relations::acquaintances(state, instance_id, philia).await
            }
        },
        fetch_world_memories(state, user_id, instance_id, query_embedding),
    );
    if acquaintances.is_empty() && memories.is_none() {
        return None;
    }
    let (digest, fragments) = memories.unwrap_or_default();
    Some(crate::prompt::WorldContext {
        acquaintances,
        digest,
        fragments,
    })
}

/// The digest and the recalled fragments of [`fetch_world_context`].
async fn fetch_world_memories(
    state: &AppState,
    user_id: Uuid,
    instance_id: Uuid,
    query_embedding: Option<&[f32]>,
) -> Option<(String, Vec<String>)> {
    if state.config.world.disabled || state.config.world.prompt_disabled || !state.world_configured
    {
        return None;
    }
    let repo = eros_engine_store::world::WorldRepo { pool: &state.pool };
    let digest = match repo.fetch_digest(user_id, instance_id).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("world digest fetch failed: {e}");
            return None;
        }
    };
    let digest = digest?; // unenrolled / no state / no entry ⇒ no injection
    let fragments = match query_embedding {
        Some(emb) => repo
            .search_fragments(user_id, instance_id, emb, WORLD_RECALL_K)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!("world fragment search failed: {e}");
                vec![]
            }),
        None => vec![],
    };
    Some((digest, fragments))
}

/// World-stories chat-time fetch (stories spec §5.3). Same degradation
/// ladder as `fetch_world_context`: disabled/unconfigured/unflagged/no-digest
/// ⇒ `None` and the prompt stays byte-identical; episode recall reuses the
/// turn's query embedding (digest-only when absent); any DB error degrades
/// with a warn — story data must never block a reply. Also requires the
/// World Memories base (`world_configured`), mirroring how the story
/// sweeper itself refuses to run without `[tasks.world_director]`
/// configured — stories are an add-on layer on top of WM, not standalone.
async fn fetch_stories_context(
    state: &AppState,
    user_id: Uuid,
    instance_id: Uuid,
    query_embedding: Option<&[f32]>,
) -> Option<crate::prompt::StoriesContext> {
    if state.config.world.disabled
        || state.config.world.stories_disabled
        || state.config.world.stories_prompt_disabled
        || !state.world_configured
        || !state.stories_configured
    {
        return None;
    }
    let repo = eros_engine_store::story::StoryRepo { pool: &state.pool };
    let digest = match repo.fetch_story_digest(user_id, instance_id).await {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("story digest fetch failed: {e}");
            return None;
        }
    };
    let digest = digest?;
    let episodes = match query_embedding {
        Some(emb) => repo
            .search_story_memories(user_id, instance_id, emb, STORY_RECALL_K)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!("story memory search failed: {e}");
                vec![]
            }),
        None => vec![],
    };
    Some(crate::prompt::StoriesContext { digest, episodes })
}

// ─── Reply ──────────────────────────────────────────────────────────

/// Build a ChatRequest for the Reply action. Called by the streaming
/// pipeline (`pipeline::stream::run_stream`).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_reply_request(
    state: &AppState,
    input: &DecisionInput,
    plan: &ActionPlan,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    user_message_id: Uuid,
    now: &crate::prompt::NowContext,
    render_reactions: bool,
    facts: &TurnFacts,
) -> Result<(ChatRequest, Vec<String>), AppError> {
    build_reply_request_with(
        state,
        input,
        plan,
        session_id,
        user_id,
        instance_id,
        user_message_id,
        now,
        render_reactions,
        facts,
        None,
        eros_engine_core::tone::Tone::Default,
        true,
    )
    .await
}

/// The reply request of a `focused` turn (spec
/// 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md
/// §5.4), or of a `mean` one (spec
/// 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md
/// §6.2): the default request with that tone's system prompt. History, the
/// profile, memories and `[reactions]` are the default's. `tone` is
/// `Tone::Focused` or `Tone::Mean`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_focused_reply_request(
    state: &AppState,
    input: &DecisionInput,
    plan: &ActionPlan,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    user_message_id: Uuid,
    now: &crate::prompt::NowContext,
    facts: &TurnFacts,
    tone: eros_engine_core::tone::Tone,
) -> Result<(ChatRequest, Vec<String>), AppError> {
    build_reply_request_with(
        state,
        input,
        plan,
        session_id,
        user_id,
        instance_id,
        user_message_id,
        now,
        true,
        facts,
        None,
        tone,
        true,
    )
    .await
}

/// [`build_reply_request`] for one group speaker: `group` swaps the 1:1
/// history for the group transcript seen from that speaker and appends its
/// `[群聊]` block to the system prompt. `None` is the 1:1 request. A `tone`
/// on the `focused` template (`Tone::Focused`, `Tone::Mean`) writes that
/// tone's system prompt (spec
/// 2026-11-24-focused-tone-four-together-actions-and-user-gender-design.md
/// §5.4, 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md
/// §6.2) and reads no `[emotional_context]`; any other value is the default
/// request.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_reply_request_with(
    state: &AppState,
    input: &DecisionInput,
    plan: &ActionPlan,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    user_message_id: Uuid,
    // `[now]`: the instant, the user's timezone and holiday window
    // (spec 2026-09-26 §5). Callers build it with `NowContext::for_user`.
    now: &crate::prompt::NowContext,
    // Only the user-driven text turn renders [reactions]; /open greetings and edit
    // turns pass false (spec 2026-10-05-message-reactions §6.3).
    render_reactions: bool,
    // The turn's facts the reply renders (spec 2026-12-04-turn-facts-and-
    // scene-state-design.md §4.1): the persona's lingering state (spec
    // 2026-10-12-given-item-lingering-effects-design.md §6.2), her needs (spec
    // 2026-10-13-persona-needs-design.md §6.2), her events (spec
    // 2026-10-15-life-events-v2-design.md §8.2) and the clothing the engine
    // or an accepted `ask_wear` gives her. Only the 1:1 text turn and an
    // event message carry any; a group reply passes only `before` and
    // `undress`, and an edited picture's text reply passes
    // `TurnFacts::default()`.
    facts: &TurnFacts,
    group: Option<&crate::pipeline::group::GroupSpeakerView>,
    tone: eros_engine_core::tone::Tone,
    // Whether her outfit line, when the plan has no clothing, carries the
    // steward's outfit, or an outfit she was asked into, from an earlier
    // picture, as `facts.before` holds it (spec 2026-11-28-wardrobe-steward-
    // design.md §6, 2026-12-01-ask-wear-design.md §9, 2026-12-04-turn-facts-
    // and-scene-state-design.md §6.4). The image-edit endpoint's text reply
    // passes false: its outfit is the plan's clothing only.
    carry_outfit: bool,
) -> Result<(ChatRequest, Vec<String>), AppError> {
    let focused = tone.on_focused_template();
    let chat_repo = ChatRepo { pool: &state.pool };
    // A quote points at one line; it never narrows the window. Every turn gets
    // the same driving-row-anchored history, so quoting something from last
    // week does not cost the model everything said since.
    let quote = match &input.event {
        eros_engine_core::types::Event::UserMessage { quote, .. } => quote.as_ref(),
        _ => None,
    };
    // `relationship` is the session holding the relationship's state: a
    // date's parent for its sub-session (spec 2026-11-12-activity-sub-session-
    // design.md §5.1), else the session itself.
    let (history, relationship) = match group {
        // The group transcript, bounded to this turn (spec §5.5), a join row
        // read as its join line (spec 2027-01-01-group-join-turn-group-admins-
        // town-pictures-and-town-mentions-design.md §4.2).
        Some(g) => (
            crate::pipeline::group::with_join_lines(
                chat_repo
                    .group_history_for_turn(g.group_session_id, user_message_id, HISTORY_WINDOW)
                    .await?,
                &g.names,
            ),
            session_id,
        ),
        None => {
            let turn = crate::pipeline::activity::turn_session(&state.pool, session_id).await?;
            // The window is anchored at the driving row, not at "now": it is
            // the last row, with nothing newer around it. On the stream path
            // the driving row IS the newest row, so this equals a newest-N
            // fetch; on the async worker path a LIFO burst that landed while
            // the turn sat queued would otherwise trail the driving row in the
            // prompt, and the model answers whatever comes last (#330). Rows
            // the burst's own turns will see are simply not this turn's
            // context yet.
            let fetch = reply_fetch_rows(
                state.model_config.history_rows(),
                !state.config.chat_noise_cancellation_disabled,
            );
            let mut rows = chat_repo
                .history_up_to(session_id, user_message_id, fetch)
                .await?;
            if rows.is_empty() {
                // Driving row not in this session at all — degrade to
                // newest-N, matching the pre-anchor behavior for an absent
                // driving row.
                rows = chat_repo.history(session_id, fetch, 0).await?;
            }
            // A date opens knowing what was just said: the slots its own rows
            // leave are filled with the parent's, up to and including her
            // accepting reply (spec §5.2).
            if let Some(a) = &turn.activity {
                let room = fetch - rows.len() as i64;
                if room > 0 {
                    let mut earlier = chat_repo
                        .history_through(a.session_id, a.started_at.unwrap_or(a.created_at), room)
                        .await?;
                    earlier.append(&mut rows);
                    rows = earlier;
                }
            }
            (rows, turn.relationship)
        }
    };

    // Recall query for the current user turn: the effective caption, or — for an
    // image-only turn — the vision description (recall_query_text), so a photo
    // with no caption still retrieves relevant memories. The MAIN prompt path
    // separately folds the full image preamble via model_facing_user_text.
    let query_text: String = history
        .iter()
        .rev()
        .find(|m| m.id == user_message_id && m.role == "user")
        .map(recall_query_text)
        .unwrap_or_else(|| match &input.event {
            Event::UserMessage { content, .. } => content.clone(),
            _ => String::new(),
        });

    let (memory_scope, affinity_scope) = match &input.event {
        Event::UserMessage {
            memory_scope,
            affinity_scope,
            ..
        } => (*memory_scope, *affinity_scope),
        _ => (MemoryScope::default(), AffinityScope::default()),
    };
    let (mem_mode, x_on, y_on) = memory_scope.resolve();
    // The scope is the ceiling; this turn's affinity narrows within it (spec
    // 2026-10-27-affinity-gated-profile-recall). Group seats arrive here with
    // their own decayed affinity.
    let gate = RecallGate::from_affinity(&input.affinity);
    // Routine turns use the defaults — keep those at debug. Surface only
    // caller-overridden scopes at info, where they're actually notable.
    if memory_scope != MemoryScope::default() || affinity_scope != AffinityScope::default() {
        tracing::info!(
            memory_scope = ?memory_scope,
            affinity_axes_active = affinity_scope.active_count(),
            x_on,
            y_on,
            bond_tier = gate.bond_tier,
            chem_tier = gate.chem_tier,
            "chat scopes resolved (non-default)"
        );
    } else {
        tracing::debug!(
            memory_scope = ?memory_scope,
            affinity_axes_active = affinity_scope.active_count(),
            bond_tier = gate.bond_tier,
            chem_tier = gate.chem_tier,
            "chat scopes resolved (defaults)"
        );
    }

    // The turn's pair compatibility words the user's `fkk`, this turn's and
    // the history rows' (spec 2026-12-05-fkk-and-thrill-moves-design.md §6),
    // as what the user starts reads the pair (spec 2026-12-05-sauna-ladder-
    // and-ask-wear-fkk-design.md §5).
    let compatible =
        eros_engine_core::scope::pair_read(affinity_scope, input.affinity.chemistry_score())
            .compatible;
    let user_rows = crate::history_window::user_rows(&history);
    // Order is load-bearing: model_facing_history strips and drops, the
    // window selects from what survived, and echo cancellation runs last so
    // it keys on exactly the strings the provider receives.
    let injected_history = if let Some(g) = group {
        // Group turns skip the 1:1 window: the fetch above is already
        // the window, and select_window would drop this turn's earlier
        // speakers. The noise strip applies to the speaker's own lines only.
        let speakers: std::collections::HashMap<Uuid, Option<Uuid>> = history
            .iter()
            .map(|m| (m.id, m.speaker_session_id))
            .collect();
        let raw = model_facing_history(history.clone(), false, compatible);
        let stripped = model_facing_history(
            history,
            !state.config.chat_noise_cancellation_disabled,
            compatible,
        );
        apply_echo_cancellation(
            crate::pipeline::group::speaker_view(raw, stripped, &speakers, g),
            user_message_id,
            state.config.chat_echo_cancellation_disabled,
            session_id,
        )
    } else if state.config.chat_noise_cancellation_disabled {
        apply_echo_cancellation(
            model_facing_history(history, false, compatible),
            user_message_id,
            state.config.chat_echo_cancellation_disabled,
            session_id,
        )
    } else {
        // Counted before `history` moves into the call. Spec §8 wants both
        // causes of a shortened injection readable per turn, and the strip's
        // drop rate is only recoverable here — `faced` no longer knows which
        // rows it swallowed.
        let assistant_before = history
            .iter()
            .filter(|m| m.channel.is_none() && m.role == "assistant")
            .count();
        let faced = model_facing_history(history, true, compatible);
        let assistant_after = faced.iter().filter(|m| m.role == "assistant").count();
        let stripped_empty = assistant_before - assistant_after;
        let before = faced.len();
        let selected = crate::history_window::select_window(
            faced,
            user_message_id,
            state.model_config.history_rows(),
        );
        if stripped_empty > 0 || selected.len() < before {
            tracing::info!(
                history_rows = state.model_config.history_rows(),
                stripped_empty,
                before,
                after = selected.len(),
                session_id = %session_id,
                "injected history shortened by the leading-sentence strip \
                 and/or the history_rows window"
            );
        }
        apply_echo_cancellation(
            selected,
            user_message_id,
            state.config.chat_echo_cancellation_disabled,
            session_id,
        )
    };

    // What the prompt already carries is what is injected, not what was
    // fetched: a line the window left out stays recallable.
    let window = crate::history_window::injected_since(&injected_history, &user_rows);
    let (rendered, query_embedding) = recall_for_reply(
        state,
        user_id,
        instance_id,
        &query_text,
        memory_scope,
        &input.affinity,
        window,
    )
    .await;
    let Rendered {
        mut profile_groups,
        relationship: relationship_facts,
        profile_found,
        relationship_found,
    } = rendered;

    let tier = match &input.event {
        Event::UserMessage { tier, .. } => tier.as_deref(),
        _ => None,
    };
    // The model the turn drew, when it drew one (spec 2026-12-20-no-earlier-
    // scene-on-a-together-start-reply-model-vision-and-inline-softening-
    // design.md §6.2).
    let resolved = facts
        .reply_model
        .clone()
        .unwrap_or_else(|| state.model_config.resolve(CHAT_TASK, tier));

    let requested_traits: &[PromptTrait] = match &input.event {
        Event::UserMessage { prompt_traits, .. } => prompt_traits.as_slice(),
        _ => &[],
    };
    let (kept_traits, dropped_tags) =
        filter_traits(requested_traits, resolved.allow_traits.as_deref());
    if !dropped_tags.is_empty() {
        tracing::info!(
            tier = tier.unwrap_or("<none>"),
            kept = kept_traits.len(),
            dropped_tags = ?dropped_tags,
            "prompt_traits: dropped tags not allowed for tier"
        );
    }

    // Most recent affinity reason for [emotional_context] (single row, not a
    // trajectory). A `focused` prompt has no such block, so it reads none.
    let emotional_context = if focused {
        Vec::new()
    } else {
        AffinityRepo { pool: &state.pool }
            .recent_emotional_reasons(relationship, user_message_id, 1)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(
                    error = %e,
                    session_id = %relationship,
                    "recent_emotional_reasons fetch failed; [emotional_context] omitted"
                );
                Vec::new()
            })
    };

    let world = fetch_world_context(
        state,
        user_id,
        instance_id,
        query_embedding.as_deref(),
        group.is_some(),
    )
    .await;
    let stories =
        fetch_stories_context(state, user_id, instance_id, query_embedding.as_deref()).await;

    // Spec 2026-10-28 memory-2-dreaming-plus §6: the relationship's arc,
    // latest episodes and journal moments join the already gated and pruned
    // raw rows in [relationship_memories]. 1:1 prompts only. A group seat, a turn
    // with the layer off, or a relationship with none of the three yet gets
    // `None` and renders the block as before.
    let (relationship_ctx, situation, limits, views, fame) = tokio::join!(
        async {
            match group {
                Some(_) => None,
                None => {
                    crate::relationship_context::load_relationship_context(
                        state,
                        instance_id,
                        query_embedding.as_deref(),
                        y_on,
                    )
                    .await
                }
            }
        },
        // What the user told this persona about their situation, read whole. A
        // group seat reads none: it is not voiced in front of the others.
        read_situation(&state.pool, user_id, instance_id, y_on && group.is_none()),
        read_limits(&state.pool, user_id),
        // A group seat gates and rolls by its own affinity.
        chat_view_lines(
            state,
            user_id,
            mem_mode,
            gate,
            Reader {
                instance_id,
                group_session: group.map(|g| g.group_session_id),
            },
            &input.affinity,
        ),
        phase_fame(
            &state.pool,
            user_id,
            group.is_none() && phase::names_fame(&input.persona.genome.phases),
        ),
    );
    // What her card's phases add to a 1:1 message, matched once against
    // where the relationship stands (spec 2026-12-30-phases-and-card-2-0-
    // design.md §5). A group seat reads none.
    let phased = match group {
        Some(_) => Matched::default(),
        None => phase::matched(
            &input.persona.genome.phases,
            &Standing::read(&input.affinity, affinity_scope, fame),
        ),
    };
    let persona = crate::prompt::in_phase(&input.persona, &phased.backstory);
    let prompt_traits = crate::prompt::with_guidance(&kept_traits, &phased.guidance);
    // The first group of [user_profile] is the user's views.
    if !views.lines.is_empty() {
        profile_groups.insert(0, (VIEWS_HEADER.into(), views.lines));
    }
    // Rows were found and none fits this line, or view lines were chosen and
    // none won its roll: an empty group keeps `build_prompt` from saying she
    // has just met him.
    if profile_groups.is_empty() && (profile_found || views.chosen) {
        profile_groups.push((String::new(), vec![]));
    }

    // #113: dedup recalled memories (mainly the cross-layer 用户：{u} / {u}
    // overlap) before they enter the prompt. Pure; no new DB calls.
    let (profile_groups, relationship_facts) =
        crate::memory_hygiene::prune_recalled(profile_groups, relationship_facts);
    let relationship_memories = crate::relationship_context::render_relationship_memories(
        &situation,
        relationship_ctx.as_ref(),
        &relationship_facts,
        now.user_timezone.unwrap_or(chrono_tz::UTC),
        crate::relationship_context::RELATIONSHIP_MEMORIES_BUDGET_CHARS,
    )
    // Likewise for the relationship: empty text leaves the block out.
    .or_else(|| (relationship_found && relationship_facts.is_empty()).then(String::new));
    // Spec §5.4: the recurring journal rows that fall on the user's local
    // day, under `[now]` whether or not `[relationship_memories]` has new content.
    // Needs the request timezone, like the holiday line.
    let today = now
        .user_timezone
        .map(|tz| now.now.with_timezone(&tz).date_naive());
    let anniversaries = relationship_ctx
        .as_ref()
        .map(|c| crate::anniversary::anniversary_lines(&c.recurring, today))
        .unwrap_or_default();

    // Her outfit line: this turn's clothing (the engine's, the plan's), else,
    // with `carry_outfit`, the steward's or an asked outfit from an earlier
    // picture, when this turn has none and asks for none (spec
    // 2026-12-04-turn-facts-and-scene-state-design.md §4.5, §6.4,
    // 2026-11-28-wardrobe-steward-design.md §6, 2026-12-01-ask-wear-design.md
    // §9). The carried outfit never joins the plan.
    let carried = carry_outfit
        .then(|| facts.carried_outfit(state.model_config.wardrobe_enabled()))
        .flatten()
        .map(str::to_string);
    let outfit = facts.reply_outfit(plan, carried);
    let event_lines = facts.event_lines();

    let mut system_prompt = if focused {
        let build = if tone == eros_engine_core::tone::Tone::Mean {
            crate::prompt::build_mean_prompt
        } else {
            crate::prompt::build_focused_prompt
        };
        build(
            &persona,
            &profile_groups,
            &relationship_facts,
            Some(&input.affinity),
            &plan.context_hints,
            plan.reply_mode,
            outfit.as_deref(),
            &prompt_traits,
            affinity_scope,
            world.as_ref(),
            stories.as_ref(),
            quote,
            now,
            facts.body_state.as_deref(),
            facts.needs.as_deref(),
            Some(&event_lines),
            relationship_memories.as_deref(),
            &anniversaries,
            facts.own,
        )
    } else {
        build_prompt(
            &persona,
            &profile_groups,
            &relationship_facts,
            Some(&input.affinity),
            &plan.context_hints,
            plan.reply_mode,
            outfit.as_deref(),
            &prompt_traits,
            affinity_scope,
            &emotional_context,
            world.as_ref(),
            stories.as_ref(),
            quote,
            plan.nudges,
            now,
            facts.body_state.as_deref(),
            facts.needs.as_deref(),
            Some(&event_lines),
            relationship_memories.as_deref(),
            &anniversaries,
            facts.own,
        )
    };

    // Directly under `[output]`, ahead of everything appended below.
    if group.is_none() {
        crate::prompt::apply_output_lines(
            &mut system_prompt,
            &state.model_config.chat_styles(tone),
            phased.length,
        );
    }
    push_limits(&mut system_prompt, &limits);

    if render_reactions {
        // Reactions set since the user's previous message, theirs and hers
        // (spec 2026-12-05-chat-reaction-design.md §9). Non-fatal: a failed
        // read omits the block.
        let reacted = chat_repo
            .reactions_since_previous_user_row(session_id, user_message_id)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, session_id = %session_id, "reactions read failed; [reactions] omitted");
                Vec::new()
            });
        let strip = !state.config.chat_noise_cancellation_disabled;
        // Her own line is quoted as history shows it; the user's as read.
        let sources: Vec<String> = reacted
            .iter()
            .map(|r| match r.role.as_str() {
                "user" => r.content.clone(),
                _ => reaction_quote_source(&r.content, strip),
            })
            .collect();
        let lines: Vec<crate::prompt::ReactionLine<'_>> = reacted
            .iter()
            .zip(&sources)
            .map(|(r, src)| {
                let by_her = r.role == "user";
                crate::prompt::ReactionLine {
                    content: src,
                    is_image: if by_her { r.has_image_url } else { r.is_image },
                    is_action: r.is_action,
                    emoji: &r.reaction,
                    by_her,
                    by_other: None,
                    line_of: None,
                }
            })
            .collect();
        system_prompt.push_str(&crate::prompt::reactions_context(&lines));
    } else if let Some(g) = group {
        // A group speaker reads the reactions her view carries: the members'
        // on the user's rows and the user's on the members' lines.
        system_prompt.push_str(&g.reactions);
    }

    if let (
        Event::UserMessage {
            action: Some(a),
            fkk,
            ..
        },
        Some(response),
    ) = (&input.event, plan.action_response)
    {
        system_prompt.push_str(&crate::prompt::user_action_context(
            a,
            a.fkk_undress(*fkk, compatible),
            response,
            input.persona.genome.tip_personality.as_deref(),
            facts.rough,
        ));
    }

    if let Some(g) = group {
        system_prompt.push_str(&g.block);
    }

    let injected_tags: Vec<String> = kept_traits.iter().map(|t| t.tag.clone()).collect();
    Ok((
        assemble_chat_request(
            resolved,
            system_prompt,
            injected_history,
            audit_from_event(&input.event),
        ),
        injected_tags,
    ))
}

/// The situation lines of a turn, read with `on`. A failed read is no line.
async fn read_situation(pool: &PgPool, user_id: Uuid, instance_id: Uuid, on: bool) -> Vec<String> {
    if !on {
        return Vec::new();
    }
    crate::relationship_context::situation_lines(pool, user_id, instance_id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, instance_id = %instance_id, "situation load failed; situation omitted");
            Vec::new()
        })
}

/// The user's fame as a card's phases read it (spec
/// 2026-12-30-phases-and-card-2-0-design.md §5.1). Read only when `named`: a
/// phase of the card names it, on a 1:1 message. A failed read counts as 0.
async fn phase_fame(pool: &PgPool, user_id: Uuid, named: bool) -> f64 {
    if !named {
        return 0.0;
    }
    UserMetadataRepo { pool }
        .fame(user_id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "fame read failed; phases read it as 0");
            0.0
        })
}

/// The limit lines of a turn, read in every `memory_scope` (spec
/// 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
/// §5.2). A failed read is no line.
pub(crate) async fn read_limits(pool: &PgPool, user_id: Uuid) -> Vec<String> {
    crate::relationship_context::limit_lines(pool, user_id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, user_id = %user_id, "limits load failed; [limits] omitted");
            Vec::new()
        })
}

/// Append `[limits]` to a finished system prompt, when there is a line.
fn push_limits(system_prompt: &mut String, lines: &[String]) {
    if let Some(block) = crate::prompt::limits_block(lines) {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(&block);
    }
}

/// The `emotional` request without its user line (spec
/// 2026-11-12-chat-tone-emotional-design.md §4): the least-hint system prompt
/// alone. It reads no profile, recalls no memory and makes no embedding call;
/// what it shows of the relationship is its latest episodes, and of shared
/// memory the `[limits]` block. The caller adds
/// the one user message: the driving line of a chat turn, or an event's cue
/// (spec 2026-11-12-emotional-event-messages-design.md §4).
///
/// `Tone::Erotic` and `Tone::Drowsy` build that tone's system prompt instead
/// (spec 2026-11-27-erotic-tone-design.md §7,
/// 2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md
/// §7.2): the same, plus the `[relationship]` block and the chemistry tier's
/// line, read from `input.affinity` and the event's affinity scope. Any other
/// `tone` is the `emotional` prompt.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_emotional_system_request(
    state: &AppState,
    input: &DecisionInput,
    plan: &ActionPlan,
    user_id: Uuid,
    instance_id: Uuid,
    now: &crate::prompt::NowContext,
    facts: &TurnFacts,
    tone: eros_engine_core::tone::Tone,
) -> Result<(ChatRequest, Vec<String>), AppError> {
    let (quote, tier, requested_traits, memory_scope, affinity_scope) = match &input.event {
        Event::UserMessage {
            quote,
            tier,
            prompt_traits,
            memory_scope,
            affinity_scope,
            ..
        } => (
            quote.as_ref(),
            tier.as_deref(),
            prompt_traits.as_slice(),
            *memory_scope,
            *affinity_scope,
        ),
        _ => (
            None,
            None,
            &[][..],
            MemoryScope::default(),
            Default::default(),
        ),
    };

    // The model the turn drew, when it drew one (spec 2026-12-20-no-earlier-
    // scene-on-a-together-start-reply-model-vision-and-inline-softening-
    // design.md §6.2).
    let resolved = facts
        .reply_model
        .clone()
        .unwrap_or_else(|| state.model_config.resolve(CHAT_TASK, tier));
    let (kept_traits, dropped_tags) =
        filter_traits(requested_traits, resolved.allow_traits.as_deref());
    if !dropped_tags.is_empty() {
        tracing::info!(
            tier = tier.unwrap_or("<none>"),
            kept = kept_traits.len(),
            dropped_tags = ?dropped_tags,
            "prompt_traits: dropped tags not allowed for tier"
        );
    }

    let (_, _, y_on) = memory_scope.resolve();
    let (episodes, limits, fame) = tokio::join!(
        crate::relationship_context::load_recent_episodes(state, instance_id, y_on),
        read_limits(&state.pool, user_id),
        phase_fame(
            &state.pool,
            user_id,
            phase::names_fame(&input.persona.genome.phases),
        ),
    );
    // What her card's phases add, as on the default path.
    let phased = phase::matched(
        &input.persona.genome.phases,
        &Standing::read(&input.affinity, affinity_scope, fame),
    );
    let persona = crate::prompt::in_phase(&input.persona, &phased.backstory);
    let prompt_traits = crate::prompt::with_guidance(&kept_traits, &phased.guidance);
    let relationship_memories = crate::relationship_context::render_relationship_memories(
        &[],
        episodes.as_ref(),
        &[],
        now.user_timezone.unwrap_or(chrono_tz::UTC),
        crate::relationship_context::RELATIONSHIP_MEMORIES_BUDGET_CHARS,
    );

    // Digest only: fragment and episode recall ride on a query embedding,
    // and this turn has none.
    let world = fetch_world_context(state, user_id, instance_id, None, false).await;
    let stories = fetch_stories_context(state, user_id, instance_id, None).await;

    // Her outfit line, as on the default path, the carried outfit always
    // taken when this turn has none (spec 2026-12-04-turn-facts-and-scene-
    // state-design.md §4.5, §6.4, 2026-11-28-wardrobe-steward-design.md §6).
    let carried = facts
        .carried_outfit(state.model_config.wardrobe_enabled())
        .map(str::to_string);
    let outfit = facts.reply_outfit(plan, carried);
    let event_lines = facts.event_lines();

    let mut system_prompt = if matches!(
        tone,
        eros_engine_core::tone::Tone::Erotic | eros_engine_core::tone::Tone::Drowsy
    ) {
        let build = if tone == eros_engine_core::tone::Tone::Drowsy {
            crate::prompt::build_drowsy_prompt
        } else {
            crate::prompt::build_erotic_prompt
        };
        build(
            &persona,
            plan.reply_mode,
            outfit.as_deref(),
            &prompt_traits,
            world.as_ref(),
            stories.as_ref(),
            quote,
            now,
            facts.body_state.as_deref(),
            facts.needs.as_deref(),
            Some(&event_lines),
            relationship_memories.as_deref(),
            &input.affinity,
            affinity_scope,
            facts.own.woken,
        )
    } else {
        crate::prompt::build_emotional_prompt(
            &persona,
            plan.reply_mode,
            outfit.as_deref(),
            &prompt_traits,
            world.as_ref(),
            stories.as_ref(),
            quote,
            now,
            facts.body_state.as_deref(),
            facts.needs.as_deref(),
            Some(&event_lines),
            relationship_memories.as_deref(),
            facts.own.woken,
        )
    };
    // Directly under `[output]`, ahead of everything appended below.
    crate::prompt::apply_output_lines(
        &mut system_prompt,
        &state.model_config.chat_styles(tone),
        phased.length,
    );
    push_limits(&mut system_prompt, &limits);

    let injected_tags: Vec<String> = kept_traits.iter().map(|t| t.tag.clone()).collect();
    Ok((
        assemble_chat_request(
            resolved,
            system_prompt,
            Vec::new(),
            audit_from_event(&input.event),
        ),
        injected_tags,
    ))
}

/// The reply request of an `emotional` turn (spec
/// 2026-11-12-chat-tone-emotional-design.md §4): the system-only request of
/// [`build_emotional_system_request`] and the driving user message, with no
/// earlier row of the session. `tone` is passed on to it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_emotional_reply_request(
    state: &AppState,
    input: &DecisionInput,
    plan: &ActionPlan,
    session_id: Uuid,
    user_id: Uuid,
    instance_id: Uuid,
    user_message_id: Uuid,
    now: &crate::prompt::NowContext,
    facts: &TurnFacts,
    tone: eros_engine_core::tone::Tone,
) -> Result<(ChatRequest, Vec<String>), AppError> {
    let (mut req, injected_tags) =
        build_emotional_system_request(state, input, plan, user_id, instance_id, now, facts, tone)
            .await?;
    let (content, action, fkk, affinity_scope) = match &input.event {
        Event::UserMessage {
            content,
            action,
            fkk,
            affinity_scope,
            ..
        } => (content.as_str(), action.as_ref(), *fkk, *affinity_scope),
        _ => ("", None, false, AffinityScope::default()),
    };
    // The turn's pair compatibility words the user's `fkk`, this turn's and
    // the driving row's (spec 2026-12-05-fkk-and-thrill-moves-design.md §6),
    // as what the user starts reads the pair (spec 2026-12-05-sauna-ladder-
    // and-ask-wear-fkk-design.md §5).
    let compatible =
        eros_engine_core::scope::pair_read(affinity_scope, input.affinity.chemistry_score())
            .compatible;
    let undress = action.and_then(|a| a.fkk_undress(fkk, compatible));
    // An action turn tells her what the user did and what she decided, as
    // the default request does (spec
    // 2026-11-12-emotional-action-replies-design.md §4).
    if let (Some(a), Some(response)) = (action, plan.action_response) {
        req.messages[0]
            .content
            .push_str(&crate::prompt::user_action_context(
                a,
                undress,
                response,
                input.persona.genome.tip_personality.as_deref(),
                facts.rough,
            ));
    }
    // The driving row in its model-facing form (image preamble and action
    // marker included). A driving row that is not in this session falls back
    // to the event's text behind the same marker, so the request never goes
    // out without the user's line.
    let rows = ChatRepo { pool: &state.pool }
        .history_up_to(session_id, user_message_id, 1)
        .await?;
    let mut injected: Vec<crate::repetition::Injected> =
        model_facing_history(rows, false, compatible)
            .into_iter()
            .filter(|m| m.id == user_message_id && m.role == "user")
            .collect();
    if injected.is_empty() {
        injected.push(crate::repetition::Injected {
            id: user_message_id,
            role: "user".to_string(),
            text: crate::prompt::user_text_with_action(action, undress, content),
        });
    }

    req.messages
        .extend(injected.into_iter().map(|m| ChatMessage {
            role: m.role,
            content: m.text,
        }));
    Ok((req, injected_tags))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eros_engine_core::memory_domain::Domain;

    /// Recall without floors: the categorised rows by category.
    fn quota_plan(tier: RecallTier) -> RecallPlan {
        RecallPlan {
            tier,
            floors: None,
            withheld_domains: vec![],
            only: None,
        }
    }

    /// Raw-line rules of a turn with no history and an unrelated query.
    fn no_lines() -> RawLines {
        RawLines::new("unrelated query", Default::default())
    }

    impl Recalled {
        /// `render` for a test about the gate and the caps.
        fn rendered(self, gate: RecallGate) -> (Vec<(String, Vec<String>)>, Vec<String>) {
            let out = self.render(gate, no_lines());
            (out.profile_groups, out.relationship)
        }
    }

    /// Every line at its top tier: the gate passes everything recall fetched.
    const OPEN_GATE: RecallGate = RecallGate {
        bond_tier: 5,
        chem_tier: 5,
    };

    // ─── Integration tests: recall_memory_with_embedding ──────────────────
    //
    // These exercise the pure-DB half of the recall pipeline against a
    // live Postgres (via `#[sqlx::test]`). The Voyage-dependent outer
    // wrapper `recall_memory` is intentionally not tested here — it would
    // either need a live Voyage key or a trait-mock indirection that
    // doesn't justify its weight for a single thin function.

    use crate::pipeline::view_extraction::tests::views_toml;
    use crate::routes::companion::testutil::seed_persona_instance;
    use crate::view_context::tests::{seed_view, support, views_state};
    use eros_engine_core::views::Level;
    use eros_engine_store::memory::{MemoryLayer, MemoryRepo};
    use sqlx::PgPool;

    /// Deterministic 512-dim "unit" vector with a single hot index. Two
    /// different seeds produce orthogonal vectors → cosine distance = 1.0;
    /// same seed → distance = 0.0. Lets us prove nearest-neighbour ordering
    /// without floating-point fuzz.
    fn unit_embedding(seed: usize) -> Vec<f32> {
        let mut v = vec![0.0_f32; 512];
        v[seed % 512] = 1.0;
        v
    }

    async fn make_session(pool: &PgPool, user_id: Uuid, instance_id: Option<Uuid>) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) \
             VALUES ($1, $2) RETURNING id",
        )
        .bind(user_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_memory_with_embedding_empty_db_returns_empty(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = Uuid::new_v4();
        let (profile, relationship) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(7),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert!(profile.is_empty());
        assert!(relationship.is_empty());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_memory_with_embedding_isolates_layers(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };

        // Same content text + same seed embedding written to BOTH layers
        // — differentiated by instance_id and category: the shared row is an
        // extracted one, the private row a raw line.
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "profile fact",
            &unit_embedding(11),
            Some("fact"),
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "relationship fact",
            &unit_embedding(11),
            None,
            None,
        )
        .await
        .unwrap();

        let (profile_groups, relationship) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(11),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert_eq!(
            profile_groups,
            vec![("客观事实".to_string(), vec!["profile fact".to_string()])]
        );
        assert_eq!(relationship, vec!["relationship fact".to_string()]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_memory_with_embedding_groups_categorised_rows(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };

        // Mix categorised + raw to confirm the shared raw row is not read.
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "lives in shanghai",
            &unit_embedding(7),
            Some("fact"),
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "loves coffee",
            &unit_embedding(8),
            Some("preference"),
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "raw turn dump — should be filtered out",
            &unit_embedding(9),
            None,
            None,
        )
        .await
        .unwrap();

        let (profile_groups, _relationship) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(7),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);

        // Categorised rows surfaced; the raw row did not.
        let labels: Vec<&str> = profile_groups.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["客观事实", "偏好"]);
        let all_contents: Vec<&String> = profile_groups
            .iter()
            .flat_map(|(_, items)| items.iter())
            .collect();
        assert!(all_contents
            .iter()
            .any(|s| s.as_str() == "lives in shanghai"));
        assert!(all_contents.iter().any(|s| s.as_str() == "loves coffee"));
        assert!(!all_contents.iter().any(|s| s.contains("raw turn dump")));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_memory_with_embedding_respects_top_k(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };

        // Insert 6 profile rows of one category (K=2) and 5 relationship rows (K=3) with
        // distinct embeddings so cosine ordering is well-defined.
        for i in 0..6 {
            repo.upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                &format!("profile-{i}"),
                &unit_embedding(100 + i),
                Some("fact"),
                None,
            )
            .await
            .unwrap();
        }
        for i in 0..5 {
            repo.upsert(
                MemoryLayer::Relationship,
                session_id,
                user_id,
                Some(instance_id),
                &format!("relationship-{i}"),
                &unit_embedding(200 + i),
                None,
                None,
            )
            .await
            .unwrap();
        }

        let (profile_groups, relationship) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(100),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);

        assert_eq!(profile_groups.len(), 1);
        assert_eq!(profile_groups[0].0, "客观事实");
        assert_eq!(profile_groups[0].1.len(), K_PER_CATEGORY as usize);
        assert_eq!(relationship.len(), RELATIONSHIP_RECALL_K as usize);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_memory_with_embedding_picks_nearest_per_layer(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };

        // Profile-layer target at seed 42, with two decoys.
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "profile target",
            &unit_embedding(42),
            Some("fact"),
            None,
        )
        .await
        .unwrap();
        for i in 0..2 {
            repo.upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                &format!("profile decoy-{i}"),
                &unit_embedding(300 + i),
                Some("fact"),
                None,
            )
            .await
            .unwrap();
        }

        // Relationship-layer target at seed 99, with one decoy.
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "relationship target",
            &unit_embedding(99),
            None,
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "relationship decoy",
            &unit_embedding(400),
            None,
            None,
        )
        .await
        .unwrap();

        // Query embedding hits the profile target seed exactly: the group's
        // first item is the cosine-nearest one.
        let (profile_groups, _relationship) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(42),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert_eq!(profile_groups.len(), 1);
        assert_eq!(profile_groups[0].0, "客观事实");
        assert_eq!(
            profile_groups[0].1.first().map(String::as_str),
            Some("profile target"),
        );

        // Query at the relationship target seed.
        let (_profile2, relationship2) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(99),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert_eq!(
            relationship2.first().map(String::as_str),
            Some("relationship target"),
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_gating_skips_layers_per_flags(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };
        repo.upsert(
            MemoryLayer::Profile,
            session_id,
            user_id,
            None,
            "profile fact",
            &unit_embedding(11),
            Some("fact"),
            None,
        )
        .await
        .unwrap();
        repo.upsert(
            MemoryLayer::Relationship,
            session_id,
            user_id,
            Some(instance_id),
            "relationship fact",
            &unit_embedding(11),
            None,
            None,
        )
        .await
        .unwrap();

        // relationship_only: x off, y on → profile groups empty, relationship present
        let (prof, rel) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(11),
            false,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert!(prof.is_empty(), "profile groups must be empty when X off");
        assert_eq!(rel, vec!["relationship fact".to_string()]);

        // both off → nothing
        let (prof2, rel2) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(11),
            false,
            false,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert!(prof2.is_empty() && rel2.is_empty());

        // both on → both layers (sanity that the hot path still works)
        let (prof3, rel3) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(11),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(OPEN_GATE);
        assert!(
            !prof3.is_empty(),
            "profile groups should be present when X on"
        );
        assert!(!rel3.is_empty(), "relationship should be present when Y on");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_memory_with_embedding_voice_tier_respects_k(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let repo = MemoryRepo { pool: &pool };

        // Two categorised profile rows in each of two categories — more than
        // the voice tier's grouped_k=1, so the cap must actually bite.
        for (i, content) in ["lives in shanghai", "works remote"].iter().enumerate() {
            repo.upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                content,
                &unit_embedding(500 + i),
                Some("fact"),
                None,
            )
            .await
            .unwrap();
        }
        for (i, content) in ["loves coffee", "loves tea"].iter().enumerate() {
            repo.upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                content,
                &unit_embedding(510 + i),
                Some("preference"),
                None,
            )
            .await
            .unwrap();
        }

        // Three relationship rows — more than the voice tier's
        // relationship_k=2, so the cap must actually bite.
        for i in 0..3 {
            repo.upsert(
                MemoryLayer::Relationship,
                session_id,
                user_id,
                Some(instance_id),
                &format!("relationship-{i}"),
                &unit_embedding(600 + i),
                None,
                None,
            )
            .await
            .unwrap();
        }

        let voice_tier = crate::pipeline::voice::VOICE_RECALL_TIER;

        let (profile_groups, relationship) = recall_memory_with_embedding(
            &pool,
            user_id,
            instance_id,
            &unit_embedding(500),
            true,
            true,
            &quota_plan(voice_tier),
        )
        .await
        .rendered(OPEN_GATE);

        // grouped_k=1 ⇒ each of the two categories is capped to a single
        // bullet even though 2 rows exist per category.
        assert_eq!(profile_groups.len(), 2, "both categories present");
        for (label, items) in &profile_groups {
            assert_eq!(
                items.len(),
                1,
                "grouped_k=1 must cap category {label:?} to 1 row"
            );
        }

        // relationship_k=2 ⇒ capped below the 3 rows seeded.
        assert_eq!(relationship.len(), 2);
    }

    // ─── recall gate: memory layers (spec 2026-10-27 §2.5–2.7) ─────────

    fn gate(bond_tier: u8, chem_tier: u8) -> RecallGate {
        RecallGate {
            bond_tier,
            chem_tier,
        }
    }

    async fn seed_profile_row(
        pool: &PgPool,
        session_id: Uuid,
        user_id: Uuid,
        content: &str,
        seed: usize,
        category: Option<&str>,
        metadata: Option<serde_json::Value>,
    ) {
        MemoryRepo { pool }
            .upsert(
                MemoryLayer::Profile,
                session_id,
                user_id,
                None,
                content,
                &unit_embedding(seed),
                category,
                metadata.as_ref(),
            )
            .await
            .unwrap();
    }

    /// Text-tier recall with both layers on, rendered through `g`.
    async fn recall_through(
        pool: &PgPool,
        user_id: Uuid,
        instance_id: Uuid,
        g: RecallGate,
    ) -> (Vec<(String, Vec<String>)>, Vec<String>) {
        recall_memory_with_embedding(
            pool,
            user_id,
            instance_id,
            &unit_embedding(7),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(g)
    }

    fn profile_items(groups: &[(String, Vec<String>)]) -> Vec<&str> {
        groups
            .iter()
            .flat_map(|(_, items)| items.iter().map(String::as_str))
            .collect()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn render_routes_profile_rows_by_domain(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let dom = |d: &str| Some(serde_json::json!({ "domain": d }));
        seed_profile_row(
            &pool,
            session_id,
            user_id,
            "S",
            7,
            Some("preference"),
            dom("sexuality"),
        )
        .await;
        seed_profile_row(
            &pool,
            session_id,
            user_id,
            "R",
            8,
            Some("preference"),
            dom("romance"),
        )
        .await;
        seed_profile_row(
            &pool,
            session_id,
            user_id,
            "C",
            9,
            Some("fact"),
            dom("career"),
        )
        .await;

        let (groups, _) = recall_through(&pool, user_id, instance_id, gate(1, 3)).await;
        let items = profile_items(&groups);
        assert!(items.contains(&"R") && items.contains(&"C"), "{items:?}");
        assert!(!items.contains(&"S"), "{items:?}");

        let (groups, _) = recall_through(&pool, user_id, instance_id, gate(1, 4)).await;
        let items = profile_items(&groups);
        for c in ["S", "R", "C"] {
            assert!(items.contains(&c), "{c} in {items:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn render_profile_k_ramps_by_higher_tier(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        for (i, c) in ["f1", "f2", "f3"].into_iter().enumerate() {
            seed_profile_row(&pool, session_id, user_id, c, 7 + i, Some("fact"), None).await;
        }
        let count = |groups: Vec<(String, Vec<String>)>| profile_items(&groups).len();
        assert_eq!(
            count(
                recall_through(&pool, user_id, instance_id, gate(1, 1))
                    .await
                    .0
            ),
            0
        );
        assert_eq!(
            count(
                recall_through(&pool, user_id, instance_id, gate(2, 1))
                    .await
                    .0
            ),
            1
        );
        assert_eq!(
            count(
                recall_through(&pool, user_id, instance_id, gate(3, 1))
                    .await
                    .0
            ),
            2
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn withheld_only_rows_leave_no_group(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let sexuality = Some(serde_json::json!({ "domain": "sexuality" }));
        seed_profile_row(
            &pool,
            session_id,
            user_id,
            "S",
            7,
            Some("preference"),
            sexuality,
        )
        .await;
        seed_profile_row(&pool, session_id, user_id, "raw", 8, None, None).await;

        let (groups, _) = recall_through(&pool, user_id, instance_id, gate(5, 3)).await;
        assert!(groups.is_empty(), "{groups:?}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn non_string_domain_is_unrouted(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let rows = [
            ("n", "fact", serde_json::json!({ "domain": 42 })),
            ("a", "event", serde_json::json!({ "domain": ["sexuality"] })),
            ("z", "emotion", serde_json::json!({ "domain": null })),
        ];
        for (i, (content, category, meta)) in rows.into_iter().enumerate() {
            seed_profile_row(
                &pool,
                session_id,
                user_id,
                content,
                7 + i,
                Some(category),
                Some(meta),
            )
            .await;
        }
        let (groups, _) = recall_through(&pool, user_id, instance_id, gate(3, 1)).await;
        let items = profile_items(&groups);
        for c in ["n", "a", "z"] {
            assert!(items.contains(&c), "{c} in {items:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn render_caps_relationship_recall_by_higher_tier(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        for i in 0..4 {
            MemoryRepo { pool: &pool }
                .upsert(
                    MemoryLayer::Relationship,
                    session_id,
                    user_id,
                    Some(instance_id),
                    &format!("relationship line {i}"),
                    &unit_embedding(7 + i),
                    None,
                    None,
                )
                .await
                .unwrap();
        }
        for (g, want) in [(gate(1, 1), 1), (gate(2, 1), 2), (gate(5, 5), 3)] {
            let (_, rel) = recall_through(&pool, user_id, instance_id, g).await;
            assert_eq!(rel.len(), want, "{g:?}");
        }
    }

    // ─── recall floors and the single ranking (spec 2026-12-22-memory-
    // recall-cleanup-design.md §3–§5) ───

    /// A vector whose cosine similarity to `unit_embedding(7)` is `sim`.
    fn at_similarity(sim: f32) -> Vec<f32> {
        let mut v = vec![0.0_f32; 512];
        v[7] = sim;
        v[8] = (1.0 - sim * sim).sqrt();
        v
    }

    const FLOORS: RecallFloors = RecallFloors {
        profile: 0.5,
        relationship: 0.7,
    };

    /// `(layer, content, similarity, category, domain)` of a seeded row.
    type Seed<'a> = (MemoryLayer, &'a str, f32, Option<&'a str>, Option<&'a str>);

    /// Seed `rows` and recall them with `floors`, the gate known to the search as on text.
    async fn recall_seeded(
        pool: &PgPool,
        rows: &[Seed<'_>],
        tier: RecallTier,
        floors: Option<RecallFloors>,
        g: RecallGate,
    ) -> Rendered {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id = make_session(pool, user_id, Some(instance_id)).await;
        for (layer, content, sim, category, domain) in rows {
            let metadata = domain.map(|d| serde_json::json!({ "domain": d }));
            MemoryRepo { pool }
                .upsert(
                    *layer,
                    session_id,
                    user_id,
                    Some(instance_id),
                    content,
                    &at_similarity(*sim),
                    *category,
                    metadata.as_ref(),
                )
                .await
                .unwrap();
        }
        let plan = RecallPlan {
            tier,
            floors,
            withheld_domains: g.withheld_memory_domains(),
            only: None,
        };
        let emb = unit_embedding(7);
        recall_memory_with_embedding(pool, user_id, instance_id, &emb, true, true, &plan)
            .await
            .render(g, no_lines())
    }

    fn group(label: &str, items: &[&str]) -> (String, Vec<String>) {
        (label.into(), items.iter().map(|s| s.to_string()).collect())
    }

    use MemoryLayer::{Profile, Relationship};

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn one_ranking_fills_no_quota_and_keeps_the_label_order(pool: PgPool) {
        let rows = [
            (Profile, "p1", 0.99, Some("preference"), None),
            (Profile, "p2", 0.98, Some("preference"), None),
            (Profile, "e1", 0.97, Some("event"), None),
            (Profile, "p3", 0.96, Some("preference"), None),
            (Profile, "f1", 0.95, Some("fact"), None),
            (Profile, "p4", 0.94, Some("preference"), None),
            (Profile, "f2", 0.93, Some("fact"), None),
        ];
        let out = |tier, floors, g| recall_seeded(&pool, &rows, tier, floors, g);
        assert_eq!(
            out(TEXT_RECALL_TIER, Some(FLOORS), gate(3, 1))
                .await
                .profile_groups,
            vec![
                group("最近发生", &["e1"]),
                group("客观事实", &["f1"]),
                group("偏好", &["p1", "p2", "p3", "p4"]),
            ],
            "the nearest six, nearest first inside a group"
        );
        assert_eq!(
            out(TEXT_RECALL_TIER, Some(FLOORS), gate(2, 1))
                .await
                .profile_groups,
            vec![group("最近发生", &["e1"]), group("偏好", &["p1", "p2"])],
            "half at tier 2"
        );
        assert!(out(TEXT_RECALL_TIER, Some(FLOORS), gate(1, 1))
            .await
            .profile_groups
            .is_empty());
        assert_eq!(
            out(
                crate::pipeline::voice::VOICE_RECALL_TIER,
                Some(FLOORS),
                OPEN_GATE
            )
            .await
            .profile_groups,
            vec![group("最近发生", &["e1"]), group("偏好", &["p1", "p2"])],
            "three on voice"
        );
        assert_eq!(
            out(TEXT_RECALL_TIER, None, OPEN_GATE).await.profile_groups,
            vec![
                group("最近发生", &["e1"]),
                group("客观事实", &["f1", "f2"]),
                group("偏好", &["p1", "p2"]),
            ],
            "without floors, two per category"
        );
    }

    /// Withheld rows take neither one of the kept places nor one of the
    /// candidates, and a user who has nothing else is shown no shared raw line.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_withheld_row_takes_no_place_in_the_ranking(pool: PgPool) {
        let mut rows: Vec<Seed> = (0..RECALL_CANDIDATES)
            .map(|_| {
                (
                    Profile,
                    "withheld",
                    0.99,
                    Some("preference"),
                    Some("\tSexuality "),
                )
            })
            .collect();
        rows.push((Profile, "career", 0.8, Some("fact"), Some("career")));
        let out = recall_seeded(&pool, &rows, TEXT_RECALL_TIER, Some(FLOORS), gate(5, 3)).await;
        assert_eq!(out.profile_groups, vec![group("客观事实", &["career"])]);

        rows.pop();
        rows.push((Profile, "a raw line", 0.9, None, None));
        let out = recall_seeded(&pool, &rows, TEXT_RECALL_TIER, Some(FLOORS), gate(5, 3)).await;
        assert!(out.profile_groups.is_empty(), "{out:?}");
        assert!(out.profile_found);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn each_pairing_reads_its_own_floor(pool: PgPool) {
        let relationship = [
            (Relationship, "relationship above", 0.72, None, None),
            (Relationship, "relationship below", 0.68, None, None),
        ];
        let mut rows = relationship.to_vec();
        rows.extend([
            (Profile, "above", 0.52, Some("fact"), None),
            (Profile, "below", 0.48, Some("fact"), None),
        ]);
        let recall = |rows: Vec<_>, floors| {
            let pool = &pool;
            async move { recall_seeded(pool, &rows, TEXT_RECALL_TIER, floors, OPEN_GATE).await }
        };
        let out = recall(rows, Some(FLOORS)).await;
        assert_eq!(out.profile_groups, vec![group("客观事实", &["above"])]);
        assert_eq!(out.relationship, ["relationship above"]);

        // Categorised rows that all fall below are not replaced by raw ones.
        let out = recall(
            vec![
                (Profile, "below", 0.48, Some("fact"), None),
                (Profile, "raw line above", 0.9, None, None),
            ],
            Some(FLOORS),
        )
        .await;
        assert!(out.profile_groups.is_empty(), "{out:?}");
        assert!(out.profile_found && !out.relationship_found);
    }

    #[test]
    fn a_row_at_the_floor_is_kept() {
        let row = |similarity| MemoryRow {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            user_id: Uuid::nil(),
            instance_id: None,
            content: format!("line at {similarity}"),
            category: None,
            metadata: None,
            created_at: chrono::Utc::now(),
            similarity,
        };
        let rows = vec![row(0.7), row(0.5), row(0.499)];
        let mut tally = Tally::of(&rows);
        let kept = keep_raw(rows, 9, Some(0.5), &mut no_lines(), &mut tally);
        assert_eq!(kept.len(), 2);
        assert_eq!(
            tally.to_string(),
            "found=3 in_window=0 short=0 same_line=0 withheld=0 below_floor=1 kept=2 best=0.700"
        );
    }

    /// A skipped raw line gives its place to the next one.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_skipped_raw_line_gives_its_place_to_the_next(pool: PgPool) {
        let out = recall_seeded(
            &pool,
            &[
                (Relationship, "用户：Unrelated, query!", 0.99, None, None),
                (Relationship, "用户：哈哈", 0.97, None, None),
                (Relationship, "用户：我分手了", 0.96, None, None),
                (Relationship, "（群聊）用户：我分手了！", 0.95, None, None),
                (Relationship, "用户：想换工作", 0.94, None, None),
                (Relationship, "用户：周末去爬山", 0.93, None, None),
                (Relationship, "用户：养了一只猫", 0.92, None, None),
            ],
            TEXT_RECALL_TIER,
            None,
            OPEN_GATE,
        )
        .await;
        assert!(out.profile_groups.is_empty(), "{out:?}");
        assert_eq!(
            out.relationship,
            ["用户：我分手了", "用户：想换工作", "用户：周末去爬山"]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_input_yields_a_recent_news_group(pool: PgPool) {
        // No row; shared raw lines only; categorised rows all withheld by the
        // gate; categorised rows all below the floor.
        // `(similarity, category, domain)` of each user's shared rows.
        type Row = (f32, Option<&'static str>, Option<&'static str>);
        let users: [Vec<Row>; 4] = [
            vec![],
            vec![(0.99, None, None), (0.9, None, None)],
            vec![(0.9, Some("preference"), Some("sexuality"))],
            vec![(0.1, Some("fact"), None)],
        ];
        for (user, rows) in users.iter().enumerate() {
            let user_id = Uuid::new_v4();
            let instance_id = seed_persona_instance(&pool, user_id).await;
            let session_id = make_session(&pool, user_id, Some(instance_id)).await;
            for (sim, category, domain) in rows {
                let metadata = domain.map(|d| serde_json::json!({ "domain": d }));
                sqlx::query(
                    "INSERT INTO engine.companion_memories \
                     (session_id, user_id, content, embedding, category, metadata) \
                     VALUES ($1, $2, '一条共用记忆', $3::real[]::vector, $4, $5)",
                )
                .bind(session_id)
                .bind(user_id)
                .bind(at_similarity(*sim))
                .bind(category)
                .bind(metadata)
                .execute(&pool)
                .await
                .unwrap();
            }
            for floors in [Some(FLOORS), None] {
                for g in [gate(5, 5), RecallGate::STRANGER] {
                    let plan = RecallPlan {
                        tier: TEXT_RECALL_TIER,
                        floors,
                        withheld_domains: g.withheld_memory_domains(),
                        only: None,
                    };
                    let emb = unit_embedding(7);
                    let out = recall_memory_with_embedding(
                        &pool,
                        user_id,
                        instance_id,
                        &emb,
                        true,
                        true,
                        &plan,
                    )
                    .await
                    .render(g, no_lines());
                    assert!(
                        out.profile_groups.iter().all(|(l, _)| l != "近况"),
                        "user {user}: {out:?}"
                    );
                    if user == 2 && g == gate(5, 5) {
                        assert_eq!(
                            out.profile_groups,
                            [("偏好".to_string(), vec!["一条共用记忆".to_string()])],
                            "{out:?}"
                        );
                    }
                    if user == 1 {
                        assert!(out.profile_groups.is_empty(), "{out:?}");
                        assert!(!out.profile_found, "{out:?}");
                    }
                }
            }
        }
    }

    // ─── recall domains (spec 2026-12-26-v3-3-2-recall-domains-view-
    // rotation-scan-basis-and-no-contraception-design.md §5.1) ───

    /// A user with one shared row each of the everyday (甲), romance (乙) and
    /// kink (丙) labels, every row on the query.
    async fn seed_labelled_rows(pool: &PgPool) -> (Uuid, Uuid) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, user_id).await;
        let session_id = make_session(pool, user_id, Some(instance_id)).await;
        for (content, category, domain) in [
            ("甲", "fact", "everyday"),
            ("乙", "preference", "romance"),
            ("丙", "event", "kink"),
        ] {
            seed_profile_row(
                pool,
                session_id,
                user_id,
                content,
                7,
                Some(category),
                Some(serde_json::json!({ "domain": domain })),
            )
            .await;
        }
        (user_id, instance_id)
    }

    /// Text-tier recall under the list `only`, the gate known to the search.
    async fn recall_listed(
        pool: &PgPool,
        (user_id, instance_id): (Uuid, Uuid),
        only: Option<&[Domain]>,
        floors: Option<RecallFloors>,
        g: RecallGate,
    ) -> Rendered {
        let plan = RecallPlan {
            floors,
            withheld_domains: g.withheld_memory_domains(),
            only: only.map(recall_filter),
            ..quota_plan(TEXT_RECALL_TIER)
        };
        let emb = unit_embedding(7);
        recall_memory_with_embedding(pool, user_id, instance_id, &emb, true, true, &plan)
            .await
            .render(g, no_lines())
    }

    fn sorted_items(groups: &[(String, Vec<String>)]) -> Vec<&str> {
        let mut items = profile_items(groups);
        items.sort_unstable();
        items
    }

    /// With a list, a row outside it is no row.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recall_returns_only_the_listed_domains(pool: PgPool) {
        let who = seed_labelled_rows(&pool).await;
        for floors in [Some(FLOORS), None] {
            let out = recall_listed(&pool, who, Some(&[Domain::Everyday]), floors, OPEN_GATE).await;
            assert_eq!(sorted_items(&out.profile_groups), ["甲"], "{floors:?}");

            let out = recall_listed(&pool, who, None, floors, OPEN_GATE).await;
            let mut want = ["甲", "乙", "丙"];
            want.sort_unstable();
            assert_eq!(sorted_items(&out.profile_groups), want, "{floors:?}");
        }
    }

    /// Spec 2026-12-26 §5.1: a row outside the list is not recalled, and its
    /// user still reads as one who has rows.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rows_outside_the_list_are_not_recalled_and_still_count_as_rows(pool: PgPool) {
        let listed = seed_labelled_rows(&pool).await;

        let user_id = Uuid::new_v4();
        let none = (user_id, seed_persona_instance(&pool, user_id).await);

        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        seed_profile_row(
            &pool,
            session_id,
            user_id,
            "界",
            7,
            Some("fact"),
            Some(serde_json::json!({ "domain": "limit" })),
        )
        .await;
        let limits_only = (user_id, instance_id);

        let cases: [(_, &[Domain], _, bool); 4] = [
            (listed, &[], OPEN_GATE, true),
            (listed, &[Domain::Romance], gate(5, 1), true),
            (none, &[Domain::Everyday], OPEN_GATE, false),
            (limits_only, &[Domain::Everyday], OPEN_GATE, false),
        ];
        for floors in [Some(FLOORS), None] {
            for (who, only, g, found) in cases {
                let out = recall_listed(&pool, who, Some(only), floors, g).await;
                assert!(out.profile_groups.is_empty(), "{only:?} {floors:?} {out:?}");
                assert_eq!(out.profile_found, found, "{only:?} {floors:?} {out:?}");
            }
            let out = recall_listed(&pool, limits_only, None, floors, OPEN_GATE).await;
            assert!(!out.profile_found, "{floors:?} {out:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_gate_still_holds_romance_inside_a_list(pool: PgPool) {
        let who = seed_labelled_rows(&pool).await;
        let listed: &[Domain] = &[Domain::Romance, Domain::Everyday];
        for floors in [Some(FLOORS), None] {
            let out = recall_listed(&pool, who, Some(listed), floors, gate(5, 1)).await;
            assert_eq!(sorted_items(&out.profile_groups), ["甲"], "{floors:?}");

            let out = recall_listed(&pool, who, Some(listed), floors, gate(1, 2)).await;
            let mut want = ["甲", "乙"];
            want.sort_unstable();
            assert_eq!(sorted_items(&out.profile_groups), want, "{floors:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn another_personas_private_rows_are_never_recalled(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let a = seed_persona_instance(&pool, user_id).await;
        let b = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(a)).await;
        let circumstance = serde_json::json!({ "domain": "circumstance" });
        for (content, category, metadata) in [
            ("用户：我分手了", None, None),
            ("刚搬了家", Some("fact"), Some(&circumstance)),
        ] {
            MemoryRepo { pool: &pool }
                .upsert(
                    MemoryLayer::Relationship,
                    session_id,
                    user_id,
                    Some(a),
                    content,
                    &unit_embedding(7),
                    category,
                    metadata,
                )
                .await
                .unwrap();
        }
        let out = recall_memory_with_embedding(
            &pool,
            user_id,
            b,
            &unit_embedding(7),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .render(gate(5, 5), no_lines());
        assert!(out.profile_groups.is_empty(), "{out:?}");
        assert!(out.relationship.is_empty(), "{out:?}");
        assert!(!out.relationship_found, "{out:?}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_gate_table(pool: PgPool) {
        let user_id = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, user_id).await;
        let session_id = make_session(&pool, user_id, Some(instance_id)).await;
        let labels = [
            "romance",
            "sexuality",
            "kink",
            "family",
            "finance",
            "mental_health",
            "everyday",
            "unlabelled",
        ];
        for (i, label) in labels.into_iter().enumerate() {
            let metadata = (label != "unlabelled").then(|| serde_json::json!({ "domain": label }));
            seed_profile_row(
                &pool,
                session_id,
                user_id,
                label,
                7 + i,
                Some("fact"),
                metadata,
            )
            .await;
        }
        let ungated = &labels[3..];
        let with_romance: Vec<&str> = [&labels[..1], ungated].concat();
        for (g, want) in [
            (gate(5, 1), ungated),
            (gate(5, 2), with_romance.as_slice()),
            (gate(5, 4), &labels[..]),
            (gate(1, 1), &[]),
        ] {
            let tier = RecallTier {
                grouped_k: 8,
                ..TEXT_RECALL_TIER
            };
            let (groups, _) = recall_memory_with_embedding(
                &pool,
                user_id,
                instance_id,
                &unit_embedding(7),
                true,
                true,
                &quota_plan(tier),
            )
            .await
            .rendered(g);
            let mut got = profile_items(&groups);
            got.sort_unstable();
            let mut want = want.to_vec();
            want.sort_unstable();
            assert_eq!(got, want, "{g:?}");
        }
    }

    // ─── audit_from_event ───────────────────────────────────────────────

    #[test]
    fn extract_audit_from_user_message() {
        let mut metadata = serde_json::Map::new();
        metadata.insert("feature".into(), serde_json::Value::String("chat".into()));
        let audit = LlmAudit {
            user: Some("u_abc".into()),
            session_id: Some("conv_xyz".into()),
            metadata: Some(metadata.clone()),
        };
        let ev = Event::UserMessage {
            content: "hi".into(),
            message_id: Uuid::new_v4(),
            prompt_traits: vec![],
            audit: Some(audit.clone()),
            tier: None,
            memory_scope: Default::default(),
            affinity_scope: Default::default(),
            quote: Default::default(),
            action: None,
            outfit: None,
            fkk: false,
        };
        let extracted = audit_from_event(&ev);
        assert_eq!(extracted, Some(&audit));
    }

    #[test]
    fn extract_audit_from_non_user_message_is_none() {
        let ev = Event::ProactiveTrigger;
        assert!(audit_from_event(&ev).is_none());
    }

    fn pt(tag: &str) -> PromptTrait {
        PromptTrait {
            tag: tag.into(),
            text: "x".into(),
        }
    }

    #[test]
    fn filter_traits_none_keeps_all() {
        let traits = vec![pt("allow_nsfw"), pt("allow_politics")];
        let (kept, dropped) = filter_traits(&traits, None);
        assert_eq!(kept.len(), 2);
        assert!(dropped.is_empty());
    }

    #[test]
    fn filter_traits_whitelist_drops_outside() {
        let traits = vec![pt("allow_politics"), pt("allow_nsfw")];
        let allow = vec!["allow_politics".to_string()];
        let (kept, dropped) = filter_traits(&traits, Some(&allow));
        assert_eq!(
            kept.iter().map(|t| t.tag.as_str()).collect::<Vec<_>>(),
            vec!["allow_politics"]
        );
        assert_eq!(dropped, vec!["allow_nsfw".to_string()]);
    }

    #[test]
    fn filter_traits_empty_whitelist_drops_all() {
        let traits = vec![pt("allow_politics"), pt("allow_nsfw")];
        let allow: Vec<String> = vec![];
        let (kept, dropped) = filter_traits(&traits, Some(&allow));
        assert!(kept.is_empty());
        assert_eq!(dropped.len(), 2);
    }

    #[test]
    fn filter_traits_whitelist_keeps_all_when_all_allowed() {
        let traits = vec![pt("allow_politics"), pt("allow_nsfw")];
        let allow = vec!["allow_nsfw".to_string(), "allow_politics".to_string()];
        let (kept, dropped) = filter_traits(&traits, Some(&allow));
        assert_eq!(kept.len(), 2);
        assert!(dropped.is_empty());
    }

    fn user_row(content: &str, pre: Option<&str>) -> eros_engine_store::chat::ChatMessage {
        eros_engine_store::chat::ChatMessage {
            id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            role: "user".into(),
            content: content.into(),
            sent_at: chrono::Utc::now(),
            client_msg_id: None,
            ghost_decision: false,
            user_message_id: None,
            continues_from_message_id: None,
            truncated: false,
            generation_id: None,
            assistant_action_type: None,
            channel: None,
            pre_filter_content: pre.map(|s| s.to_string()),
            metadata: None,
            read_at: None,
            reaction: None,
            reacted_at: None,
            speaker_session_id: None,
        }
    }

    #[test]
    fn effective_user_text_prefers_nonblank_rewrite() {
        let mut row = user_row("1111", None);
        assert_eq!(effective_user_text(&row), "1111");
        row.pre_filter_content = Some("有意义的问题".into());
        assert_eq!(effective_user_text(&row), "有意义的问题");
        row.pre_filter_content = Some("   ".into()); // blank → fall back to content
        assert_eq!(effective_user_text(&row), "1111");
    }

    fn user_row_meta(
        content: &str,
        metadata: serde_json::Value,
    ) -> eros_engine_store::chat::ChatMessage {
        let mut r = user_row(content, None);
        r.metadata = Some(metadata);
        r
    }

    #[test]
    fn model_facing_text_folds_vision_preamble() {
        let row = user_row_meta(
            "看看这个",
            serde_json::json!({
                "image_url": "https://x/y.png",
                "vision": { "description": "一只猫", "ocr_text": "", "people": "", "scene": "客厅" }
            }),
        );
        let t = model_facing_user_text(&row, false);
        assert!(t.contains("[用户发送了一张图片]"));
        assert!(t.contains("画面：一只猫"));
        assert!(t.contains("场景：客厅"));
        assert!(!t.contains("文字：")); // blank ocr dropped
        assert!(t.ends_with("看看这个"));
    }

    #[test]
    fn model_facing_text_image_only_uses_placeholder_body() {
        let row = user_row_meta(
            "",
            serde_json::json!({ "image_url": "https://x/y.png", "vision": { "description": "日落" } }),
        );
        let t = model_facing_user_text(&row, false);
        assert!(t.contains("画面：日落"));
        assert!(t.ends_with("[用户未附文字]"));
    }

    #[test]
    fn model_facing_text_undescribed_image_placeholder() {
        let row = user_row_meta("hi", serde_json::json!({ "image_url": "https://x/y.png" }));
        let t = model_facing_user_text(&row, false);
        assert!(t.contains("无法识别"));
        assert!(t.ends_with("hi"));
    }

    /// Spec 2026-12-20-no-earlier-scene-on-a-together-start-reply-model-
    /// vision-and-inline-softening-design.md §6.5: a row the reply model
    /// was handed reads as the neutral placeholder until it is described.
    #[test]
    fn model_facing_text_reads_a_seen_picture_as_the_neutral_placeholder() {
        let seen = user_row_meta(
            "你看",
            serde_json::json!({ "image_url": "https://x/y.png", "image_seen": true }),
        );
        assert_eq!(
            model_facing_user_text(&seen, false),
            "[用户发送了一张图片]\n\n你看"
        );
        let alone = user_row_meta(
            "",
            serde_json::json!({ "image_url": "https://x/y.png", "image_seen": true }),
        );
        assert_eq!(
            model_facing_user_text(&alone, false),
            "[用户发送了一张图片]\n\n[用户未附文字]"
        );
        let described = user_row_meta(
            "你看",
            serde_json::json!({
                "image_url": "https://x/y.png",
                "image_seen": true,
                "vision": { "description": "日落" },
            }),
        );
        // Once described, the description follows the same first line.
        assert_eq!(
            model_facing_user_text(&described, false),
            "[用户发送了一张图片]\n画面：日落\n\n你看"
        );
    }

    #[test]
    fn model_facing_text_plain_turn_unchanged() {
        let row = user_row("普通消息", None);
        assert_eq!(model_facing_user_text(&row, false), "普通消息");
    }

    #[test]
    fn assemble_renders_a_tip_row_with_its_marker() {
        use eros_engine_llm::model_config::ResolvedModel;

        // A tip is a user row with a `tip` action; the model sees its marker.
        let mut tip = user_row("", None);
        tip.metadata = Some(serde_json::json!({"action": {"type": "tip", "amount_usd": 5.0}}));
        let plain = user_row("普通消息", None);
        let mut assistant = user_row("回复", None);
        assistant.role = "assistant".into();

        let resolved = ResolvedModel {
            model: "m".into(),
            fallback_model: vec![],
            temperature: 0.7,
            sampling: eros_engine_llm::model_config::Sampling {
                top_p: Some(0.9),
                frequency_penalty: Some(0.4),
                presence_penalty: Some(0.2),
                repetition_penalty: Some(1.15),
            },
            max_tokens: 100,
            allow_traits: None,
            retry_depth: 0,
        };
        let req = assemble_chat_request(
            resolved,
            "SYS".into(),
            model_facing_history(vec![tip, plain, assistant], true, false),
            None,
        );

        // Sampling knobs flow from ResolvedModel onto the ChatRequest.
        assert_eq!(req.sampling.top_p, Some(0.9));
        assert_eq!(req.sampling.frequency_penalty, Some(0.4));
        assert_eq!(req.sampling.presence_penalty, Some(0.2));
        assert_eq!(req.sampling.repetition_penalty, Some(1.15));

        let user_contents: Vec<&str> = req
            .messages
            .iter()
            .filter(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .collect();
        assert!(
            user_contents.contains(&"（给你发了一个红包，相当于一杯饮料）"),
            "the tip reaches the model as its marker: {user_contents:?}"
        );
        assert!(user_contents.contains(&"普通消息"));
        // Only roles OpenRouter knows reach the wire (system/user/assistant).
        assert!(req
            .messages
            .iter()
            .all(|m| matches!(m.role.as_str(), "system" | "user" | "assistant")));
    }

    /// `channel`-marked rows (voice / product_qa) are out of companion context —
    /// they must never re-enter the model's own conversation history, mirroring
    /// the isolation invariant already enforced for signals/dreaming/judge.
    #[test]
    fn assemble_excludes_channel_marked_rows() {
        use eros_engine_llm::model_config::ResolvedModel;

        let mut product_qa_user = user_row("这个产品是什么", None);
        product_qa_user.channel = Some("product_qa".into());
        let mut product_qa_assistant = user_row("这是官方说明", None);
        product_qa_assistant.role = "assistant".into();
        product_qa_assistant.channel = Some("product_qa".into());
        let plain = user_row("普通消息", None);

        let resolved = ResolvedModel {
            model: "m".into(),
            fallback_model: vec![],
            temperature: 0.7,
            sampling: Default::default(),
            max_tokens: 100,
            allow_traits: None,
            retry_depth: 0,
        };
        let req = assemble_chat_request(
            resolved,
            "SYS".into(),
            model_facing_history(
                vec![product_qa_user, product_qa_assistant, plain],
                true,
                false,
            ),
            None,
        );

        let contents: Vec<&str> = req.messages.iter().map(|m| m.content.as_str()).collect();
        assert!(
            !contents.contains(&"这个产品是什么"),
            "channel-marked user row must not enter the model's messages: {contents:?}"
        );
        assert!(
            !contents.contains(&"这是官方说明"),
            "channel-marked assistant row must not enter the model's messages: {contents:?}"
        );
        assert!(contents.contains(&"普通消息"));
        // system prompt + the one surviving (unmarked) turn only.
        assert_eq!(req.messages.len(), 2);
    }

    #[test]
    fn recall_query_prefers_caption() {
        let row = user_row_meta(
            "你看这个",
            serde_json::json!({ "vision": { "description": "一只猫" } }),
        );
        assert_eq!(recall_query_text(&row), "你看这个");
    }

    #[test]
    fn recall_query_falls_back_to_description_when_caption_blank() {
        let row = user_row_meta(
            "",
            serde_json::json!({ "image_url": "https://x/y.png", "vision": { "description": "一只猫在沙滩" } }),
        );
        assert_eq!(recall_query_text(&row), "一只猫在沙滩");
    }

    #[test]
    fn recall_query_empty_when_no_caption_no_vision() {
        let row = user_row("", None);
        assert_eq!(recall_query_text(&row), "");
    }

    #[test]
    fn recall_query_plain_text_turn() {
        let row = user_row("普通消息", None);
        assert_eq!(recall_query_text(&row), "普通消息");
    }

    // ─── compose_image_prompt ───────────────────────────────────────────

    /// Build a `CompanionPersona` with arbitrary `art_metadata` key-value pairs,
    /// matching the construction pattern from `pde_test_persona` in stream.rs.
    fn test_persona_with_meta(
        pairs: &[(&str, &str)],
    ) -> eros_engine_core::persona::CompanionPersona {
        use eros_engine_core::persona::{CompanionPersona, PersonaGenome, PersonaInstance};
        let iid = uuid::Uuid::new_v4();
        let gid = uuid::Uuid::new_v4();
        let oid = uuid::Uuid::new_v4();
        let meta: serde_json::Map<String, serde_json::Value> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), serde_json::Value::String(v.to_string())))
            .collect();
        CompanionPersona {
            instance_id: iid,
            genome: PersonaGenome {
                id: Some(gid),
                name: "TestPersona".into(),
                system_prompt: "You are TestPersona.".into(),
                tip_personality: None,
                art_metadata: serde_json::Value::Object(meta),
                phases: Vec::new(),
            },
            instance: PersonaInstance {
                id: iid,
                genome_id: Some(gid),
                owner_uid: oid,
                status: "active".into(),
            },
            items: vec![],
        }
    }

    #[test]
    fn compose_image_prompt_layers_style_appearance_subject() {
        let persona = test_persona_with_meta(&[("appearance", "auburn hair, green eyes")]);
        let out = compose_image_prompt(Some(StyleKey::Anime), &persona, "smiling in a cafe");
        assert!(out.starts_with("High-quality Japanese anime"));
        assert!(out.contains("auburn hair, green eyes"));
        assert!(out.contains("smiling in a cafe"));
    }

    #[test]
    fn compose_image_prompt_omits_absent_appearance() {
        let persona = test_persona_with_meta(&[]);
        let out = compose_image_prompt(Some(StyleKey::Realistic), &persona, "a cat");
        assert!(out.starts_with("Photorealistic"));
        assert!(out.contains("a cat"));
    }

    #[test]
    fn compose_image_prompt_without_a_preset_is_appearance_and_subject() {
        let persona = test_persona_with_meta(&[("appearance", "auburn hair")]);
        assert_eq!(
            compose_image_prompt(None, &persona, "a watercolour of a cafe"),
            "auburn hair\na watercolour of a cafe"
        );
    }

    // ─── model_facing_assistant_text / history fold ──────────────────────

    fn assistant_row(
        content: &str,
        metadata: Option<serde_json::Value>,
    ) -> eros_engine_store::chat::ChatMessage {
        eros_engine_store::chat::ChatMessage {
            id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            role: "assistant".into(),
            content: content.into(),
            sent_at: chrono::Utc::now(),
            client_msg_id: None,
            ghost_decision: false,
            user_message_id: None,
            continues_from_message_id: None,
            truncated: false,
            generation_id: None,
            assistant_action_type: None,
            channel: None,
            pre_filter_content: None,
            metadata,
            read_at: None,
            reaction: None,
            reacted_at: None,
            speaker_session_id: None,
        }
    }

    #[test]
    fn assistant_row_with_image_caption_appends_marker() {
        let row = assistant_row(
            "这是我的回复",
            Some(serde_json::json!({ "image": {
                "prompt": "Photorealistic, ultra-detailed, smiling in a cafe",
                "caption": "在咖啡店笑着"
            }})),
        );
        let out = model_facing_assistant_text(&row, false);
        assert!(out.contains("这是我的回复"));
        assert!(out.contains("[你的照片：在咖啡店笑着]"));
        assert!(
            !out.contains("Photorealistic"),
            "the image prompt must never reach the chat model's history: {out}"
        );
        assert!(out.contains("这是我的回复\n\n[你的照片：在咖啡店笑着]"));
    }

    #[test]
    fn assistant_row_without_caption_uses_bare_marker() {
        let row = assistant_row(
            "",
            Some(serde_json::json!({ "image": { "prompt": "a long english image prompt" } })),
        );
        let out = model_facing_assistant_text(&row, false);
        assert_eq!(out, "[你的照片]");
    }

    #[test]
    fn assistant_row_without_image_metadata_unchanged() {
        let row = assistant_row("普通回复", None);
        assert_eq!(model_facing_assistant_text(&row, false), "普通回复");
    }

    /// Even when `image` carries neither `prompt` nor `caption` (e.g. an older
    /// row shape, or a `url`-only marker), the mere presence of the `image`
    /// key means a picture was sent — the bare marker still appends. This
    /// mirrors `assistant_transcript_line`'s guard (keyed on `image` presence,
    /// not on any particular field inside it).
    #[test]
    fn assistant_row_image_metadata_without_caption_or_prompt_appends_bare_marker() {
        let row = assistant_row(
            "普通回复",
            Some(serde_json::json!({ "image": { "url": "https://x/y.png" } })),
        );
        assert_eq!(
            model_facing_assistant_text(&row, false),
            "普通回复\n\n[你的照片]"
        );
    }

    #[test]
    fn model_facing_history_keeps_distinct_photos_distinct() {
        // Same prose, different photo captions ⇒ different injected strings.
        // Echo cancellation keys on this string (design §4.2), so collapsing
        // these two would delete a photo the persona actually sent.
        let mut a = user_row("给你看~", None);
        a.role = "assistant".into();
        a.metadata = Some(serde_json::json!({ "image": { "caption": "海边的黄昏" } }));
        let mut b = user_row("给你看~", None);
        b.role = "assistant".into();
        b.metadata = Some(serde_json::json!({ "image": { "caption": "厨房里的猫" } }));

        let out = model_facing_history(vec![a, b], true, false);
        assert_eq!(out.len(), 2);
        assert_ne!(
            out[0].text, out[1].text,
            "different captions must not collapse to one injected string"
        );
        assert!(out[0].text.contains("海边的黄昏"));
        assert!(out[1].text.contains("厨房里的猫"));
        assert_eq!(out[0].role, "assistant");
    }

    #[test]
    fn injected_assistant_prose_loses_its_action_blocks() {
        // Audit 54: parenthesized stage directions in injected history are the
        // contagion carrier. The leading-sentence strip (§4.3) runs first, then
        // the action-block strip cleans the remainder.
        let row = assistant_row("好呀。我等你（凑近你耳边）别迟到哦。", None);
        let out = model_facing_history(vec![row], true, false);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "我等你别迟到哦。");
    }

    #[test]
    fn action_block_only_remainder_drops_the_row_but_never_the_marker() {
        // Prose that strips to nothing (leading sentence gone, remainder all
        // action block) rides the existing stripped-empty drop path…
        let bare = assistant_row("嗯。（转身离开）", None);
        assert!(model_facing_history(vec![bare], true, false).is_empty());
        // …unless a photo marker exists: it is folded in AFTER the strip, so
        // parentheses inside a caption are never touched.
        let photo = assistant_row(
            "嗯。（转身离开）",
            Some(serde_json::json!({ "image": { "caption": "海边（自拍）" } })),
        );
        let out = model_facing_history(vec![photo], true, false);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "[你的照片：海边（自拍）]");
    }

    #[test]
    fn action_blocks_survive_when_noise_cancellation_is_disabled() {
        // strip=false is the operator opt-out AND the persisted-transcript
        // rendering path — both must see the row whole.
        let row = assistant_row("好呀。我等你（凑近你耳边）别迟到哦。", None);
        let out = model_facing_history(vec![row], false, false);
        assert_eq!(out[0].text, "好呀。我等你（凑近你耳边）别迟到哦。");
    }

    #[test]
    fn model_facing_history_drops_channel_rows_and_renders_a_tip() {
        // Same contract assemble_chat_request had before the split: channel-
        // marked rows never reach the model, a tip renders as its marker.
        let mut qa = user_row("这个产品是什么", None);
        qa.channel = Some("product_qa".into());
        let mut tip = user_row("", None);
        tip.metadata = Some(serde_json::json!({"action": {"type": "tip", "amount_usd": 5.0}}));
        let plain = user_row("普通消息", None);

        let out = model_facing_history(vec![qa, tip, plain], true, false);
        let texts: Vec<&str> = out.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            texts,
            vec!["（给你发了一个红包，相当于一杯饮料）", "普通消息"]
        );
        assert!(out.iter().all(|m| m.role == "user"));
    }

    #[test]
    fn apply_echo_cancellation_respects_the_operator_flag() {
        let dup = || crate::repetition::Injected {
            id: uuid::Uuid::new_v4(),
            role: "assistant".into(),
            text: "同一句话".into(),
        };
        let a = dup();
        let b = dup();
        // The exemption id is row `b`'s — a real row in the input, so the
        // assertions below go red the moment the exemption stops working. What
        // that pins is THIS function's parameter semantics: feed `session_id`
        // to `cancel_echo` instead of `current_id` and `b` no longer survives.
        // It does not pin the production call site — `build_reply_request` has
        // no test coverage, so a swap made only there is caught by review.
        let current = b.id;
        let session = uuid::Uuid::new_v4();
        let input = vec![a, b];

        // disabled=true ⇒ byte-for-byte what we had before this change.
        let untouched = apply_echo_cancellation(input.clone(), current, true, session);
        assert_eq!(untouched, input);

        // disabled=false ⇒ the duplicate group collapses to the exempt row only.
        let cancelled = apply_echo_cancellation(input, current, false, session);
        assert_eq!(
            cancelled.len(),
            1,
            "only the current turn survives: {cancelled:?}"
        );
        assert_eq!(cancelled[0].id, current);
    }

    #[test]
    fn distinct_photos_both_survive_cancellation() {
        // Same prose, different captions ⇒ different keys ⇒ neither is a
        // duplicate. A key built from `content` instead of the model-facing
        // string would delete one of the two photos.
        let mut a = user_row("给你看~", None);
        a.role = "assistant".into();
        a.metadata = Some(serde_json::json!({ "image": { "caption": "海边的黄昏" } }));
        let mut b = user_row("给你看~", None);
        b.role = "assistant".into();
        b.metadata = Some(serde_json::json!({ "image": { "caption": "厨房里的猫" } }));
        let current = user_row("嗯", None);
        let current_id = current.id;

        let kept = apply_echo_cancellation(
            model_facing_history(vec![a, b, current], true, false),
            current_id,
            false,
            uuid::Uuid::new_v4(),
        );
        assert_eq!(kept.len(), 3, "no row may be dropped: {kept:?}");
    }

    // ─── model_facing_history leading-sentence strip (spec §4.3) ─────────

    fn chat_row(role: &str, content: &str) -> eros_engine_store::chat::ChatMessage {
        eros_engine_store::chat::ChatMessage {
            id: uuid::Uuid::new_v4(),
            session_id: uuid::Uuid::new_v4(),
            role: role.to_string(),
            content: content.to_string(),
            sent_at: chrono::Utc::now(),
            client_msg_id: None,
            ghost_decision: false,
            user_message_id: None,
            continues_from_message_id: None,
            truncated: false,
            generation_id: None,
            assistant_action_type: None,
            channel: None,
            pre_filter_content: None,
            metadata: None,
            read_at: None,
            reaction: None,
            reacted_at: None,
            speaker_session_id: None,
        }
    }

    #[test]
    fn injected_assistant_rows_lose_their_leading_sentence() {
        let rows = vec![
            chat_row("user", "在吗"),
            chat_row("assistant", "唔。我在呢，刚洗完澡。"),
        ];
        let out = model_facing_history(rows, true, false);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "在吗", "user rows are untouched");
        assert_eq!(out[1].text, "我在呢，刚洗完澡。");
    }

    #[test]
    fn assistant_rows_that_strip_to_empty_are_dropped() {
        let rows = vec![
            chat_row("user", "在吗"),
            chat_row("assistant", "唔。"),
            chat_row("user", "怎么了"),
        ];
        let out = model_facing_history(rows, true, false);
        let texts: Vec<&str> = out.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, vec!["在吗", "怎么了"]);
    }

    #[test]
    fn no_injected_row_is_ever_empty() {
        // The invariant assemble_chat_request depends on: an empty `content`
        // is rejected by some providers.
        let rows = vec![
            chat_row("assistant", "唔。"),
            chat_row("assistant", "   "),
            chat_row("assistant", "。。。"),
            chat_row("user", "hi"),
        ];
        for m in model_facing_history(rows, true, false) {
            assert!(
                !m.text.trim().is_empty(),
                "empty injected row: role={}",
                m.role
            );
        }
    }

    #[test]
    fn user_rows_are_never_stripped_even_when_single_sentence() {
        let rows = vec![chat_row("user", "在吗？")];
        let out = model_facing_history(rows, true, false);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "在吗？");
    }

    #[test]
    fn strip_false_leaves_assistant_rows_whole() {
        // The flag's actual rollback promise: CHAT_NOISE_CANCELLATION_DISABLED
        // must restore assistant rows byte-identical to their model-facing
        // text, leading sentence and all.
        let rows = vec![
            chat_row("user", "在吗"),
            chat_row("assistant", "唔。我在呢，刚洗完澡。"),
        ];
        let out = model_facing_history(rows, false, false);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "在吗");
        assert_eq!(
            out[1].text, "唔。我在呢，刚洗完澡。",
            "strip=false must not remove the leading sentence"
        );
    }

    #[test]
    fn stripped_empty_counts_only_the_assistant_rows_the_strip_dropped() {
        // Spec §8's drop read-out, computed exactly as build_reply_request
        // computes it. Channel rows are outside both counts, and user rows
        // must never move it — otherwise the 4.0%-of-turns prediction is
        // measured against the wrong denominator.
        let mut qa = chat_row("assistant", "唔。");
        qa.channel = Some("product_qa".to_string());
        let rows = vec![
            chat_row("user", "在吗"),
            chat_row("assistant", "唔。"),
            chat_row("assistant", "唔。我在呢。"),
            qa,
            chat_row("user", "谢谢"),
        ];
        let assistant_before = rows
            .iter()
            .filter(|m| m.channel.is_none() && m.role == "assistant")
            .count();
        let faced = model_facing_history(rows, true, false);
        let assistant_after = faced.iter().filter(|m| m.role == "assistant").count();
        assert_eq!(assistant_before, 2, "the product_qa row is out of scope");
        assert_eq!(assistant_after, 1);
        assert_eq!(
            assistant_before - assistant_after,
            1,
            "exactly the row that stripped to empty"
        );
    }

    // ─── the strip must never eat a photo marker (spec §4.3 + §9) ────────

    /// Assistant row carrying a photo, with optional caption. `None` mirrors a
    /// composer that produced no caption — the bare-marker shape.
    fn photo_row(content: &str, caption: Option<&str>) -> eros_engine_store::chat::ChatMessage {
        let image = match caption {
            Some(c) => serde_json::json!({ "image": { "caption": c } }),
            None => serde_json::json!({ "image": {} }),
        };
        assistant_row(content, Some(image))
    }

    #[test]
    fn a_pure_image_row_keeps_its_whole_marker() {
        // The character sent a photo and nothing else. `SENTENCE_DELIMS` has
        // no member inside the marker, so stripping the folded string erased
        // the row — and 68.7% of turns inject only three rows, of which this
        // is one.
        let out = model_facing_history(vec![photo_row("", Some("海边的黄昏"))], true, false);
        assert_eq!(out.len(), 1, "the photo row must not be dropped: {out:?}");
        assert_eq!(out[0].text, "[你的照片：海边的黄昏]");
        assert_eq!(out[0].role, "assistant");
    }

    #[test]
    fn a_pure_image_row_without_a_caption_keeps_the_bare_marker() {
        let out = model_facing_history(vec![photo_row("", None)], true, false);
        assert_eq!(out.len(), 1, "the photo row must not be dropped: {out:?}");
        assert_eq!(out[0].text, "[你的照片]");
    }

    #[test]
    fn a_caption_carrying_a_sentence_delimiter_does_not_fragment_the_marker() {
        // Worse than the drop: stripping the folded string split inside the
        // caption and injected `夕阳下的海边]` / `]` — malformed output
        // demonstrated to the model in its own context window.
        let rows = vec![
            photo_row("", Some("好美啊！夕阳下的海边")),
            photo_row("", Some("在沙滩上~")),
        ];
        let out = model_facing_history(rows, true, false);
        assert_eq!(out.len(), 2, "neither photo row may be dropped: {out:?}");
        assert_eq!(out[0].text, "[你的照片：好美啊！夕阳下的海边]");
        assert_eq!(out[1].text, "[你的照片：在沙滩上~]");
    }

    #[test]
    fn prose_before_a_marker_loses_only_its_first_sentence() {
        let out =
            model_facing_history(vec![photo_row("唔。你看这个。", Some("海边"))], true, false);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "你看这个。\n\n[你的照片：海边]");
    }

    #[test]
    fn prose_that_strips_to_empty_still_leaves_the_photo() {
        // One sentence of prose ⇒ the strip empties it. The row still survives
        // because the photo IS the content.
        let out = model_facing_history(vec![photo_row("给你看~", Some("海边"))], true, false);
        assert_eq!(out.len(), 1, "the photo must survive: {out:?}");
        assert_eq!(out[0].text, "[你的照片：海边]");
    }

    #[test]
    fn stripped_empty_is_zero_when_every_assistant_row_survives() {
        let rows = vec![
            chat_row("user", "在吗"),
            chat_row("assistant", "唔。我在呢。"),
            chat_row("assistant", "嗯？怎么了。"),
        ];
        let assistant_before = rows
            .iter()
            .filter(|m| m.channel.is_none() && m.role == "assistant")
            .count();
        let faced = model_facing_history(rows, true, false);
        let assistant_after = faced.iter().filter(|m| m.role == "assistant").count();
        assert_eq!(assistant_before - assistant_after, 0);
    }

    // ─── fetch_world_context ────────────────────────────────────────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn fetch_world_context_gates_on_enrollment_and_flags(pool: sqlx::PgPool) {
        let owner = uuid::Uuid::new_v4();
        let genome_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('H','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(genome_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        // test_state defaults world_configured=false (pins the unconfigured-
        // deployment gate, see below); flip it on so this test exercises the
        // enrollment/flag gating instead.
        state.world_configured = true;

        // No enrollment, no state ⇒ None.
        assert!(fetch_world_context(&state, owner, instance, None, false)
            .await
            .is_none());

        // Enrolled + digest present ⇒ Some, digest-only without an embedding.
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) \
             VALUES ($1, '{}'::jsonb, $2)",
        )
        .bind(owner)
        .bind(serde_json::json!({ instance.to_string(): "小圈子近况" }))
        .execute(&pool)
        .await
        .unwrap();
        let ctx = fetch_world_context(&state, owner, instance, None, false)
            .await
            .expect("enrolled with digest ⇒ Some");
        assert_eq!(ctx.digest, "小圈子近况");
        assert!(ctx.fragments.is_empty(), "no embedding ⇒ digest-only");

        // world_configured=false (no [tasks.world_director] section) ⇒ None
        // even when enrolled+digest present — the unconfigured-deployment gate.
        let mut unconfigured = state.clone();
        unconfigured.world_configured = false;
        assert!(
            fetch_world_context(&unconfigured, owner, instance, None, false)
                .await
                .is_none()
        );

        // WORLD_PROMPT_DISABLED ⇒ None even when data exists.
        let mut muted = state.clone();
        muted.config.world.prompt_disabled = true;
        assert!(fetch_world_context(&muted, owner, instance, None, false)
            .await
            .is_none());

        // WORLD_DISABLED ⇒ None.
        let mut off = state.clone();
        off.config.world.disabled = true;
        assert!(fetch_world_context(&off, owner, instance, None, false)
            .await
            .is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn fetch_world_context_recalls_fragments_with_embedding(pool: sqlx::PgPool) {
        let owner = uuid::Uuid::new_v4();
        let genome_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('F','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance: uuid::Uuid = sqlx::query_scalar(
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
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests) \
             VALUES ($1, '{}'::jsonb, $2)",
        )
        .bind(owner)
        .bind(serde_json::json!({ instance.to_string(): "d" }))
        .execute(&pool)
        .await
        .unwrap();

        let mut emb = vec![0.0_f32; 512];
        emb[42] = 1.0;
        let repo = eros_engine_store::world::WorldRepo { pool: &pool };
        // Claim first so persist_round's ownership-token guard has a real
        // claimed_at to match (the row above was inserted directly, so
        // claimed_at is still NULL).
        let claimed = repo
            .claim_due(
                std::time::Duration::from_secs(24 * 3600),
                std::time::Duration::from_secs(1800),
                5,
                &crate::pipeline::world::worldview_sha256_hex(""),
                None,
            )
            .await
            .unwrap();
        let (_o, token) = claimed[0];
        let wv_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "SELECT updated_at FROM engine.world_worldviews WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        repo.persist_round(
            owner,
            &serde_json::json!({}),
            &serde_json::json!({ instance.to_string(): "d" }),
            &[eros_engine_store::world::FragmentInsert {
                instance_id: instance,
                content: "剧本片段A".into(),
                embedding: emb.clone(),
            }],
            &[],
            &[],
            chrono::Utc::now().date_naive(),
            30,
            "h",
            false,
            Some(wv_at),
            token,
        )
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.world_configured = true;
        let ctx = fetch_world_context(&state, owner, instance, Some(&emb), false)
            .await
            .expect("Some");
        assert_eq!(ctx.fragments, vec!["剧本片段A".to_string()]);
    }

    // ─── fetch_stories_context ───────────────────────────────────────────

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn fetch_stories_context_gates_on_flag_and_config(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let genome_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('S','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let instance: Uuid = sqlx::query_scalar(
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
            "INSERT INTO engine.persona_story_insights (instance_id, owner_uid, digest) \
             VALUES ($1, $2, '近况')",
        )
        .bind(instance)
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.stories_configured = true;
        state.world_configured = true;
        let ctx = fetch_stories_context(&state, owner, instance, None)
            .await
            .expect("some");
        assert_eq!(ctx.digest, "近况");
        assert!(ctx.episodes.is_empty(), "no embedding ⇒ digest-only");

        // Gating matrix ⇒ None:
        let mut unconfigured = crate::routes::companion::test_state(pool.clone());
        unconfigured.stories_configured = false;
        unconfigured.world_configured = true;
        assert!(fetch_stories_context(&unconfigured, owner, instance, None)
            .await
            .is_none());

        let mut off = crate::routes::companion::test_state(pool.clone());
        off.stories_configured = true;
        off.world_configured = true;
        off.config.world.stories_disabled = true;
        assert!(fetch_stories_context(&off, owner, instance, None)
            .await
            .is_none());

        let mut muted = crate::routes::companion::test_state(pool.clone());
        muted.stories_configured = true;
        muted.world_configured = true;
        muted.config.world.stories_prompt_disabled = true;
        assert!(fetch_stories_context(&muted, owner, instance, None)
            .await
            .is_none());

        let mut world_off = crate::routes::companion::test_state(pool.clone());
        world_off.stories_configured = true;
        world_off.world_configured = true;
        world_off.config.world.disabled = true;
        assert!(fetch_stories_context(&world_off, owner, instance, None)
            .await
            .is_none());

        // stories_configured=true but world_configured=false ⇒ None: stories
        // injection requires the WM base, mirroring the sweeper's
        // [tasks.world_director] prerequisite.
        let mut wm_off = crate::routes::companion::test_state(pool.clone());
        wm_off.stories_configured = true;
        wm_off.world_configured = false;
        assert!(
            fetch_stories_context(&wm_off, owner, instance, None)
                .await
                .is_none(),
            "stories injection requires the world-memories base (world_configured)"
        );

        // stories_enabled=false ⇒ None (digest query's JOIN filters it).
        sqlx::query(
            "UPDATE engine.world_enrollments SET stories_enabled = false WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
        assert!(fetch_stories_context(&state, owner, instance, None)
            .await
            .is_none());
    }

    // ─── build_reply_request: history window ────────────────────────────

    fn window_test_persona(
        instance_id: Uuid,
        owner: Uuid,
    ) -> eros_engine_core::persona::CompanionPersona {
        use eros_engine_core::persona::{PersonaGenome, PersonaInstance};
        eros_engine_core::persona::CompanionPersona {
            instance_id,
            genome: PersonaGenome {
                id: Some(Uuid::new_v4()),
                name: "Mia".into(),
                system_prompt: "You are Mia.".into(),
                tip_personality: None,
                art_metadata: serde_json::json!({}),
                phases: Vec::new(),
            },
            instance: PersonaInstance {
                id: instance_id,
                genome_id: Some(Uuid::new_v4()),
                owner_uid: owner,
                status: "active".into(),
            },
            items: vec![],
        }
    }

    fn window_test_affinity(
        session_id: Uuid,
        user_id: Uuid,
        instance_id: Uuid,
    ) -> eros_engine_core::affinity::Affinity {
        let now = chrono::Utc::now();
        eros_engine_core::affinity::Affinity {
            id: Uuid::new_v4(),
            session_id,
            user_id,
            instance_id,
            warmth: 0.4,
            trust: 0.3,
            intrigue: 0.2,
            intimacy: 0.2,
            patience: 0.2,
            tension: 0.3,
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

    /// The default `history_rows` sends the current turn plus the previous
    /// exchange (the seeded shape below alternates strictly, so that exchange is
    /// 2 rows). Twelve rows are seeded, six alternating assistant/user
    /// exchanges, so the fetch is provably wider than what survives selection.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_default_window_is_the_previous_exchange_and_the_current_row(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;

        // Twelve rows, strictly alternating starting on "assistant" so the
        // history ends on the "user" current turn: a0,u0,a1,u1,...,a5,u5.
        // Each assistant row carries two sentences so the leading-sentence
        // strip never empties it out.
        //
        // a4's content is deliberately made byte-identical to a5's (the
        // OUTSIDE-window copy vs. the INSIDE-window copy — a5 is the
        // assistant reply kept by the window, a4 is not). This pins the
        // ordering requirement: under the correct order (select, then
        // cancel) a4 is never selected, so cancellation never sees the
        // duplicate and a5 survives untouched. Under the wrong order
        // (cancel, then select) both a4 and a5 would be dropped as a
        // duplicate pair before selection ever runs, and an older row
        // would fill the freed budget slot instead — different content at
        // the same position, caught by the assertion below.
        let mut user_message_ids = Vec::with_capacity(6);
        for i in 0..6i64 {
            let assistant_content = if i == 4 {
                "唔。这是第5轮回复，够长不会被吃空。".to_string()
            } else {
                format!("唔。这是第{i}轮回复，够长不会被吃空。")
            };
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'assistant', $2, now() + make_interval(secs => $3::float8))",
            )
            .bind(session_id)
            .bind(assistant_content)
            .bind((2 * i) as f64)
            .execute(&pool)
            .await
            .unwrap();
            let uid = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() + make_interval(secs => $3::float8)) \
                 RETURNING id",
            )
            .bind(session_id)
            .bind(format!("第{i}轮用户消息"))
            .bind((2 * i + 1) as f64)
            .fetch_one(&pool)
            .await
            .unwrap();
            user_message_ids.push(uid);
        }
        let user_message_id = *user_message_ids.last().unwrap();

        let state = crate::routes::companion::test_state(pool.clone());
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "第5轮用户消息".into(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                // MemoryScope::None ⇒ no Voyage call: this test is about the
                // history window, not memory recall.
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 12,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };

        let (req, _tags) = build_reply_request(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &crate::prompt::NowContext::default(),
            false,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");

        // system + 3: the current turn plus the previous exchange (its user
        // message and the assistant's reply to it). Without the window this
        // would carry all 12 seeded rows plus system.
        //
        // NOTE: this length assertion alone does NOT discriminate the
        // select/cancel ordering — cancel_echo drops every occurrence of a
        // duplicate group when neither copy is the current turn, so the
        // wrong order still ends up selecting exactly 3 rows (just a
        // different 3, reaching one row further back to fill the budget
        // freed by dropping a4+a5 before selection ever runs). It stays
        // here as a sanity check; the assertion on req.messages[2] below is
        // the one that actually pins the order (verified by temporarily
        // swapping select_window and apply_echo_cancellation and watching
        // this test fail — see the fix report).
        assert_eq!(
            req.messages.len(),
            4,
            "the default window is system + current turn + previous exchange: {:?}",
            req.messages
        );
        assert_eq!(req.messages[0].role, "system");
        assert_eq!(
            req.messages[1].content, "第4轮用户消息",
            "the previous exchange's user message"
        );
        // This is the load-bearing assertion for the ordering requirement
        // (spec §4.6: select_window, then apply_echo_cancellation) AND for
        // the leading-sentence strip (spec §4.3):
        // - Correct order: select_window picks a5 by identity (it is
        //   "inside" the surviving window); a4 — the byte-identical
        //   "outside" copy — was never selected, so cancellation sees no
        //   duplicate and a5's STRIPPED text survives untouched.
        // - Wrong order: cancellation would see both a4 and a5 as one
        //   duplicate group with neither being the current turn, drop BOTH,
        //   and selection would then reach one row further back (to the
        //   earlier user row "第3轮用户消息") to fill the freed slot —
        //   different content at this position.
        // - strip=false (the leading-sentence strip skipped): this position
        //   would carry the "唔。" prefix instead of the stripped text.
        assert_eq!(
            req.messages[2].content, "这是第5轮回复，够长不会被吃空。",
            "the previous exchange's assistant reply, selected by identity \
             (not dropped as a duplicate) and stripped of its leading \
             sentence: {:?}",
            req.messages
        );
        assert_eq!(
            req.messages.last().unwrap().content,
            "第5轮用户消息",
            "the current turn must be the newest injected message"
        );
    }

    /// The user's clock and holiday window reach `[now]` through
    /// `build_reply_request` (spec 2026-09-26 §5).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_users_now_context_reaches_the_system_prompt(pool: sqlx::PgPool) {
        use chrono::TimeZone;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let user_message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', '中秋快乐') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = crate::routes::companion::test_state(pool.clone());
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "中秋快乐".into(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            // No persona timezone ⇒ the persona clock falls back to the user's.
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 1,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let locale = crate::holiday::UserLocale::resolve(Some("Asia/Taipei"), Some("TW"), None);
        let now = crate::prompt::NowContext::for_user(
            &locale,
            chrono::Utc.with_ymd_and_hms(2026, 9, 24, 20, 0, 0).unwrap(),
        );

        let (req, _tags) = build_reply_request(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &now,
            false,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");

        let system = &req.messages[0].content;
        assert!(system.contains("现在你当地时间是 2026-09-25"), "{system}");
        assert!(
            system.contains("对方那边今天是中秋节、Mid-Autumn Festival"),
            "{system}"
        );
    }

    // ─── `[tasks.chat_companion] styles` ──────────────────────────────────

    const STYLED: &str = "[tasks.chat_companion]\nmodel = \"x/y\"\nstyles = [\n\
         { tones = [\"default\", \"emotional\"], text = \"手机聊天\" },\n\
         { tones = [\"mean\"], text = \"冷\" },\n]\n";

    fn config_state(pool: &PgPool, toml: &str) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(toml).unwrap(),
        );
        state
    }

    /// A 1:1 session and its driving row. The row is empty, so no request
    /// built on it makes an embedding call.
    async fn styled_turn(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, owner).await;
        let session_id = make_session(pool, owner, Some(instance_id)).await;
        let user_message_id = emotional_row(pool, session_id, "user", "", 0.0, None).await;
        (owner, instance_id, session_id, user_message_id)
    }

    /// The system prompt of the request `tone` selects for a turn of
    /// `styled_turn`, at one fixed clock.
    async fn styled_system(
        state: &AppState,
        turn: (Uuid, Uuid, Uuid, Uuid),
        tone: eros_engine_core::tone::Tone,
        group: Option<&crate::pipeline::group::GroupSpeakerView>,
    ) -> String {
        turn_system(state, turn, tone, group, |_| {}).await
    }

    /// `styled_system`, on a turn `tweak` has changed: its card, its
    /// affinity, its scope.
    async fn turn_system(
        state: &AppState,
        (owner, instance_id, session_id, user_message_id): (Uuid, Uuid, Uuid, Uuid),
        tone: eros_engine_core::tone::Tone,
        group: Option<&crate::pipeline::group::GroupSpeakerView>,
        tweak: impl FnOnce(&mut DecisionInput),
    ) -> String {
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let mut input = DecisionInput {
            event: Event::UserMessage {
                content: String::new(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::default(),
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 1,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        tweak(&mut input);
        let now = crate::prompt::NowContext {
            now: relationship_turn_now(),
            user_timezone: Some(chrono_tz::Asia::Taipei),
            ..Default::default()
        };
        let facts = TurnFacts::default();
        let built = match tone {
            tone if tone.on_emotional_template() => {
                build_emotional_reply_request(
                    state,
                    &input,
                    &plan,
                    session_id,
                    owner,
                    instance_id,
                    user_message_id,
                    &now,
                    &facts,
                    tone,
                )
                .await
            }
            _ => {
                build_reply_request_with(
                    state,
                    &input,
                    &plan,
                    session_id,
                    owner,
                    instance_id,
                    user_message_id,
                    &now,
                    false,
                    &facts,
                    group,
                    tone,
                    true,
                )
                .await
            }
        };
        let (req, _tags) = built.expect("the reply request builds");
        req.messages[0].content.clone()
    }

    fn output_line(system: &str) -> &str {
        system
            .lines()
            .find(|l| l.starts_with("[output]"))
            .expect("the prompt has an [output] line")
    }

    fn reply_length_line(system: &str) -> &str {
        system
            .lines()
            .skip_while(|l| *l != "[reply_length]")
            .nth(1)
            .expect("the prompt has a [reply_length] line")
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_default_reply_carries_its_style_after_the_output_line(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        seed_limits(&pool, turn.2, turn.0, &["不要叫他宝宝"]).await;
        let system = styled_system(
            &config_state(&pool, STYLED),
            turn,
            eros_engine_core::tone::Tone::Default,
            None,
        )
        .await;
        let output = output_line(&system);
        assert!(
            system.contains(&format!("{output}\n手机聊天\n\n[limits]")),
            "{system}"
        );
        assert!(!system.contains('冷'), "{system}");
        assert!(!reply_length_line(&system).contains("最多 "), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emotional_reply_carries_its_style(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let system = styled_system(
            &config_state(&pool, STYLED),
            turn,
            eros_engine_core::tone::Tone::Emotional,
            None,
        )
        .await;
        let output = output_line(&system);
        assert!(system.ends_with(&format!("{output}\n手机聊天")), "{system}");
        assert!(system.contains("[reply_length]\n不超过 40 字"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_tone_without_an_entry_is_untouched(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let tone = eros_engine_core::tone::Tone::Focused;
        let styled = styled_system(&config_state(&pool, STYLED), turn, tone, None).await;
        let plain = config_state(&pool, "[tasks.chat_companion]\nmodel = \"x/y\"\n");
        assert_eq!(styled, styled_system(&plain, turn, tone, None).await);
        assert!(
            styled.contains("[reply_length]\n最多 1 句，不超过 40 字"),
            "{styled}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_is_not_styled(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let (owner, _, member, _) = turn;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let driving = emotional_row(&pool, group, "user", "", 0.0, None).await;
        let view = crate::pipeline::group::GroupSpeakerView {
            group_session_id: group,
            speaker_session_id: member,
            names: std::collections::HashMap::from([(member, "小美".to_string())]),
            block: "\n\n[群聊]\nTEST-BLOCK".to_string(),
            reactions: String::new(),
        };
        let every_tone = "[tasks.chat_companion]\nmodel = \"x/y\"\nstyles = [{ text = \"ALL\" }]\n";
        let system = styled_system(
            &config_state(&pool, every_tone),
            (turn.0, turn.1, turn.2, driving),
            eros_engine_core::tone::Tone::Default,
            Some(&view),
        )
        .await;
        assert!(system.ends_with("[群聊]\nTEST-BLOCK"), "{system}");
        assert!(!system.contains("ALL"), "{system}");
        assert!(reply_length_line(&system).contains("最多 "), "{system}");
    }

    // ─── a card's phases (spec 2026-12-30-phases-and-card-2-0-design.md) ───

    const PLAIN: &str = "[tasks.chat_companion]\nmodel = \"x/y\"\n";
    const ALL_TONES: [eros_engine_core::tone::Tone; 6] = {
        use eros_engine_core::tone::Tone;
        [
            Tone::Default,
            Tone::Emotional,
            Tone::Focused,
            Tone::Erotic,
            Tone::Mean,
            Tone::Drowsy,
        ]
    };

    fn phases_of(card: serde_json::Value) -> Vec<eros_engine_core::phase::Phase> {
        eros_engine_core::phase::parse(&card).unwrap()
    }

    /// An early phase (bond tier 2 and under) and a close one (tier 4 and up).
    fn early_and_close() -> Vec<eros_engine_core::phase::Phase> {
        phases_of(serde_json::json!([
            { "when": { "bond_tier_max": 2 },
              "beats": [ { "at": "guidance", "text": "EARLY" } ] },
            { "when": { "bond_tier_min": 4 },
              "beats": [ { "at": "backstory", "text": "CLOSE-B" },
                         { "at": "guidance",  "text": "CLOSE-G" },
                         { "at": "length",    "text": "CLOSE-L" } ] }
        ]))
    }

    /// One phase with `when` and one `guidance` beat saying `text`.
    fn guided(when: serde_json::Value, text: &str) -> serde_json::Value {
        serde_json::json!({ "when": when, "beats": [{ "at": "guidance", "text": text }] })
    }

    /// Bond tier 4, the middle of it.
    fn close(input: &mut DecisionInput) {
        input.affinity.trust = 0.7;
        input.affinity.intrigue = 0.7;
        assert_eq!(input.affinity.bond_tier_signed(), 4);
    }

    /// Bond tier 1.
    fn early(input: &mut DecisionInput) {
        input.affinity.trust = 0.05;
        input.affinity.intrigue = 0.05;
        assert_eq!(input.affinity.bond_tier_signed(), 1);
    }

    fn scoped(input: &mut DecisionInput, scope: AffinityScope) {
        let Event::UserMessage { affinity_scope, .. } = &mut input.event else {
            unreachable!()
        };
        *affinity_scope = scope;
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_card_without_phases_builds_the_same_prompt(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, STYLED);
        for tone in ALL_TONES {
            let plain = styled_system(&state, turn, tone, None).await;
            let never = turn_system(&state, turn, tone, None, |input| {
                input.persona.genome.phases = phases_of(serde_json::json!([guided(
                    serde_json::json!({ "bond_tier_min": 5 }),
                    "NEVER"
                )]));
            })
            .await;
            assert_eq!(plain, never, "{tone:?}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_matching_phase_is_placed_in_all_three_positions(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        seed_limits(&pool, turn.2, turn.0, &["不要叫他宝宝"]).await;
        let system = turn_system(
            &config_state(&pool, PLAIN),
            turn,
            eros_engine_core::tone::Tone::Default,
            None,
            |input| {
                input.persona.genome.phases = early_and_close();
                close(input);
            },
        )
        .await;
        assert!(system.contains("CLOSE-B\n\n[speech_style]"), "{system}");
        assert!(
            system.contains("[additional_guidance]\n- CLOSE-G\n"),
            "{system}"
        );
        assert!(!system.contains("[reply_length]"), "{system}");
        assert!(!system.contains("最多 "), "{system}");
        let output = output_line(&system);
        assert!(
            system.contains(&format!("{output}\nCLOSE-L\n\n[limits]")),
            "{system}"
        );
        assert!(!system.contains("EARLY"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_phase_that_stops_matching_stops_injecting(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, PLAIN);
        let tone = eros_engine_core::tone::Tone::Default;
        let system = turn_system(&state, turn, tone, None, |input| {
            input.persona.genome.phases = early_and_close();
            early(input);
        })
        .await;
        assert!(
            system.contains("[additional_guidance]\n- EARLY\n"),
            "{system}"
        );
        assert!(!system.contains("CLOSE-"), "{system}");
        assert!(reply_length_line(&system).contains("最多 "), "{system}");

        // Tier 3 is neither phase's: the prompt is the card's without phases.
        let between = turn_system(&state, turn, tone, None, |input| {
            input.persona.genome.phases = early_and_close();
            input.affinity.trust = 0.5;
            input.affinity.intrigue = 0.5;
        })
        .await;
        let plain = turn_system(&state, turn, tone, None, |input| {
            input.affinity.trust = 0.5;
            input.affinity.intrigue = 0.5;
        })
        .await;
        assert_eq!(between, plain);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn phases_reach_every_tone(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, PLAIN);
        for tone in ALL_TONES {
            let system = turn_system(&state, turn, tone, None, |input| {
                input.persona.genome.phases = early_and_close();
                close(input);
            })
            .await;
            assert!(
                system.contains("CLOSE-B\n\n[speech_style]"),
                "{tone:?}: {system}"
            );
            assert!(system.contains("- CLOSE-G\n"), "{tone:?}: {system}");
            assert!(!system.contains("[reply_length]"), "{tone:?}: {system}");
            let output = output_line(&system);
            assert!(
                system.contains(&format!("{output}\nCLOSE-L")),
                "{tone:?}: {system}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_reads_no_phase(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let (owner, _, member, _) = turn;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let driving = emotional_row(&pool, group, "user", "", 0.0, None).await;
        let view = crate::pipeline::group::GroupSpeakerView {
            group_session_id: group,
            speaker_session_id: member,
            names: std::collections::HashMap::from([(member, "小美".to_string())]),
            block: "\n\n[群聊]\nTEST-BLOCK".to_string(),
            reactions: String::new(),
        };
        let state = config_state(&pool, PLAIN);
        let seat = (turn.0, turn.1, turn.2, driving);
        let tone = eros_engine_core::tone::Tone::Default;
        let phased = turn_system(&state, seat, tone, Some(&view), |input| {
            input.persona.genome.phases = phases_of(serde_json::json!([
                { "when": { "bond_tier_min": 4, "fame_max": 1 },
                  "beats": [ { "at": "backstory", "text": "CLOSE-B" },
                             { "at": "guidance",  "text": "CLOSE-G" },
                             { "at": "length",    "text": "CLOSE-L" } ] }
            ]));
            close(input);
        })
        .await;
        assert!(!phased.contains("CLOSE-"), "{phased}");
        assert_eq!(
            phased,
            turn_system(&state, seat, tone, Some(&view), close).await
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_deployments_style_comes_before_the_cards_length(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, STYLED);
        for tone in [
            eros_engine_core::tone::Tone::Default,
            eros_engine_core::tone::Tone::Emotional,
        ] {
            let system = turn_system(&state, turn, tone, None, |input| {
                input.persona.genome.phases = early_and_close();
                close(input);
            })
            .await;
            let output = output_line(&system);
            assert!(
                system.contains(&format!("{output}\n手机聊天\nCLOSE-L")),
                "{tone:?}: {system}"
            );
            assert!(!system.contains("[reply_length]"), "{tone:?}: {system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_incompatible_pair_never_matches_a_chemistry_phase(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, PLAIN);
        let tone = eros_engine_core::tone::Tone::Default;
        let card = || {
            phases_of(serde_json::json!([
                guided(serde_json::json!({ "chem_tier_min": 4 }), "CHEM-HIGH"),
                guided(
                    serde_json::json!({ "chem_tier_max": 1, "chem_max": 0 }),
                    "CHEM-NONE"
                ),
            ]))
        };
        let hot = |input: &mut DecisionInput| {
            input.persona.genome.phases = card();
            input.affinity.intimacy = 0.95;
            input.affinity.tension = 0.95;
        };
        let apart = turn_system(&state, turn, tone, None, |input| {
            hot(input);
            scoped(input, AffinityScope::bond());
        })
        .await;
        assert!(!apart.contains("CHEM-HIGH"), "{apart}");
        assert!(apart.contains("- CHEM-NONE"), "{apart}");

        let together = turn_system(&state, turn, tone, None, |input| {
            hot(input);
            scoped(input, AffinityScope::full());
        })
        .await;
        assert!(together.contains("- CHEM-HIGH"), "{together}");
        assert!(!together.contains("CHEM-NONE"), "{together}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn fame_reads_zero_without_a_row(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, PLAIN);
        let card = |input: &mut DecisionInput| {
            input.persona.genome.phases = phases_of(serde_json::json!([
                guided(serde_json::json!({ "fame_max": 0 }), "FAME-0"),
                guided(serde_json::json!({ "fame_min": 0.01 }), "FAME-UP"),
            ]));
        };
        for tone in [
            eros_engine_core::tone::Tone::Default,
            eros_engine_core::tone::Tone::Emotional,
        ] {
            let system = turn_system(&state, turn, tone, None, card).await;
            assert!(system.contains("- FAME-0"), "{tone:?}: {system}");
            assert!(!system.contains("FAME-UP"), "{tone:?}: {system}");
        }

        sqlx::query("INSERT INTO engine.user_metadata (user_id, fame) VALUES ($1, 0.5)")
            .bind(turn.0)
            .execute(&pool)
            .await
            .unwrap();
        for tone in [
            eros_engine_core::tone::Tone::Default,
            eros_engine_core::tone::Tone::Emotional,
        ] {
            let system = turn_system(&state, turn, tone, None, card).await;
            assert!(system.contains("- FAME-UP"), "{tone:?}: {system}");
            assert!(!system.contains("FAME-0"), "{tone:?}: {system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_status_phase_follows_the_status(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, PLAIN);
        let tone = eros_engine_core::tone::Tone::Default;
        let card = || {
            phases_of(serde_json::json!([guided(
                serde_json::json!({ "status": ["ex"] }),
                "AS-EX"
            )]))
        };
        let before = turn_system(&state, turn, tone, None, |input| {
            input.persona.genome.phases = card();
        })
        .await;
        assert!(!before.contains("AS-EX"), "{before}");
        let after = turn_system(&state, turn, tone, None, |input| {
            input.persona.genome.phases = card();
            input.affinity.relationship.status =
                eros_engine_core::relationship::RelationshipStatus::Ex;
        })
        .await;
        assert!(after.contains("- AS-EX"), "{after}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_goodwill_phase_follows_goodwill(pool: PgPool) {
        let turn = styled_turn(&pool).await;
        let state = config_state(&pool, PLAIN);
        let tone = eros_engine_core::tone::Tone::Default;
        let card = || {
            phases_of(serde_json::json!([guided(
                serde_json::json!({ "goodwill_min": 0.2 }),
                "LIKED"
            )]))
        };
        let cool = turn_system(&state, turn, tone, None, |input| {
            input.persona.genome.phases = card();
            input.affinity.goodwill = 0.19;
        })
        .await;
        assert!(!cool.contains("LIKED"), "{cool}");
        let warm = turn_system(&state, turn, tone, None, |input| {
            input.persona.genome.phases = card();
            input.affinity.goodwill = 0.2;
        })
        .await;
        assert!(warm.contains("- LIKED"), "{warm}");
    }

    /// A group turn reads the group transcript (bounded to this turn), seen
    /// from the speaker: its own lines as `assistant`, everyone else's as
    /// labelled `user` lines, and the `[群聊]` block closing the system prompt.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn build_reply_request_with_renders_the_group_view(pool: sqlx::PgPool) {
        use crate::pipeline::group::GroupSpeakerView;
        use std::collections::HashMap;

        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let member = make_session(&pool, owner, Some(instance_id)).await;
        let other_instance = seed_persona_instance(&pool, owner).await;
        let other = make_session(&pool, owner, Some(other_instance)).await;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();

        async fn row(
            pool: &sqlx::PgPool,
            group: Uuid,
            role: &str,
            content: &str,
            secs: f64,
            user_message_id: Option<Uuid>,
            speaker: Option<Uuid>,
        ) -> Uuid {
            sqlx::query_scalar(
                "INSERT INTO engine.chat_messages \
                   (session_id, role, content, sent_at, user_message_id, speaker_session_id) \
                 VALUES ($1, $2, $3, now() + make_interval(secs => $4::float8), $5, $6) \
                 RETURNING id",
            )
            .bind(group)
            .bind(role)
            .bind(content)
            .bind(secs)
            .bind(user_message_id)
            .bind(speaker)
            .fetch_one(pool)
            .await
            .unwrap()
        }
        let u1 = row(&pool, group, "user", "早", 0.0, None, None).await;
        row(
            &pool,
            group,
            "assistant",
            "早呀",
            1.0,
            Some(u1),
            Some(member),
        )
        .await;
        let u2 = row(&pool, group, "user", "去哪爬", 2.0, None, None).await;
        row(
            &pool,
            group,
            "assistant",
            "我想去香山",
            3.0,
            Some(u2),
            Some(other),
        )
        .await;

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.config.chat_noise_cancellation_disabled = true;
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "去哪爬".into(),
                message_id: u2,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(member, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 2,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let view = GroupSpeakerView {
            group_session_id: group,
            speaker_session_id: member,
            names: HashMap::from([(member, "小美".to_string()), (other, "阿哲".to_string())]),
            block: "\n\n[群聊]\nTEST-BLOCK".to_string(),
            reactions: String::new(),
        };

        let (req, _tags) = build_reply_request_with(
            &state,
            &input,
            &plan,
            member,
            owner,
            instance_id,
            u2,
            &crate::prompt::NowContext::default(),
            false,
            &TurnFacts::default(),
            Some(&view),
            eros_engine_core::tone::Tone::Default,
            true,
        )
        .await
        .expect("build_reply_request_with succeeds");

        assert!(
            req.messages[0].content.ends_with("[群聊]\nTEST-BLOCK"),
            "{}",
            req.messages[0].content
        );
        let rest: Vec<(&str, &str)> = req.messages[1..]
            .iter()
            .map(|m| (m.role.as_str(), m.content.as_str()))
            .collect();
        assert_eq!(
            rest,
            vec![
                ("user", "用户：早"),
                ("assistant", "早呀"),
                ("user", "用户：去哪爬"),
                ("user", "阿哲：我想去香山"),
            ]
        );
    }

    /// A group speaker's `[reactions]` fragment is the one her view carries,
    /// placed before the `[群聊]` block; `render_reactions = false` reads no
    /// 1:1 reactions for her (spec 2026-12-07-group-seven-members-and-group-
    /// chat-reaction-design.md §9).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn build_reply_request_with_renders_the_group_reactions(pool: sqlx::PgPool) {
        use crate::pipeline::group::GroupSpeakerView;
        use std::collections::HashMap;

        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let member = make_session(&pool, owner, Some(instance_id)).await;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let u1: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', '早') RETURNING id",
        )
        .bind(group)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.config.chat_noise_cancellation_disabled = true;
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "早".into(),
                message_id: u1,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(member, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 1,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let system = |reactions: &str| {
            let (state, input, plan) = (&state, &input, &plan);
            let view = GroupSpeakerView {
                group_session_id: group,
                speaker_session_id: member,
                names: HashMap::from([(member, "小美".to_string())]),
                block: "\n\n[群聊]\nTEST-BLOCK".to_string(),
                reactions: reactions.to_string(),
            };
            async move {
                let (req, _tags) = build_reply_request_with(
                    state,
                    input,
                    plan,
                    member,
                    owner,
                    instance_id,
                    u1,
                    &crate::prompt::NowContext::default(),
                    false,
                    &TurnFacts::default(),
                    Some(&view),
                    eros_engine_core::tone::Tone::Default,
                    true,
                )
                .await
                .expect("build_reply_request_with succeeds");
                req.messages[0].content.clone()
            }
        };

        let fragment = "\n\n[reactions]\n对方说的「早」，小美回了 ❤️";
        let with = system(fragment).await;
        assert_eq!(with.matches("[reactions]").count(), 1, "{with}");
        assert!(with.contains(fragment), "{with}");
        assert!(
            with.ends_with(&format!("{fragment}\n\n[群聊]\nTEST-BLOCK")),
            "the fragment sits right before the [群聊] block: {with}"
        );
        let without = system("").await;
        assert!(!without.contains("[reactions]"), "{without}");
    }

    /// `CHAT_NOISE_CANCELLATION_DISABLED` must reach the actual wiring, not
    /// just `model_facing_history`'s `strip` parameter in isolation
    /// (`strip_false_leaves_assistant_rows_whole` already pins that in
    /// unit): with the flag on, `build_reply_request` must skip BOTH the
    /// leading-sentence strip and the `history_rows` window, which would
    /// otherwise narrow the injection to 3. This is the rollback path that
    /// does not need a rebuild, so it has to be known-working, not just
    /// assumed from the unit-level test.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn chat_noise_cancellation_disabled_bypasses_strip_and_history_rows(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;

        // Same twelve-row shape as the default-window test, but with no duplicate
        // content — this test is about the flag bypassing strip + window,
        // not about echo cancellation.
        let mut user_message_ids = Vec::with_capacity(6);
        for i in 0..6i64 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'assistant', $2, now() + make_interval(secs => $3::float8))",
            )
            .bind(session_id)
            .bind(format!("唔。这是第{i}轮回复，够长不会被吃空。"))
            .bind((2 * i) as f64)
            .execute(&pool)
            .await
            .unwrap();
            let uid = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() + make_interval(secs => $3::float8)) \
                 RETURNING id",
            )
            .bind(session_id)
            .bind(format!("第{i}轮用户消息"))
            .bind((2 * i + 1) as f64)
            .fetch_one(&pool)
            .await
            .unwrap();
            user_message_ids.push(uid);
        }
        let user_message_id = *user_message_ids.last().unwrap();

        let mut state = crate::routes::companion::test_state(pool.clone());
        state.config.chat_noise_cancellation_disabled = true;
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            // Plan-carried outfit (spec §3.5): never part of what the flag
            // turns off, so it must survive even with the flag on.
            clothing: Some("米色开衫".into()),
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "第5轮用户消息".into(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 12,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };

        let (req, _tags) = build_reply_request(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &crate::prompt::NowContext::default(),
            false,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");

        // system + all 12 seeded rows — the window never ran, which would
        // otherwise narrow this to system + 3.
        assert_eq!(
            req.messages.len(),
            13,
            "CHAT_NOISE_CANCELLATION_DISABLED must skip the window entirely: {:?}",
            req.messages
        );
        // The first injected row (a0, chronologically oldest) must still
        // carry its leading sentence — the strip must not have run either.
        assert_eq!(req.messages[1].role, "assistant");
        assert_eq!(
            req.messages[1].content, "唔。这是第0轮回复，够长不会被吃空。",
            "CHAT_NOISE_CANCELLATION_DISABLED must skip the leading-sentence \
             strip: {:?}",
            req.messages
        );

        // The outfit line is plan-carried (ActionPlan.clothing), so the flag
        // leaves it in (spec §3.5).
        assert_eq!(req.messages[0].role, "system");
        let system_prompt = &req.messages[0].content;
        assert!(
            system_prompt.contains("- 此刻的穿着：米色开衫"),
            "a plan-carried outfit line must survive \
             CHAT_NOISE_CANCELLATION_DISABLED: {system_prompt:?}",
        );
    }

    // ─── The carried outfit (spec 2026-11-28-wardrobe-steward-design.md
    // §5.3, §6) ──

    /// The reply prompt's outfit line, as it renders `clothing`.
    fn outfit_line(clothing: &str) -> String {
        format!("- 此刻的穿着：{clothing}")
    }

    /// The `sent_at` of a carried-outfit turn's user message.
    fn outfit_moment() -> chrono::DateTime<chrono::Utc> {
        "2026-11-01T12:00:00Z".parse().unwrap()
    }

    /// A test state with the image composer configured, and the wardrobe
    /// steward on when `steward`.
    fn outfit_state(pool: PgPool, steward: bool) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                "[tasks.chat_companion]\nmodel = \"m\"\n\
                 [tasks.chat_image_prompt_compose]\nmodel = \"composer\"\nfilter_prompt = \"COMPOSE\"\n{}",
                if steward {
                    "[tasks.pde_wardrobe]\nmodel = \"steward\"\nfilter_prompt = \"DRESS\"\n"
                } else {
                    ""
                }
            ))
            .unwrap(),
        );
        state
    }

    /// The rows of a carried-outfit turn.
    struct OutfitTurn {
        owner: Uuid,
        instance_id: Uuid,
        session_id: Uuid,
        user_message_id: Uuid,
    }

    /// A seeded instance and session, its user message `在干嘛` sent at
    /// [`outfit_moment`], and, for each `(minutes, clothing, source)` of
    /// `pictures`, what a picture of hers that many minutes before the moment
    /// (after it when negative), dressed by `source` when given, leaves in the
    /// scene state.
    async fn outfit_turn(pool: &PgPool, pictures: &[(i64, &str, Option<&str>)]) -> OutfitTurn {
        let worn: Vec<_> = pictures.iter().map(|&(m, c, s)| (m, c, s, None)).collect();
        outfit_turn_worn(pool, &worn).await
    }

    /// [`outfit_turn`] with a fourth element per picture: its `wear` when
    /// given. The pictures are applied oldest first, so the scene state ends
    /// as they would have left it.
    async fn outfit_turn_worn(
        pool: &PgPool,
        pictures: &[(i64, &str, Option<&str>, Option<&str>)],
    ) -> OutfitTurn {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, owner).await;
        let session_id = make_session(pool, owner, Some(instance_id)).await;
        let user_message_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, 'user', '在干嘛', $2) RETURNING id",
        )
        .bind(session_id)
        .bind(outfit_moment())
        .fetch_one(pool)
        .await
        .unwrap();
        let mut oldest_first = pictures.to_vec();
        oldest_first.sort_by_key(|&(minutes, ..)| std::cmp::Reverse(minutes));
        for (minutes, clothing, source, wear) in oldest_first {
            crate::pipeline::scene::test_support::seed_picture(
                pool,
                instance_id,
                clothing,
                source,
                wear,
                outfit_moment() - chrono::Duration::minutes(minutes),
            )
            .await;
        }
        OutfitTurn {
            owner,
            instance_id,
            session_id,
            user_message_id,
        }
    }

    /// The system prompt of `turn`'s default reply request, the plan dressed
    /// in `clothing`, answering `driving`, at [`outfit_moment`].
    async fn outfit_prompt(
        state: &AppState,
        turn: &OutfitTurn,
        clothing: Option<&str>,
        driving: Uuid,
    ) -> String {
        outfit_prompt_with(state, turn, clothing, driving, &TurnFacts::default()).await
    }

    /// What the scene state held before `turn`, read as the turn's entrance
    /// reads it, answering `driving` (none when nil) at [`outfit_moment`].
    async fn outfit_before(
        pool: &PgPool,
        turn: &OutfitTurn,
        driving: Uuid,
    ) -> eros_engine_store::scene_state::SceneBefore {
        eros_engine_store::scene_state::SceneStateRepo { pool }
            .before(
                turn.instance_id,
                (!driving.is_nil()).then_some(driving),
                outfit_moment(),
            )
            .await
            .unwrap()
    }

    /// [`outfit_prompt`] with the turn's `facts` passed through, `before`
    /// read from the scene state.
    async fn outfit_prompt_with(
        state: &AppState,
        turn: &OutfitTurn,
        clothing: Option<&str>,
        driving: Uuid,
        facts: &TurnFacts,
    ) -> String {
        let facts = &TurnFacts {
            before: outfit_before(&state.pool, turn, driving).await,
            ..facts.clone()
        };
        let (mut plan, input) = anchored_window_input(
            turn.session_id,
            turn.owner,
            turn.instance_id,
            turn.user_message_id,
            "在干嘛",
        );
        plan.clothing = clothing.map(str::to_string);
        let now = crate::prompt::NowContext {
            now: outfit_moment(),
            ..Default::default()
        };
        let (req, _tags) = build_reply_request(
            state,
            &input,
            &plan,
            turn.session_id,
            turn.owner,
            turn.instance_id,
            driving,
            &now,
            false,
            facts,
        )
        .await
        .expect("build_reply_request succeeds");
        req.messages[0].content.clone()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_steward_outfit_is_carried_for_45_minutes(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(10, "毛衣", Some("steward"))]).await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(p.contains(&outfit_line("毛衣")), "{p}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_carried_outfit_lapses(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(46, "毛衣", Some("steward"))]).await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(!p.contains("此刻的穿着"), "{p}");
    }

    /// The read stops at the turn's moment: a picture created after the
    /// driving message was sent is not this turn's to carry.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_picture_after_the_moment_is_not_carried(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(-1, "毛衣", Some("steward"))]).await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(!p.contains("此刻的穿着"), "{p}");
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2, §6.7: an
    /// event picture the engine dressed sits over her outfit and does not end
    /// it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_picture_does_not_end_the_carried_outfit(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        // The row holds 毛衣 by the steward, 20 minutes old; an engine-dressed
        // water picture 5 minutes ago wrote nothing.
        let turn = outfit_turn(
            &pool,
            &[
                (20, "毛衣", Some("steward")),
                (5, "Bandeau bikini", Some("engine")),
            ],
        )
        .await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(p.contains("毛衣"), "{p}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_row_without_source_is_not_carried(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(10, "毛衣", None)]).await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(!p.contains("此刻的穿着"), "{p}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn this_turns_outfit_wins_over_the_carried_one(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(10, "毛衣", Some("steward"))]).await;
        let p = outfit_prompt(&state, &turn, Some("红色旗袍"), turn.user_message_id).await;
        assert!(p.contains(&outfit_line("红色旗袍")), "{p}");
        assert!(!p.contains("毛衣"), "{p}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn nothing_is_carried_with_the_steward_off(pool: PgPool) {
        let state = outfit_state(pool.clone(), false);
        let turn = outfit_turn(&pool, &[(10, "毛衣", Some("steward"))]).await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(!p.contains("此刻的穿着"), "{p}");
    }

    /// Spec 2026-12-01-ask-wear-design.md §9: a picture with `wear` is carried
    /// whoever dressed it, with the steward on or off.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_worn_ask_is_carried_with_the_steward_on_and_off(pool: PgPool) {
        let turn = outfit_turn_worn(&pool, &[(10, "女仆装", Some("engine"), Some("maid"))]).await;
        for steward in [true, false] {
            let state = outfit_state(pool.clone(), steward);
            let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
            assert!(p.contains(&outfit_line("女仆装")), "steward {steward}: {p}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_worn_ask_lapses(pool: PgPool) {
        let state = outfit_state(pool.clone(), false);
        let turn = outfit_turn_worn(&pool, &[(46, "女仆装", Some("engine"), Some("maid"))]).await;
        let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
        assert!(!p.contains("此刻的穿着"), "{p}");
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §6.2, §6.7: a
    /// newer picture without `wear` that the engine dressed for an event does
    /// not end the asked outfit.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_picture_does_not_end_the_asked_outfit(pool: PgPool) {
        let turn = outfit_turn_worn(
            &pool,
            &[
                (20, "女仆装", Some("engine"), Some("maid")),
                (5, "Halter bikini", Some("engine"), None),
            ],
        )
        .await;
        for steward in [true, false] {
            let state = outfit_state(pool.clone(), steward);
            let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
            assert!(p.contains(&outfit_line("女仆装")), "steward {steward}: {p}");
        }
    }

    /// A `wear` row whose slot was empty is the last picture: it carries
    /// nothing and ends the outfit before it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_wear_row_ends_the_outfit_before_it(pool: PgPool) {
        let turn = outfit_turn_worn(
            &pool,
            &[
                (20, "女仆装", Some("engine"), Some("maid")),
                (5, "", None, Some("favorite")),
            ],
        )
        .await;
        for steward in [true, false] {
            let state = outfit_state(pool.clone(), steward);
            let p = outfit_prompt(&state, &turn, None, turn.user_message_id).await;
            assert!(!p.contains("此刻的穿着"), "steward {steward}: {p}");
        }
    }

    /// The empty slot is the carry's own answer, not only a line the prompt
    /// leaves out: nothing is read as an outfit.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_wear_row_is_carried_as_nothing(pool: PgPool) {
        let turn = outfit_turn_worn(&pool, &[(5, "", None, Some("favorite"))]).await;
        let facts = TurnFacts {
            before: outfit_before(&pool, &turn, turn.user_message_id).await,
            ..Default::default()
        };
        assert!(facts.before.outfit.is_some(), "the wear row is stored");
        for steward in [true, false] {
            assert_eq!(facts.carried_outfit(steward), None, "steward {steward}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_emotional_request_carries_it_too(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(10, "毛衣", Some("steward"))]).await;
        let req = emotional_request(
            &state,
            turn.session_id,
            turn.owner,
            turn.instance_id,
            turn.user_message_id,
            "在干嘛",
            MemoryScope::default(),
        )
        .await;
        let p = &req.messages[0].content;
        assert!(p.contains(&outfit_line("毛衣")), "{p}");
    }

    /// Spec 2026-12-04-turn-facts-and-scene-state-design.md §4.5: the engine's
    /// clothing is the reply's outfit line over the carried outfit.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_engines_clothing_is_the_reply_outfit(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(10, "毛衣", Some("steward"))]).await;
        let facts = TurnFacts {
            engine_clothing: Some("身上只裹着一条浴巾".into()),
            ..Default::default()
        };
        let p = outfit_prompt_with(&state, &turn, None, turn.user_message_id, &facts).await;
        assert!(
            p.contains("身上只裹着一条浴巾") && !p.contains("毛衣"),
            "{p}"
        );
        let p = outfit_prompt_with(
            &state,
            &turn,
            None,
            turn.user_message_id,
            &TurnFacts::default(),
        )
        .await;
        assert!(p.contains("毛衣"), "{p}");
    }

    /// An event message answers no user message: the moment is `now.now`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_event_message_carries_it(pool: PgPool) {
        let state = outfit_state(pool.clone(), true);
        let turn = outfit_turn(&pool, &[(10, "毛衣", Some("steward"))]).await;
        let p = outfit_prompt(&state, &turn, None, Uuid::nil()).await;
        assert!(p.contains(&outfit_line("毛衣")), "{p}");
    }

    // ─── build_reply_request: window anchored at the driving row (#330) ──

    /// Shared plan/input shape for the two anchored-window tests below.
    fn anchored_window_input(
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        user_message_id: Uuid,
        content: &str,
    ) -> (ActionPlan, DecisionInput) {
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: content.into(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 12,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        (plan, input)
    }

    /// The #330 shape: on the async worker path (strict per-session LIFO), a
    /// burst that landed while a turn sat queued can push the driving row out
    /// of the newest-N fetch entirely. The window must be anchored at the
    /// driving row — it comes LAST, with nothing newer around it — or the
    /// model answers the newest burst message while the reply persists
    /// against the older driving row.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_buried_driving_row_anchors_the_window_at_itself(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;

        // Six alternating exchanges, ending on the driving user row (u5).
        let mut user_message_ids = Vec::with_capacity(6);
        for i in 0..6i64 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'assistant', $2, now() + make_interval(secs => $3::float8))",
            )
            .bind(session_id)
            .bind(format!("唔。这是第{i}轮回复，够长不会被吃空。"))
            .bind((2 * i) as f64)
            .execute(&pool)
            .await
            .unwrap();
            let uid = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() + make_interval(secs => $3::float8)) \
                 RETURNING id",
            )
            .bind(session_id)
            .bind(format!("第{i}轮用户消息"))
            .bind((2 * i + 1) as f64)
            .fetch_one(&pool)
            .await
            .unwrap();
            user_message_ids.push(uid);
        }
        let user_message_id = *user_message_ids.last().unwrap();

        // A burst of 22 newer rows — more than HISTORY_WINDOW — so the
        // newest-N fetch misses the driving row entirely (the shape the old
        // pin logic handled by inserting it at index 0, oldest-first).
        for j in 0..11i64 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) VALUES \
                 ($1, 'user', $2, now() + make_interval(secs => $3::float8)), \
                 ($1, 'assistant', $4, now() + make_interval(secs => $5::float8))",
            )
            .bind(session_id)
            .bind(format!("burst用户消息{j}"))
            .bind((12 + 2 * j) as f64)
            .bind(format!("唔。burst回复{j}，够长不会被吃空。"))
            .bind((13 + 2 * j) as f64)
            .execute(&pool)
            .await
            .unwrap();
        }

        let state = crate::routes::companion::test_state(pool.clone());
        let (plan, input) = anchored_window_input(
            session_id,
            owner,
            instance_id,
            user_message_id,
            "第5轮用户消息",
        );

        let (req, _tags) = build_reply_request(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &crate::prompt::NowContext::default(),
            false,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");

        assert_eq!(
            req.messages.last().unwrap().content,
            "第5轮用户消息",
            "the driving row must be the LAST injected message — the model \
             answers whatever comes last: {:?}",
            req.messages
        );
        assert!(
            req.messages.iter().all(|m| !m.content.contains("burst")),
            "rows newer than the driving row must not enter its window: {:?}",
            req.messages
        );
        // Anchored fetch + the default window: system + previous exchange +
        // driving row, exactly as if the burst never happened.
        assert_eq!(req.messages.len(), 4, "{:?}", req.messages);
        assert_eq!(req.messages[1].content, "第4轮用户消息");
    }

    /// Same inversion inside the newest-N fetch: the driving row is still in
    /// the window, but newer burst rows follow it and a wide
    /// window would spend budget on them from the newest end. Causal
    /// consistency must hold here too, not only in the buried-past-N shape.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn newer_in_window_rows_never_trail_the_driving_row(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;

        // Three exchanges ending on the driving row (u2), then two newer
        // exchanges — well inside HISTORY_WINDOW, so no fetch miss occurs.
        let mut user_message_ids = Vec::with_capacity(3);
        for i in 0..3i64 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'assistant', $2, now() + make_interval(secs => $3::float8))",
            )
            .bind(session_id)
            .bind(format!("唔。这是第{i}轮回复，够长不会被吃空。"))
            .bind((2 * i) as f64)
            .execute(&pool)
            .await
            .unwrap();
            let uid = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, 'user', $2, now() + make_interval(secs => $3::float8)) \
                 RETURNING id",
            )
            .bind(session_id)
            .bind(format!("第{i}轮用户消息"))
            .bind((2 * i + 1) as f64)
            .fetch_one(&pool)
            .await
            .unwrap();
            user_message_ids.push(uid);
        }
        let user_message_id = *user_message_ids.last().unwrap();
        for j in 0..2i64 {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) VALUES \
                 ($1, 'user', $2, now() + make_interval(secs => $3::float8)), \
                 ($1, 'assistant', $4, now() + make_interval(secs => $5::float8))",
            )
            .bind(session_id)
            .bind(format!("burst用户消息{j}"))
            .bind((6 + 2 * j) as f64)
            .bind(format!("唔。burst回复{j}，够长不会被吃空。"))
            .bind((7 + 2 * j) as f64)
            .execute(&pool)
            .await
            .unwrap();
        }

        // A window wide enough to pull the burst rows in from the newest end.
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(rows_config(17));
        let (plan, input) = anchored_window_input(
            session_id,
            owner,
            instance_id,
            user_message_id,
            "第2轮用户消息",
        );

        let (req, _tags) = build_reply_request(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &crate::prompt::NowContext::default(),
            false,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");

        assert_eq!(
            req.messages.last().unwrap().content,
            "第2轮用户消息",
            "the driving row must be the LAST injected message: {:?}",
            req.messages
        );
        assert!(
            req.messages.iter().all(|m| !m.content.contains("burst")),
            "rows newer than the driving row must not enter its window: {:?}",
            req.messages
        );
    }

    // ─── `[tasks.chat_companion] history_rows` ────────────────────────────

    fn rows_config(n: u32) -> eros_engine_llm::model_config::ModelConfig {
        eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[tasks.chat_companion]\nhistory_rows = {n}\n"
        ))
        .unwrap()
    }

    fn rows_state(pool: &PgPool, n: u32) -> AppState {
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(rows_config(n));
        state
    }

    /// One row per entry of `roles`, a second apart, each with its own text and
    /// each assistant row two sentences long. Returns the last row's id and the
    /// rows as a request carries them unstripped.
    async fn seed_rows(
        pool: &PgPool,
        session_id: Uuid,
        roles: &[&'static str],
    ) -> (Uuid, Vec<(&'static str, String)>) {
        let mut last = Uuid::nil();
        let mut rows = Vec::new();
        for (i, &role) in roles.iter().enumerate() {
            let content = match role {
                "assistant" => format!("唔。这是第{i}条回复，够长不会被吃空。"),
                _ => format!("第{i}条用户消息"),
            };
            last = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
                 VALUES ($1, $2, $3, '2026-01-01T00:00:00Z'::timestamptz \
                                     + make_interval(secs => $4::float8)) RETURNING id",
            )
            .bind(session_id)
            .bind(role)
            .bind(&content)
            .bind(i as f64)
            .fetch_one(pool)
            .await
            .unwrap();
            rows.push((role, content));
        }
        (last, rows)
    }

    /// `n` alternating rows, the last a `user` row.
    fn alternating(n: usize) -> Vec<&'static str> {
        (0..n)
            .map(|i| {
                if (n - i) % 2 == 1 {
                    "user"
                } else {
                    "assistant"
                }
            })
            .collect()
    }

    /// The rows as the window sends them: assistant rows without their first
    /// sentence.
    fn stripped(rows: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
        rows.iter()
            .map(|(role, text)| (*role, text.trim_start_matches("唔。").to_string()))
            .collect()
    }

    /// The rows of the reply request behind the system message.
    async fn sent_rows(
        state: &AppState,
        (owner, instance_id, session_id, user_message_id): (Uuid, Uuid, Uuid, Uuid),
    ) -> Vec<(String, String)> {
        let (plan, input) =
            anchored_window_input(session_id, owner, instance_id, user_message_id, "现在这条");
        let (req, _tags) = build_reply_request(
            state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &crate::prompt::NowContext::default(),
            false,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");
        assert_eq!(req.messages[0].role, "system");
        req.messages[1..]
            .iter()
            .map(|m| (m.role.clone(), m.content.clone()))
            .collect()
    }

    fn owned(rows: Vec<(&'static str, String)>) -> Vec<(String, String)> {
        rows.into_iter()
            .map(|(role, text)| (role.to_string(), text))
            .collect()
    }

    /// A 1:1 session holding `roles`: the turn driven by its last row, and the
    /// rows as seeded.
    async fn rows_turn(
        pool: &PgPool,
        roles: &[&'static str],
    ) -> ((Uuid, Uuid, Uuid, Uuid), Vec<(&'static str, String)>) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, owner).await;
        let session_id = make_session(pool, owner, Some(instance_id)).await;
        let (user_message_id, rows) = seed_rows(pool, session_id, roles).await;
        ((owner, instance_id, session_id, user_message_id), rows)
    }

    #[test]
    fn the_reply_fetch_follows_history_rows_above_twenty() {
        assert_eq!(reply_fetch_rows(3, true), 20);
        assert_eq!(reply_fetch_rows(20, true), 20);
        assert_eq!(reply_fetch_rows(25, true), 25);
        assert_eq!(reply_fetch_rows(60, true), 60);
        assert_eq!(reply_fetch_rows(3, false), 20);
        assert_eq!(reply_fetch_rows(40, false), 20);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_configured_history_rows_is_the_number_sent(pool: sqlx::PgPool) {
        let (turn, rows) = rows_turn(&pool, &alternating(12)).await;
        assert_eq!(
            sent_rows(&rows_state(&pool, 7), turn).await,
            owned(stripped(&rows[5..]))
        );
        assert_eq!(
            sent_rows(&rows_state(&pool, 60), turn).await,
            owned(stripped(&rows))
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_previous_exchange_is_kept_whole_past_the_number(pool: sqlx::PgPool) {
        let roles = [
            "user",
            "assistant",
            "user",
            "assistant",
            "assistant",
            "user",
        ];
        let (turn, rows) = rows_turn(&pool, &roles).await;
        assert_eq!(
            sent_rows(&rows_state(&pool, 1), turn).await,
            owned(stripped(&rows[2..]))
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_value_above_twenty_widens_the_fetch(pool: sqlx::PgPool) {
        let (turn, rows) = rows_turn(&pool, &alternating(30)).await;
        assert_eq!(
            sent_rows(&rows_state(&pool, 25), turn).await,
            owned(stripped(&rows[5..]))
        );
        let state = crate::routes::companion::test_state(pool.clone());
        assert_eq!(sent_rows(&state, turn).await, owned(stripped(&rows[27..])));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn noise_cancellation_off_sends_the_fixed_twenty(pool: sqlx::PgPool) {
        let (turn, rows) = rows_turn(&pool, &alternating(30)).await;
        let twenty = owned(rows[10..].to_vec());
        let mut wide = rows_state(&pool, 40);
        wide.config.chat_noise_cancellation_disabled = true;
        assert_eq!(sent_rows(&wide, turn).await, twenty);
        let mut default = crate::routes::companion::test_state(pool.clone());
        default.config.chat_noise_cancellation_disabled = true;
        assert_eq!(sent_rows(&default, turn).await, twenty);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_keeps_its_own_window(pool: sqlx::PgPool) {
        use crate::pipeline::group::GroupSpeakerView;
        use std::collections::HashMap;

        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let member = make_session(&pool, owner, Some(instance_id)).await;
        let other_instance = seed_persona_instance(&pool, owner).await;
        let other = make_session(&pool, owner, Some(other_instance)).await;
        let group: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, channel) VALUES ($1, 'group') RETURNING id",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut u2 = Uuid::nil();
        for (i, (role, content, speaker)) in [
            ("user", "早", None),
            ("assistant", "唔。早呀", Some(member)),
            ("user", "去哪爬", None),
            ("assistant", "我想去香山", Some(other)),
        ]
        .into_iter()
        .enumerate()
        {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.chat_messages \
                   (session_id, role, content, sent_at, user_message_id, speaker_session_id) \
                 VALUES ($1, $2, $3, '2026-01-01T00:00:00Z'::timestamptz \
                                     + make_interval(secs => $4::float8), $5, $6) \
                 RETURNING id",
            )
            .bind(group)
            .bind(role)
            .bind(content)
            .bind(i as f64)
            .bind((role == "assistant").then_some(u2))
            .bind(speaker)
            .fetch_one(&pool)
            .await
            .unwrap();
            if role == "user" {
                u2 = id;
            }
        }
        let view = GroupSpeakerView {
            group_session_id: group,
            speaker_session_id: member,
            names: HashMap::from([(member, "小美".to_string()), (other, "阿哲".to_string())]),
            block: "\n\n[群聊]\nTEST-BLOCK".to_string(),
            reactions: String::new(),
        };
        let (plan, input) = anchored_window_input(member, owner, instance_id, u2, "去哪爬");
        let mut sent = Vec::new();
        for state in [
            rows_state(&pool, 1),
            crate::routes::companion::test_state(pool.clone()),
        ] {
            let (req, _tags) = build_reply_request_with(
                &state,
                &input,
                &plan,
                member,
                owner,
                instance_id,
                u2,
                &crate::prompt::NowContext::default(),
                false,
                &TurnFacts::default(),
                Some(&view),
                eros_engine_core::tone::Tone::Default,
                true,
            )
            .await
            .expect("build_reply_request_with succeeds");
            sent.push(
                req.messages[1..]
                    .iter()
                    .map(|m| (m.role.clone(), m.content.clone()))
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(sent[0].len(), 4, "{:?}", sent[0]);
        assert_eq!(sent[0], sent[1]);
    }

    #[test]
    fn model_facing_user_text_puts_the_action_marker_before_the_text() {
        let row = user_row_meta(
            "来，陪我喝点",
            serde_json::json!({"action": {"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2, "response": "accept"}}),
        );
        assert_eq!(
            model_facing_user_text(&row, false),
            "（递给你 2 杯「威士忌」）来，陪我喝点"
        );
        let row = user_row_meta("", serde_json::json!({"action": {"type": "kiss"}}));
        assert_eq!(model_facing_user_text(&row, false), "（凑过来想亲你）");
    }

    #[test]
    fn model_facing_user_text_puts_the_action_marker_after_the_image_preamble() {
        let row = user_row_meta(
            "",
            serde_json::json!({"action": {"type": "hug"}, "vision": {"description": "一只猫"}}),
        );
        assert_eq!(
            model_facing_user_text(&row, false),
            "[用户发送了一张图片]\n画面：一只猫\n\n（想抱你）"
        );
    }

    /// Spec 2026-12-05-fkk-and-thrill-moves-design.md §6: a history row reads
    /// the `fkk` stored on its own action with the turn's compatibility.
    #[test]
    fn model_facing_user_text_words_a_stored_fkk() {
        use crate::prompt::FKK_HALF;
        let row = user_row_meta(
            "跑吧",
            serde_json::json!({"action": {"type": "jog_together", "fkk": true, "response": "accept"}}),
        );
        assert_eq!(
            model_facing_user_text(&row, true),
            format!("（想和你一起慢跑{FKK_HALF}）跑吧")
        );
        assert_eq!(
            model_facing_user_text(&row, false),
            "（想和你一起慢跑）跑吧"
        );
    }

    /// A row of the reactions tests, at a fixed time.
    async fn reactions_row(
        pool: &sqlx::PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        at: &str,
    ) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content, sent_at) \
             VALUES ($1, $2, $3, $4::timestamptz) RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Stamps a reaction on a row of the reactions tests.
    async fn react_at(pool: &sqlx::PgPool, id: Uuid, emoji: &str, at: &str) {
        sqlx::query(
            "UPDATE engine.chat_messages SET reaction = $2, \
             reacted_at = $3::timestamptz WHERE id = $1",
        )
        .bind(id)
        .bind(emoji)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
    }

    /// The system prompt of the reply turn `current` drives.
    async fn reactions_prompt(
        pool: &sqlx::PgPool,
        (session_id, owner, instance_id): (Uuid, Uuid, Uuid),
        current: Uuid,
        render: bool,
    ) -> String {
        let state = crate::routes::companion::test_state(pool.clone());
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "都行".into(),
                message_id: current,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                // No Voyage call: these tests are about the [reactions] block.
                memory_scope: MemoryScope::None,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 3,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let (req, _tags) = build_reply_request(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            current,
            &crate::prompt::NowContext::default(),
            render,
            &TurnFacts::default(),
        )
        .await
        .expect("build_reply_request succeeds");
        req.messages[0].content.clone()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn build_reply_request_renders_reactions_only_when_asked(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let ids = (session_id, owner, instance_id);
        let previous = reactions_row(
            &pool,
            session_id,
            "user",
            "我升职了",
            "2026-10-01T10:00:00Z",
        )
        .await;
        let a = reactions_row(
            &pool,
            session_id,
            "assistant",
            "今晚想吃什么",
            "2026-10-01T10:00:05Z",
        )
        .await;
        let current =
            reactions_row(&pool, session_id, "user", "都行", "2026-10-01T11:00:00Z").await;
        // Hers lands right after her reply; the user's later.
        react_at(&pool, previous, "🎉", "2026-10-01T10:00:06Z").await;
        react_at(&pool, a, "❤️", "2026-10-01T10:30:00Z").await;

        let with = reactions_prompt(&pool, ids, current, true).await;
        assert!(
            with.contains(
                "[reactions]\n对方说的「我升职了」，你回了 🎉\n你说的「今晚想吃什么」，对方回了 ❤️"
            ),
            "{with}"
        );
        let without = reactions_prompt(&pool, ids, current, false).await;
        assert!(!without.contains("[reactions]"), "{without}");
    }

    /// A second message queued before her reaction to the first lands: the
    /// reaction is stamped after the second row, so the second turn does not
    /// read it and the third reads it, once.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_reaction_to_a_queued_message_shows_once(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let ids = (session_id, owner, instance_id);
        let first = reactions_row(
            &pool,
            session_id,
            "user",
            "我升职了",
            "2026-10-01T10:00:00Z",
        )
        .await;
        let second = reactions_row(&pool, session_id, "user", "在吗", "2026-10-01T10:00:02Z").await;
        let third = reactions_row(&pool, session_id, "user", "都行", "2026-10-01T10:05:00Z").await;
        let fourth = reactions_row(&pool, session_id, "user", "嗯", "2026-10-01T10:06:00Z").await;
        react_at(&pool, first, "🎉", "2026-10-01T10:00:08Z").await;

        let line = "对方说的「我升职了」，你回了 🎉";
        let on_second = reactions_prompt(&pool, ids, second, true).await;
        assert!(!on_second.contains("[reactions]"), "{on_second}");
        let on_third = reactions_prompt(&pool, ids, third, true).await;
        assert!(
            on_third.contains(&format!("[reactions]\n{line}")),
            "{on_third}"
        );
        assert_eq!(on_third.matches(line).count(), 1, "{on_third}");
        let on_fourth = reactions_prompt(&pool, ids, fourth, true).await;
        assert!(!on_fourth.contains("[reactions]"), "{on_fourth}");
    }

    /// Her reaction quotes the user's row as read: nothing of it is stripped,
    /// where a quote of her own line loses its stage direction.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_reaction_quotes_the_user_row_unstripped(pool: sqlx::PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let ids = (session_id, owner, instance_id);
        let previous = reactions_row(
            &pool,
            session_id,
            "user",
            "（凑近）我升职了",
            "2026-10-01T10:00:00Z",
        )
        .await;
        let current =
            reactions_row(&pool, session_id, "user", "都行", "2026-10-01T11:00:00Z").await;
        react_at(&pool, previous, "🎉", "2026-10-01T10:00:06Z").await;

        let with = reactions_prompt(&pool, ids, current, true).await;
        assert!(
            with.contains("[reactions]\n对方说的「（凑近）我升职了」，你回了 🎉"),
            "{with}"
        );
    }

    // ─── build_reply_request: relationship memory in [relationship_memories] ───

    /// One turn on a relationship, for the [relationship_memories] tests.
    #[derive(Default)]
    struct RelationshipTurn<'a> {
        /// Seed these shared `everyday` rows. The turn's recall finds them,
        /// embedded as for `raw`.
        shared: &'a [&'a str],
        /// `[tasks.embedding.recall_chance]` as `(base_max, lift_max)`.
        recall_chance: Option<(f64, f64)>,
        /// The user's fame; without one the user has no metadata row.
        fame: Option<f64>,
        memory_scope: MemoryScope,
        /// Every affinity axis at this value (0 is the stranger tier).
        axes: Option<f64>,
        /// Seed an arc row and one episode.
        arc: bool,
        /// Seed these raw relationship rows, nearest first. The user row then
        /// carries text and a mock embedder hands back the first row's
        /// vector, so recall finds them in order; without any the user row is
        /// blank and recall embeds nothing.
        raw: &'a [String],
        /// Leave those rows as written after the turn's own message, so they
        /// read as part of the injected history. Otherwise they are an hour
        /// older than it.
        raw_in_window: bool,
        /// File those rows under the group session, as a group turn does.
        raw_of_group: bool,
        /// Configure recall floors. Only the first raw row is near the query.
        floors: bool,
        /// Seed a `first_meet` journal row one month before the request's
        /// local date, and give the persona a birthday the next day.
        met_a_month_ago: bool,
        /// Run the turn as a group seat.
        group: bool,
        /// Seed these extracted private rows of the turn's instance, the
        /// first the newest.
        situation: &'a [&'a str],
        /// Seed them under a second instance of the same owner instead.
        situation_elsewhere: bool,
        /// Seed these extracted shared `limit` rows of the owner, the first
        /// the newest.
        limits: &'a [&'a str],
        /// File them under another user instead.
        limits_of_another_user: bool,
        /// Seed these views of the owner as (category, statement, level), the
        /// first the newest, an hour apart from 2026-10-01 backwards, and
        /// configure `[tasks.view_extraction]`.
        views: &'a [(&'a str, &'a str, Level)],
        /// Leave `[tasks.view_extraction]` out though views are seeded.
        no_view_section: bool,
        /// Seed one more `values` view, supported only by the turn's own
        /// source: the group session for a seat, else the 1:1 session.
        own_view: Option<&'a str>,
        /// `[tasks.view_extraction.injection]` as `(base_max, min_sources)`.
        view_injection: Option<(f64, u32)>,
    }

    /// Extracted shared `limit` rows of `owner`, the first the newest, a
    /// minute apart from 2026-10-01 backwards.
    async fn seed_limits(pool: &PgPool, session_id: Uuid, owner: Uuid, rows: &[&str]) {
        let newest: chrono::DateTime<chrono::Utc> = "2026-10-01T00:00:00Z".parse().unwrap();
        let metadata = serde_json::json!({ "domain": "limit" });
        for (i, content) in (0..).zip(rows) {
            let id = MemoryRepo { pool }
                .upsert(
                    MemoryLayer::Profile,
                    session_id,
                    owner,
                    None,
                    content,
                    &unit_embedding(401),
                    Some("preference"),
                    Some(&metadata),
                )
                .await
                .unwrap();
            sqlx::query("UPDATE engine.companion_memories SET created_at = $2 WHERE id = $1")
                .bind(id)
                .bind(newest - chrono::Duration::minutes(i))
                .execute(pool)
                .await
                .unwrap();
        }
    }

    /// Extracted private rows of `instance_id`, the first the newest, a
    /// minute apart from 2026-10-01 backwards.
    async fn seed_situation(
        pool: &PgPool,
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        rows: &[&str],
    ) {
        let newest: chrono::DateTime<chrono::Utc> = "2026-10-01T00:00:00Z".parse().unwrap();
        let metadata = serde_json::json!({ "domain": "circumstance" });
        for (i, content) in (0..).zip(rows) {
            let id = MemoryRepo { pool }
                .upsert(
                    MemoryLayer::Relationship,
                    session_id,
                    owner,
                    Some(instance_id),
                    content,
                    &unit_embedding(400),
                    Some("fact"),
                    Some(&metadata),
                )
                .await
                .unwrap();
            sqlx::query("UPDATE engine.companion_memories SET created_at = $2 WHERE id = $1")
                .bind(id)
                .bind(newest - chrono::Duration::minutes(i))
                .execute(pool)
                .await
                .unwrap();
        }
    }

    /// The request's instant: 2026-10-29 04:00 in Taipei, still the 28th in
    /// UTC.
    fn relationship_turn_now() -> chrono::DateTime<chrono::Utc> {
        "2026-10-28T20:00:00Z".parse().unwrap()
    }

    /// The system prompt of `turn`, the user in Taipei.
    async fn relationship_turn_system(pool: &PgPool, turn: RelationshipTurn<'_>) -> String {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(pool, owner).await;
        let session_id = make_session(pool, owner, Some(instance_id)).await;
        // A group seat's driving row lives in the group session.
        let group_session_id: Option<Uuid> = if turn.group {
            Some(
                sqlx::query_scalar(
                    "INSERT INTO engine.chat_sessions (user_id, channel) \
                     VALUES ($1, 'group') RETURNING id",
                )
                .bind(owner)
                .fetch_one(pool)
                .await
                .unwrap(),
            )
        } else {
            None
        };
        let recalls = !turn.raw.is_empty() || !turn.shared.is_empty();
        let user_text = if recalls { "还记得吗" } else { "" };
        let user_message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', $2) RETURNING id",
        )
        .bind(group_session_id.unwrap_or(session_id))
        .bind(user_text)
        .fetch_one(pool)
        .await
        .unwrap();
        if turn.arc {
            sqlx::query(
                "INSERT INTO engine.relationship_arcs (instance_id, opening, arc, folded_through) \
                 VALUES ($1, '在咖啡店认识', '后来常常聊到深夜', now())",
            )
            .bind(instance_id)
            .execute(pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO engine.relationship_episodes (instance_id, summary, started_at, ended_at) \
                 VALUES ($1, '一起挑了猫粮', '2026-10-11T20:00:00Z', '2026-10-11T21:00:00Z')",
            )
            .bind(instance_id)
            .execute(pool)
            .await
            .unwrap();
        }

        if turn.met_a_month_ago {
            eros_engine_store::journal::JournalRepo { pool }
                .insert(&eros_engine_store::journal::first_meet(
                    instance_id,
                    chrono::NaiveDate::from_ymd_opt(2026, 9, 29).unwrap(),
                ))
                .await
                .unwrap();
        }

        let mut state = crate::routes::companion::test_state(pool.clone());
        let views_seeded = !turn.views.is_empty() || turn.own_view.is_some();
        if turn.floors || views_seeded || turn.recall_chance.is_some() {
            let mut toml = String::from("[tasks.chat_companion]\nmodel = \"x/y\"\n");
            if turn.floors {
                toml.push_str(
                    "[tasks.embedding.recall_floors]\n\
                     calibrated_for = { read = \"voyage-4-lite\", write = \"voyage-4-lite\" }\n\
                     profile = 0.5\nrelationship = 0.5\n",
                );
            }
            if views_seeded && !turn.no_view_section {
                let table =
                    turn.view_injection
                        .map_or_else(String::new, |(base_max, min_sources)| {
                            format!(
                                "[tasks.view_extraction.injection]\nbase_max = {base_max:?}\n\
                             lift_max = 0.0\nmin_sources = {min_sources}\n"
                            )
                        });
                toml.push_str(&views_toml(&table));
            }
            if let Some((base_max, lift_max)) = turn.recall_chance {
                toml.push_str(&format!(
                    "[tasks.embedding.recall_chance]\n\
                     base_max = {base_max:?}\nlift_max = {lift_max:?}\n"
                ));
            }
            state.model_config = std::sync::Arc::new(
                eros_engine_llm::model_config::ModelConfig::from_toml_str(&toml).unwrap(),
            );
        }
        let newest: chrono::DateTime<chrono::Utc> = "2026-10-01T00:00:00Z".parse().unwrap();
        for (i, (category, statement, level)) in (0..).zip(turn.views) {
            let at = newest - chrono::Duration::hours(i);
            seed_view(pool, owner, category, statement, *level, at).await;
        }
        if let Some(statement) = turn.own_view {
            // `mid` under `views_toml`: one persona, stated.
            let view: Uuid = sqlx::query_scalar(
                "INSERT INTO engine.user_views (user_id, category, statement) \
                 VALUES ($1, 'values', $2) RETURNING id",
            )
            .bind(owner)
            .bind(statement)
            .fetch_one(pool)
            .await
            .unwrap();
            let source = group_session_id.unwrap_or(session_id);
            support(pool, view, source, &[newest], "stated").await;
        }
        for content in turn.shared {
            seed_profile_row(
                pool,
                session_id,
                owner,
                content,
                3,
                Some("preference"),
                Some(serde_json::json!({ "domain": "everyday" })),
            )
            .await;
        }
        if let Some(fame) = turn.fame {
            sqlx::query("INSERT INTO engine.user_metadata (user_id, fame) VALUES ($1, $2)")
                .bind(owner)
                .bind(fame)
                .execute(pool)
                .await
                .unwrap();
        }
        // Held until the request is built.
        let _embedder = if !recalls {
            None
        } else {
            for (i, raw) in turn.raw.iter().enumerate() {
                MemoryRepo { pool }
                    .upsert(
                        MemoryLayer::Relationship,
                        group_session_id
                            .filter(|_| turn.raw_of_group)
                            .unwrap_or(session_id),
                        owner,
                        Some(instance_id),
                        raw,
                        &unit_embedding(3 + i),
                        None,
                        None,
                    )
                    .await
                    .unwrap();
            }
            if !turn.raw_in_window {
                sqlx::query(
                    "UPDATE engine.companion_memories \
                        SET created_at = created_at - interval '1 hour'",
                )
                .execute(pool)
                .await
                .unwrap();
            }
            {
                let server = wiremock::MockServer::start().await;
                wiremock::Mock::given(wiremock::matchers::any())
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                        serde_json::json!({ "data": [ { "embedding": unit_embedding(3) } ] }),
                    ))
                    .mount(&server)
                    .await;
                let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
                    "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
                     [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
                    server.uri()
                ))
                .expect("embedding provider config parses");
                state.embed = std::sync::Arc::new(
                    eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&cfg, |k| {
                        (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
                    })
                    .expect("mock embedding router builds"),
                );
                Some(server)
            }
        };

        let situation_instance = if turn.situation_elsewhere {
            seed_persona_instance(pool, owner).await
        } else {
            instance_id
        };
        seed_situation(pool, session_id, owner, situation_instance, turn.situation).await;
        let limits_owner = if turn.limits_of_another_user {
            Uuid::new_v4()
        } else {
            owner
        };
        seed_limits(pool, session_id, limits_owner, turn.limits).await;

        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let mut affinity = window_test_affinity(session_id, owner, instance_id);
        if let Some(v) = turn.axes {
            affinity.warmth = v;
            affinity.trust = v;
            affinity.intrigue = v;
            affinity.intimacy = v;
            affinity.tension = v;
        }
        let mut persona = window_test_persona(instance_id, owner);
        if turn.met_a_month_ago {
            persona.genome.art_metadata = serde_json::json!({ "birthday": "10-30" });
        }
        let input = DecisionInput {
            event: Event::UserMessage {
                content: user_text.into(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: turn.memory_scope,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity,
            persona,
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 1,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let view = group_session_id.map(|g| crate::pipeline::group::GroupSpeakerView {
            group_session_id: g,
            speaker_session_id: session_id,
            names: std::collections::HashMap::from([(session_id, "小美".to_string())]),
            block: String::new(),
            reactions: String::new(),
        });
        let now = crate::prompt::NowContext {
            now: relationship_turn_now(),
            user_timezone: Some(chrono_tz::Asia::Taipei),
            ..Default::default()
        };
        let (req, _tags) = build_reply_request_with(
            &state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &now,
            false,
            &TurnFacts::default(),
            view.as_ref(),
            eros_engine_core::tone::Tone::Default,
            true,
        )
        .await
        .expect("build_reply_request_with succeeds");
        req.messages[0].content.clone()
    }

    const NO_MEMORY_YET: &str = "（还没有专属记忆，慢慢来）";

    /// Two raw rows, 702 rendered characters each: either fits the
    /// relationship budget alone, together they run over it.
    fn raw_rows_over_budget() -> Vec<String> {
        ["想", "念"]
            .iter()
            .map(|c| format!("用户：{}", c.repeat(697)))
            .collect()
    }

    /// Today's block for `raw`: every row, in recall order, unbudgeted.
    fn todays_block(raw: &[String]) -> String {
        let lines: Vec<String> = raw.iter().map(|r| format!("- {r}")).collect();
        format!("[relationship_memories]\n{}\n", lines.join("\n"))
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn relationship_memories_block_carries_arc_for_text_turn(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                arc: true,
                ..Default::default()
            },
        )
        .await;
        assert!(
            system.contains(
                "[relationship_memories]\n在咖啡店认识\n后来常常聊到深夜\n- 2026-10-12：一起挑了猫粮"
            ),
            "the arc paragraph, then the episode dated in the user's timezone: {system}"
        );
        assert!(!system.contains(NO_MEMORY_YET), "{system}");
    }

    /// The arc is this relationship's own memory: it renders with the
    /// profile layer off and at the stranger tier.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn relationship_only_scope_still_renders_arc(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                memory_scope: MemoryScope::RelationshipOnly,
                axes: Some(0.0),
                arc: true,
                ..Default::default()
            },
        )
        .await;
        assert!(
            system.contains("[relationship_memories]\n在咖啡店认识\n后来常常聊到深夜"),
            "{system}"
        );
        assert!(!system.contains(NO_MEMORY_YET), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn neutral_only_scope_renders_no_arc(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                memory_scope: MemoryScope::NeutralOnly,
                arc: true,
                ..Default::default()
            },
        )
        .await;
        assert!(!system.contains("在咖啡店认识"), "{system}");
        assert!(!system.contains("一起挑了猫粮"), "{system}");
        assert!(
            system.contains(&format!("[relationship_memories]\n{NO_MEMORY_YET}")),
            "{system}"
        );
    }

    /// No arc, episode or journal hit: the raw rows render as they always
    /// have, unbudgeted, even when together they run over the budget.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_relationship_context_keeps_todays_block(pool: PgPool) {
        let raw = raw_rows_over_budget();
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.9),
                raw: &raw,
                ..Default::default()
            },
        )
        .await;
        assert!(system.contains(&todays_block(&raw)), "{system}");
        assert!(!system.contains(NO_MEMORY_YET), "{system}");
    }

    /// A group seat loads no relationship context: its raw rows render as
    /// before, unbudgeted, and the seat's arc stays out.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn group_seat_relationship_memories_unchanged(pool: PgPool) {
        let raw = raw_rows_over_budget();
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.9),
                arc: true,
                raw: &raw,
                group: true,
                ..Default::default()
            },
        )
        .await;
        assert!(system.contains(&todays_block(&raw)), "{system}");
        assert!(!system.contains("在咖啡店认识"), "{system}");
        assert!(!system.contains("一起挑了猫粮"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_configured_floor_reaches_the_reply_prompt(pool: PgPool) {
        let raw = raw_rows_over_budget();
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.9),
                raw: &raw,
                floors: true,
                ..Default::default()
            },
        )
        .await;
        assert!(system.contains(&todays_block(&raw[..1])), "{system}");
        assert!(!system.contains(&raw[1]), "{system}");
    }

    /// Memories were found and none adds anything to this turn: the block is
    /// left out, and nothing says that there is no memory yet.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn raw_rows_the_window_carries_leave_the_block_out(pool: PgPool) {
        let raw = vec!["用户：昨天聊到的那本书".to_string()];
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.9),
                raw: &raw,
                raw_in_window: true,
                ..Default::default()
            },
        )
        .await;
        assert!(!system.contains("[relationship_memories]"), "{system}");
        assert!(!system.contains(NO_MEMORY_YET), "{system}");
    }

    /// The same on a group seat, where the window is the group's own rows: a
    /// row of the member's 1:1 session is not in it, a short one is dropped.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_reads_the_window_of_the_group(pool: PgPool) {
        let turn = |raw| RelationshipTurn {
            axes: Some(0.9),
            raw,
            raw_in_window: true,
            group: true,
            ..Default::default()
        };
        let raw = vec!["用户：昨天聊到的那本书".to_string()];
        let system = relationship_turn_system(&pool, turn(&raw)).await;
        assert!(system.contains(&todays_block(&raw)), "{system}");

        let of_group = RelationshipTurn {
            raw_of_group: true,
            ..turn(&raw)
        };
        let short = vec!["用户：好呀～".to_string()];
        for turn in [of_group, turn(&short)] {
            let system = relationship_turn_system(&pool, turn).await;
            assert!(!system.contains("[relationship_memories]"), "{system}");
            assert!(!system.contains(NO_MEMORY_YET), "{system}");
        }
    }

    const SITUATION_HEADER: &str = "他告诉过你的事：";

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_situation_group_reaches_a_stranger(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.0),
                situation: &["在医院上夜班", "妈妈住院了"],
                ..Default::default()
            },
        )
        .await;
        assert!(
            system.contains(
                "[relationship_memories]\n他告诉过你的事：\n- 在医院上夜班\n- 妈妈住院了\n"
            ),
            "{system}"
        );
        assert!(!system.contains(NO_MEMORY_YET), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_situation_group_sits_above_the_arc(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                arc: true,
                situation: &["在医院上夜班"],
                ..Default::default()
            },
        )
        .await;
        assert!(
            system.contains(
                "[relationship_memories]\n他告诉过你的事：\n- 在医院上夜班\n\
                 在咖啡店认识\n后来常常聊到深夜\n- 2026-10-12：一起挑了猫粮"
            ),
            "{system}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_situation_group_stops_at_600_characters(pool: PgPool) {
        let rows: Vec<String> = "一二三四五六七八九十甲乙"
            .chars()
            .map(|c| c.to_string().repeat(58))
            .collect();
        let situation: Vec<&str> = rows.iter().map(String::as_str).collect();
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                situation: &situation,
                ..Default::default()
            },
        )
        .await;
        let lines: Vec<String> = rows[..9].iter().map(|r| format!("- {r}")).collect();
        let lines = lines.join("\n");
        assert_eq!(lines.chars().count(), 548);
        assert!(
            system.contains(&format!("{SITUATION_HEADER}\n{lines}\n")),
            "{system}"
        );
        for left_out in &rows[9..] {
            assert!(!system.contains(left_out.as_str()), "{system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn another_personas_situation_is_not_in_the_block(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                situation: &["在医院上夜班"],
                situation_elsewhere: true,
                ..Default::default()
            },
        )
        .await;
        assert!(!system.contains("在医院上夜班"), "{system}");
        assert!(
            system.contains(&format!("[relationship_memories]\n{NO_MEMORY_YET}")),
            "{system}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_situation_group_follows_the_relationship_layer(pool: PgPool) {
        for (memory_scope, present) in [
            (MemoryScope::NeutralOnly, false),
            (MemoryScope::RelationshipOnly, true),
        ] {
            let system = relationship_turn_system(
                &pool,
                RelationshipTurn {
                    memory_scope,
                    situation: &["在医院上夜班"],
                    ..Default::default()
                },
            )
            .await;
            assert_eq!(system.contains(SITUATION_HEADER), present, "{system}");
        }
    }

    /// What the user told one persona is not voiced in front of the others.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_reads_no_situation_group(pool: PgPool) {
        let raw = vec!["用户：昨天聊到的那本书".to_string()];
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.9),
                raw: &raw,
                group: true,
                situation: &["在医院上夜班"],
                ..Default::default()
            },
        )
        .await;
        assert!(system.contains(&todays_block(&raw)), "{system}");
        assert!(!system.contains(SITUATION_HEADER), "{system}");
        assert!(!system.contains("在医院上夜班"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emotional_request_carries_no_situation_group(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "在吗", 0.0, None).await;
        emotional_episodes(&pool, instance_id).await;
        seed_situation(&pool, session_id, owner, instance_id, &["在医院上夜班"]).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "在吗",
            MemoryScope::default(),
        )
        .await;
        let system = &req.messages[0].content;
        assert!(!system.contains(SITUATION_HEADER), "{system}");
        assert!(!system.contains("在医院上夜班"), "{system}");
        assert!(system.contains("EP-2"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_private_raw_search_returns_no_categorised_row(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        for (content, category) in [("用户：我在医院上班", None), ("在医院上夜班", Some("fact"))]
        {
            MemoryRepo { pool: &pool }
                .upsert(
                    MemoryLayer::Relationship,
                    session_id,
                    owner,
                    Some(instance_id),
                    content,
                    &unit_embedding(3),
                    category,
                    None,
                )
                .await
                .unwrap();
        }
        let (_, relationship) = recall_memory_with_embedding(
            &pool,
            owner,
            instance_id,
            &unit_embedding(3),
            true,
            true,
            &quota_plan(TEXT_RECALL_TIER),
        )
        .await
        .rendered(gate(5, 5));
        assert_eq!(relationship, ["用户：我在医院上班"]);
    }

    const LIMITS: &[&str] = &["不要叫他宝宝", "不要提他的前任"];
    const LIMITS_BLOCK: &str =
        "\n\n[limits]\n他说过的界限（照着做，不要主动提起）：\n- 不要叫他宝宝\n- 不要提他的前任";

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.2.
    #[test]
    fn roll_profile_keeps_the_rows_that_win_and_refills_nothing() {
        let rendered = || Rendered {
            profile_groups: vec![group("偏好", &["甲", "乙"]), group("客观事实", &["丙"])],
            relationship: vec!["丁".into()],
            profile_found: true,
            relationship_found: true,
        };
        let whole = rendered().profile_groups;
        for (probability, rolls, groups, counts) in [
            (
                0.5,
                [0.1, 0.9, 0.1],
                vec![group("偏好", &["甲"]), group("客观事实", &["丙"])],
                (3, 2),
            ),
            (0.5, [0.9; 3], vec![], (3, 0)),
            (1.0, [0.999_999; 3], whole, (3, 3)),
            (0.0, [0.0; 3], vec![], (3, 0)),
        ] {
            let mut out = rendered();
            let mut rolls = rolls.into_iter();
            let got = out.roll_profile(probability, || rolls.next().expect("one roll per row"));
            assert_eq!(got, counts, "{probability}");
            assert_eq!(rolls.next(), None, "{probability}");
            assert_eq!(out.profile_groups, groups, "{probability}");
            assert_eq!(out.relationship, ["丁"]);
            assert!(out.profile_found);
        }
    }

    // ─── build_reply_request: shared memories by chance ─────────────────

    const SHARED: [&str; 2] = ["喜欢喝手冲咖啡", "周末常去爬山"];

    /// The system prompt of a turn that recalls the two `SHARED` rows and one
    /// raw row, at bond tier 5.
    async fn chance_turn_system(
        pool: &PgPool,
        recall_chance: Option<(f64, f64)>,
        fame: Option<f64>,
    ) -> String {
        relationship_turn_system(
            pool,
            RelationshipTurn {
                axes: Some(1.0),
                shared: &SHARED,
                raw: &["用户：上次一起看了海".to_string()],
                recall_chance,
                fame,
                ..Default::default()
            },
        )
        .await
    }

    fn shared_rows_in(system: &str) -> usize {
        SHARED.iter().filter(|row| system.contains(*row)).count()
    }

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.2.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn without_recall_chance_every_recalled_row_is_shown(pool: PgPool) {
        let system = chance_turn_system(&pool, None, None).await;
        assert_eq!(shared_rows_in(&system), 2, "{system}");
    }

    /// The probability is the bond tier's base plus fame's lift.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn recalled_rows_are_shown_at_the_bond_tiers_and_fames_probability(pool: PgPool) {
        for (chance, fame, shown) in [
            ((0.7, 0.3), Some(1.0), 2),
            // Bond tier 5 alone reaches `base_max`.
            ((1.0, 0.0), None, 2),
            // Fame alone, and none for a user with no metadata row.
            ((0.0, 1.0), Some(1.0), 2),
            ((0.0, 1.0), None, 0),
        ] {
            let system = chance_turn_system(&pool, Some(chance), fame).await;
            assert_eq!(
                shared_rows_in(&system),
                shown,
                "{chance:?} {fame:?} {system}"
            );
        }
    }

    /// Rows that all lose leave no line, no "just met" placeholder, and the
    /// relationship's raw line in place.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_whose_rows_all_lose_still_reads_as_one_that_found_rows(pool: PgPool) {
        let system = chance_turn_system(&pool, Some((0.0, 0.0)), None).await;
        assert_eq!(shared_rows_in(&system), 0, "{system}");
        assert!(!system.contains("（刚认识，还不了解他）"), "{system}");
        assert!(system.contains("用户：上次一起看了海"), "{system}");
    }

    // ─── build_reply_request: the views group of [user_profile] ─────────

    /// The views group as `[user_profile]` opens with it, up to its bullets.
    fn profile_head() -> String {
        format!("[user_profile]\n{VIEWS_HEADER}\n")
    }

    const NEW_TO_HIM: &str = "[user_profile]\n（刚认识，还不了解他）";

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_views_group_heads_the_user_profile(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.0),
                views: &[
                    ("values", "用户看重说到做到", Level::High),
                    ("life", "用户觉得工作只是谋生", Level::Mid),
                ],
                ..Default::default()
            },
        )
        .await;
        let block = format!(
            "{}- 用户看重说到做到\n- 似乎：用户觉得工作只是谋生\n\n",
            profile_head()
        );
        assert!(system.contains(&block), "{system}");
        assert!(!system.contains("（刚认识，还不了解他）"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn low_and_past_views_never_reach_the_prompt(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                views: &[
                    ("taste", "用户喜欢冷色调", Level::Low),
                    ("world", "用户不信命", Level::Past),
                ],
                ..Default::default()
            },
        )
        .await;
        assert!(!system.contains("他的观念"), "{system}");
        assert!(system.contains(NEW_TO_HIM), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn love_and_kink_views_follow_scope_and_chemistry(pool: PgPool) {
        use MemoryScope::{
            Full, InsightsOnly, NeutralAndRelationship, NeutralOnly, RelationshipOnly,
        };
        let cases: &[(MemoryScope, f64, &[&str])] = &[
            (Full, 0.0, &["用户甲"]),
            (Full, 0.2, &["用户甲", "用户乙"]),
            (Full, 0.4, &["用户甲", "用户乙"]),
            (Full, 0.7, &["用户甲", "用户乙", "用户丙"]),
            (InsightsOnly, 0.7, &["用户甲", "用户乙", "用户丙"]),
            (NeutralAndRelationship, 0.7, &["用户甲"]),
            (NeutralOnly, 0.7, &["用户甲"]),
            (RelationshipOnly, 0.7, &[]),
            (MemoryScope::None, 0.7, &[]),
        ];
        for &(memory_scope, axes, expected) in cases {
            let system = relationship_turn_system(
                &pool,
                RelationshipTurn {
                    memory_scope,
                    axes: Some(axes),
                    views: &[
                        ("values", "用户甲", Level::High),
                        ("love", "用户乙", Level::High),
                        ("kink", "用户丙", Level::High),
                    ],
                    ..Default::default()
                },
            )
            .await;
            let case = format!("{memory_scope:?} {axes}: {system}");
            if expected.is_empty() {
                assert!(!system.contains("他的观念"), "{case}");
                continue;
            }
            let lines: Vec<String> = expected.iter().map(|l| format!("- {l}")).collect();
            let block = format!("{}{}\n\n", profile_head(), lines.join("\n"));
            assert!(system.contains(&block), "{case}");
        }
    }

    /// Two seats in the full scope: each is gated by its own chemistry tier.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_reads_the_views(pool: PgPool) {
        // Axes 0.0 are chemistry tier 1, axes 0.2 tier 2.
        for (axes, expected) in [(0.0, "- 用户甲"), (0.2, "- 用户甲\n- 用户乙")] {
            let system = relationship_turn_system(
                &pool,
                RelationshipTurn {
                    memory_scope: MemoryScope::Full,
                    axes: Some(axes),
                    group: true,
                    views: &[
                        ("values", "用户甲", Level::High),
                        ("love", "用户乙", Level::High),
                    ],
                    ..Default::default()
                },
            )
            .await;
            let block = format!("{}{expected}\n\n", profile_head());
            assert!(system.contains(&block), "{axes}: {system}");
        }
    }

    /// Spec 2026-12-26-injection-by-chance-and-view-sources-design.md §5.3:
    /// the reader is the persona replying, and for a seat its group session
    /// too.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_reads_the_views_of_its_own_sources(pool: PgPool) {
        for group in [false, true] {
            let system = relationship_turn_system(
                &pool,
                RelationshipTurn {
                    group,
                    axes: Some(1.0),
                    own_view: Some("用户甲"),
                    // Held by two other personas.
                    views: &[("values", "用户乙", Level::High)],
                    view_injection: Some((1.0, 3)),
                    ..Default::default()
                },
            )
            .await;
            let block = format!("{}- 似乎：用户甲\n\n", profile_head());
            assert!(system.contains(&block), "{group}: {system}");
            assert!(!system.contains("用户乙"), "{group}: {system}");
        }
    }

    /// Lines that all lose leave no views group and no "just met" placeholder;
    /// with no eligible view the turn reads as one with no view.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_turn_whose_view_lines_all_lose_still_reads_as_one_that_had_lines(pool: PgPool) {
        for (min_sources, new_to_him) in [(2, false), (3, true)] {
            let system = relationship_turn_system(
                &pool,
                RelationshipTurn {
                    axes: Some(1.0),
                    views: &[("values", "用户甲", Level::High)],
                    view_injection: Some((0.0, min_sources)),
                    ..Default::default()
                },
            )
            .await;
            assert!(!system.contains("用户甲"), "{min_sources}: {system}");
            assert_eq!(
                system.contains(NEW_TO_HIM),
                new_to_him,
                "{min_sources}: {system}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn no_section_no_views_group(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                no_view_section: true,
                views: &[("values", "用户甲", Level::High)],
                ..Default::default()
            },
        )
        .await;
        assert!(!system.contains("他的观念"), "{system}");
        assert!(system.contains(NEW_TO_HIM), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_views_group_stops_at_prompt_chars(pool: PgPool) {
        let statements: Vec<String> = "一二三四五六七八九十"
            .chars()
            .map(|c| c.to_string().repeat(60))
            .collect();
        let views: Vec<(&str, &str, Level)> = statements
            .iter()
            .map(|s| ("taste", s.as_str(), Level::High))
            .collect();
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                views: &views,
                ..Default::default()
            },
        )
        .await;
        let lines: Vec<String> = statements[..9].iter().map(|s| format!("- {s}")).collect();
        let block = lines.join("\n");
        assert_eq!(block.chars().count(), 566);
        let block = format!("{}{block}\n\n", profile_head());
        assert!(system.contains(&block), "{system}");
        assert!(!system.contains(&statements[9]), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emotional_request_carries_no_views(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let user_message_id: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content) \
             VALUES ($1, 'user', '你好') RETURNING id",
        )
        .bind(session_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        seed_view(
            &pool,
            owner,
            "values",
            "用户甲",
            Level::High,
            "2026-10-01T00:00:00Z".parse().unwrap(),
        )
        .await;
        let req = emotional_request(
            &views_state(pool.clone()),
            session_id,
            owner,
            instance_id,
            user_message_id,
            "你好",
            MemoryScope::default(),
        )
        .await;
        let system = &req.messages[0].content;
        assert!(!system.contains("他的观念"), "{system}");
        assert!(!system.contains("[user_profile]"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn limits_reach_a_stranger_whole(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                axes: Some(0.0),
                limits: LIMITS,
                ..Default::default()
            },
        )
        .await;
        assert!(system.ends_with(LIMITS_BLOCK), "{system}");
        assert!(
            system.contains("[user_profile]\n（刚认识，还不了解他）"),
            "{system}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn limits_stop_at_400_characters(pool: PgPool) {
        let rows: Vec<String> = "一二三四五六七八九十甲乙"
            .chars()
            .map(|c| c.to_string().repeat(38))
            .collect();
        let limits: Vec<&str> = rows.iter().map(String::as_str).collect();
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                limits: &limits,
                ..Default::default()
            },
        )
        .await;
        let lines: Vec<String> = rows[..9].iter().map(|r| format!("- {r}")).collect();
        let lines = lines.join("\n");
        assert_eq!(lines.chars().count(), 368);
        assert!(
            system.ends_with(&format!("（照着做，不要主动提起）：\n{lines}")),
            "{system}"
        );
        for left_out in &rows[9..] {
            assert!(!system.contains(left_out.as_str()), "{system}");
        }
    }

    /// Spec 2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md
    /// §5.2.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn every_scope_reads_the_limits(pool: PgPool) {
        for memory_scope in [
            MemoryScope::Full,
            MemoryScope::NeutralAndRelationship,
            MemoryScope::RelationshipOnly,
            MemoryScope::NeutralOnly,
            MemoryScope::InsightsOnly,
            MemoryScope::None,
        ] {
            let system = relationship_turn_system(
                &pool,
                RelationshipTurn {
                    memory_scope,
                    limits: LIMITS,
                    ..Default::default()
                },
            )
            .await;
            assert!(system.contains(LIMITS_BLOCK), "{memory_scope:?}: {system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_group_seat_reads_the_limits(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                group: true,
                limits: LIMITS,
                ..Default::default()
            },
        )
        .await;
        assert!(system.contains(LIMITS_BLOCK), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn another_users_limits_are_not_read(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                limits: LIMITS,
                limits_of_another_user: true,
                ..Default::default()
            },
        )
        .await;
        assert!(!system.contains("[limits]"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emotional_request_carries_the_limits_and_no_profile(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "在吗", 0.0, None).await;
        seed_limits(&pool, session_id, owner, LIMITS).await;
        let state = crate::routes::companion::test_state(pool.clone());

        for memory_scope in [
            MemoryScope::Full,
            MemoryScope::NeutralAndRelationship,
            MemoryScope::RelationshipOnly,
            MemoryScope::NeutralOnly,
            MemoryScope::InsightsOnly,
            MemoryScope::None,
        ] {
            let req = emotional_request(
                &state,
                session_id,
                owner,
                instance_id,
                driving,
                "在吗",
                memory_scope,
            )
            .await;
            let system = &req.messages[0].content;
            assert!(system.ends_with(LIMITS_BLOCK), "{memory_scope:?}: {system}");
            assert!(!system.contains("[user_profile]"), "{system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_shared_search_returns_no_limit_row(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let mut further = unit_embedding(3);
        further[3] = 0.8;
        further[4] = 0.6;
        for (content, domain, embedding) in [
            ("不要叫他宝宝", "limit", unit_embedding(3)),
            ("喜欢爬山", "everyday", further),
        ] {
            let metadata = serde_json::json!({ "domain": domain });
            MemoryRepo { pool: &pool }
                .upsert(
                    MemoryLayer::Profile,
                    session_id,
                    owner,
                    None,
                    content,
                    &embedding,
                    Some("preference"),
                    Some(&metadata),
                )
                .await
                .unwrap();
        }
        let floors = RecallFloors {
            profile: 0.5,
            relationship: 0.5,
        };
        for floors in [None, Some(floors)] {
            let plan = RecallPlan {
                floors,
                ..quota_plan(TEXT_RECALL_TIER)
            };
            let (profile_groups, _) = recall_memory_with_embedding(
                &pool,
                owner,
                instance_id,
                &unit_embedding(3),
                true,
                true,
                &plan,
            )
            .await
            .rendered(gate(5, 5));
            assert_eq!(profile_items(&profile_groups), ["喜欢爬山"]);
        }
    }

    /// The first meeting's monthly line lands in `[now]` right after the
    /// birthday line, on the user's local date, with no relationship memory
    /// to put in `[relationship_memories]`.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn anniversary_line_renders_under_now(pool: PgPool) {
        let system = relationship_turn_system(
            &pool,
            RelationshipTurn {
                met_a_month_ago: true,
                ..Default::default()
            },
        )
        .await;
        let now_block = &system[system.find("[now]").unwrap()..system.find("[iron_rules").unwrap()];
        assert!(
            now_block.contains("明天是你的生日。\n今天是你们认识满 1 个月的日子。"),
            "{now_block}"
        );
        assert!(
            system.contains(&format!("[relationship_memories]\n{NO_MEMORY_YET}")),
            "{system}"
        );
    }

    #[test]
    fn reaction_quote_source_matches_what_history_shows() {
        assert_eq!(
            reaction_quote_source("唔。（凑近）今晚想吃什么", true),
            "今晚想吃什么"
        );
        // Stripping would empty it: the raw text still identifies the message.
        assert_eq!(reaction_quote_source("（凑近）", true), "（凑近）");
        assert_eq!(
            reaction_quote_source("唔。（凑近）今晚想吃什么", false),
            "唔。（凑近）今晚想吃什么"
        );
        assert_eq!(reaction_quote_source("  ", true), "");
    }

    async fn rated_row(pool: &PgPool, session_id: Uuid, at: &str, social: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, $3::timestamptz) RETURNING id",
        )
        .bind(session_id)
        .bind(serde_json::json!({"needs": {"social": social, "emotional": "mid"}}))
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn load_bearing_defaults_without_a_persona(pool: PgPool) {
        let (habits, sleeper) = load_bearing(&pool, Uuid::new_v4()).await.unwrap();
        assert_eq!(habits, eros_engine_core::needs::Habits::default());
        assert!(sleeper.is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn load_bearing_reads_the_cards_clock(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        assert!(load_bearing(&pool, instance_id).await.unwrap().1.is_none());
        sqlx::query(
            "UPDATE engine.persona_genomes g \
                SET art_metadata = g.art_metadata || '{\"timezone\":\"Asia/Taipei\",\"chronotype\":\"nightowl\"}'::jsonb \
               FROM engine.persona_instances i WHERE i.id = $1 AND g.id = i.genome_id",
        )
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();
        let sleeper = load_bearing(&pool, instance_id).await.unwrap().1.unwrap();
        assert_eq!(sleeper.tz, chrono_tz::Asia::Taipei);
        assert_eq!(
            sleeper.chronotype,
            eros_engine_core::sleep::Chronotype::Nightowl
        );
    }

    fn taipei() -> Option<crate::prompt::Sleeper> {
        Some(crate::prompt::Sleeper {
            tz: chrono_tz::Asia::Taipei,
            chronotype: eros_engine_core::sleep::Chronotype::Normal,
        })
    }

    fn utc(s: &str) -> chrono::DateTime<chrono::Utc> {
        s.parse().unwrap()
    }

    /// A user row carrying `state` as its snapshot.
    async fn state_row(
        pool: &PgPool,
        session_id: Uuid,
        at: &str,
        state: &eros_engine_core::drives::State,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, 'user', '', $2, $3::timestamptz) RETURNING id",
        )
        .bind(session_id)
        .bind(serde_json::json!({
            "needs": eros_engine_core::needs::snapshot_json(state, &Default::default())
        }))
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Spec §7.5, §11.2: over the hours she is asleep time away does not run
    /// and her mood comes back faster. Taipei's 01:00 to 07:00 is 17:00 to
    /// 23:00 UTC.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_night_asleep_is_folded_into_her_state(pool: PgPool) {
        use eros_engine_core::needs::NeedLevel;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(&pool, owner, instance_id).await;
        let mut state = eros_engine_core::drives::State::at_rest(0);
        state.base.anxiety = 0.7;
        state.mood.anxiety = 0.7;
        // 23:00 on her clock; read at 08:00.
        state_row(&pool, session_id, "2026-10-01T15:00:00Z", &state).await;
        let now = utc("2026-10-02T00:00:00Z");
        let awake = load_state(&pool, instance_id, None, now, Default::default(), None)
            .await
            .unwrap()
            .unwrap();
        let slept = load_state(&pool, instance_id, None, now, Default::default(), taipei())
            .await
            .unwrap()
            .unwrap();
        assert!(awake.asleep.is_empty());
        assert_eq!(
            slept.asleep[0],
            eros_engine_core::drives::Span {
                from: utc("2026-10-01T17:00:00Z"),
                to: utc("2026-10-01T23:00:00Z"),
            }
        );
        let level = |f: &Folded| eros_engine_core::needs::levels(&f.state).needs.social;
        assert_eq!(level(&awake), NeedLevel::High, "nine hours with nobody");
        assert_eq!(level(&slept), NeedLevel::Mid, "three of them awake");
        assert!(
            slept.state.mood.anxiety < awake.state.mood.anxiety,
            "{} {}",
            slept.state.mood.anxiety,
            awake.state.mood.anxiety
        );
    }

    /// Her sleep starts half an hour after the stored message, and not
    /// while something she is in the middle of is under way.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn her_sleep_waits_for_quiet_and_for_what_she_is_doing(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(&pool, owner, instance_id).await;
        let state = eros_engine_core::drives::State::at_rest(0);
        // 03:00 on her clock, read at 05:00.
        let row = state_row(&pool, session_id, "2026-10-01T19:00:00Z", &state).await;
        let got = load_state(
            &pool,
            instance_id,
            None,
            utc("2026-10-01T21:00:00Z"),
            Default::default(),
            taipei(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(got.asleep[0].from, utc("2026-10-01T19:30:00Z"));
        assert_eq!(got.asleep[0].to, utc("2026-10-01T23:00:00Z"));

        // Stored at 23:00 the night before, with a date until 02:00; read
        // three days on.
        sqlx::query("DELETE FROM engine.chat_messages WHERE id = $1")
            .bind(row)
            .execute(&pool)
            .await
            .unwrap();
        state_row(&pool, session_id, "2026-10-01T15:00:00Z", &state).await;
        sqlx::query(
            "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'd', 'on_a_date', '2026-10-01T16:30:00Z', '2026-10-01T18:00:00Z')",
        )
        .bind(instance_id)
        .bind(session_id)
        .execute(&pool)
        .await
        .unwrap();
        let got = load_state(
            &pool,
            instance_id,
            None,
            utc("2026-10-04T15:00:00Z"),
            Default::default(),
            taipei(),
        )
        .await
        .unwrap()
        .unwrap();
        let spans: Vec<_> = got.asleep.iter().take(3).map(|s| (s.from, s.to)).collect();
        assert_eq!(
            spans,
            [
                (utc("2026-10-01T18:00:00Z"), utc("2026-10-01T23:00:00Z")),
                (utc("2026-10-02T17:00:00Z"), utc("2026-10-02T23:00:00Z")),
                (utc("2026-10-03T17:00:00Z"), utc("2026-10-03T23:00:00Z")),
            ]
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn load_needs_folds_the_newest_snapshot_to_now(pool: PgPool) {
        use eros_engine_core::needs::NeedLevel;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(&pool, owner, instance_id).await;
        rated_row(&pool, session_id, "2026-10-01T00:00:00Z", "low").await;
        let now: chrono::DateTime<chrono::Utc> = "2026-10-02T00:30:00Z".parse().unwrap();
        let got = load_needs(&pool, instance_id, None, now, Default::default(), None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            got.needs.social,
            NeedLevel::High,
            "a day with nobody to talk to"
        );
        assert_eq!(got.needs.emotional, NeedLevel::Mid);
        assert_eq!(got.feelings, Default::default());
        assert!(
            load_needs(&pool, Uuid::new_v4(), None, now, Default::default(), None)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn load_needs_with_an_anchor_folds_to_the_anchor_not_to_now(pool: PgPool) {
        use eros_engine_core::needs::NeedLevel;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(&pool, owner, instance_id).await;
        rated_row(&pool, session_id, "2026-10-01T00:00:00Z", "low").await;
        let anchor = rated_row(&pool, session_id, "2026-10-01T00:30:00Z", "high").await;
        let far: chrono::DateTime<chrono::Utc> = "2026-10-05T00:00:00Z".parse().unwrap();
        let got = load_state(
            &pool,
            instance_id,
            Some(anchor),
            far,
            Default::default(),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            got.at,
            "2026-10-01T00:30:00Z"
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap()
        );
        assert_eq!(
            eros_engine_core::needs::levels(&got.state).needs.social,
            NeedLevel::Low,
            "half an hour on, not four days"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn load_state_folds_the_events_since_the_snapshot(pool: PgPool) {
        use eros_engine_core::needs::NeedLevel;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id =
            crate::routes::companion::testutil::seed_session(&pool, owner, instance_id).await;
        rated_row(&pool, session_id, "2026-10-01T00:00:00Z", "mid").await;
        for (key, kind, started) in [
            // At the snapshot's own instant: already in it.
            ("a", "got_hit_by_stranger", "2026-10-01T00:00:00Z"),
            ("b", "want_quarrel", "2026-10-01T00:10:00Z"),
            // After the read: not yet.
            ("c", "period_scare", "2026-10-01T00:30:00Z"),
            // A kind that moves nothing.
            ("d", "reading", "2026-10-01T00:05:00Z"),
        ] {
            sqlx::query(
                "INSERT INTO engine.persona_events (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, $3, $4, $5::timestamptz, $5::timestamptz + interval '1 hour')",
            )
            .bind(instance_id)
            .bind(session_id)
            .bind(key)
            .bind(kind)
            .bind(started)
            .execute(&pool)
            .await
            .unwrap();
        }
        let now: chrono::DateTime<chrono::Utc> = "2026-10-01T00:20:00Z".parse().unwrap();
        let got = load_state(&pool, instance_id, None, now, Default::default(), None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(got.inputs.len(), 1, "{:?}", got.inputs);
        let l = eros_engine_core::needs::levels(&got.state);
        assert_eq!(l.feelings.irritability, NeedLevel::Mid);
        assert_eq!(l.feelings.fear, NeedLevel::Low);
    }

    /// Spec 2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-
    /// design.md §5.6: sex her ask with a variant placed adds to `play` what
    /// the user's own without protection does.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn load_state_folds_sex_without_protection_as_more_play(pool: PgPool) {
        use eros_engine_core::drives::{apply_deltas, Dim};
        let mut play = Vec::new();
        for variant in [None, Some("unprotected"), Some("angry")] {
            let owner = Uuid::new_v4();
            let instance_id = seed_persona_instance(&pool, owner).await;
            let session_id =
                crate::routes::companion::testutil::seed_session(&pool, owner, instance_id).await;
            rated_row(&pool, session_id, "2026-10-01T00:00:00Z", "low").await;
            sqlx::query(
                "WITH placed AS (INSERT INTO engine.persona_events \
                     (instance_id, session_id, event_key, kind, started_at, ends_at) \
                 VALUES ($1, $2, 'k', 'having_sex_together', '2026-10-01T00:10:00Z', \
                         '2026-10-01T00:40:00Z') RETURNING id) \
                 INSERT INTO engine.life_choices \
                     (session_id, kind, status, variant, asked_at, event_id) \
                 SELECT $2, 'sleep_together', 'accepted', $3, '2026-10-01T00:10:00Z', id \
                   FROM placed",
            )
            .bind(instance_id)
            .bind(session_id)
            .bind(variant)
            .execute(&pool)
            .await
            .unwrap();
            // At the event's own instant, so that nothing decays after it.
            let got = load_state(
                &pool,
                instance_id,
                None,
                "2026-10-01T00:10:00Z".parse().unwrap(),
                Default::default(),
                None,
            )
            .await
            .unwrap()
            .unwrap();
            play.push(got.state);
        }
        let mut want = play[0].clone();
        apply_deltas(&mut want, eros_engine_core::needs::UNPROTECTED_SEX);
        assert!(want.base.get(Dim::Play) > play[0].base.get(Dim::Play));
        for state in &play[1..] {
            assert!((state.base.get(Dim::Play) - want.base.get(Dim::Play)).abs() < 1e-9);
        }
    }

    // ─── build_emotional_reply_request (spec 2026-11-12-chat-tone-emotional-design.md §4) ───

    async fn emotional_row(
        pool: &PgPool,
        session_id: Uuid,
        role: &str,
        content: &str,
        secs: f64,
        metadata: Option<serde_json::Value>,
    ) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata, sent_at) \
             VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5::float8)) \
             RETURNING id",
        )
        .bind(session_id)
        .bind(role)
        .bind(content)
        .bind(metadata)
        .bind(secs)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Four episodes, `EP-1` the oldest.
    async fn emotional_episodes(pool: &PgPool, instance_id: Uuid) {
        for i in 1..=4i32 {
            sqlx::query(
                "INSERT INTO engine.relationship_episodes \
                     (instance_id, summary, started_at, ended_at) \
                 VALUES ($1, $2, \
                         '2026-11-01T00:00:00Z'::timestamptz + make_interval(days => $3), \
                         '2026-11-01T01:00:00Z'::timestamptz + make_interval(days => $3))",
            )
            .bind(instance_id)
            .bind(format!("EP-{i}"))
            .bind(i)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    async fn emotional_request(
        state: &AppState,
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        user_message_id: Uuid,
        content: &str,
        memory_scope: MemoryScope,
    ) -> ChatRequest {
        emotional_request_drawn(
            state,
            session_id,
            owner,
            instance_id,
            user_message_id,
            content,
            memory_scope,
            None,
        )
        .await
    }

    /// [`emotional_request`] with `reply_model` as the turn's drawn model.
    #[allow(clippy::too_many_arguments)]
    async fn emotional_request_drawn(
        state: &AppState,
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        user_message_id: Uuid,
        content: &str,
        memory_scope: MemoryScope,
        reply_model: Option<ResolvedModel>,
    ) -> ChatRequest {
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec!["JUDGE-HINT".into()],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: content.into(),
                message_id: user_message_id,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope,
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 3,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let (req, _tags) = build_emotional_reply_request(
            state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            user_message_id,
            &crate::prompt::NowContext::default(),
            // What the scene state held before the turn, as the turn's
            // entrance reads it.
            &TurnFacts {
                before: eros_engine_store::scene_state::SceneStateRepo { pool: &state.pool }
                    .before(instance_id, Some(user_message_id), chrono::Utc::now())
                    .await
                    .unwrap(),
                reply_model,
                ..Default::default()
            },
            eros_engine_core::tone::Tone::Emotional,
        )
        .await
        .expect("build_emotional_reply_request succeeds");
        req
    }

    /// Spec 2026-12-20-no-earlier-scene-on-a-together-start-reply-model-
    /// vision-and-inline-softening-design.md §6.2: an `emotional` request
    /// ends on the driving row, read with its picture's placeholder, so the
    /// picture the turn attaches lands on it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emotional_request_ends_on_the_row_that_carries_the_picture(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(
            &pool,
            session_id,
            "user",
            "今天好累",
            0.0,
            Some(serde_json::json!({ "image_url": "https://x/y.png", "image_seen": true })),
        )
        .await;
        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "今天好累",
            MemoryScope::default(),
        )
        .await;
        let last = req.messages.last().expect("the driving line");
        assert_eq!(last.role, "user");
        assert_eq!(last.content, "[用户发送了一张图片]\n\n今天好累");
    }

    /// Spec 2026-12-20-no-earlier-scene-on-a-together-start-reply-model-
    /// vision-and-inline-softening-design.md §6.2: a builder sends the model
    /// the turn drew, and draws none of its own.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_builder_uses_the_turns_drawn_model(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "今天好累", 0.0, None).await;
        let state = crate::routes::companion::test_state(pool.clone());
        let drawn = ResolvedModel {
            model: "x/y".into(),
            fallback_model: vec!["x/z".into()],
            ..state.model_config.resolve(CHAT_TASK, None)
        };
        let req = emotional_request_drawn(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "今天好累",
            MemoryScope::default(),
            Some(drawn),
        )
        .await;
        assert_eq!(req.model, "x/y");
        assert_eq!(req.fallback_model, vec!["x/z".to_string()]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_is_the_system_prompt_and_the_driving_line(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        emotional_row(&pool, session_id, "user", "早", 0.0, None).await;
        emotional_row(
            &pool,
            session_id,
            "assistant",
            "早呀。今天也要加油。",
            1.0,
            None,
        )
        .await;
        let driving = emotional_row(&pool, session_id, "user", "今天好累", 2.0, None).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "今天好累",
            MemoryScope::default(),
        )
        .await;

        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[0].role, "system");
        assert_eq!(req.messages[1].role, "user");
        assert_eq!(req.messages[1].content, "今天好累");
        let system = &req.messages[0].content;
        for gone in ["早呀", "[user_profile]", "JUDGE-HINT", "[inner_state]"] {
            assert!(!system.contains(gone), "{gone} must not render: {system}");
        }
        assert!(
            system.contains("[reply_length]\n最多 1 句，不超过 40 字"),
            "{system}"
        );
        assert_eq!(req.task.as_deref(), Some(CHAT_TASK));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_shows_the_three_latest_episodes(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "在吗", 0.0, None).await;
        emotional_episodes(&pool, instance_id).await;
        sqlx::query(
            "INSERT INTO engine.relationship_arcs (instance_id, opening, arc, folded_through) \
             VALUES ($1, 'ARC-OPENING', 'ARC-BODY', now())",
        )
        .bind(instance_id)
        .execute(&pool)
        .await
        .unwrap();
        MemoryRepo { pool: &pool }
            .upsert(
                MemoryLayer::Relationship,
                session_id,
                owner,
                Some(instance_id),
                "用户：RAW-ROW",
                &unit_embedding(3),
                None,
                None,
            )
            .await
            .unwrap();

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "在吗",
            MemoryScope::default(),
        )
        .await;
        let system = &req.messages[0].content;

        let at = |needle: &str| {
            system
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} must render: {system}"))
        };
        assert!(at("[relationship_memories]") < at("EP-2"));
        assert!(at("EP-2") < at("EP-3") && at("EP-3") < at("EP-4"));
        for gone in ["EP-1", "ARC-OPENING", "ARC-BODY", "RAW-ROW"] {
            assert!(!system.contains(gone), "{gone} must not render: {system}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_reads_no_episode_with_the_relationship_layer_off(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "在吗", 0.0, None).await;
        emotional_episodes(&pool, instance_id).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "在吗",
            MemoryScope::NeutralOnly,
        )
        .await;
        let system = &req.messages[0].content;
        assert!(!system.contains("EP-"), "{system}");
        assert!(
            system.contains("[relationship_memories]\n（还没有专属记忆，慢慢来）"),
            "{system}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_survives_a_driving_row_outside_the_session(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        emotional_row(&pool, session_id, "user", "别的话", 0.0, None).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            Uuid::new_v4(),
            "在吗",
            MemoryScope::default(),
        )
        .await;
        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[1].role, "user");
        assert_eq!(req.messages[1].content, "在吗");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_keeps_the_image_preamble(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(
            &pool,
            session_id,
            "user",
            "",
            0.0,
            Some(serde_json::json!({
                "image_url": "https://example.test/cat.png",
                "vision": { "description": "一只猫" }
            })),
        )
        .await;
        let row = ChatRepo { pool: &pool }
            .history_up_to(session_id, driving, 1)
            .await
            .unwrap()
            .pop()
            .expect("the driving row");
        let want = model_facing_user_text(&row, false);
        assert!(
            want.contains("一只猫"),
            "the fixture has a preamble: {want}"
        );

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "",
            MemoryScope::default(),
        )
        .await;
        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[1].content, want);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_system_request_holds_the_system_message_alone(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        emotional_row(&pool, session_id, "user", "早", 0.0, None).await;
        let driving = emotional_row(&pool, session_id, "user", "今天好累", 1.0, None).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let full = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "今天好累",
            MemoryScope::default(),
        )
        .await;

        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec!["JUDGE-HINT".into()],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: None,
            refusal_free: false,
        };
        let input = DecisionInput {
            event: Event::UserMessage {
                content: "今天好累".into(),
                message_id: driving,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::default(),
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: None,
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 2,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let (system_only, _tags) = build_emotional_system_request(
            &state,
            &input,
            &plan,
            owner,
            instance_id,
            &crate::prompt::NowContext::default(),
            &TurnFacts::default(),
            eros_engine_core::tone::Tone::Emotional,
        )
        .await
        .expect("build_emotional_system_request succeeds");

        assert_eq!(system_only.messages.len(), 1, "{:?}", system_only.messages);
        assert_eq!(system_only.messages[0].role, "system");
        assert_eq!(system_only.messages[0].content, full.messages[0].content);
    }

    // ─── The emotional reply to a user action (spec 2026-11-12-emotional-action-replies-design.md §4) ───

    #[allow(clippy::too_many_arguments)]
    async fn emotional_action_request(
        state: &AppState,
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        driving: Uuid,
        content: &str,
        action: eros_engine_core::types::UserAction,
        response: eros_engine_core::types::ActionResponse,
        tip_personality: Option<&str>,
    ) -> ChatRequest {
        let plan = ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec![],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: Some(response),
            refusal_free: false,
        };
        let mut persona = window_test_persona(instance_id, owner);
        persona.genome.tip_personality = tip_personality.map(str::to_string);
        let input = DecisionInput {
            event: Event::UserMessage {
                content: content.into(),
                message_id: driving,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::default(),
                affinity_scope: Default::default(),
                quote: Default::default(),
                action: Some(action),
                outfit: None,
                fkk: false,
            },
            affinity: window_test_affinity(session_id, owner, instance_id),
            persona,
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 2,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        };
        let (req, _tags) = build_emotional_reply_request(
            state,
            &input,
            &plan,
            session_id,
            owner,
            instance_id,
            driving,
            &crate::prompt::NowContext::default(),
            &TurnFacts::default(),
            eros_engine_core::tone::Tone::Emotional,
        )
        .await
        .expect("build_emotional_reply_request succeeds");
        req
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_tells_her_what_she_decided(pool: PgPool) {
        use eros_engine_core::types::{ActionResponse, UserAction};
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        emotional_row(&pool, session_id, "user", "早", 0.0, None).await;
        let driving = emotional_row(
            &pool,
            session_id,
            "user",
            "",
            1.0,
            Some(serde_json::json!({"action": {"type": "touch"}})),
        )
        .await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_action_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "",
            UserAction::Touch,
            ActionResponse::Refuse,
            None,
        )
        .await;
        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[1].content, "（伸手想摸你）");
        let system = &req.messages[0].content;
        assert!(
            system.contains("[user_action]\n对方伸手想摸你，你没有接受。用你自己的话回应：怎么说随你的性子，吊着对方、含糊带过都行，但别说成你同意了。"),
            "{system}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_keeps_the_tip_personality(pool: PgPool) {
        use eros_engine_core::types::{ActionResponse, UserAction};
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(
            &pool,
            session_id,
            "user",
            "",
            0.0,
            Some(serde_json::json!({"action": {"type": "tip", "amount_usd": 5.0}})),
        )
        .await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_action_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "",
            UserAction::Tip { amount_usd: 5.0 },
            ActionResponse::Accept,
            Some("傲娇"),
        )
        .await;
        let system = &req.messages[0].content;
        assert!(system.contains("[user_action]\n"), "{system}");
        assert!(system.contains("代入你「傲娇」的打赏人格"), "{system}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn emotional_request_fallback_keeps_the_marker(pool: PgPool) {
        use eros_engine_core::types::{ActionResponse, UserAction};
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = emotional_action_request(
            &state,
            session_id,
            owner,
            instance_id,
            Uuid::new_v4(),
            "在吗",
            UserAction::Touch,
            ActionResponse::Accept,
            None,
        )
        .await;
        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[1].content, "（伸手想摸你）在吗");
    }

    // ─── The erotic request (spec 2026-11-27-erotic-tone-design.md §7) ───

    const EROTIC_TIER_4_LINE: &str = "- 你现在很想要对方：语气放软、放慢，带着勾人的意味";

    /// A pair at chemistry tier 4 under the full scope, with a user action
    /// when `action` names one. `erotic` is the builders' flag.
    fn erotic_input(
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        driving: Uuid,
        content: &str,
        action: Option<eros_engine_core::types::UserAction>,
    ) -> DecisionInput {
        let mut affinity = window_test_affinity(session_id, owner, instance_id);
        (affinity.intimacy, affinity.tension) = (0.7, 0.7);
        assert_eq!(affinity.chem_tier(), 4);
        DecisionInput {
            event: Event::UserMessage {
                content: content.into(),
                message_id: driving,
                prompt_traits: vec![],
                audit: None,
                tier: None,
                memory_scope: MemoryScope::default(),
                affinity_scope: eros_engine_core::scope::AffinityScope::full(),
                quote: Default::default(),
                action,
                outfit: None,
                fkk: false,
            },
            affinity,
            persona: window_test_persona(instance_id, owner),
            signals: eros_engine_core::types::ConversationSignals {
                message_count: 2,
                hours_since_last_message: 0.1,
                ghost_streak: 0,
                hours_since_last_ghost: None,
            },
        }
    }

    fn erotic_plan(response: Option<eros_engine_core::types::ActionResponse>) -> ActionPlan {
        ActionPlan {
            action_type: eros_engine_core::types::ActionType::ReplyText,
            reply_style: eros_engine_core::types::ReplyStyle::Neutral,
            affinity_deltas: Default::default(),
            energy_cost: 0.0,
            context_hints: vec!["JUDGE-HINT".into()],
            reply_mode: None,
            nudges: Default::default(),
            clothing: None,
            image_caption: None,
            image_ref: eros_engine_core::types::ImageRef::Face,
            aspect_ratio: None,
            action_response: response,
            refusal_free: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn erotic_reply_request(
        state: &AppState,
        session_id: Uuid,
        owner: Uuid,
        instance_id: Uuid,
        driving: Uuid,
        content: &str,
        action: Option<(
            eros_engine_core::types::UserAction,
            eros_engine_core::types::ActionResponse,
        )>,
        erotic: bool,
    ) -> ChatRequest {
        let (action, response) = action.unzip();
        let input = erotic_input(session_id, owner, instance_id, driving, content, action);
        let (req, _tags) = build_emotional_reply_request(
            state,
            &input,
            &erotic_plan(response),
            session_id,
            owner,
            instance_id,
            driving,
            &crate::prompt::NowContext::default(),
            &TurnFacts::default(),
            if erotic {
                eros_engine_core::tone::Tone::Erotic
            } else {
                eros_engine_core::tone::Tone::Emotional
            },
        )
        .await
        .expect("build_emotional_reply_request succeeds");
        req
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_erotic_request_is_the_system_prompt_and_the_driving_line(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        emotional_row(&pool, session_id, "user", "早", 0.0, None).await;
        emotional_row(&pool, session_id, "assistant", "早呀。", 1.0, None).await;
        let driving = emotional_row(&pool, session_id, "user", "想你了", 2.0, None).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = erotic_reply_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "想你了",
            None,
            true,
        )
        .await;

        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[0].role, "system");
        assert_eq!(req.messages[1].role, "user");
        assert_eq!(req.messages[1].content, "想你了");
        let system = &req.messages[0].content;
        assert!(system.contains("[relationship]\n你是用户的"), "{system}");
        assert!(
            system.contains(&format!(
                "[this_turn]（这一轮自然融入，别刻意）\n{EROTIC_TIER_4_LINE}"
            )),
            "{system}"
        );
        for gone in [
            "早呀",
            "[user_profile]",
            "JUDGE-HINT",
            "[inner_state]",
            "[mood]",
            "[feelings]",
        ] {
            assert!(!system.contains(gone), "{gone} must not render: {system}");
        }
        assert!(
            system.contains("[reply_length]\n最多 1 句，不超过 40 字"),
            "{system}"
        );
    }

    /// The flag decides, not the affinity: the same warm pair under the same
    /// scope gets the plain `emotional` request without it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_emotional_request_does_not_move(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "今天好累", 0.0, None).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let plain = emotional_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "今天好累",
            MemoryScope::default(),
        )
        .await;
        let off = erotic_reply_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "今天好累",
            None,
            false,
        )
        .await;
        for gone in ["[relationship]", "[this_turn]", "很想要对方"] {
            assert!(!off.messages[0].content.contains(gone), "{gone}");
        }
        assert_eq!(off.messages[0].content, plain.messages[0].content);
        assert_eq!(off.messages[1].content, plain.messages[1].content);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_erotic_action_request_keeps_user_action(pool: PgPool) {
        use eros_engine_core::types::{ActionResponse, UserAction};
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(
            &pool,
            session_id,
            "user",
            "",
            0.0,
            Some(serde_json::json!({"action": {"type": "sex_together"}})),
        )
        .await;

        let state = crate::routes::companion::test_state(pool.clone());
        let req = erotic_reply_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "",
            Some((UserAction::sex_together(), ActionResponse::Accept)),
            true,
        )
        .await;
        assert_eq!(req.messages.len(), 2, "{:?}", req.messages);
        assert_eq!(req.messages[1].content, "（想和你上床）");
        let system = &req.messages[0].content;
        assert!(system.contains("[user_action]\n"), "{system}");
        assert!(system.contains(EROTIC_TIER_4_LINE), "{system}");
        assert!(system.contains("[relationship]"), "{system}");
    }

    /// Frith needs no World system: it is off in `test_state`, on every
    /// template.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_frith_reaches_chat_with_the_world_system_off(pool: PgPool) {
        use eros_engine_core::tone::Tone;
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "想你了", 0.0, None).await;
        let state = crate::routes::companion::test_state(pool.clone());
        let mut input = erotic_input(session_id, owner, instance_id, driving, "想你了", None);
        if let Event::UserMessage { memory_scope, .. } = &mut input.event {
            *memory_scope = MemoryScope::None;
        }
        let plan = erotic_plan(None);
        let now = crate::prompt::NowContext::default();
        let facts = TurnFacts::default();
        let prompts = || async {
            let (chat, _) = build_reply_request(
                &state,
                &input,
                &plan,
                session_id,
                owner,
                instance_id,
                driving,
                &now,
                false,
                &facts,
            )
            .await
            .unwrap();
            let mut all = vec![chat.messages[0].content.clone()];
            for tone in [Tone::Emotional, Tone::Erotic, Tone::Drowsy] {
                let (req, _) = build_emotional_system_request(
                    &state,
                    &input,
                    &plan,
                    owner,
                    instance_id,
                    &now,
                    &facts,
                    tone,
                )
                .await
                .unwrap();
                all.push(req.messages[0].content.clone());
            }
            all
        };
        for p in prompts().await {
            assert!(!p.contains("[acquaintances]"), "{p}");
        }

        // Nine relations: the eight newest are read.
        let relations = eros_engine_store::relations::RelationRepo { pool: &pool };
        for i in 0..9 {
            let other = seed_persona_instance(&pool, owner).await;
            relations
                .put_frith(instance_id, other, &format!("旧识{i}"), false)
                .await
                .unwrap();
        }
        for p in prompts().await {
            assert!(p.contains("\n\n[acquaintances]\n"), "{p}");
            assert_eq!(p.matches("：旧识").count(), 8, "{p}");
            assert!(p.contains("：旧识8。") && !p.contains("旧识0"), "{p}");
        }
    }

    /// What grew between them is World system content: it needs the flags and
    /// the enrollment `[world_memories]` needs, and no digest. Frith needs
    /// neither.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_philia_reaches_chat_where_world_memories_would(pool: PgPool) {
        let owner = Uuid::new_v4();
        let me = seed_persona_instance(&pool, owner).await;
        let other = seed_persona_instance(&pool, owner).await;
        eros_engine_store::relations::RelationRepo { pool: &pool }
            .put_frith(me, other, "旧识", false)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.persona_philias (a_instance_id, b_instance_id, status) \
             VALUES ($1, $2, 'partner')",
        )
        .bind(me.min(other))
        .bind(me.max(other))
        .execute(&pool)
        .await
        .unwrap();
        let mut on = crate::routes::companion::test_state(pool.clone());
        on.world_configured = true;
        let lines = |state: AppState| async move {
            let ctx = fetch_world_context(&state, owner, me, None, false).await;
            let ctx = ctx.expect("Frith is there in every case");
            assert!(ctx.digest.is_empty() && ctx.fragments.is_empty());
            assert!(ctx.acquaintances[0].contains("：旧识。"));
            ctx.acquaintances[0].contains("你们现在是伙伴。")
        };
        assert!(!lines(on.clone()).await, "not enrolled");
        sqlx::query("INSERT INTO engine.world_enrollments (owner_uid) VALUES ($1)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        assert!(lines(on.clone()).await, "no digest needed");
        let mut muted = on.clone();
        muted.config.world.prompt_disabled = true;
        let mut off = on.clone();
        off.config.world.disabled = true;
        let mut unconfigured = on.clone();
        unconfigured.world_configured = false;
        for state in [muted, off, unconfigured] {
            assert!(!lines(state).await);
        }
        assert!(
            fetch_world_context(&on, owner, me, None, true)
                .await
                .is_none(),
            "a group speaker reads the member lines"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_erotic_system_request_holds_the_system_message_alone(pool: PgPool) {
        let owner = Uuid::new_v4();
        let instance_id = seed_persona_instance(&pool, owner).await;
        let session_id = make_session(&pool, owner, Some(instance_id)).await;
        let driving = emotional_row(&pool, session_id, "user", "想你了", 0.0, None).await;

        let state = crate::routes::companion::test_state(pool.clone());
        let full = erotic_reply_request(
            &state,
            session_id,
            owner,
            instance_id,
            driving,
            "想你了",
            None,
            true,
        )
        .await;
        let input = erotic_input(session_id, owner, instance_id, driving, "想你了", None);
        let (system_only, _tags) = build_emotional_system_request(
            &state,
            &input,
            &erotic_plan(None),
            owner,
            instance_id,
            &crate::prompt::NowContext::default(),
            &TurnFacts::default(),
            eros_engine_core::tone::Tone::Erotic,
        )
        .await
        .expect("build_emotional_system_request succeeds");
        assert_eq!(system_only.messages.len(), 1, "{:?}", system_only.messages);
        assert_eq!(system_only.messages[0].content, full.messages[0].content);
    }
}
