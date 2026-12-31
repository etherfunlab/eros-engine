// SPDX-License-Identifier: AGPL-3.0-only

//! Group chat turns (spec 2026-10-12-group-chat-design.md §5): how one
//! speaker sees the group, and the turn that casts and relays the speakers.

use std::collections::HashMap;
use std::sync::Arc;

use eros_engine_core::affinity::Affinity;
use eros_engine_core::group::{
    fallback_cues, handle, join_fallback_cues, join_line, normalize, render_line, Cue, LineSpeaker,
    JOIN_CAST, SMALL_GROUP, UNKNOWN_SPEAKER,
};
use eros_engine_core::persona::CompanionPersona;
use eros_engine_core::types::{
    ActionType, ConversationSignals, DecisionInput, Event, ImageRef, LlmAudit, PromptTrait,
};
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::{ChatMessage, ChatRepo};
use eros_engine_store::group::{GroupMember, GroupReactedMessage, GroupRepo};
use eros_engine_store::persona::PersonaRepo;
use rand::{seq::SliceRandom as _, Rng as _};
use ulid::Ulid;
use uuid::Uuid;

use crate::holiday::UserLocale;
use crate::pipeline::chat_queue::{classify_outcome, TurnOutcome};
use crate::pipeline::group_director::{
    director_context, record_director_event, run_director, DirectorSeat, Newcomers,
};
use crate::pipeline::post_process::{
    GroupReactionMember, GroupReactionTurn, GroupSpoken, ProducedMessage,
};
use crate::pipeline::reasoning_call::JudgeStep;
use crate::pipeline::stream::{
    build_delegated_image_marker_with, build_delegated_image_prompt_with, build_final_frame,
    build_image_request_frame_with, delegated_image_only_frames_with, drive_chat_burst_for,
    foreground_undress, frame_action_for, pictures_possible, sanitize_inner_state,
    split_failures_typed, state_for_picture, ulid_string, withholds_picture, AbortOnDrop,
    BurstOutcome, CastEntry, ImageCompanion, ImageCompanionContext, PdeStatus, ProtocolFrame,
    StreamErrorCode,
};
use crate::prompt::{reactions_context, ReactionLine};
use crate::repetition::Injected;
use crate::routes::companion_stream::ImageReplyParams;
use crate::state::AppState;

/// One speaker's view of the group, handed to `build_reply_request_with`.
pub(crate) struct GroupSpeakerView {
    pub group_session_id: Uuid,
    pub speaker_session_id: Uuid,
    /// Persona names by member session, for every speaker in the window.
    pub names: HashMap<Uuid, String>,
    /// The `[群聊]` block appended to the system prompt.
    pub block: String,
    /// The speaker's rendered `[reactions]` fragment, empty when the turn's
    /// window holds none (spec 2026-12-07-group-seven-members-and-group-chat-
    /// reaction-design.md §9).
    pub reactions: String,
}

impl GroupSpeakerView {
    fn name_of(&self, s: Uuid) -> &str {
        self.names
            .get(&s)
            .map(String::as_str)
            .unwrap_or(UNKNOWN_SPEAKER)
    }
}

/// Relabel the model-facing history for one speaker. `raw` is the history
/// without the noise strip and `stripped` with it; own lines take the
/// stripped text (dropped if the strip dropped them), everyone else's keep
/// the raw text.
pub(crate) fn speaker_view(
    raw: Vec<Injected>,
    stripped: Vec<Injected>,
    speakers: &HashMap<Uuid, Option<Uuid>>,
    view: &GroupSpeakerView,
) -> Vec<Injected> {
    let own: HashMap<Uuid, String> = stripped.into_iter().map(|m| (m.id, m.text)).collect();
    raw.into_iter()
        .filter_map(|m| {
            let speaker = speakers.get(&m.id).copied().flatten();
            let line = match (m.role.as_str(), speaker) {
                ("user", _) => LineSpeaker::User,
                ("assistant", Some(s)) if s == view.speaker_session_id => LineSpeaker::Me,
                ("assistant", Some(s)) => LineSpeaker::Other(view.name_of(s)),
                ("assistant", None) => LineSpeaker::Other(UNKNOWN_SPEAKER),
                _ => return None,
            };
            let text = match line {
                LineSpeaker::Me => own.get(&m.id)?.clone(),
                _ => m.text,
            };
            if text.trim().is_empty() {
                return None;
            }
            let (role, text) = render_line(line, &text);
            Some(Injected {
                id: m.id,
                role: role.to_string(),
                text,
            })
        })
        .collect()
}

/// Another seated member as the speaker's `[群聊]` block names her.
pub(crate) struct Present {
    pub name: String,
    pub personality: Option<String>,
    /// What she is to the speaker.
    pub relation: Option<String>,
    pub admin: bool,
}

/// The speaker's `[群聊]` block. `admin` is the speaker's own role.
/// `joined`: the fully worded join sentence, or None.
pub(crate) fn group_block(
    title: Option<&str>,
    admin: bool,
    others: &[Present],
    joined: Option<&str>,
) -> String {
    let mut s = String::from("\n\n[群聊]\n");
    match title {
        Some(t) => s.push_str(&format!("你现在在群聊「{t}」里。\n")),
        None => s.push_str("你现在在一个群聊里。\n"),
    }
    if admin {
        s.push_str("你是这个群的管理员。\n");
    }
    if others.is_empty() {
        s.push_str("群里只有你和对方。\n");
    } else {
        s.push_str("在场的还有：\n");
        for Present {
            name,
            personality,
            relation,
            admin: is_admin,
        } in others
        {
            let role = if *is_admin { "（管理员）" } else { "" };
            let about: Vec<&str> = [personality, relation]
                .into_iter()
                .filter_map(|p| p.as_deref().map(str::trim).filter(|p| !p.is_empty()))
                .collect();
            if about.is_empty() {
                s.push_str(&format!("- {name}{role}\n"));
            } else {
                s.push_str(&format!("- {name}{role}：{}\n", about.join("；")));
            }
        }
    }
    if let Some(j) = joined {
        s.push_str(j);
        s.push('\n');
    }
    s.push_str("只说你自己的话，不替别人说话，不在开头写名字。");
    s
}

/// The `[reactions]` fragment one speaker reads: the reactions in the turn's
/// window, each worded for her. A member's reaction on a user row (spec
/// 2026-12-07-group-seven-members-and-group-chat-reaction-design.md §9): her
/// own reads 「你回了」, another member's her name. The user's reaction on a
/// member's line (spec 2026-12-28-group-user-reaction-and-claims-released-on-
/// stop-design.md §1): her own line reads 「你说的」, another member's her
/// name, quoted as injected history shows it when `strip`. A member with no
/// session or no name reads `UNKNOWN_SPEAKER`.
pub(crate) fn group_reactions_fragment(
    rows: &[GroupReactedMessage],
    speaker: Uuid,
    names: &HashMap<Uuid, String>,
    strip: bool,
) -> String {
    // `None` for the speaker herself, else the name the member reads by.
    let named = |member: Option<Uuid>| match member {
        Some(m) if m == speaker => None,
        Some(m) => Some(names.get(&m).map_or(UNKNOWN_SPEAKER, String::as_str)),
        None => Some(UNKNOWN_SPEAKER),
    };
    let sources: Vec<String> = rows
        .iter()
        .map(|r| {
            if r.by_user {
                crate::pipeline::handlers::reaction_quote_source(&r.content, strip)
            } else {
                r.content.clone()
            }
        })
        .collect();
    let lines: Vec<ReactionLine<'_>> = rows
        .iter()
        .zip(&sources)
        .map(|(r, src)| {
            if r.by_user {
                ReactionLine {
                    content: src,
                    is_image: r.is_image,
                    emoji: &r.emoji,
                    line_of: named(r.speaker_session_id),
                    ..Default::default()
                }
            } else {
                ReactionLine {
                    content: src,
                    is_image: r.has_image_url,
                    is_action: r.is_action,
                    emoji: &r.emoji,
                    by_her: true,
                    by_other: named(r.member_session_id),
                    line_of: None,
                }
            }
        })
        .collect();
    reactions_context(&lines)
}

/// How many rows before the user's a member's reaction call reads: the input
/// filter's window.
const REACTION_CONTEXT_ROWS: usize = 8;

/// What a member's message with no text but a picture reads as in a
/// transcript, and in the reaction call's view of a turn.
pub(crate) const PICTURE_ONLY: &str = "（发了一张照片）";

/// The director's and the composer's plain-text transcript. An empty assistant
/// row is a photo when it carries the `image` marker; any other empty row (a
/// failed attempt's truncated bubble, an empty-reply ghost) said nothing. A
/// join row reads as its join line.
pub(crate) fn transcript_text(rows: &[ChatMessage], names: &HashMap<Uuid, String>) -> String {
    rows.iter()
        .filter(|m| m.channel.is_none())
        .filter_map(|m| match m.role.as_str() {
            "user" => {
                let joined = joined_of(m.metadata.as_ref());
                Some(format!(
                    "用户：{}",
                    said_with_joined(&joined, names, &m.content)
                ))
            }
            "assistant" => {
                let name = m
                    .speaker_session_id
                    .and_then(|s| names.get(&s))
                    .map(String::as_str)
                    .unwrap_or(UNKNOWN_SPEAKER);
                let text = if !m.content.trim().is_empty() {
                    m.content.as_str()
                } else if m
                    .metadata
                    .as_ref()
                    .is_some_and(|md| md.get("image").is_some())
                {
                    PICTURE_ONLY
                } else {
                    return None;
                };
                Some(format!("{name}：{text}"))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The member sessions a row says joined: its `metadata.joined`, else empty.
pub(crate) fn joined_of(metadata: Option<&serde_json::Value>) -> Vec<Uuid> {
    metadata
        .and_then(|m| m.get("joined"))
        .and_then(|j| serde_json::from_value(j.clone()).ok())
        .unwrap_or_default()
}

/// What a user line reads as when `joined` were added with it: the join line
/// (spec 2027-01-01-group-join-turn-group-admins-town-pictures-and-town-
/// mentions-design.md §4.2), a blank `content` read as none. With nobody
/// `joined` it is `content` unchanged.
fn said_with_joined(joined: &[Uuid], names: &HashMap<Uuid, String>, content: &str) -> String {
    if joined.is_empty() {
        return content.to_string();
    }
    let who: Vec<&str> = joined
        .iter()
        .map(|j| names.get(j).map_or(UNKNOWN_SPEAKER, String::as_str))
        .collect();
    let content = if content.trim().is_empty() {
        ""
    } else {
        content
    };
    join_line(&who, content)
}

/// `rows` with every join row's `content` replaced by its join line.
pub(crate) fn with_join_lines(
    mut rows: Vec<ChatMessage>,
    names: &HashMap<Uuid, String>,
) -> Vec<ChatMessage> {
    for m in &mut rows {
        let joined = joined_of(m.metadata.as_ref());
        if !joined.is_empty() {
            m.content = said_with_joined(&joined, names, &m.content);
        }
    }
    rows
}

pub(crate) struct GroupTurn {
    pub group_session_id: Uuid,
    pub user_id: Uuid,
    pub user_message_id: Uuid,
    pub content: String,
    pub title: Option<String>,
    pub members: Vec<GroupMember>,
    pub mentions: Vec<Uuid>,
    /// The members the user just added, no session twice, in request order.
    /// Empty on an ordinary turn; `content` may be blank only when it is not.
    pub joined: Vec<Uuid>,
    /// Per-speaker scopes; a seat without an entry runs on the defaults.
    pub member_scopes: std::collections::HashMap<Uuid, crate::routes::group::MemberScopeDto>,
    pub prompt_traits: Vec<PromptTrait>,
    pub audit: Option<LlmAudit>,
    pub tier: Option<String>,
    pub user_locale: UserLocale,
    pub image: Option<ImageReplyParams>,
}

struct Seat {
    member_session_id: Uuid,
    instance_id: Uuid,
    persona: CompanionPersona,
    affinity: Affinity,
    signals: ConversationSignals,
    admin: bool,
}

impl GroupTurn {
    /// The seat's resolved scopes: its `member_scopes` entry, each field
    /// falling back to the engine default.
    fn scopes(
        &self,
        member_session_id: Uuid,
    ) -> (
        eros_engine_core::scope::MemoryScope,
        eros_engine_core::scope::AffinityScope,
    ) {
        let entry = self.member_scopes.get(&member_session_id);
        (
            entry.and_then(|e| e.memory_scope).unwrap_or_default(),
            entry
                .and_then(|e| e.affinity_scope.as_ref())
                .map(|a| a.resolve())
                .unwrap_or_default(),
        )
    }

    /// `said`: the user's line as the turn reads it.
    fn event(&self, member_session_id: Uuid, said: &str) -> Event {
        let (memory_scope, affinity_scope) = self.scopes(member_session_id);
        Event::UserMessage {
            content: said.to_string(),
            message_id: self.user_message_id,
            prompt_traits: self.prompt_traits.clone(),
            audit: self.audit.clone(),
            tier: self.tier.clone(),
            memory_scope,
            affinity_scope,
            quote: None,
            action: None,
            outfit: None,
            fkk: false,
        }
    }
}

/// How many seats of one turn load at the same time. The pool is shared with
/// every other turn.
const SEATS_LOADED_AT_ONCE: usize = 8;

/// One member's persona, affinity and signals. `None`, not seated this turn:
/// the persona is inactive or missing, or its read failed.
async fn load_seat(state: &AppState, group_session_id: Uuid, m: &GroupMember) -> Option<Seat> {
    let persona = match (PersonaRepo { pool: &state.pool })
        .load_companion(m.instance_id)
        .await
    {
        Ok(p) => p?,
        Err(e) => {
            tracing::warn!(
                group_session_id = %group_session_id,
                member_session_id = %m.member_session_id,
                "group: persona load failed, member not seated: {e}"
            );
            return None;
        }
    };
    let mut affinity = match (AffinityRepo { pool: &state.pool })
        .load(m.member_session_id)
        .await
    {
        Ok(Some(a)) => a,
        Ok(None) => Affinity::unrecorded(),
        Err(e) => {
            tracing::warn!("group: affinity read failed: {e}");
            Affinity::unrecorded()
        }
    };
    affinity.apply_time_decay();
    affinity.refresh_endpoints(&state.config.affinity_tuning);
    let signals =
        match super::compute_signals_for_session(&state.pool, m.member_session_id, &affinity, None)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(
                    member_session_id = %m.member_session_id,
                    "group: signals read failed, using defaults: {e}"
                );
                ConversationSignals::default()
            }
        };
    Some(Seat {
        member_session_id: m.member_session_id,
        instance_id: m.instance_id,
        persona,
        affinity,
        signals,
        admin: m.is_admin,
    })
}

/// Add the seats of `sessions` to `order`, in their order; a seat already
/// there and a session that is not seated are passed over.
fn add_seats(order: &mut Vec<usize>, seats: &[Seat], sessions: &[Uuid]) {
    for session in sessions {
        if let Some(i) = seats.iter().position(|s| s.member_session_id == *session) {
            if !order.contains(&i) {
                order.push(i);
            }
        }
    }
}

/// The rule fallback's cast: the mentioned members in the order they were
/// mentioned, then the others shuffled, as many of them as the roll allows. On
/// a join turn the newcomers follow the mentioned and nobody else is drawn,
/// unless neither has a seat (spec 2027-01-01-group-join-turn-group-admins-
/// town-pictures-and-town-mentions-design.md §4.4).
fn fallback(seats: &[Seat], mentions: &[Uuid], joined: &[Uuid]) -> Vec<Cue> {
    let mut order: Vec<usize> = Vec::with_capacity(seats.len());
    add_seats(&mut order, seats, mentions);
    let mentioned = order.len();
    if !joined.is_empty() {
        add_seats(&mut order, seats, joined);
        if !order.is_empty() {
            return join_fallback_cues(&order, mentioned);
        }
    }
    let mut rest: Vec<usize> = (0..seats.len()).filter(|i| !order.contains(i)).collect();
    let mut rng = rand::thread_rng();
    rest.shuffle(&mut rng);
    order.extend(rest);
    fallback_cues(&order, mentioned, rng.gen())
}

/// Who remembers the user's line: every member of a small group, and in a
/// larger one those who spoke or were mentioned.
fn who_remembers(
    seated: Vec<(Uuid, Uuid)>,
    spoken: &[GroupSpoken],
    mentions: &[Uuid],
) -> Vec<(Uuid, Uuid)> {
    if seated.len() <= SMALL_GROUP {
        return seated;
    }
    seated
        .into_iter()
        .filter(|(session, _)| {
            mentions.contains(session) || spoken.iter().any(|s| s.speaker_session_id == *session)
        })
        .collect()
}

/// Drive one group turn (spec §5). Never writes `companion_affinity`.
pub(crate) fn run_group_turn(
    state: Arc<AppState>,
    turn: GroupTurn,
) -> impl futures_util::Stream<Item = ProtocolFrame> + Send + 'static {
    async_stream::stream! {
        use futures_util::StreamExt as _;
        let started = tokio::time::Instant::now();
        let chat_repo = ChatRepo { pool: &state.pool };

        // ── seats: persona + read-only, decayed affinity per member ──
        let loads: Vec<_> = turn
            .members
            .iter()
            .map(|m| load_seat(&state, turn.group_session_id, m))
            .collect();
        let seats: Vec<Seat> = futures_util::stream::iter(loads)
            .buffered(SEATS_LOADED_AT_ONCE)
            .filter_map(std::future::ready)
            .collect()
            .await;
        if seats.is_empty() {
            yield ProtocolFrame::Error {
                code: StreamErrorCode::Internal,
                retryable: false,
                message: "no seatable group member".into(),
                user_message: "群里暂时没有可以回复的角色".into(),
                upstream_status: None,
                provider_code: None,
            };
            return;
        }

        // ── names and the transcript the director and composer read ──
        let window = match chat_repo
            .history_up_to(
                turn.group_session_id,
                turn.user_message_id,
                crate::pipeline::handlers::HISTORY_WINDOW,
            )
            .await
        {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(
                    group_session_id = %turn.group_session_id,
                    "group: history read failed, director and composer see no transcript: {e}"
                );
                Vec::new()
            }
        };
        // Reactions in this turn's window, the members' on the user's rows
        // and the user's on the members' lines, read by every speaker (specs
        // 2026-12-07-group-seven-members-and-group-chat-reaction-design.md §9,
        // 2026-12-28-group-user-reaction-and-claims-released-on-stop-design.md
        // §1). Non-fatal: a failed read omits the block.
        let reacted = match (GroupRepo { pool: &state.pool })
            .reactions_since_previous_user_row(turn.group_session_id, turn.user_message_id)
            .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(
                    group_session_id = %turn.group_session_id,
                    "group: reactions read failed, [reactions] omitted: {e}"
                );
                Vec::new()
            }
        };
        let mut names: HashMap<Uuid, String> = seats
            .iter()
            .map(|s| (s.member_session_id, s.persona.genome.name.clone()))
            .collect();
        // Speakers in the window, reactors, the speakers of reacted lines, the
        // newcomers of this turn and of the window's join rows whose names are
        // not yet known: one lookup.
        let unknown: Vec<Uuid> = window
            .iter()
            .filter_map(|m| m.speaker_session_id)
            .chain(reacted.iter().filter_map(|r| r.member_session_id))
            .chain(reacted.iter().filter_map(|r| r.speaker_session_id))
            .chain(turn.joined.iter().copied())
            .chain(window.iter().flat_map(|m| joined_of(m.metadata.as_ref())))
            .filter(|s| !names.contains_key(s))
            .collect();
        if !unknown.is_empty() {
            match (GroupRepo { pool: &state.pool })
                .speaker_names(&unknown)
                .await
            {
                Ok(more) => names.extend(more),
                Err(e) => tracing::warn!(
                    group_session_id = %turn.group_session_id,
                    "group: speaker name read failed, departed speakers read as {UNKNOWN_SPEAKER}: {e}"
                ),
            }
        }
        // The user's line as the director, the speakers and the composer read
        // it. Post-process reads what was sent.
        let said = said_with_joined(&turn.joined, &names, &turn.content);
        // Only a join turn comes without text.
        let silent = turn.content.trim().is_empty();
        // The newcomers seated this turn, with their seats.
        let newcomers: Vec<(String, usize)> = turn
            .joined
            .iter()
            .filter_map(|j| seats.iter().position(|s| s.member_session_id == *j))
            .map(|i| (seats[i].persona.genome.name.clone(), i))
            .collect();
        let before_now: Vec<ChatMessage> = window
            .iter()
            .filter(|m| m.id != turn.user_message_id)
            .cloned()
            .collect();
        let transcript = transcript_text(&before_now, &names);
        // What the members are to each other (spec 2026-12-22-persona-relations-
        // frith-and-philia-design.md §8), read by the director and by each
        // speaker about her own side.
        let instances: Vec<Uuid> = seats.iter().map(|s| s.instance_id).collect();
        let relations = crate::relations::among(&state, turn.user_id, &instances).await;
        // A picture can be directed whenever a composer is configured; with no
        // `image` block it is withheld (spec 2026-12-27-withheld-picture-flag-
        // design.md §3).
        let image_available = pictures_possible(&state.model_config);

        // ── director (or the rule fallback) ──
        let mut turn_failures: Vec<eros_engine_llm::failure::AttemptFailure> = Vec::new();
        let cues: Vec<Cue> = match state.model_config.resolve_group_director() {
            None => fallback(&seats, &turn.mentions, &turn.joined),
            Some(p) => {
                let dseats: Vec<DirectorSeat<'_>> = seats
                    .iter()
                    .map(|s| DirectorSeat {
                        name: &s.persona.genome.name,
                        personality: s.persona.genome.tip_personality.as_deref(),
                        bond: s.affinity.bond_label(),
                        chemistry: s.affinity.chemistry_label(),
                        rung: s.affinity.intimacy_rung(),
                        admin: s.admin,
                    })
                    .collect();
                let mention_names: Vec<String> = turn
                    .mentions
                    .iter()
                    .filter_map(|m| names.get(m).cloned())
                    .collect();
                let ctx = director_context(
                    turn.title.as_deref(),
                    &dseats,
                    image_available,
                    &transcript,
                    &mention_names,
                    &crate::relations::director_lines(&relations, &instances),
                    (!newcomers.is_empty())
                        .then_some(Newcomers {
                            who: &newcomers,
                            silent,
                        })
                        .as_ref(),
                    &said,
                );
                let inputs = serde_json::json!({
                    "members": seats.iter().enumerate().map(|(i, s)| serde_json::json!({
                        "handle": handle(i),
                        "member_session_id": s.member_session_id,
                        "bond": s.affinity.bond_label().as_key(),
                        "chemistry": s.affinity.chemistry_label().as_key(),
                        "rung": s.affinity.intimacy_rung(),
                    })).collect::<Vec<_>>(),
                    "image_available": image_available,
                    "mentions": turn.mentions,
                });
                let mut run = None;
                let steps = run_director(state.clone(), turn.group_session_id, p, ctx, seats.len());
                futures_util::pin_mut!(steps);
                while let Some(step) = steps.next().await {
                    match step {
                        JudgeStep::Reasoning(content) => {
                            yield ProtocolFrame::Reasoning { message_id: None, content };
                        }
                        JudgeStep::Finished(r) => run = Some(r),
                    }
                }
                let run = run.expect("run_director always finishes");
                let mut cues = run
                    .verdict
                    .as_ref()
                    .map(|v| normalize(v, seats.len(), image_available))
                    .unwrap_or_default();
                if silent {
                    cues.truncate(JOIN_CAST);
                }
                let status = if run.status == PdeStatus::Ok && cues.is_empty() {
                    "empty"
                } else {
                    run.status.as_str()
                };
                turn_failures.extend(run.failures.iter().cloned());
                record_director_event(
                    &state.pool,
                    turn.user_id,
                    turn.group_session_id,
                    turn.user_message_id,
                    status,
                    &run,
                    inputs,
                )
                .await;
                if cues.is_empty() {
                    fallback(&seats, &turn.mentions, &turn.joined)
                } else {
                    cues
                }
            }
        };

        // What each cue does, and whether its picture is withheld.
        let settled = |c: &Cue| {
            if withholds_picture(c.action, turn.image.is_some()) {
                (ActionType::ReplyText, true)
            } else {
                (c.action, false)
            }
        };
        yield ProtocolFrame::Cast {
            speakers: cues
                .iter()
                .map(|c| CastEntry {
                    member_session_id: seats[c.seat].member_session_id,
                    action_type: frame_action_for(settled(c).0),
                })
                .collect(),
        };

        // ── relay ──
        let now_ctx = crate::prompt::NowContext::for_user(&turn.user_locale, chrono::Utc::now());
        // The facts a speaker's picture reads (spec 2026-12-04-turn-facts-
        // and-scene-state-design.md §4.6): the turn's `[now]` and the user
        // message it answers, as the wardrobe steward reads them (spec
        // 2026-11-28-wardrobe-steward-design.md §5.3), and the user's text.
        let picture_of_turn = crate::pipeline::turn::TurnFacts {
            now: now_ctx.clone(),
            driving_message: Some(turn.user_message_id),
            user_text: said.clone(),
            ..Default::default()
        };
        let mut spoken: Vec<GroupSpoken> = Vec::new();
        let (mut any_filtered, mut retries_chat, mut retries_filter) = (false, 0u32, 0u32);
        let mut prompt_injected: Option<Vec<String>> = None;
        // Once somebody has spoken, the last fifth of the budget starts no
        // speaker, so a long cast ends the turn with those who answered and
        // not with a timeout.
        let last_start = state.config.chat_queue.generation_timeout * 4 / 5;
        for cue in &cues {
            let seat = &seats[cue.seat];
            if !spoken.is_empty() && started.elapsed() >= last_start {
                yield ProtocolFrame::SpeakerError {
                    speaker_session_id: seat.member_session_id,
                    code: StreamErrorCode::GenerationTimeout,
                    message: "no time left in this turn".into(),
                };
                continue;
            }
            // What the speaker's scene state held before the turn, read once
            // for her reply and her picture (spec 2026-12-04-turn-facts-and-
            // scene-state-design.md §6.3).
            let before = crate::pipeline::scene::before(
                &state,
                seat.instance_id,
                Some(turn.user_message_id),
                now_ctx.now,
            )
            .await;
            let input = DecisionInput {
                event: turn.event(seat.member_session_id, &said),
                affinity: seat.affinity.clone(),
                persona: seat.persona.clone(),
                signals: seat.signals.clone(),
            };
            let hints: Vec<String> = cue
                .inner_state
                .as_deref()
                .map(sanitize_inner_state)
                .filter(|s| !s.is_empty())
                .into_iter()
                .collect();
            // With the wardrobe steward on, the cue's clothing stays out of
            // the plan (spec 2026-11-28-wardrobe-steward-design.md §8).
            let clothing = cue
                .clothing
                .as_deref()
                .filter(|_| !state.model_config.wardrobe_enabled())
                .map(sanitize_inner_state)
                .filter(|s| !s.is_empty());
            let (action, image_withheld) = settled(cue);
            let mut plan = eros_engine_core::pde::plan_for(
                &input,
                action,
                hints,
                cue.reply_mode,
                clothing,
                ImageRef::Face,
                None,
                None,
            );
            if plan.reply_mode.is_none() && plan.action_type.bears_text() {
                plan.nudges = crate::prompt::roll_nudges(
                    Some(&seat.affinity),
                    Default::default(),
                    &mut rand::thread_rng(),
                );
            }

            // The second person in the picture, when the director seated one
            // (spec 2026-10-26-group-two-person-image-design.md §2–§4): what
            // the composer hears, and who the client fetches a face for.
            let companion = cue.with.filter(|_| !image_withheld).map(|w| &seats[w]);
            let companion_ctx = companion.map(|c| ImageCompanionContext {
                name: c.persona.genome.name.clone(),
                appearance: crate::prompt::meta_str(&c.persona, "appearance").map(str::to_string),
                personality: c.persona.genome.tip_personality.clone(),
                speaker_name: seat.persona.genome.name.clone(),
            });
            let companion_id = companion.map(|c| ImageCompanion {
                member_session_id: c.member_session_id,
                instance_id: c.instance_id,
            });
            let seat_scopes = turn.scopes(seat.member_session_id);
            // The speaker's pair as what the user starts reads it (spec
            // 2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md §5).
            let pair = eros_engine_core::scope::pair_read(
                seat_scopes.1,
                seat.affinity.chemistry_score(),
            );
            let compatible = pair.compatible;
            let draws = matches!(
                plan.action_type,
                ActionType::ReplyImage | ActionType::ReplyTextImage
            );
            // What the speaker is doing, for the composer's `[此刻状态]`, and
            // what she wears in the water or naked by the speaker's scopes
            // and chemistry (spec 2026-11-26-more-together-actions-bath-
            // outfit-chemistry-drop-and-custom-together-design.md §5; spec
            // 2026-11-27-swim-outfit-ladder-and-fish-together-design.md §4);
            // read only for a turn that draws.
            let picture = if draws {
                state_for_picture(
                    &state.pool,
                    seat.instance_id,
                    Some(turn.user_message_id),
                    chrono::Utc::now(),
                    None,
                    crate::prompt::persona_traits(&seat.persona).cycle_health(),
                    crate::prompt::WaterWear::of(&seat.persona, pair),
                )
                .await
            } else {
                Default::default()
            };
            // In a world without clothes she wears nothing, and no `fkk`
            // undresses her (spec 2026-12-09-unclothed-world-battle-maidens-
            // and-four-wear-styles-design.md §2.2).
            let nothing_on = crate::prompt::world_clothing(&seat.persona);
            let picture = match (&nothing_on, draws) {
                (Some(_), true) => picture.clothes_free(),
                _ => picture,
            };
            // How far the user's `fkk` on her foreground undresses her, by
            // the speaker's scopes, for her picture and her reply: the
            // picture's read on a turn that draws, else her events at the
            // user's message (spec 2026-12-05-fkk-and-thrill-moves-design.md
            // §6). Fail-open: a failed read is warned and reads as none.
            let (undress, fighting) = if draws {
                (picture.undress, picture.foreground)
            } else {
                match (eros_engine_store::events::EventRepo { pool: &state.pool })
                    .current(
                        seat.instance_id,
                        Some(turn.user_message_id),
                        chrono::Utc::now(),
                        None,
                    )
                    .await
                {
                    Ok(current) => (
                        foreground_undress(
                            &current,
                            compatible,
                            crate::prompt::persona_traits(&seat.persona).decorum,
                        ),
                        current.foreground.as_ref().map(|e| e.kind),
                    ),
                    Err(e) => {
                        tracing::warn!(instance_id = %seat.instance_id, "group: event read failed: {e}");
                        (None, None)
                    }
                }
            };
            let undress = undress.filter(|_| nothing_on.is_none());
            // A fight in the battle maidens' world tears her clothes (spec
            // 2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-
            // design.md §3.3).
            let torn = crate::pipeline::turn::torn_in_fight(
                crate::prompt::persona_traits(&seat.persona).setting,
                fighting,
            );
            // The speaker's picture: what she is doing, the engine's clothing,
            // the `wear` of the outfit she keeps into the water (spec
            // 2026-12-01-ask-wear-design.md §10) and her `undress`; the write
            // of her outfit checks her own 1:1 session, which an archive of
            // her relationship ends while the group stays live (spec
            // 2026-12-04-turn-facts-and-scene-state-design.md §6.2).
            let speaker_facts = crate::pipeline::turn::TurnFacts {
                home_session: Some(seat.member_session_id),
                before: before.clone(),
                doing: picture.state,
                engine_clothing: picture.clothing_override,
                inherited: picture.wear,
                undress,
                torn,
                ..picture_of_turn.clone()
            };

            // Image only: compose, persist an image row, emit meta/done/image_request.
            if plan.action_type == ActionType::ReplyImage {
                let img = build_delegated_image_prompt_with(
                    &state,
                    &seat.persona,
                    &plan,
                    turn.image.as_ref(),
                    &transcript,
                    turn.user_id,
                    turn.group_session_id,
                    companion_ctx.as_ref(),
                    &speaker_facts,
                )
                .await;
                turn_failures.extend(img.failures.iter().cloned());
                // A solo portrait (the composer produced no subject) names
                // no companion: the client must not draw two faces into it.
                let shown = img.compose_model.is_some().then(|| companion_id.clone()).flatten();
                let msg_ulid = Ulid::new();
                let msg_uuid: Uuid = msg_ulid.into();
                let marker = build_delegated_image_marker_with(
                    &img.subject,
                    img.caption.as_deref(),
                    img.aspect_ratio.as_deref(),
                    img.compose_variant.as_deref(),
                    img.compose_model.as_deref(),
                    img.compose_generation_id.as_deref(),
                    img.compose_event_id,
                    plan.image_ref,
                    None,
                    shown.as_ref(),
                );
                let row = eros_engine_store::chat::AssistantInsert {
                    id: msg_uuid,
                    content: String::new(),
                    assistant_action_type: "reply".into(),
                    continues_from_message_id: None,
                    truncated: false,
                    generation_id: None,
                    filter_audit: None,
                    metadata: Some(serde_json::json!({ "image": marker })),
                    llm_attempts: None,
                    gateway_errors: None,
                    speaker_session_id: Some(seat.member_session_id),
                };
                if let Err(e) = chat_repo
                    .insert_assistant_batch(
                        turn.group_session_id,
                        turn.user_message_id,
                        std::slice::from_ref(&row),
                    )
                    .await
                {
                    tracing::warn!("group(image): persist failed: {e}");
                    yield ProtocolFrame::SpeakerError {
                        speaker_session_id: seat.member_session_id,
                        code: StreamErrorCode::Internal,
                        message: "image persist failed".into(),
                    };
                    continue;
                }
                for mut frame in delegated_image_only_frames_with(
                    ulid_string(msg_ulid),
                    &img.composed_prompt,
                    plan.image_ref,
                    img.aspect_ratio.as_deref(),
                    shown,
                ) {
                    if let ProtocolFrame::Meta {
                        speaker_session_id, ..
                    } = &mut frame
                    {
                        *speaker_session_id = Some(seat.member_session_id);
                    }
                    yield frame;
                }
                spoken.push(GroupSpoken {
                    speaker_session_id: seat.member_session_id,
                    name: seat.persona.genome.name.clone(),
                    produced: vec![ProducedMessage {
                        message_id: msg_uuid,
                        full_text: String::new(),
                        action: ActionType::ReplyImage,
                    }],
                });
                continue;
            }

            // Text, or text + image: the composer starts before the chat call.
            let mut compose = if plan.action_type == ActionType::ReplyTextImage {
                let (st, persona, plan_c, image_c, scene, ctx_c, facts_c) = (
                    (*state).clone(),
                    seat.persona.clone(),
                    plan.clone(),
                    turn.image.clone(),
                    transcript.clone(),
                    companion_ctx.clone(),
                    speaker_facts.clone(),
                );
                let (uid, gid) = (turn.user_id, turn.group_session_id);
                AbortOnDrop(Some(tokio::spawn(async move {
                    build_delegated_image_prompt_with(
                        &st,
                        &persona,
                        &plan_c,
                        image_c.as_ref(),
                        &scene,
                        uid,
                        gid,
                        ctx_c.as_ref(),
                        &facts_c,
                    )
                    .await
                })))
            } else {
                AbortOnDrop(None)
            };

            let others: Vec<Present> = seats
                .iter()
                .filter(|s| s.member_session_id != seat.member_session_id)
                .map(|s| Present {
                    name: s.persona.genome.name.clone(),
                    personality: s.persona.genome.tip_personality.clone(),
                    relation: crate::relations::between(
                        &relations,
                        seat.instance_id,
                        s.instance_id,
                    )
                    .and_then(|r| crate::relations::body(r, seat.instance_id)),
                    admin: s.admin,
                })
                .collect();
            // Who just joined, as this speaker reads it (spec 2027-01-01-group-
            // join-turn-group-admins-town-pictures-and-town-mentions-design.md
            // §4.5).
            let joined = if turn.joined.contains(&seat.member_session_id) {
                Some("你刚被对方拉进这个群。".to_string())
            } else if !newcomers.is_empty() {
                let who: Vec<&str> = newcomers.iter().map(|(name, _)| name.as_str()).collect();
                Some(format!("{}刚被对方拉进这个群。", who.join("、")))
            } else {
                None
            };
            let view = GroupSpeakerView {
                group_session_id: turn.group_session_id,
                speaker_session_id: seat.member_session_id,
                names: names.clone(),
                block: group_block(turn.title.as_deref(), seat.admin, &others, joined.as_deref()),
                reactions: group_reactions_fragment(
                    &reacted,
                    seat.member_session_id,
                    &names,
                    !state.config.chat_noise_cancellation_disabled,
                ),
            };
            let (req, injected_tags) = match crate::pipeline::handlers::build_reply_request_with(
                &state,
                &input,
                &plan,
                seat.member_session_id,
                turn.user_id,
                seat.instance_id,
                turn.user_message_id,
                &now_ctx,
                false,
                // The group reply reads what the scene state held and her
                // `undress`, not the rest of the picture's `speaker_facts`:
                // its outfit line is the plan's clothing or the carried
                // outfit (spec 2026-12-04-turn-facts-and-scene-state-
                // design.md §4.6, §6.4), shown half undressed during an fkk
                // event that leaves her so (spec 2026-12-05-fkk-and-thrill-
                // moves-design.md §6).
                &crate::pipeline::turn::TurnFacts {
                    before,
                    engine_clothing: nothing_on.clone(),
                    undress,
                    torn,
                    ..Default::default()
                },
                Some(&view),
                eros_engine_core::tone::Tone::Default,
                true,
            )
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    yield ProtocolFrame::SpeakerError {
                        speaker_session_id: seat.member_session_id,
                        code: StreamErrorCode::Internal,
                        message: format!("build_reply_request failed: {e}"),
                    };
                    continue;
                }
            };
            if !injected_tags.is_empty() {
                prompt_injected = Some(injected_tags.clone());
            }
            let chain = crate::byok::reply_chain(&req, None);
            if let Some(dir) = state.config.prompt_log_dir.as_ref() {
                let labels: Vec<String> = chain.iter().map(|h| h.audit.clone()).collect();
                crate::prompt_log::spawn_write(
                    dir.clone(),
                    &req,
                    &labels,
                    turn.group_session_id,
                    turn.user_message_id,
                    Some(seat.member_session_id),
                );
            }
            let filter = state
                .model_config
                .resolve_output_filter(turn.tier.as_deref());
            let random_draw = filter
                .as_ref()
                .and_then(|f| f.trigger.random)
                .map(|_| rand::thread_rng().gen::<f64>());
            let text_action = if plan.action_type == ActionType::ReplyTextImage {
                ActionType::ReplyTextImage
            } else {
                ActionType::ReplyText
            };
            let outcome = Arc::new(std::sync::Mutex::new(BurstOutcome::default()));
            let burst = drive_chat_burst_for(
                state.clone(),
                turn.group_session_id,
                turn.user_message_id,
                frame_action_for(text_action),
                "reply",
                text_action,
                req,
                state.model_config.display_override("chat_companion"),
                filter,
                injected_tags,
                turn.tier.clone(),
                seat_scopes.0,
                seat_scopes.1,
                random_draw,
                outcome.clone(),
                chain,
                Some(seat.member_session_id),
                // A group turn draws no tone.
                None,
                image_withheld,
            );
            futures_util::pin_mut!(burst);
            let mut failed = false;
            while let Some(frame) = burst.next().await {
                if let ProtocolFrame::Error { code, message, .. } = frame {
                    yield ProtocolFrame::SpeakerError {
                        speaker_session_id: seat.member_session_id,
                        code,
                        message,
                    };
                    failed = true;
                    break;
                }
                yield frame;
            }
            if failed {
                continue;
            }
            let (produced, filtered, rc, rf, failures) = {
                let g = outcome.lock().unwrap();
                (
                    g.produced.clone(),
                    g.filtered,
                    g.retries_chat,
                    g.retries_filter,
                    g.failures.clone(),
                )
            };
            any_filtered |= filtered;
            retries_chat += rc;
            retries_filter += rf;
            turn_failures.extend(failures);

            if plan.action_type == ActionType::ReplyTextImage {
                if let Some(last) = produced.last() {
                    let img = match compose.join().await {
                        Some(Ok(v)) => v,
                        failed => {
                            if let Some(Err(e)) = failed {
                                tracing::warn!("image-compose task failed: {e}");
                            }
                            build_delegated_image_prompt_with(
                                &state,
                                &seat.persona,
                                &plan,
                                turn.image.as_ref(),
                                &transcript,
                                turn.user_id,
                                turn.group_session_id,
                                companion_ctx.as_ref(),
                                &speaker_facts,
                            )
                            .await
                        }
                    };
                    turn_failures.extend(img.failures.iter().cloned());
                    let shown = img.compose_model.is_some().then(|| companion_id.clone()).flatten();
                    let marker = build_delegated_image_marker_with(
                        &img.subject,
                        img.caption.as_deref(),
                        img.aspect_ratio.as_deref(),
                        img.compose_variant.as_deref(),
                        img.compose_model.as_deref(),
                        img.compose_generation_id.as_deref(),
                        img.compose_event_id,
                        plan.image_ref,
                        None,
                        shown.as_ref(),
                    );
                    if let Err(e) = chat_repo
                        .merge_assistant_image_meta(turn.group_session_id, last.message_id, &marker)
                        .await
                    {
                        tracing::warn!("group(text_image): merge marker failed: {e}");
                    }
                    yield build_image_request_frame_with(
                        ulid_string(Ulid::from(last.message_id)),
                        &img.composed_prompt,
                        plan.image_ref,
                        img.aspect_ratio.as_deref(),
                        shown,
                    );
                }
            }
            if !produced.is_empty() {
                spoken.push(GroupSpoken {
                    speaker_session_id: seat.member_session_id,
                    name: seat.persona.genome.name.clone(),
                    produced,
                });
            }
        }

        if spoken.is_empty() {
            yield ProtocolFrame::Error {
                code: StreamErrorCode::UpstreamUnavailable,
                retryable: true,
                message: "no group member produced a reply".into(),
                user_message: "暂时没有人回复，请稍后再试".into(),
                upstream_status: None,
                provider_code: None,
            };
            return;
        }

        let (attempts, gateways) = split_failures_typed(&turn_failures);
        yield build_final_frame(
            any_filtered,
            prompt_injected,
            turn.tier.clone(),
            retries_chat,
            retries_filter,
            attempts,
            gateways,
        );

        // The user said nothing: nothing to remember or react to.
        if silent {
            return;
        }
        let members = who_remembers(
            seats
                .iter()
                .map(|s| (s.member_session_id, s.instance_id))
                .collect(),
            &spoken,
            &turn.mentions,
        );
        let (st, gid, uid, msg) = (
            (*state).clone(),
            turn.group_session_id,
            turn.user_id,
            turn.content.clone(),
        );
        // The seats may react to the user's message; the call
        // reads the eight newest rows before it, worded as the director's
        // transcript is.
        let reaction = GroupReactionTurn {
            user_message_id: turn.user_message_id,
            transcript: transcript_text(
                &before_now[before_now.len().saturating_sub(REACTION_CONTEXT_ROWS)..],
                &names,
            ),
            members: seats
                .iter()
                .map(|s| GroupReactionMember {
                    member_session_id: s.member_session_id,
                    persona: s.persona.clone(),
                })
                .collect(),
            client_id: turn.audit.as_ref().and_then(|a| a.user.clone()),
        };
        tokio::spawn(async move {
            crate::pipeline::post_process::run_group(
                st,
                gid,
                uid,
                msg,
                members,
                spoken,
                Some(reaction),
            )
            .await;
        });
    }
}

/// The stream handler's driver: forwards every frame to the SSE tap and
/// classifies the turn for `settle_turn` (any `done` ⇒ success).
pub(crate) async fn drive_group_to_exhaustion(
    state: Arc<AppState>,
    turn: GroupTurn,
    tap: tokio::sync::mpsc::UnboundedSender<ProtocolFrame>,
) -> TurnOutcome {
    use futures_util::StreamExt as _;
    let s = run_group_turn(state, turn);
    futures_util::pin_mut!(s);
    let mut done = 0usize;
    let mut last_error: Option<String> = None;
    while let Some(frame) = s.next().await {
        match &frame {
            ProtocolFrame::Done { .. } => done += 1,
            ProtocolFrame::Error { message, .. } => last_error = Some(message.clone()),
            _ => {}
        }
        let _ = tap.send(frame);
    }
    classify_outcome(done, last_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repetition::Injected;

    fn inj(id: Uuid, role: &str, text: &str) -> Injected {
        Injected {
            id,
            role: role.into(),
            text: text.into(),
        }
    }

    #[test]
    fn speaker_view_relabels_by_speaker() {
        let (me, other) = (Uuid::new_v4(), Uuid::new_v4());
        let (u, a_me, a_other, a_gone) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let raw = vec![
            inj(u, "user", "早"),
            inj(a_other, "assistant", "早上好呀。今天去哪"),
            inj(a_me, "assistant", "哈喽。我也在"),
            inj(a_gone, "assistant", "我先走了"),
        ];
        // The noise strip only ever applies to the speaker's own lines.
        let stripped = vec![
            inj(u, "user", "早"),
            inj(a_other, "assistant", "今天去哪"),
            inj(a_me, "assistant", "我也在"),
        ];
        let speakers = HashMap::from([
            (u, None),
            (a_other, Some(other)),
            (a_me, Some(me)),
            (a_gone, None),
        ]);
        let view = GroupSpeakerView {
            group_session_id: Uuid::new_v4(),
            speaker_session_id: me,
            names: HashMap::from([(other, "小美".to_string())]),
            block: String::new(),
            reactions: String::new(),
        };
        let out = speaker_view(raw, stripped, &speakers, &view);
        let pairs: Vec<(&str, &str)> = out
            .iter()
            .map(|m| (m.role.as_str(), m.text.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("user", "用户：早"),
                ("user", "小美：早上好呀。今天去哪"),
                ("assistant", "我也在"),
                ("user", "某位群友：我先走了"),
            ]
        );
    }

    #[test]
    fn group_reactions_fragment_words_each_reactor_for_the_speaker() {
        let (s, m, gone) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let names = HashMap::from([(s, "阿哲".to_string()), (m, "小美".to_string())]);
        let reacted = |member: Option<Uuid>, emoji: &str| GroupReactedMessage {
            content: "我升职了".into(),
            is_action: false,
            has_image_url: false,
            is_image: false,
            by_user: false,
            member_session_id: member,
            speaker_session_id: None,
            emoji: emoji.into(),
        };
        let rows = [
            reacted(Some(s), "🎉"),
            reacted(Some(m), "❤️"),
            reacted(None, "👍"),
            reacted(Some(gone), "😂"),
        ];
        assert_eq!(
            group_reactions_fragment(&rows, s, &names, true),
            "\n\n[reactions]\n对方说的「我升职了」，你回了 🎉\n\
             对方说的「我升职了」，小美回了 ❤️\n\
             对方说的「我升职了」，某位群友回了 👍\n\
             对方说的「我升职了」，某位群友回了 😂"
        );
        // The same rows read from M's seat: hers is 你, S's is S's name.
        assert_eq!(
            group_reactions_fragment(&rows[..2], m, &names, true),
            "\n\n[reactions]\n对方说的「我升职了」，阿哲回了 🎉\n\
             对方说的「我升职了」，你回了 ❤️"
        );
        assert_eq!(group_reactions_fragment(&[], s, &names, true), "");
    }

    #[test]
    fn group_reactions_fragment_reads_a_picture_and_an_action_row() {
        let (s, m) = (Uuid::new_v4(), Uuid::new_v4());
        let names = HashMap::from([(m, "小美".to_string())]);
        let rows = [
            GroupReactedMessage {
                content: String::new(),
                is_action: false,
                has_image_url: true,
                is_image: false,
                by_user: false,
                member_session_id: Some(m),
                speaker_session_id: None,
                emoji: "😍".into(),
            },
            GroupReactedMessage {
                content: " ".into(),
                is_action: true,
                has_image_url: false,
                is_image: false,
                by_user: false,
                member_session_id: Some(m),
                speaker_session_id: None,
                emoji: "😳".into(),
            },
            // No text, no picture, no action: nothing to quote.
            GroupReactedMessage {
                content: String::new(),
                is_action: false,
                has_image_url: false,
                is_image: false,
                by_user: false,
                member_session_id: Some(m),
                speaker_session_id: None,
                emoji: "👍".into(),
            },
        ];
        assert_eq!(
            group_reactions_fragment(&rows, s, &names, true),
            "\n\n[reactions]\n对方发的图片，小美回了 😍\n对方的动作，小美回了 😳"
        );
    }

    #[test]
    fn group_reactions_fragment_words_the_users_reaction_for_owner_and_others() {
        let (s, m) = (Uuid::new_v4(), Uuid::new_v4());
        let names = HashMap::from([(s, "阿哲".to_string()), (m, "小美".to_string())]);
        let on_line =
            |speaker: Option<Uuid>, content: &str, is_image, emoji: &str| GroupReactedMessage {
                content: content.into(),
                is_action: false,
                has_image_url: false,
                is_image,
                by_user: true,
                member_session_id: None,
                speaker_session_id: speaker,
                emoji: emoji.into(),
            };
        let rows = [
            on_line(Some(s), "唔。（凑近）今晚想吃什么", false, "❤️"),
            on_line(Some(s), "", true, "😍"),
            on_line(None, "有人说过", false, "🔥"),
            GroupReactedMessage {
                content: "我升职了".into(),
                is_action: false,
                has_image_url: false,
                is_image: false,
                by_user: false,
                member_session_id: Some(m),
                speaker_session_id: None,
                emoji: "🎉".into(),
            },
            // A blank line that is not a picture: nothing to quote.
            on_line(Some(s), " ", false, "👍"),
        ];
        // The line's owner reads it as her own, quoted as history shows it.
        assert_eq!(
            group_reactions_fragment(&rows, s, &names, true),
            "\n\n[reactions]\n你说的「今晚想吃什么」，对方回了 ❤️\n\
             你发的照片，对方回了 😍\n\
             某位群友说的「有人说过」，对方回了 🔥\n\
             对方说的「我升职了」，小美回了 🎉"
        );
        // Anyone else reads whose line it was.
        assert_eq!(
            group_reactions_fragment(&rows, m, &names, true),
            "\n\n[reactions]\n阿哲说的「今晚想吃什么」，对方回了 ❤️\n\
             阿哲发的照片，对方回了 😍\n\
             某位群友说的「有人说过」，对方回了 🔥\n\
             对方说的「我升职了」，你回了 🎉"
        );
        // Without noise cancellation the line is quoted whole.
        assert_eq!(
            group_reactions_fragment(&rows[..1], m, &names, false),
            "\n\n[reactions]\n阿哲说的「唔。（凑近）今晚想吃什么」，对方回了 ❤️"
        );
    }

    #[test]
    fn a_large_group_remembers_only_through_those_the_turn_involved() {
        let seated = |n: usize| -> Vec<(Uuid, Uuid)> {
            (0..n).map(|_| (Uuid::new_v4(), Uuid::new_v4())).collect()
        };
        let said = |(session, _): (Uuid, Uuid)| GroupSpoken {
            speaker_session_id: session,
            name: "A".into(),
            produced: vec![],
        };
        let small = seated(SMALL_GROUP);
        assert_eq!(
            who_remembers(small.clone(), &[said(small[0])], &[]),
            small,
            "all of a small group"
        );
        let large = seated(SMALL_GROUP + 1);
        assert_eq!(
            who_remembers(large.clone(), &[said(large[2])], &[large[5].0, large[2].0]),
            vec![large[2], large[5]]
        );
    }

    #[test]
    fn speaker_view_drops_own_lines_the_strip_emptied() {
        let me = Uuid::new_v4();
        let a = Uuid::new_v4();
        let raw = vec![inj(a, "assistant", "嗯。")];
        let stripped = vec![]; // model_facing_history dropped it
        let speakers = HashMap::from([(a, Some(me))]);
        let view = GroupSpeakerView {
            group_session_id: Uuid::new_v4(),
            speaker_session_id: me,
            names: HashMap::new(),
            block: String::new(),
            reactions: String::new(),
        };
        assert!(speaker_view(raw, stripped, &speakers, &view).is_empty());
    }

    fn row(
        role: &str,
        content: &str,
        speaker: Option<Uuid>,
        metadata: Option<serde_json::Value>,
    ) -> ChatMessage {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(),
            "session_id": Uuid::nil(),
            "role": role,
            "content": content,
            "sent_at": chrono::Utc::now(),
            "speaker_session_id": speaker,
            "metadata": metadata,
        }))
        .unwrap()
    }

    #[test]
    fn transcript_marks_photos_and_skips_empty_lines() {
        let a = Uuid::new_v4();
        let rows = vec![
            row("user", "早", None, None),
            row("assistant", "", Some(a), None),
            row(
                "assistant",
                "",
                Some(a),
                Some(serde_json::json!({"image": {"prompt": "x"}})),
            ),
            row("assistant", "嗨", Some(a), None),
        ];
        let names = HashMap::from([(a, "A".to_string())]);
        let text = transcript_text(&rows, &names);
        assert_eq!(
            text.split('\n').collect::<Vec<_>>(),
            vec!["用户：早", "A：（发了一张照片）", "A：嗨"]
        );
    }

    #[test]
    fn transcript_words_a_join_row() {
        let (a, gone) = (Uuid::new_v4(), Uuid::new_v4());
        let joined = |ids: &[Uuid]| Some(serde_json::json!({ "joined": ids }));
        let rows = vec![
            row("user", "", None, joined(&[a])),
            row("user", "大家好", None, joined(&[a])),
            row("user", "", None, joined(&[gone])),
        ];
        let names = HashMap::from([(a, "小美".to_string())]);
        assert_eq!(
            transcript_text(&rows, &names),
            "用户：（把小美拉进了群聊）\n用户：（把小美拉进了群聊）大家好\n用户：（把某位群友拉进了群聊）"
        );
    }

    #[test]
    fn joined_of_reads_the_rows_metadata() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let of = |v: serde_json::Value| joined_of(Some(&v));
        assert_eq!(of(serde_json::json!({"joined": [b, a]})), vec![b, a]);
        assert!(of(serde_json::json!({"joined": []})).is_empty());
        assert!(of(serde_json::json!({"joined": "小美"})).is_empty());
        assert!(of(serde_json::json!({"mentions": [a]})).is_empty());
        assert!(joined_of(None).is_empty());
    }

    #[test]
    fn with_join_lines_words_the_join_rows_and_no_other() {
        let (a, gone) = (Uuid::new_v4(), Uuid::new_v4());
        let joined = |ids: &[Uuid]| Some(serde_json::json!({ "joined": ids }));
        let rows = vec![
            row("user", "", None, joined(&[a])),
            row("user", "  ", None, joined(&[a])),
            row("user", "大家好", None, joined(&[a, gone])),
            row(
                "user",
                "早",
                None,
                Some(serde_json::json!({"mentions": [a]})),
            ),
            row("user", "", None, None),
            row("assistant", "嗨", Some(a), None),
        ];
        let names = HashMap::from([(a, "小美".to_string())]);
        let out = with_join_lines(rows, &names);
        assert_eq!(
            out.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec![
                "（把小美拉进了群聊）",
                "（把小美拉进了群聊）",
                "（把小美、某位群友拉进了群聊）大家好",
                "早",
                "",
                "嗨",
            ]
        );
    }

    #[test]
    fn group_block_is_byte_exact() {
        let present = |name: &str, personality: Option<&str>, relation: Option<&str>| Present {
            name: name.into(),
            personality: personality.map(Into::into),
            relation: relation.map(Into::into),
            admin: false,
        };
        let b = group_block(
            Some("周末爬山"),
            false,
            &[
                present("小美", Some("活泼"), None),
                present("阿哲", None, None),
            ],
            None,
        );
        assert_eq!(
            b,
            "\n\n[群聊]\n你现在在群聊「周末爬山」里。\n在场的还有：\n- 小美：活泼\n- 阿哲\n只说你自己的话，不替别人说话，不在开头写名字。"
        );
        let known = group_block(
            None,
            false,
            &[
                present("小美", Some("活泼"), Some("姐妹。")),
                present("阿哲", None, Some("同事。")),
            ],
            None,
        );
        assert!(
            known.contains("在场的还有：\n- 小美：活泼；姐妹。\n- 阿哲：同事。\n只说"),
            "{known}"
        );
        let alone = group_block(None, false, &[], None);
        assert_eq!(
            alone,
            "\n\n[群聊]\n你现在在一个群聊里。\n群里只有你和对方。\n只说你自己的话，不替别人说话，不在开头写名字。"
        );
    }

    #[test]
    fn group_block_names_the_admins_and_the_join() {
        let admin = |name: &str, personality: Option<&str>| Present {
            name: name.into(),
            personality: personality.map(Into::into),
            relation: None,
            admin: true,
        };
        let b = group_block(
            Some("周末爬山"),
            true,
            &[admin("小美", Some("活泼")), admin("阿哲", None)],
            Some("小林刚进群。"),
        );
        assert_eq!(
            b,
            "\n\n[群聊]\n你现在在群聊「周末爬山」里。\n你是这个群的管理员。\n在场的还有：\n- 小美（管理员）：活泼\n- 阿哲（管理员）\n小林刚进群。\n只说你自己的话，不替别人说话，不在开头写名字。"
        );
    }
}
