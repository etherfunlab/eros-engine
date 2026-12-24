// SPDX-License-Identifier: AGPL-3.0-only
//! Profile rebuild: the derived `human_insights` row is regenerated from the
//! user's fact ledger, never patched from its previous value.
//!
//! The ledger is read as fact groups, selected by importance within a
//! character budget, and put to the model in two calls: a reality call that
//! writes every profile column but `kinks`, and a kinks call that writes
//! `kinks` (spec 2026-12-21-rebuild-selection-two-calls-and-button-only-
//! turns-design.md). Each call owns its half of the row: a call that fails
//! leaves its half as stored while the other half is still written.
//!
//! A rebuild runs for one user at a time and always ends by releasing that
//! user's `human_profile_state` claim, so the idle-flush sweeper below and any
//! other caller can hand it a user without tracking the claim themselves.
//! `Ok` and `Empty` settle the pending counter; `Failed` keeps it for the
//! bounded retry in `ProfileStateRepo`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use uuid::Uuid;

use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::human_fact::{FactGroup, HumanFactRepo, HumanFactRow, Recurrence};
use eros_engine_store::human_insight::{project_profile, HumanInsightRepo, ProjectedColumns};
use eros_engine_store::insight::{InsightEventInsert, InsightEventRepo};
use eros_engine_store::parse_error_payload;
use eros_engine_store::profile_state::{ClaimToken, ProfileStateRepo};

use super::press_habits;
use crate::state::AppState;

/// Cap on the reality call's rendered input, in characters.
pub const REALITY_BUDGET_CHARS: usize = 16_000;
/// Cap on the kinks call's block of reality-evidence groups, in characters.
pub const STATED_BUDGET_CHARS: usize = 4_000;
/// Cap on the kinks call's block of roleplay groups, in characters.
pub const ROLEPLAY_BUDGET_CHARS: usize = 8_000;
/// How many groups the reality selection brings each domain up to before the
/// remaining budget is spent by rank alone.
const DOMAIN_FLOOR: usize = 3;
pub const PROFILE_REBUILD_TASK: &str = "profile_rebuild";
/// Sentinel OpenRouter `user` for rebuild calls, so their spend is attributable
/// apart from the other background subsystems (dreaming `…111`, world `…112`,
/// stories `…113`). Not a real auth UUID; cannot collide with a real user.
pub(crate) const PROFILE_REBUILD_AUDIT_USER: &str = "11111111-1111-1111-1111-111111111114";

/// What a rebuild did to the profile row.
#[derive(Debug, PartialEq)]
pub enum RebuildOutcome {
    /// At least one half of the profile was replaced, and no call failed.
    Ok,
    /// Nothing to write: no ledger facts, or the model supported no field.
    Empty,
    /// A call got no usable reply, or the write failed. The half of a failed
    /// call is untouched.
    Failed,
}

// ── Selection ───────────────────────────────────────────────────────────

/// A rendered line's characters plus the newline that joins it to the next.
fn line_cost(line: &str) -> usize {
    line.chars().count() + 1
}

/// One group as one line: the representative's content and evidence type,
/// the strongest persistence among the members, the counts summed over them.
fn group_line(g: &FactGroup) -> String {
    let representative = &g.facts[0];
    // `unknown` says nothing the model can use, so the segment is dropped.
    let persistence = match g.persistence() {
        "unknown" => String::new(),
        p => format!("持续性: {p}；"),
    };
    let frequency = if g.occurrences() > 1 {
        format!("，×{}，{} 个会话", g.occurrences(), g.session_count())
    } else {
        String::new()
    };
    let members = if g.facts.len() > 1 {
        format!("；组内 {} 条", g.facts.len())
    } else {
        String::new()
    };
    // The labels are printed as their literal codes: the prompts' rules name
    // `transient`, `repeated_across_sessions` and `roleplay_expression`.
    format!(
        "- {}（证据: {}；{persistence}复现: {}{frequency}；最近 {}{members}）",
        representative.content,
        representative.evidence_type,
        g.recurrence().as_str(),
        g.last_seen_at().format("%Y-%m-%d"),
    )
}

/// The domain a group is filed under: its representative's.
fn domain_of(g: &FactGroup) -> &str {
    &g.facts[0].domain
}

/// What a selection hands a prompt.
#[derive(Debug, PartialEq)]
pub(crate) struct Selection {
    /// `## domain` blocks of one line per admitted group; empty when nothing
    /// was admitted.
    pub text: String,
    /// Every candidate group was admitted.
    pub complete: bool,
}

/// Groups admitted so far against a character budget. The output counts each
/// line with its newline, a `## domain` header the first time a domain
/// appears, and no newline after the last line.
struct Walk<'a> {
    budget: usize,
    used: usize,
    domains: Vec<(&'a str, Vec<String>)>,
    admitted: HashSet<Uuid>,
}

impl<'a> Walk<'a> {
    fn new(budget: usize) -> Self {
        Walk {
            budget,
            used: 0,
            domains: Vec::new(),
            admitted: HashSet::new(),
        }
    }

    /// Admit `g` when its line (and its domain's header, if new) still fits,
    /// and say whether it went in. A group that does not fit is passed over:
    /// the walk goes on to smaller ones. A group already in is left alone.
    fn admit(&mut self, g: &'a FactGroup) -> bool {
        if self.admitted.contains(&g.group_id) {
            return false;
        }
        let line = group_line(g);
        let domain = domain_of(g);
        let slot = self.domains.iter().position(|(d, _)| *d == domain);
        let header = if slot.is_none() {
            line_cost(&format!("## {domain}"))
        } else {
            0
        };
        let cost = header + line_cost(&line);
        if (self.used + cost).saturating_sub(1) > self.budget {
            return false;
        }
        self.used += cost;
        self.admitted.insert(g.group_id);
        match slot {
            Some(i) => self.domains[i].1.push(line),
            None => self.domains.push((domain, vec![line])),
        }
        true
    }

    fn admitted_in(&self, domain: &str) -> usize {
        self.domains
            .iter()
            .find(|(d, _)| *d == domain)
            .map_or(0, |(_, lines)| lines.len())
    }

    fn finish(self, candidates: usize) -> Selection {
        Selection {
            complete: self.admitted.len() == candidates,
            text: self
                .domains
                .into_iter()
                .flat_map(|(domain, lines)| std::iter::once(format!("## {domain}")).chain(lines))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

/// How long a group's facts are said to last, as the selection ranks it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Stable,
    Ongoing,
    Unknown,
    /// `transient` or `one_off`.
    Passing,
}

fn tier(g: &FactGroup) -> Tier {
    match g.persistence() {
        "stable" => Tier::Stable,
        "ongoing" => Tier::Ongoing,
        "transient" | "one_off" => Tier::Passing,
        _ => Tier::Unknown,
    }
}

/// Most sessions first, then most occurrences, then most recent. The id
/// settles what is left, so one ledger always selects the same groups.
fn by_sessions(a: &&FactGroup, b: &&FactGroup) -> Ordering {
    b.session_count()
        .cmp(&a.session_count())
        .then(b.occurrences().cmp(&a.occurrences()))
        .then(b.last_seen_at().cmp(&a.last_seen_at()))
        .then(a.group_id.cmp(&b.group_id))
}

/// The order of the long-term stage: `stable` before `ongoing`, then most
/// sessions, then most recent.
fn long_term_first(a: &&FactGroup, b: &&FactGroup) -> Ordering {
    tier(a)
        .cmp(&tier(b))
        .then(b.session_count().cmp(&a.session_count()))
        .then(b.last_seen_at().cmp(&a.last_seen_at()))
        .then(a.group_id.cmp(&b.group_id))
}

/// A reality group the kinks call reads: one filed under `kink` or
/// `sexuality`.
fn is_stated(g: &FactGroup) -> bool {
    !g.roleplay() && matches!(domain_of(g), "kink" | "sexuality")
}

/// The reality call's input (spec §4.3). Of the reality groups: the long-term
/// ones first; then every domain but `other` is brought up to `DOMAIN_FLOOR`
/// groups, one slot at a time across the domains, from its `unknown` groups
/// and its passing groups seen in more than one session; then the rest of
/// `unknown`; then the passing groups.
pub(crate) fn select_reality(groups: &[FactGroup], budget: usize) -> Selection {
    let candidates: Vec<&FactGroup> = groups.iter().filter(|g| !g.roleplay()).collect();
    let of = |wanted: fn(Tier) -> bool, order: fn(&&FactGroup, &&FactGroup) -> Ordering| {
        let mut run: Vec<&FactGroup> = candidates
            .iter()
            .copied()
            .filter(|g| wanted(tier(g)))
            .collect();
        run.sort_by(order);
        run
    };
    let long_term = of(|t| t <= Tier::Ongoing, long_term_first);
    let unknown = of(|t| t == Tier::Unknown, by_sessions);
    let passing = of(|t| t == Tier::Passing, by_sessions);

    let mut walk = Walk::new(budget);
    for g in &long_term {
        walk.admit(g);
    }

    let mut floor: BTreeMap<&str, Vec<&FactGroup>> = BTreeMap::new();
    let repeated = passing.iter().filter(|g| g.session_count() >= 2);
    for g in unknown.iter().chain(repeated) {
        if domain_of(g) != "other" {
            floor.entry(domain_of(g)).or_default().push(g);
        }
    }
    for slot in 1..=DOMAIN_FLOOR {
        for (domain, run) in &floor {
            if walk.admitted_in(domain) >= slot {
                continue;
            }
            // The slot goes to the domain's first candidate that fits.
            for g in run {
                if walk.admit(g) {
                    break;
                }
            }
        }
    }

    for g in unknown.iter().chain(&passing) {
        walk.admit(g);
    }
    walk.finish(candidates.len())
}

/// The kinks call's block of what the user stated or did in reality (spec
/// §4.4): the reality groups of the `kink` and `sexuality` domains, `stable`
/// first, then `ongoing`, `unknown` and the passing ones.
pub(crate) fn select_stated(groups: &[FactGroup], budget: usize) -> Selection {
    let mut candidates: Vec<&FactGroup> = groups.iter().filter(|g| is_stated(g)).collect();
    candidates.sort_by(|a, b| tier(a).cmp(&tier(b)).then_with(|| by_sessions(a, b)));
    select_in_order(&candidates, budget)
}

/// The kinks call's block of roleplay groups (spec §4.4), most sessions first.
pub(crate) fn select_roleplay(groups: &[FactGroup], budget: usize) -> Selection {
    let mut candidates: Vec<&FactGroup> = groups.iter().filter(|g| g.roleplay()).collect();
    candidates.sort_by(by_sessions);
    select_in_order(&candidates, budget)
}

fn select_in_order(ordered: &[&FactGroup], budget: usize) -> Selection {
    let mut walk = Walk::new(budget);
    for g in ordered {
        walk.admit(g);
    }
    walk.finish(ordered.len())
}

/// A row that can support a profile field. A `transient` fact never repeated
/// across sessions supports none (the prompts' transient rule).
fn usable(r: &HumanFactRow) -> bool {
    r.persistence != "transient" || r.recurrence() == Recurrence::RepeatedAcrossSessions
}

/// The reality call's input, or `None` when the call is not made: no usable
/// row among the reality groups, or nothing that fits the budget.
fn reality_input(groups: &[FactGroup], budget: usize) -> Option<Selection> {
    let owed = groups
        .iter()
        .filter(|g| !g.roleplay())
        .any(|g| g.facts.iter().any(usable));
    let selection = select_reality(groups, budget);
    (owed && !selection.text.is_empty()).then_some(selection)
}

/// The kinks call's two blocks of facts (stated, roleplay), or `None` when the
/// call is not made: no usable row among its groups, or nothing that fits
/// either budget, and no counted habit (`press_habits::habit_lines`) either.
fn kinks_input(
    groups: &[FactGroup],
    habits: &str,
    stated_budget: usize,
    roleplay_budget: usize,
) -> Option<(Selection, Selection)> {
    let owed = groups
        .iter()
        .filter(|g| g.roleplay() || is_stated(g))
        .any(|g| g.facts.iter().any(usable));
    let stated = select_stated(groups, stated_budget);
    let roleplay = select_roleplay(groups, roleplay_budget);
    let facts = owed && !(stated.text.is_empty() && roleplay.text.is_empty());
    (facts || !habits.is_empty()).then_some((stated, roleplay))
}

// ── The rebuild ─────────────────────────────────────────────────────────

/// Rebuild one user's profile from their ledger and release their claim.
///
/// The caller already holds the claim (`ProfileStateRepo::claim` /
/// `claim_due`) and passes its token: claiming is what keeps two workers off
/// the same user, and this function only settles the state row once it is
/// done. A rebuild whose token is no longer the claim (the user was erased, a
/// fact was deleted, or a stale claim was taken over) writes and settles
/// nothing, and the outcome is `Empty`.
pub(crate) async fn rebuild_user(
    state: &AppState,
    user_id: Uuid,
    token: ClaimToken,
) -> RebuildOutcome {
    let Some(outcome) = rebuild(state, user_id, token).await else {
        return RebuildOutcome::Empty;
    };
    let repo = ProfileStateRepo { pool: &state.pool };
    if outcome == RebuildOutcome::Failed {
        strike_out_clear(state, user_id, token).await;
    }
    let released = match outcome {
        RebuildOutcome::Failed => repo.finish_failed(user_id, token).await,
        RebuildOutcome::Ok | RebuildOutcome::Empty => repo.finish_ok(user_id, token).await,
    };
    // An unreleased claim is not lost work: it goes stale and is re-claimed.
    if let Err(e) = released {
        tracing::warn!(%user_id, "profile rebuild: releasing the claim failed: {e}");
    }
    outcome
}

/// A rebuild owed to a deleted fact that is about to strike out (its last
/// allowed failure) clears the profile, so the deleted fact does not stay in it
/// until the next new fact (spec 2026-11-10-row-deletion §5.1). Any other
/// failure keeps the profile. Fail-open: a read or clear error leaves the
/// profile as it was.
async fn strike_out_clear(state: &AppState, user_id: Uuid, token: ClaimToken) {
    let striking = match (ProfileStateRepo { pool: &state.pool }).load(user_id).await {
        Ok(Some(s)) => {
            s.rebuild_due
                && s.rebuild_failures + 1 >= eros_engine_store::profile_state::MAX_REBUILD_FAILURES
        }
        Ok(None) => false,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: reading the state row failed: {e}");
            false
        }
    };
    if !striking {
        return;
    }
    if let Err(e) = (HumanInsightRepo { pool: &state.pool })
        .clear_profile_if_claimed(user_id, token)
        .await
    {
        tracing::warn!(%user_id, "profile rebuild: clearing a struck-out profile failed: {e}");
    }
}

/// The two halves of the profile, as the audit rows name them.
const REALITY_HALF: &str = "reality";
const KINKS_HALF: &str = "kinks";

/// What one model call of a rebuild came back with.
enum Asked {
    /// A transport error: the model said nothing, so there is nothing to
    /// audit.
    NoReply,
    /// A reply that is not a JSON object; the payload is the parse-error
    /// record.
    Unreadable {
        payload: serde_json::Value,
        generation_id: Option<String>,
    },
    Object {
        object: serde_json::Value,
        generation_id: Option<String>,
    },
}

/// What a rebuild does to one half of the profile.
enum Half<T> {
    /// Its call failed: the half stays as stored.
    Keep,
    /// Its call was not made, or its reply supported nothing.
    Clear,
    Replace(T),
}

impl<T> Half<T> {
    /// The value to write, `None` to keep the stored half.
    fn to_write(&self, empty: T) -> Option<T>
    where
        T: Clone,
    {
        match self {
            Half::Keep => None,
            Half::Clear => Some(empty),
            Half::Replace(v) => Some(v.clone()),
        }
    }
}

/// One `profile` audit row a rebuild owes.
struct AuditRow {
    half: &'static str,
    status: &'static str,
    payload: serde_json::Value,
    generation_id: Option<String>,
}

/// One model call of a rebuild, on the `profile_rebuild` task block.
async fn ask(state: &AppState, user_id: Uuid, prompt: String) -> Asked {
    let resolved = state.model_config.resolve_profile_rebuild();
    let req = ChatRequest {
        model: resolved.model,
        fallback_model: resolved.fallback_model,
        messages: vec![ChatMessage {
            role: "user".into(),
            content: prompt,
        }],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(PROFILE_REBUILD_AUDIT_USER.into()),
        task: Some(PROFILE_REBUILD_TASK.into()),
        ..Default::default()
    };
    // No reply, no audit row: the table records what a model said, and a
    // transport error says nothing.
    let started = std::time::Instant::now();
    let resp = match state.openrouter.execute(req).await {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: LLM call failed: {e}");
            return Asked::NoReply;
        }
    };
    let generation_id = super::record_generation(
        &state.pool,
        super::GenerationRecord {
            task: PROFILE_REBUILD_TASK,
            session_id: None,
            generation_id: resp.generation_id.as_deref(),
            model: resp.model.as_deref(),
            served_model: resp.model.as_deref(),
            usage: resp.usage.as_ref(),
            first_token_ms: None,
            duration_ms: Some(super::elapsed_ms(started)),
        },
    )
    .await;

    let raw = resp.reply.trim();
    // A bare scalar or array parses as JSON but is no profile: that is a reply
    // the model got wrong, to be retried, not a profile with nothing in it.
    match super::parse_llm_json::<serde_json::Value>(raw).filter(serde_json::Value::is_object) {
        Some(object) => Asked::Object {
            object,
            generation_id,
        },
        None => {
            // `finish_reason = "length"` makes truncation readable apart from
            // a malformed reply without inspecting the (capped) raw text.
            let mut payload = parse_error_payload(raw);
            if let Some(reason) = resp.finish_reason.as_deref() {
                payload["finish_reason"] = reason.into();
            }
            Asked::Unreadable {
                payload,
                generation_id,
            }
        }
    }
}

/// Turn one call's result into what happens to its half, and note the audit
/// row its reply is owed. `asked` is `None` for a call that was not made;
/// `project` reads the half out of the model's object, `None` when the object
/// supports nothing of it.
fn settle<T>(
    half: &'static str,
    asked: Option<Asked>,
    project: impl FnOnce(&serde_json::Value) -> Option<T>,
    audit: &mut Vec<AuditRow>,
) -> Half<T> {
    let mut row = |status, payload, generation_id| {
        audit.push(AuditRow {
            half,
            status,
            payload,
            generation_id,
        })
    };
    match asked {
        None => Half::Clear,
        Some(Asked::NoReply) => Half::Keep,
        Some(Asked::Unreadable {
            payload,
            generation_id,
        }) => {
            row("parse_error", payload, generation_id);
            Half::Keep
        }
        Some(Asked::Object {
            object,
            generation_id,
        }) => match project(&object) {
            Some(value) => {
                row("ok", object, generation_id);
                Half::Replace(value)
            }
            None => {
                row("empty", object, generation_id);
                Half::Clear
            }
        },
    }
}

/// `None` when the claim was gone before the profile write (see
/// `HumanInsightRepo::write_halves_if_claimed`): the state row is then no
/// longer this rebuild's to settle.
async fn rebuild(state: &AppState, user_id: Uuid, token: ClaimToken) -> Option<RebuildOutcome> {
    let rows = match (HumanFactRepo { pool: &state.pool })
        .list_for_user(user_id)
        .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: ledger read failed: {e}");
            return Some(RebuildOutcome::Failed);
        }
    };
    // Without facts there is nothing to ask the model, and the counter that
    // brought the user here would otherwise trigger the same empty rebuild again.
    // A profile the ledger no longer supports is cleared.
    if rows.is_empty() {
        return clear(state, user_id, token).await;
    }
    let presses = match (ChatRepo { pool: &state.pool })
        .action_presses(user_id, press_habits::since(chrono::Utc::now()))
        .await
    {
        Ok(presses) => presses,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: reading action presses failed: {e}");
            return Some(RebuildOutcome::Failed);
        }
    };
    let habits = press_habits::habit_lines(&presses);
    let groups = FactGroup::fold(rows);
    let reality_in = reality_input(&groups, REALITY_BUDGET_CHARS);
    let kinks_in = kinks_input(&groups, &habits, STATED_BUDGET_CHARS, ROLEPLAY_BUDGET_CHARS);
    // Neither call is owed (a ledger of nothing but transient facts that
    // never recurred across sessions, and no habit): the replies are always `{}`,
    // so no model call is spent and the profile is cleared.
    if reality_in.is_none() && kinks_in.is_none() {
        return clear(state, user_id, token).await;
    }

    let (reality_asked, kinks_asked) = tokio::join!(
        async {
            match &reality_in {
                Some(s) => {
                    let prompt = crate::prompt::reality_rebuild_prompt(&s.text, s.complete);
                    Some(ask(state, user_id, prompt).await)
                }
                None => None,
            }
        },
        async {
            match &kinks_in {
                Some((stated, roleplay)) => {
                    let prompt = crate::prompt::kinks_rebuild_prompt(
                        &stated.text,
                        &roleplay.text,
                        &habits,
                        stated.complete && roleplay.complete,
                    );
                    Some(ask(state, user_id, prompt).await)
                }
                None => None,
            }
        },
    );

    // Each reply may write its own half and nothing else, whatever the model
    // returned: the reality call's `kinks` is dropped, and only `kinks` is
    // read from the kinks call. The projection is pure and cannot see the
    // ledger, so the guards that need it live here.
    // mental_health records only what the user said about their health; with
    // no reality fact of a health domain there is nothing it could restate.
    let health_fact = groups.iter().filter(|g| !g.roleplay()).any(|g| {
        g.facts
            .iter()
            .any(|r| r.domain == "health" || r.domain == "mental_health")
    });
    let mut audit = Vec::new();
    let reality = settle(
        REALITY_HALF,
        reality_asked,
        |object| {
            let mut columns = project_profile(object);
            columns.kinks = Vec::new();
            if !health_fact {
                columns.mental_health = None;
            }
            (!columns.reality_is_empty()).then_some(columns)
        },
        &mut audit,
    );
    let kinks = settle(
        KINKS_HALF,
        kinks_asked,
        |object| Some(project_profile(object).kinks).filter(|k| !k.is_empty()),
        &mut audit,
    );

    let failed = matches!(reality, Half::Keep) || matches!(kinks, Half::Keep);
    let replaced = matches!(reality, Half::Replace(_)) || matches!(kinks, Half::Replace(_));
    let reality_write = reality.to_write(ProjectedColumns::default());
    let kinks_write = kinks.to_write(Vec::new());
    // With both calls failed both halves are kept and the write changes
    // nothing, but it still says whether the claim holds: no audit row is
    // written under a user who was erased meanwhile.
    match (HumanInsightRepo { pool: &state.pool })
        .write_halves_if_claimed(
            user_id,
            token,
            reality_write.as_ref(),
            kinks_write.as_deref(),
        )
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::info!(
                %user_id,
                "profile rebuild: claim gone before the write, profile not written"
            );
            return None;
        }
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: profile write failed: {e}");
            return Some(RebuildOutcome::Failed);
        }
    }
    // The rows of one rebuild share a run id, so a reader counts rebuilds by it.
    let run_id = Uuid::new_v4();
    for row in audit {
        write_profile_event(&state.pool, user_id, run_id, row).await;
    }
    Some(if failed {
        RebuildOutcome::Failed
    } else if replaced {
        RebuildOutcome::Ok
    } else {
        RebuildOutcome::Empty
    })
}

/// The `Empty` outcome of a ledger that supports no profile: an existing
/// profile is emptied (spec 2026-11-10-row-deletion-and-deletion-stream-
/// design.md §5.4), so a deleted fact never outlives its rebuild. `None` when
/// the claim was gone, as for the profile write.
async fn clear(state: &AppState, user_id: Uuid, token: ClaimToken) -> Option<RebuildOutcome> {
    match (HumanInsightRepo { pool: &state.pool })
        .clear_profile_if_claimed(user_id, token)
        .await
    {
        Ok(true) => Some(RebuildOutcome::Empty),
        Ok(false) => None,
        Err(e) => {
            tracing::warn!(%user_id, "profile rebuild: clearing the profile failed: {e}");
            Some(RebuildOutcome::Failed)
        }
    }
}

/// Append one `profile`-stage audit row. The rebuild belongs to the user, not
/// to a session or message, so both pointers stay empty. The payload is the
/// model's object as returned (or the parse-error record), not the projected
/// columns, so a value the projection dropped stays visible to an operator;
/// the engine adds `_half`, which says whose reply the row holds. Fail-open:
/// a lost audit row must not undo a rebuild.
async fn write_profile_event(pool: &sqlx::PgPool, user_id: Uuid, run_id: Uuid, row: AuditRow) {
    let mut payload = row.payload;
    if let Some(object) = payload.as_object_mut() {
        object.insert("_half".into(), row.half.into());
    }
    let ev = InsightEventInsert {
        run_id,
        user_id,
        session_id: None,
        message_id: None,
        stage: "profile",
        status: row.status,
        payload: Some(payload),
        generation_id: row.generation_id,
    };
    if let Err(e) = (InsightEventRepo { pool }).record(ev).await {
        tracing::warn!("insight event (profile) persist failed: {e}");
    }
}

/// Run forever, rebuilding users whose new facts have sat idle. Spawn once at
/// server startup; returns at once when the configured tick is zero.
pub async fn sweeper(state: AppState) {
    let cfg = state.config.profile_rebuild.clone();
    if cfg.tick.is_zero() {
        tracing::info!("profile rebuild sweeper disabled (PROFILE_REBUILD_DISABLED=1 or tick=0)");
        return;
    }
    tracing::info!(
        tick = ?cfg.tick,
        idle = ?cfg.idle,
        claim_stale = ?cfg.claim_stale,
        batch = cfg.batch,
        "profile rebuild sweeper starting"
    );

    let mut tick = tokio::time::interval(cfg.tick);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let claimed = match (ProfileStateRepo { pool: &state.pool })
            .claim_due(cfg.idle, cfg.claim_stale, cfg.batch)
            .await
        {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!("profile rebuild claim failed: {e}");
                continue;
            }
        };
        if claimed.is_empty() {
            continue;
        }
        let (ok, empty, failed, skipped) = rebuild_claimed(&state, &claimed).await;
        tracing::info!(ok, empty, failed, skipped, "profile rebuild: users swept");
    }
}

/// Rebuild a claimed batch one user at a time and tally the outcomes as
/// `(ok, empty, failed, skipped)`.
///
/// The whole batch was claimed at once, so a user late in the line would
/// otherwise reach its turn with a claim older than the stale window and be
/// rebuilt a second time by another instance. Each claim is therefore
/// refreshed just before its rebuild. A user whose claim cannot be refreshed
/// is skipped: the state row is gone (erased) or the claim was released, and
/// either way no model call should be spent on it.
async fn rebuild_claimed(state: &AppState, claimed: &[(Uuid, ClaimToken)]) -> (u32, u32, u32, u32) {
    let repo = ProfileStateRepo { pool: &state.pool };
    let (mut ok, mut empty, mut failed, mut skipped) = (0, 0, 0, 0);
    for (user_id, token) in claimed {
        let token = match repo.refresh_claim(*user_id, *token).await {
            Ok(Some(token)) => token,
            Ok(None) => {
                skipped += 1;
                continue;
            }
            Err(e) => {
                // The claim stays as it was and goes stale into a later sweep.
                tracing::warn!(%user_id, "profile rebuild: refreshing the claim failed: {e}");
                skipped += 1;
                continue;
            }
        };
        match rebuild_user(state, *user_id, token).await {
            RebuildOutcome::Ok => ok += 1,
            RebuildOutcome::Empty => empty += 1,
            RebuildOutcome::Failed => failed += 1,
        }
    }
    (ok, empty, failed, skipped)
}

#[cfg(test)]
mod tests {
    use super::super::dreaming::SYSTEM_AUDIT_USER;
    use super::super::story::STORY_AUDIT_USER;
    use super::super::world::WORLD_AUDIT_USER;
    use super::*;
    use chrono::{TimeZone, Utc};
    use eros_engine_store::erasure::ErasureRepo;
    use eros_engine_store::human_fact::{FactInput, FactSource, HumanFactRepo};
    use eros_engine_store::profile_state::ProfileStateRepo;
    use sqlx::PgPool;
    use std::time::Duration;
    use wiremock::matchers::{method, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn row(
        content: &str,
        domain: &str,
        occurrences: i32,
        last_seen_day: u32,
        persistence: &str,
    ) -> HumanFactRow {
        let seen = Utc
            .with_ymd_and_hms(2026, 10, last_seen_day, 8, 30, 0)
            .unwrap();
        HumanFactRow {
            id: Uuid::new_v4(),
            user_id: Uuid::nil(),
            content: content.into(),
            category: "other".into(),
            domain: domain.into(),
            evidence_type: "explicit_statement".into(),
            temporality: "current".into(),
            persistence: persistence.into(),
            confidence: "high".into(),
            occurrences,
            session_count: if occurrences > 1 { 2 } else { 1 },
            first_seen_at: seen,
            last_seen_at: seen,
            group_id: Uuid::new_v4(),
        }
    }

    // ── Selection (spec 2026-12-21-rebuild-selection-two-calls-and-button-
    //    only-turns-design.md §4) ─────────────────────────────────────────

    /// A one-member reality group seen on day `last_seen_day` of October.
    fn group(
        content: &str,
        domain: &str,
        persistence: &str,
        sessions: i32,
        last_seen_day: u32,
    ) -> FactGroup {
        let mut r = row(content, domain, sessions, last_seen_day, persistence);
        r.session_count = sessions;
        FactGroup {
            group_id: r.group_id,
            facts: vec![r],
        }
    }

    fn roleplay(mut g: FactGroup) -> FactGroup {
        for f in &mut g.facts {
            f.evidence_type = "roleplay_expression".into();
        }
        g
    }

    /// The contents of the selected lines, in output order.
    fn picked(s: &Selection) -> Vec<String> {
        s.text
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|l| l.split('（').next().unwrap().to_string())
            .collect()
    }

    fn chars(s: &str) -> usize {
        s.chars().count()
    }

    #[test]
    fn the_group_line() {
        let once = group("在做后端", "career", "unknown", 1, 20);
        assert_eq!(
            group_line(&once),
            "- 在做后端（证据: explicit_statement；复现: once；最近 2026-10-20）",
            "persistence is omitted when unknown; no frequency tail for a single occurrence"
        );

        // Three members: the representative's words, the strongest
        // persistence, the counts summed, the latest day, the member count.
        let mut lead = row("爱爬山", "hobby", 3, 21, "unknown");
        lead.session_count = 2;
        let mut second = row("喜欢爬山", "hobby", 1, 25, "stable");
        second.session_count = 1;
        let mut third = row("常去爬山", "hobby", 1, 9, "transient");
        third.session_count = 1;
        let three = FactGroup {
            group_id: Uuid::new_v4(),
            facts: vec![lead, second, third],
        };
        assert_eq!(
            group_line(&three),
            "- 爱爬山（证据: explicit_statement；持续性: stable；\
             复现: repeated_across_sessions，×5，4 个会话；最近 2026-10-25；组内 3 条）"
        );

        let mut in_session = row("在煮面", "lifestyle", 2, 22, "transient");
        in_session.session_count = 1;
        let g = FactGroup {
            group_id: Uuid::new_v4(),
            facts: vec![in_session],
        };
        assert!(
            group_line(&g).contains("持续性: transient；复现: repeated_in_session，×2，1 个会话；")
        );
    }

    #[test]
    fn long_term_groups_come_before_a_more_repeated_unknown() {
        let groups = vec![
            group("聊过天气", "lifestyle", "unknown", 9, 30),
            group("在读研", "education", "ongoing", 1, 2),
            group("是独生子", "family", "stable", 1, 1),
            group("今天很累", "lifestyle", "transient", 1, 31),
        ];
        let all = select_reality(&groups, usize::MAX);
        assert_eq!(
            picked(&all),
            ["是独生子", "在读研", "聊过天气", "今天很累"],
            "stable, ongoing, unknown, then the passing ones: {}",
            all.text
        );
        assert!(all.complete);

        // With room for two lines only, the long-term pair is what stays.
        let two = select_reality(&groups[1..3], usize::MAX);
        let tight = select_reality(&groups, chars(&two.text));
        assert_eq!(picked(&tight), ["是独生子", "在读研"]);
        assert!(!tight.complete);
    }

    #[test]
    fn long_term_ranks_by_sessions_then_recency() {
        let groups = vec![
            group("甲", "career", "stable", 1, 20),
            group("乙", "career", "stable", 3, 1),
            group("丙", "career", "stable", 1, 25),
            group("丁", "career", "ongoing", 9, 30),
        ];
        assert_eq!(
            picked(&select_reality(&groups, usize::MAX)),
            ["乙", "丙", "甲", "丁"]
        );
    }

    #[test]
    fn the_floor_reaches_a_small_domain() {
        // `lifestyle` holds the five most repeated groups; `family` and
        // `hobby` hold one little-repeated group each.
        let mut groups: Vec<FactGroup> = (1..=5)
            .map(|i| group(&format!("生活{i}"), "lifestyle", "unknown", 10 - i, 20))
            .collect();
        groups.push(group("有个妹妹", "family", "unknown", 1, 3));
        groups.push(group("爱钓鱼", "hobby", "one_off", 2, 4));

        // Room for five lines and the three headers: by rank alone all five
        // would be lifestyle's.
        let five = [
            "## lifestyle",
            &group_line(&groups[0]),
            &group_line(&groups[1]),
            &group_line(&groups[2]),
            "## family",
            &group_line(&groups[5]),
            "## hobby",
            &group_line(&groups[6]),
        ]
        .join("\n");
        let s = select_reality(&groups, chars(&five));
        assert_eq!(
            picked(&s),
            ["有个妹妹", "爱钓鱼", "生活1", "生活2", "生活3"],
            "each domain gets its first before any gets its second: {}",
            s.text
        );
        assert!(!s.complete);
    }

    /// A domain whose first floor candidate does not fit is offered its
    /// next one in the same slot, not passed over until the budget is gone.
    #[test]
    fn the_floor_goes_past_a_group_that_does_not_fit() {
        let long = "很长".repeat(300);
        let groups = vec![
            group(&long, "career", "unknown", 9, 20),
            group("在做后端", "career", "unknown", 1, 20),
            group("家1", "family", "unknown", 5, 20),
            group("家2", "family", "unknown", 4, 20),
            group("家3", "family", "unknown", 3, 20),
        ];
        // Room for the short career line and two of family's: by the floor,
        // career gets its line before family gets its third.
        let fits = [
            "## career",
            &group_line(&groups[1]),
            "## family",
            &group_line(&groups[2]),
            &group_line(&groups[3]),
        ]
        .join("\n");
        let s = select_reality(&groups, chars(&fits));
        assert_eq!(picked(&s), ["在做后端", "家1", "家2"], "{}", s.text);
    }

    #[test]
    fn the_floor_takes_no_other_and_no_single_session_passing_group() {
        let groups = vec![
            group("生活1", "lifestyle", "unknown", 9, 20),
            group("生活2", "lifestyle", "unknown", 8, 20),
            group("杂项", "other", "unknown", 1, 3),
            group("今天加班", "career", "transient", 1, 4),
        ];
        // Room for the two lifestyle lines and nothing else: the floor has no
        // claim for `other`, nor for a passing group seen in one session.
        let two = select_reality(&groups[..2], usize::MAX);
        let s = select_reality(&groups, chars(&two.text));
        assert_eq!(picked(&s), ["生活1", "生活2"]);
        // With room, they come last, in rank order.
        assert_eq!(
            picked(&select_reality(&groups, usize::MAX)),
            ["生活1", "生活2", "杂项", "今天加班"]
        );
    }

    #[test]
    fn a_group_that_does_not_fit_is_skipped_and_the_walk_goes_on() {
        let long = "很长".repeat(40);
        let groups = vec![
            group("甲", "career", "stable", 3, 20),
            group(&long, "career", "stable", 2, 20),
            group("乙", "career", "stable", 1, 20),
        ];
        let short = select_reality(&[groups[0].clone(), groups[2].clone()], usize::MAX);
        let s = select_reality(&groups, chars(&short.text));
        assert_eq!(picked(&s), ["甲", "乙"]);
        assert!(!s.complete);
    }

    #[test]
    fn the_budget_counts_headers() {
        let groups = vec![
            group("one", "career", "stable", 3, 20),
            group("two", "hobby", "stable", 2, 20),
        ];
        let both = select_reality(&groups, usize::MAX);
        assert_eq!(both.text.lines().count(), 4, "two headers, two lines");
        assert_eq!(select_reality(&groups, chars(&both.text)), both);

        // One char short: the second line's header is part of its cost, so it
        // is left out with its header rather than leaving `## hobby` behind.
        let tight = chars(&both.text) - 1;
        let s = select_reality(&groups, tight);
        assert!(chars(&s.text) <= tight);
        assert_eq!(picked(&s), ["one"]);
        assert!(!s.text.contains("## hobby"));
    }

    #[test]
    fn reality_reads_no_roleplay_group() {
        let groups = vec![
            group("是医生", "career", "stable", 1, 20),
            roleplay(group("扮演医生", "career", "stable", 9, 20)),
        ];
        let s = select_reality(&groups, usize::MAX);
        assert_eq!(picked(&s), ["是医生"]);
        assert!(s.complete, "a roleplay group is no candidate of this call");
    }

    #[test]
    fn stated_reads_reality_kink_and_sexuality_only() {
        let groups = vec![
            group("说过喜欢被绑", "kink", "unknown", 5, 20),
            group("是双性恋", "sexuality", "stable", 1, 2),
            group("试过一次蒙眼", "kink", "one_off", 1, 28),
            group("在做后端", "career", "stable", 9, 20),
            roleplay(group("扮演医生", "kink", "stable", 9, 20)),
        ];
        let s = select_stated(&groups, usize::MAX);
        assert_eq!(
            picked(&s),
            ["是双性恋", "说过喜欢被绑", "试过一次蒙眼"],
            "long-term first, then unknown, then the passing ones: {}",
            s.text
        );
        assert!(s.complete);
        assert!(!select_stated(&groups, 10).complete);
    }

    #[test]
    fn roleplay_reads_roleplay_only_by_sessions() {
        let groups = vec![
            roleplay(group("扮演学生", "kink", "one_off", 1, 30)),
            roleplay(group("扮演医生", "romance", "unknown", 4, 2)),
            roleplay(group("扮演老师", "kink", "stable", 2, 9)),
            group("说过喜欢被绑", "kink", "stable", 9, 20),
        ];
        let s = select_roleplay(&groups, usize::MAX);
        assert_eq!(picked(&s), ["扮演医生", "扮演老师", "扮演学生"]);
        assert!(s.complete);
    }

    #[test]
    fn an_empty_ledger_selects_nothing() {
        for s in [
            select_reality(&[], REALITY_BUDGET_CHARS),
            select_stated(&[], STATED_BUDGET_CHARS),
            select_roleplay(&[], ROLEPLAY_BUDGET_CHARS),
        ] {
            assert_eq!((s.text.as_str(), s.complete), ("", true));
        }
    }

    /// Which calls a ledger owes: a call is made over a usable row among its
    /// own groups, and only with something that fits to put to the model.
    #[test]
    fn the_calls_a_ledger_owes() {
        let job = group("在做后端", "career", "stable", 1, 20);
        let play = roleplay(group("扮演医生", "kink", "one_off", 1, 20));
        let said = group("说过喜欢被绑", "kink", "unknown", 1, 20);
        let tired = group("今天很累", "lifestyle", "transient", 1, 20);
        let owes = |groups: &[FactGroup]| {
            (
                reality_input(groups, REALITY_BUDGET_CHARS).is_some(),
                kinks_input(groups, "", STATED_BUDGET_CHARS, ROLEPLAY_BUDGET_CHARS).is_some(),
            )
        };
        assert_eq!(owes(std::slice::from_ref(&job)), (true, false));
        assert_eq!(owes(std::slice::from_ref(&play)), (false, true));
        assert_eq!(owes(&[job.clone(), play.clone()]), (true, true));
        // A stated preference is read by both calls.
        assert_eq!(owes(std::slice::from_ref(&said)), (true, true));
        // A passing fact seen in one session supports nothing.
        assert_eq!(owes(std::slice::from_ref(&tired)), (false, false));
        assert_eq!(owes(&[tired, play.clone()]), (false, true));

        // Nothing fits: the call is not made rather than put an empty prompt.
        assert!(reality_input(&[job], 3).is_none());
        assert!(kinks_input(&[play.clone(), said.clone()], "", 3, 3).is_none());
        // One block empty, the other not: the call is still made.
        let (stated, played) = kinks_input(&[play, said], "", 3, ROLEPLAY_BUDGET_CHARS).unwrap();
        assert!(stated.text.is_empty() && !stated.complete);
        assert!(!played.text.is_empty() && played.complete);
        // A habit alone is enough.
        assert!(kinks_input(&[], "- x", 3, 3).is_some());
    }

    async fn seed_fact_as(
        pool: &PgPool,
        user_id: Uuid,
        content: &str,
        domain: &str,
        evidence_type: &str,
        persistence: &str,
    ) {
        let fact = FactInput {
            content: content.into(),
            category: "other".into(),
            domain: domain.into(),
            evidence_type: evidence_type.into(),
            temporality: "current".into(),
            persistence: persistence.into(),
            confidence: "high".into(),
        };
        let src = FactSource {
            session_id: None,
            message_id: None,
            run_id: None,
        };
        HumanFactRepo { pool }
            .upsert_run(user_id, &[fact], &src)
            .await
            .unwrap();
    }

    async fn seed_fact(pool: &PgPool, user_id: Uuid, content: &str, domain: &str) {
        seed_fact_as(
            pool,
            user_id,
            content,
            domain,
            "explicit_statement",
            "stable",
        )
        .await;
    }

    /// A state whose LLM calls go to `mock`. The caller mounts expectations.
    fn state_pointing_at(pool: PgPool, mock: &MockServer) -> AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(
                "[tasks.insight_extraction]\nmodel=\"i/m\"\nfilter_prompt=\"p\"\n\
                 [tasks.profile_rebuild]\nmodel=\"p/m\"\n",
            )
            .unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        state
    }

    /// A state whose single LLM call is answered with `reply` verbatim.
    async fn state_replying(pool: PgPool, reply: &str) -> (AppState, MockServer) {
        state_replying_after(pool, reply, Duration::ZERO).await
    }

    /// Like `state_replying`, with the reply held back for `delay`.
    async fn state_replying_after(
        pool: PgPool,
        reply: &str,
        delay: Duration,
    ) -> (AppState, MockServer) {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({
                        "id": "gen-profile", "model": "p/m",
                        "choices": [{"message": {"content": reply}}],
                    }))
                    .set_delay(delay),
            )
            .expect(1)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool, &mock);
        (state, mock)
    }

    /// The state a rebuild starts from: one pending fact, claimed. Returns the
    /// claim's token.
    async fn seed_claim(pool: &PgPool, user_id: Uuid) -> ClaimToken {
        let state_repo = ProfileStateRepo { pool };
        state_repo.bump(user_id, 1).await.unwrap();
        state_repo
            .claim(user_id, Duration::from_secs(600))
            .await
            .unwrap()
            .expect("claimed")
    }

    /// The user's current claim token.
    async fn token_of(pool: &PgPool, user_id: Uuid) -> ClaimToken {
        ProfileStateRepo { pool }
            .load(user_id)
            .await
            .unwrap()
            .and_then(|s| s.claimed_at)
            .expect("a claim")
    }

    async fn count(pool: &PgPool, sql: &str, user_id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[test]
    fn audit_users_are_pairwise_distinct() {
        let all = [
            SYSTEM_AUDIT_USER,
            WORLD_AUDIT_USER,
            STORY_AUDIT_USER,
            PROFILE_REBUILD_AUDIT_USER,
        ];
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(distinct.len(), all.len(), "{all:?}");
        assert_eq!(
            PROFILE_REBUILD_AUDIT_USER,
            "11111111-1111-1111-1111-111111111114"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_with_empty_ledger_is_empty_and_zeroes_counter(pool: PgPool) {
        let user = Uuid::new_v4();
        let state_repo = ProfileStateRepo { pool: &pool };
        state_repo.bump(user, 20).await.unwrap();
        state_repo
            .claim(user, Duration::from_secs(600))
            .await
            .unwrap()
            .expect("claimed");

        let state = crate::routes::companion::test_state(pool.clone());
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );

        let s = state_repo.load(user).await.unwrap().unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (0, None));
        assert!(s.last_rebuilt_at.is_some());
        let profiles: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (profiles, events),
            (0, 0),
            "no ledger, no profile, no audit"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn profile_audit_row_uses_stage_profile_without_session(pool: PgPool) {
        let user = Uuid::new_v4();
        let payload = serde_json::json!({"occupation": "工程师"});
        let row = AuditRow {
            half: REALITY_HALF,
            status: "ok",
            payload: payload.clone(),
            generation_id: None,
        };
        write_profile_event(&pool, user, Uuid::new_v4(), row).await;

        let (stage, status, session, message, stored): (
            String,
            String,
            Option<Uuid>,
            Option<Uuid>,
            Option<serde_json::Value>,
        ) = sqlx::query_as(
            "SELECT stage, status, session_id, message_id, payload \
             FROM engine.human_insights_events WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((stage.as_str(), status.as_str()), ("profile", "ok"));
        assert_eq!((session, message), (None, None));
        assert_eq!(
            stored,
            Some(serde_json::json!({"occupation": "工程师", "_half": "reality"})),
            "the model's object, with the half the engine adds"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_writes_profile_and_audits_ok(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, mock) = state_replying(pool.clone(), &reply.to_string()).await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Ok
        );

        let sent = mock.received_requests().await.unwrap();
        let body: serde_json::Value = sent[0].body_json().unwrap();
        assert_eq!(body["user"], PROFILE_REBUILD_AUDIT_USER);

        let occupation: Option<String> =
            sqlx::query_scalar("SELECT occupation FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(occupation.as_deref(), Some("后端工程师"));
        let (status, payload): (String, Option<serde_json::Value>) = sqlx::query_as(
            "SELECT status, payload FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "ok");
        assert_eq!(
            payload,
            Some(serde_json::json!({"occupation": "后端工程师", "_half": "reality"})),
            "audit payload is the model's JSON and its half"
        );
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.rebuild_failures), (0, 0));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_unparseable_reply_fails_and_audits_parse_error(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let (state, _mock) = state_replying(pool.clone(), "抱歉，我无法完成这个请求。").await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Failed
        );

        let status: String = sqlx::query_scalar(
            "SELECT status FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "parse_error");
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (s.pending_facts, s.rebuild_failures, s.claimed_at),
            (1, 1, None),
            "a failed rebuild keeps the pending count and releases the claim"
        );
        let profiles: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(profiles, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_reply_with_no_supported_field_is_empty_and_zeroes_counter(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "今天心情一般", "lifestyle").await;
        seed_claim(&pool, user).await;

        let (state, _mock) = state_replying(pool.clone(), "{}").await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );

        let status: String = sqlx::query_scalar(
            "SELECT status FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "empty");
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.rebuild_failures), (0, 0));
        let profiles: i64 =
            sqlx::query_scalar("SELECT count(*) FROM engine.human_insights WHERE user_id = $1")
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(profiles, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_transient_only_ledger_is_empty_without_model_call(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "在煮面",
            "lifestyle",
            "observed_behavior",
            "transient",
        )
        .await;
        seed_claim(&pool, user).await;

        // expect(0): the correct reply to such a ledger is always `{}`, so no
        // model call is spent on it.
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );

        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (0, None));
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights_events WHERE user_id = $1",
                user
            )
            .await,
            0,
            "skipped like an empty ledger: no call, no audit row"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_cross_session_transient_fact_still_calls_model(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "最近在赶版本",
            "career",
            "explicit_statement",
            "transient",
        )
        .await;
        // The prompt's transient rule admits a fact repeated across sessions.
        sqlx::query(
            "UPDATE engine.human_facts SET occurrences = 3, session_count = 2 \
             WHERE user_id = $1",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        seed_claim(&pool, user).await;

        let (state, mock) = state_replying(pool.clone(), "{}").await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Empty
        );
        assert_eq!(mock.received_requests().await.unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_roleplay_only_ledger_writes_only_kinks(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "喜欢扮演医生",
            "kink",
            "roleplay_expression",
            "one_off",
        )
        .await;
        seed_claim(&pool, user).await;

        // A reply that ignored the prompt's roleplay rule: kinks is the only
        // field such evidence may enter, the rest is dropped at write time.
        let reply = serde_json::json!({
            "occupation": "医生",
            "kinks": ["角色扮演中扮演医生"],
            "mental_health": "焦虑",
        });
        let (state, _mock) = state_replying(pool.clone(), &reply.to_string()).await;
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Ok
        );

        let (occupation, kinks, mental_health): (Option<String>, Vec<String>, Option<String>) =
            sqlx::query_as(
                "SELECT occupation, interests || personality_traits || deal_breakers || kinks, \
                        mental_health \
                 FROM engine.human_insights WHERE user_id = $1",
            )
            .bind(user)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(occupation, None);
        assert_eq!(kinks, vec!["角色扮演中扮演医生".to_string()]);
        assert_eq!(mental_health, None);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_mental_health_needs_a_health_fact(pool: PgPool) {
        let (without, with) = (Uuid::new_v4(), Uuid::new_v4());
        seed_fact(&pool, without, "是后端工程师", "career").await;
        seed_fact(&pool, with, "长期失眠", "mental_health").await;

        let mock = MockServer::start().await;
        let reply = serde_json::json!({
            "occupation": "后端工程师",
            "mental_health": "长期失眠，压力大",
        });
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-profile", "model": "p/m",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(2)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);

        for user in [without, with] {
            seed_claim(&pool, user).await;
            assert_eq!(
                rebuild_user(&state, user, token_of(&state.pool, user).await).await,
                RebuildOutcome::Ok
            );
        }
        const MH: &str = "SELECT mental_health FROM engine.human_insights WHERE user_id = $1";
        let dropped: Option<String> = sqlx::query_scalar(MH)
            .bind(without)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            dropped, None,
            "no health/mental_health fact in the ledger, nothing it could be"
        );
        let kept: Option<String> = sqlx::query_scalar(MH)
            .bind(with)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(kept.as_deref(), Some("长期失眠，压力大"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_user_truncated_reply_audits_finish_reason(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-profile", "model": "p/m",
                "choices": [{
                    "message": {"content": "{\"interests\": [\"爬山\", \"手冲"},
                    "finish_reason": "length",
                }],
            })))
            .expect(1)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        assert_eq!(
            rebuild_user(&state, user, token_of(&state.pool, user).await).await,
            RebuildOutcome::Failed
        );

        let (status, payload): (String, serde_json::Value) = sqlx::query_as(
            "SELECT status, payload FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "parse_error");
        assert_eq!(
            payload["finish_reason"].as_str(),
            Some("length"),
            "truncation is readable without the raw text: {payload}"
        );
        assert!(payload["raw"]
            .as_str()
            .unwrap()
            .starts_with("{\"interests\""));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_of_a_user_erased_mid_flight_writes_nothing(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_claim(&pool, user).await;

        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, mock) =
            state_replying_after(pool.clone(), &reply.to_string(), Duration::from_millis(600))
                .await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_user(&state, user, token_of(&state.pool, user).await).await }
        });
        // The erase lands after the model call left and before its reply does.
        while mock.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        assert_eq!(rebuild.await.unwrap(), RebuildOutcome::Empty);
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0,
            "the erased profile stays erased"
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights_events \
                 WHERE user_id = $1 AND stage = 'profile'",
                user
            )
            .await,
            0,
            "no audit row for a profile that was never written"
        );
        assert!(ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn rebuild_claimed_skips_users_whose_claim_is_gone(pool: PgPool) {
        let (kept, erased) = (Uuid::new_v4(), Uuid::new_v4());
        let mut claimed = Vec::new();
        for user in [erased, kept] {
            seed_fact(&pool, user, "是后端工程师", "career").await;
            claimed.push((user, seed_claim(&pool, user).await));
        }
        ErasureRepo { pool: &pool }
            .erase_user(erased)
            .await
            .unwrap();

        // The mock allows exactly one model call: the erased user costs none.
        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, _mock) = state_replying(pool.clone(), &reply.to_string()).await;
        assert_eq!(
            rebuild_claimed(&state, &claimed).await,
            (1, 0, 0, 1),
            "(ok, empty, failed, skipped)"
        );
        let profiles = "SELECT count(*) FROM engine.human_insights WHERE user_id = $1";
        assert_eq!(count(&pool, profiles, kept).await, 1);
        assert_eq!(count(&pool, profiles, erased).await, 0);
    }

    /// A rebuild whose claim was released and taken again while its model
    /// call was out writes nothing and settles nothing: the newer claim owns
    /// the user (spec 2026-11-10-row-deletion §5.2).
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_rebuild_outliving_its_claim_writes_and_settles_nothing(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        let first = seed_claim(&pool, user).await;

        let reply = serde_json::json!({"occupation": "后端工程师"});
        let (state, mock) =
            state_replying_after(pool.clone(), &reply.to_string(), Duration::from_millis(600))
                .await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_user(&state, user, first).await }
        });
        while mock.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // While the reply is out: the claim is released (as a deleted fact
        // does) and another worker takes it.
        sqlx::query(
            "UPDATE engine.human_profile_state \
                SET claimed_at = NULL, pending_facts = pending_facts + 1 \
              WHERE user_id = $1",
        )
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        let second = ProfileStateRepo { pool: &pool }
            .claim(user, Duration::from_secs(600))
            .await
            .unwrap()
            .expect("re-claimed");

        assert_eq!(rebuild.await.unwrap(), RebuildOutcome::Empty);
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0,
            "the stale rebuild wrote no profile"
        );
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(s.claimed_at, Some(second), "the newer claim stands");
        assert_eq!(s.pending_facts, 2, "and its count was not zeroed");
        assert!(s.last_rebuilt_at.is_none());
    }

    // ── A ledger that supports no profile clears it (spec 2026-11-10-row-
    //    deletion §5.4) ──

    /// A profile written a day ago, with one field set.
    async fn seed_profile(pool: &PgPool, user_id: Uuid) {
        eros_engine_store::human_insight::HumanInsightRepo { pool }
            .replace_profile(
                user_id,
                &crate::pipeline::profile_rebuild::project_profile(
                    &serde_json::json!({"occupation": "后端工程师", "interests": ["爬山"]}),
                ),
            )
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.human_insights SET updated_at = now() - interval '1 day' \
             WHERE user_id = $1",
        )
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// (occupation, interests, updated within the last minute).
    async fn profile_now(pool: &PgPool, user_id: Uuid) -> (Option<String>, Vec<String>, bool) {
        sqlx::query_as(
            "SELECT occupation, interests, updated_at > now() - interval '1 minute' \
             FROM engine.human_insights WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_emptied_ledger_clears_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        let token = seed_claim(&pool, user).await;
        let state = crate::routes::companion::test_state(pool.clone());

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(profile_now(&pool, user).await, (None, vec![], true));
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((s.pending_facts, s.claimed_at), (0, None));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_transient_only_ledger_clears_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        seed_fact_as(
            &pool,
            user,
            "今天有点累",
            "lifestyle",
            "explicit_self_report",
            "transient",
        )
        .await;
        let token = seed_claim(&pool, user).await;
        let state = crate::routes::companion::test_state(pool.clone());

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(profile_now(&pool, user).await, (None, vec![], true));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_empty_projection_clears_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        seed_fact(&pool, user, "今天心情一般", "lifestyle").await;
        let token = seed_claim(&pool, user).await;
        let (state, _mock) = state_replying(pool.clone(), "{}").await;

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(profile_now(&pool, user).await, (None, vec![], true));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn clearing_never_creates_a_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        let token = seed_claim(&pool, user).await;
        let state = crate::routes::companion::test_state(pool.clone());

        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Empty
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0
        );
    }

    /// A failed call or an unreadable reply says nothing about the ledger:
    /// its half of the profile stays. (The row itself is written: the kinks
    /// half, which this ledger owes no call, is cleared.)
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_or_unreadable_reply_keeps_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_profile(&pool, user).await;
        seed_fact(&pool, user, "是后端工程师", "career").await;

        let token = seed_claim(&pool, user).await;
        let (state, _mock) = state_replying(pool.clone(), "抱歉，我无法完成这个请求。").await;
        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Failed
        );
        assert_eq!(
            halves_now(&pool, user).await,
            (Some("后端工程师".into()), vec!["爬山".to_string()], vec![])
        );

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        let token = ProfileStateRepo { pool: &pool }
            .claim(user, Duration::ZERO)
            .await
            .unwrap()
            .expect("claimed");
        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Failed
        );
        assert_eq!(
            halves_now(&pool, user).await,
            (Some("后端工程师".into()), vec!["爬山".to_string()], vec![])
        );
    }

    // ── Two calls, two halves (spec 2026-12-21-rebuild-selection-two-calls-
    //    and-button-only-turns-design.md §5) ──────────────────────────────

    /// The kinks call's request, told by a phrase only its schema carries.
    fn is_kinks_call(req: &wiremock::Request) -> bool {
        String::from_utf8_lossy(&req.body).contains("画像中的一个字段")
    }

    fn replying(reply: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "gen-profile", "model": "p/m",
            "choices": [{"message": {"content": reply}}],
        }))
    }

    /// A state whose reality call is answered with `reality` and whose kinks
    /// call with `kinks`.
    async fn state_replying_apart(
        pool: PgPool,
        reality: ResponseTemplate,
        kinks: ResponseTemplate,
    ) -> (AppState, MockServer) {
        let mock = MockServer::start().await;
        Mock::given(is_kinks_call)
            .respond_with(kinks)
            .mount(&mock)
            .await;
        Mock::given(|req: &wiremock::Request| !is_kinks_call(req))
            .respond_with(reality)
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool, &mock);
        (state, mock)
    }

    /// The prompts sent, as (reality, kinks).
    async fn prompts_sent(mock: &MockServer) -> (Option<String>, Option<String>) {
        let (mut reality, mut kinks) = (None, None);
        for req in mock.received_requests().await.unwrap() {
            let body: serde_json::Value = req.body_json().unwrap();
            let prompt = body["messages"][0]["content"].as_str().unwrap().to_string();
            if is_kinks_call(&req) {
                kinks = Some(prompt);
            } else {
                reality = Some(prompt);
            }
        }
        (reality, kinks)
    }

    /// A ledger with one fact for each call: a job, and a roleplay scene.
    async fn seed_mixed_ledger(pool: &PgPool, user: Uuid) {
        seed_fact(pool, user, "是后端工程师", "career").await;
        seed_fact_as(
            pool,
            user,
            "喜欢扮演医生",
            "kink",
            "roleplay_expression",
            "one_off",
        )
        .await;
    }

    /// (occupation, interests, kinks) as stored.
    async fn halves_now(pool: &PgPool, user: Uuid) -> (Option<String>, Vec<String>, Vec<String>) {
        sqlx::query_as(
            "SELECT occupation, interests, kinks FROM engine.human_insights WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// The rebuild's audit rows as (half, status), with how many run ids
    /// they carry between them.
    async fn audit_rows(pool: &PgPool, user: Uuid) -> (Vec<(String, String)>, i64) {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT payload->>'_half', status FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile' ORDER BY 1",
        )
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap();
        let runs = count(
            pool,
            "SELECT count(DISTINCT run_id) FROM engine.human_insights_events \
             WHERE user_id = $1 AND stage = 'profile'",
            user,
        )
        .await;
        (rows, runs)
    }

    fn pair(half: &str, status: &str) -> (String, String) {
        (half.to_string(), status.to_string())
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_mixed_ledger_makes_two_calls_and_writes_both_halves(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_mixed_ledger(&pool, user).await;
        let token = seed_claim(&pool, user).await;

        let (state, mock) = state_replying_apart(
            pool.clone(),
            replying(r#"{"occupation":"后端工程师"}"#),
            replying(r#"{"kinks":["角色扮演中扮演医生"]}"#),
        )
        .await;
        assert_eq!(rebuild_user(&state, user, token).await, RebuildOutcome::Ok);

        let (reality, kinks) = prompts_sent(&mock).await;
        let (reality, kinks) = (reality.expect("reality call"), kinks.expect("kinks call"));
        assert_eq!(mock.received_requests().await.unwrap().len(), 2);
        assert!(reality.contains("是后端工程师"));
        assert!(
            !reality.contains("roleplay_expression") && !reality.contains("喜欢扮演医生"),
            "no roleplay line reaches the reality call: {reality}"
        );
        assert!(kinks.contains("喜欢扮演医生") && !kinks.contains("是后端工程师"));
        assert!(
            kinks.contains("【角色扮演中的表现】") && !kinks.contains("【现实中的表述与行为】")
        );

        assert_eq!(
            halves_now(&pool, user).await,
            (
                Some("后端工程师".into()),
                vec![],
                vec!["角色扮演中扮演医生".to_string()]
            )
        );
        assert_eq!(
            audit_rows(&pool, user).await,
            (vec![pair("kinks", "ok"), pair("reality", "ok")], 1),
            "one row per reply, one run id for the rebuild"
        );
    }

    /// Six accepted asks over two days, `days_ago` and the day before.
    async fn seed_presses(pool: &PgPool, user: Uuid, days_ago: i32) {
        sqlx::query(
            "WITH s AS (INSERT INTO engine.chat_sessions (user_id) VALUES ($1) RETURNING id) \
             INSERT INTO engine.chat_messages (session_id, role, content, sent_at, metadata) \
             SELECT s.id, 'user', '', now() - make_interval(days => $2 + n % 2), \
                    '{\"action\": {\"type\": \"ask_massage\", \"response\": \"accept\"}}' \
               FROM s, generate_series(1, 6) n",
        )
        .bind(user)
        .bind(days_ago)
        .execute(pool)
        .await
        .unwrap();
    }

    /// A habit makes the kinks call on its own, and the reality call never
    /// reads it.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_habit_reaches_the_kinks_call_alone(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        seed_presses(&pool, user, 3).await;
        let token = seed_claim(&pool, user).await;
        let (state, mock) = state_replying_apart(
            pool.clone(),
            replying(r#"{"occupation":"后端工程师"}"#),
            replying(r#"{"kinks":["常主动要对方按摩"]}"#),
        )
        .await;
        assert_eq!(rebuild_user(&state, user, token).await, RebuildOutcome::Ok);
        let (reality, kinks) = prompts_sent(&mock).await;
        let kinks = kinks.expect("kinks call");
        assert!(
            kinks.contains("让 AI 按摩：提出 6 次，分 2 天；AI 答应 6 次；最近 "),
            "{kinks}"
        );
        assert!(!reality.expect("reality call").contains("按摩"));
        assert_eq!(halves_now(&pool, user).await.2, ["常主动要对方按摩"]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn presses_past_the_window_or_of_an_empty_ledger_make_no_call(pool: PgPool) {
        let (old, bare) = (Uuid::new_v4(), Uuid::new_v4());
        seed_fact(&pool, old, "是后端工程师", "career").await;
        seed_presses(&pool, old, 61).await;
        seed_presses(&pool, bare, 3).await;
        seed_profile(&pool, bare).await;
        let (state, mock) =
            state_replying_apart(pool.clone(), replying("{}"), replying("{}")).await;
        for user in [old, bare] {
            let token = seed_claim(&pool, user).await;
            assert_eq!(
                rebuild_user(&state, user, token).await,
                RebuildOutcome::Empty
            );
        }
        let (reality, kinks) = prompts_sent(&mock).await;
        assert!(reality.is_some() && kinks.is_none());
        assert_eq!(mock.received_requests().await.unwrap().len(), 1);
        assert!(halves_now(&pool, bare).await.2.is_empty(), "cleared");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_stated_preference_reaches_both_calls(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact_as(
            &pool,
            user,
            "说过喜欢被绑",
            "kink",
            "explicit_statement",
            "stable",
        )
        .await;
        let token = seed_claim(&pool, user).await;

        let (state, mock) = state_replying_apart(
            pool.clone(),
            replying("{}"),
            replying(r#"{"kinks":["喜欢被绑"]}"#),
        )
        .await;
        assert_eq!(rebuild_user(&state, user, token).await, RebuildOutcome::Ok);

        let (reality, kinks) = prompts_sent(&mock).await;
        assert!(reality.expect("reality call").contains("说过喜欢被绑"));
        let kinks = kinks.expect("kinks call");
        assert!(kinks.contains("说过喜欢被绑"));
        assert!(
            kinks.contains("【现实中的表述与行为】") && !kinks.contains("【角色扮演中的表现】")
        );
        assert_eq!(
            halves_now(&pool, user).await,
            (None, vec![], vec!["喜欢被绑".to_string()])
        );
        assert_eq!(
            audit_rows(&pool, user).await,
            (vec![pair("kinks", "ok"), pair("reality", "empty")], 1)
        );
    }

    /// Whatever the model returns, a reply writes its own half only.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_reply_cannot_write_the_other_half(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_mixed_ledger(&pool, user).await;
        let token = seed_claim(&pool, user).await;

        let (state, _mock) = state_replying_apart(
            pool.clone(),
            replying(r#"{"interests":["爬山"],"kinks":["现实调用写的"]}"#),
            replying(r#"{"occupation":"医生","kinks":["角色扮演中扮演医生"]}"#),
        )
        .await;
        assert_eq!(rebuild_user(&state, user, token).await, RebuildOutcome::Ok);
        assert_eq!(
            halves_now(&pool, user).await,
            (
                None,
                vec!["爬山".to_string()],
                vec!["角色扮演中扮演医生".to_string()]
            )
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn one_call_failing_keeps_its_stored_half_and_writes_the_other(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_mixed_ledger(&pool, user).await;
        eros_engine_store::human_insight::HumanInsightRepo { pool: &pool }
            .replace_profile(
                user,
                &project_profile(&serde_json::json!({
                    "occupation": "学生", "interests": ["爬山"], "kinks": ["旧的一条"],
                })),
            )
            .await
            .unwrap();
        let token = seed_claim(&pool, user).await;

        let (state, _mock) = state_replying_apart(
            pool.clone(),
            replying(r#"{"occupation":"后端工程师"}"#),
            replying("抱歉，我无法完成这个请求。"),
        )
        .await;
        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Failed
        );
        assert_eq!(
            halves_now(&pool, user).await,
            (
                Some("后端工程师".into()),
                vec![],
                vec!["旧的一条".to_string()]
            ),
            "the reality half is replaced whole, the kinks half is as stored"
        );
        assert_eq!(
            audit_rows(&pool, user).await,
            (vec![pair("kinks", "parse_error"), pair("reality", "ok")], 1)
        );
        let s = ProfileStateRepo { pool: &pool }
            .load(user)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (s.pending_facts, s.rebuild_failures, s.claimed_at),
            (1, 1, None),
            "counted as a failed rebuild, to be retried"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn both_calls_failing_keeps_the_profile(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_mixed_ledger(&pool, user).await;
        seed_profile(&pool, user).await;
        let token = seed_claim(&pool, user).await;

        let (state, _mock) =
            state_replying_apart(pool.clone(), replying("抱歉。"), ResponseTemplate::new(500))
                .await;
        assert_eq!(
            rebuild_user(&state, user, token).await,
            RebuildOutcome::Failed
        );
        assert_eq!(
            profile_now(&pool, user).await,
            (Some("后端工程师".into()), vec!["爬山".into()], false),
            "nothing is written, the row is not even touched"
        );
        assert_eq!(
            audit_rows(&pool, user).await,
            (vec![pair("reality", "parse_error")], 1),
            "the call that got no reply has no row"
        );
    }

    /// A half whose call the ledger no longer owes is cleared.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_half_whose_call_is_not_made_is_cleared(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_fact(&pool, user, "是后端工程师", "career").await;
        eros_engine_store::human_insight::HumanInsightRepo { pool: &pool }
            .replace_profile(
                user,
                &project_profile(&serde_json::json!({"kinks": ["旧的一条"]})),
            )
            .await
            .unwrap();
        let token = seed_claim(&pool, user).await;

        let (state, mock) = state_replying(pool.clone(), r#"{"occupation":"后端工程师"}"#).await;
        assert_eq!(rebuild_user(&state, user, token).await, RebuildOutcome::Ok);
        assert!(prompts_sent(&mock).await.1.is_none(), "no kinks call");
        assert_eq!(
            halves_now(&pool, user).await,
            (Some("后端工程师".into()), vec![], vec![])
        );
    }

    /// Both calls failing writes nothing to the profile, and still asks
    /// whether the claim holds: a user erased meanwhile gets no audit row.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn both_calls_failing_under_a_gone_claim_writes_no_audit_row(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_mixed_ledger(&pool, user).await;
        let token = seed_claim(&pool, user).await;

        let slow = |reply: &str| replying(reply).set_delay(Duration::from_millis(600));
        let (state, mock) =
            state_replying_apart(pool.clone(), slow("抱歉。"), slow("我无法完成。")).await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_user(&state, user, token).await }
        });
        while mock.received_requests().await.unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        assert_eq!(
            rebuild.await.unwrap(),
            RebuildOutcome::Empty,
            "the claim is gone: nothing is this rebuild's to settle"
        );
        assert_eq!(audit_rows(&pool, user).await, (vec![], 0));
    }

    /// A user erased while the replies are out leaves no audit row behind,
    /// the row of an unreadable reply included.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_gone_claim_writes_no_audit_row(pool: PgPool) {
        let user = Uuid::new_v4();
        seed_mixed_ledger(&pool, user).await;
        let token = seed_claim(&pool, user).await;

        let slow = |reply: &str| replying(reply).set_delay(Duration::from_millis(600));
        let (state, mock) = state_replying_apart(
            pool.clone(),
            slow(r#"{"occupation":"后端工程师"}"#),
            slow("抱歉，我无法完成这个请求。"),
        )
        .await;
        let rebuild = tokio::spawn({
            let state = state.clone();
            async move { rebuild_user(&state, user, token).await }
        });
        while mock.received_requests().await.unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        ErasureRepo { pool: &pool }.erase_user(user).await.unwrap();

        assert_eq!(rebuild.await.unwrap(), RebuildOutcome::Empty);
        assert_eq!(audit_rows(&pool, user).await, (vec![], 0));
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM engine.human_insights WHERE user_id = $1",
                user
            )
            .await,
            0
        );
    }

    /// The model refused for good: a rebuild owed to a deleted fact that
    /// strikes out clears the profile rather than leave the fact in it; any
    /// other strike-out keeps the profile, as before.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_due_rebuild_that_strikes_out_clears_the_profile(pool: PgPool) {
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        let state = state_pointing_at(pool.clone(), &mock);
        let strike = eros_engine_store::profile_state::MAX_REBUILD_FAILURES - 1;
        let (due, plain) = (Uuid::new_v4(), Uuid::new_v4());
        for user in [due, plain] {
            seed_profile(&pool, user).await;
            seed_fact(&pool, user, "是后端工程师", "career").await;
            sqlx::query(
                "INSERT INTO engine.human_profile_state \
                    (user_id, pending_facts, last_fact_at, rebuild_failures, rebuild_due) \
                 VALUES ($1, 1, now(), $2, $3)",
            )
            .bind(user)
            .bind(strike)
            .bind(user == due)
            .execute(&pool)
            .await
            .unwrap();
            let token = ProfileStateRepo { pool: &pool }
                .claim(user, Duration::from_secs(600))
                .await
                .unwrap()
                .expect("claimed");
            assert_eq!(
                rebuild_user(&state, user, token).await,
                RebuildOutcome::Failed
            );
            let s = ProfileStateRepo { pool: &pool }
                .load(user)
                .await
                .unwrap()
                .unwrap();
            assert_eq!((s.pending_facts, s.rebuild_due), (0, false), "struck out");
        }
        assert_eq!(profile_now(&pool, due).await, (None, vec![], true));
        assert_eq!(
            halves_now(&pool, plain).await,
            (Some("后端工程师".into()), vec!["爬山".to_string()], vec![])
        );
    }
}
