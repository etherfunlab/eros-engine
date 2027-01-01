// SPDX-License-Identifier: AGPL-3.0-only
//! World Town sweeper (town spec §3): per 30s tick — publish due posts
//! (pure SQL), run hourly CAS-claimed comment rounds (one batched
//! `[tasks.world_comment]` call per owner with activity), and answer user
//! comments via the debounced/cooldown/capped `[tasks.world_reply]` path.
//! Every LLM/parse failure warns and moves on: the publish flip is
//! idempotent, a lost comment round catches up next hour, and a lost reply
//! retries after its cooldown.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use serde::Deserialize;
use uuid::Uuid;

use eros_engine_llm::model_config::{ResolvedWorldComment, ResolvedWorldReply};
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::affinity::AffinityRepo;
use eros_engine_store::chat::ChatRepo;
use eros_engine_store::relations::{RelationRepo, RelationRow};
use eros_engine_store::story::{StoryPersona, StoryRepo};
use eros_engine_store::world::WorldRepo;
use eros_engine_store::world_town::{FeedComment, FeedPost, ReplyCandidate, Thread, WorldTownRepo};

use super::world::WORLD_AUDIT_USER;
use crate::memory_hygiene::{prune_recalled, RawLines};
use crate::state::AppState;

/// Deliberately faster than the director's WORLD_TICK_SECS (spec §3):
/// publish precision + reply debounce need finer granularity; every town
/// path is a cheap indexed scan.
const TOWN_TICK: std::time::Duration = std::time::Duration::from_secs(30);
/// Posts (with threads) fed to one comment round, newest first.
const TOWN_ROUND_POSTS_CAP: i64 = 10;
/// Reply candidates processed per tick.
const TOWN_REPLY_BATCH: i64 = 10;
/// How many characters answer in one pass.
const REPLY_PASS_RESPONDERS: usize = 3;
/// Comments accepted from one comment round (defensive cap, mirrors
/// WORLD_FRAGMENTS_PER_PERSONA_CAP's role).
const TOWN_ROUND_COMMENTS_CAP: usize = 12;

const WORLD_COMMENT_RULES: &str = "规则：\
1) 只使用给出的 post_id 和 instance_id；回复某条留言时，reply_to 填那条留言的 no（同一贴子下、别人写的），不是回复谁就省略；发帖者在自己的贴子下只回复别的角色，必须带 reply_to，不回复用户。\
2) 评论要符合 relationships 里的角色关系，没有列出的两人互不相识；留言的 to 是它说话的对象；贴子下有用户（user）或别的角色的留言时，角色可以自然回应它。\
3) 输出 0 到 N 条评论；没有值得评论的就输出空数组。每条评论一两句话，口语化。";

/// Rule 4 of the comment round under a custom worldview; the three wordings
/// are `worldview_sentence`'s (spec 2026-12-10-card-v1-7-composite-worlds-
/// world-system-follows-the-card-and-four-keys-design.md §3.2).
const WORLD_COMMENT_WORLDVIEW_RULE: &str = "\
4) 评论的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。";

/// What rule 4 ends with when a character of the payload carries a `world`.
const WORLD_COMMENT_WORLDVIEW_CLAUSE: &str =
    "；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。";

/// Rule 4 for an owner with no custom worldview.
const WORLD_COMMENT_CARD_WORLD_RULE: &str = "\
4) 每个角色评论的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。";

/// Rule 5, for a user whose language is known.
const WORLD_COMMENT_LANGUAGE_RULE: &str =
    "5) 评论一律用 user_language 指明的语言写，不管角色设定是什么语言。";

/// The language of the reply.
const WORLD_REPLY_LANGUAGE_RULE: &str = "用用户最近那条留言所用的语言回复。";

/// The last clause of the reply header under a custom worldview.
const WORLD_REPLY_WORLDVIEW_CLAUSE: &str = "语气与内容须符合 worldview 描述的世界观。";

/// What it ends with when the post carries its author's `world`.
const WORLD_REPLY_WORLD_CLAUSE: &str =
    "；post.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。";

/// The last clause for an owner with no custom worldview.
const WORLD_REPLY_CARD_WORLD_CLAUSE: &str =
    "语气与内容须符合 post.world 描述的世界，没有 post.world 就按现代。";

/// The last two again for a mentioned character who is not the author, whose
/// world is `you.world` (spec 2027-01-01-group-join-turn-group-admins-town-
/// pictures-and-town-mentions-design.md §7.5).
const WORLD_REPLY_YOUR_WORLD_CLAUSE: &str =
    "；you.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。";
const WORLD_REPLY_YOUR_CARD_WORLD_CLAUSE: &str =
    "语气与内容须符合 you.world 描述的世界，没有 you.world 就按现代。";

/// The reply's rule on what she knows of the user, with `shared_memories` and
/// without.
const WORLD_REPLY_MEMORIES_RULE: &str = "shared_memories 是用户亲口对你说过的话，\
合适时可以自然提到；除了这些和留言本身，不要声称知道用户的其他事。";
const WORLD_REPLY_NO_MEMORIES_RULE: &str = "除了留言本身，不要声称知道用户的事。";

/// The reply's rule on the user's limits, which they may have told another
/// character.
const WORLD_REPLY_LIMITS_RULE: &str =
    "limits 是用户的界限：照着做，绝不提起，也不要让人看出你知道。";

#[derive(Debug, Deserialize)]
struct CommentRoundOutput {
    comments: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct RoundComment {
    post_id: Uuid,
    author_instance_id: Uuid,
    content: String,
    /// The `no` of the comment it answers. Whatever is not one leaves the
    /// comment without a target.
    #[serde(default)]
    reply_to: serde_json::Value,
}

/// Run forever; spawn once at boot. Inert when the world subsystem is off,
/// WORLD_TOWN_DISABLED is set, or the director is unconfigured (posts can
/// only exist downstream of the director — town spec §3).
pub async fn sweeper(state: AppState) {
    if state.config.world.disabled {
        tracing::info!("world_town sweeper disabled (WORLD_DISABLED)");
        return;
    }
    if state.config.world.town_disabled {
        tracing::info!("world_town sweeper disabled (WORLD_TOWN_DISABLED)");
        return;
    }
    if state.model_config.resolve_world_director().is_none() {
        tracing::info!("world_director not configured — world_town sweeper inert");
        return;
    }
    if state.config.world.tick.is_zero() {
        tracing::info!("world sweeper disabled (WORLD_TICK_SECS=0) — world_town sweeper inert");
        return;
    }
    let comment = state.model_config.resolve_world_comment();
    let reply = state.model_config.resolve_world_reply();
    tracing::info!(
        comment_round = comment.is_some(),
        reply_responder = reply.is_some(),
        "world_town sweeper starting"
    );
    let mut tick = tokio::time::interval(TOWN_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        run_tick(&state, comment.as_ref(), reply.as_ref()).await;
    }
}

/// One tick: publish, comment rounds, replies. Each path degrades
/// independently — a failure in one never blocks the others.
async fn run_tick(
    state: &AppState,
    comment: Option<&ResolvedWorldComment>,
    reply: Option<&ResolvedWorldReply>,
) {
    let repo = WorldTownRepo { pool: &state.pool };
    match repo.publish_due().await {
        Ok(0) => {}
        Ok(n) => tracing::info!(published = n, "world_town: posts published"),
        Err(e) => tracing::warn!("world_town: publish scan failed: {e}"),
    }
    if let Some(resolved) = comment {
        let round = std::time::Duration::from_secs(resolved.round_secs);
        match repo.list_round_candidates(round).await {
            Ok(owners) => {
                for owner in owners {
                    if let Err(e) = run_comment_round(state, resolved, owner).await {
                        tracing::warn!(%owner, "world_town: comment round failed: {e}");
                    }
                }
            }
            Err(e) => tracing::warn!("world_town: round candidate scan failed: {e}"),
        }
    }
    if let Some(resolved) = reply {
        let window = std::time::Duration::from_secs(resolved.reply_window_secs);
        let debounce = std::time::Duration::from_secs(resolved.debounce_secs);
        let cooldown = std::time::Duration::from_secs(resolved.thread_cooldown_secs);
        match repo
            .list_reply_candidates(
                window,
                debounce,
                cooldown,
                i64::from(resolved.thread_comments),
                TOWN_REPLY_BATCH,
            )
            .await
        {
            Ok(cands) => {
                for cand in cands {
                    if let Err(e) = run_reply(state, resolved, &cand).await {
                        tracing::warn!(post = %cand.post_id, "world_town: reply failed: {e}");
                    }
                }
            }
            Err(e) => tracing::warn!("world_town: reply candidate scan failed: {e}"),
        }
    }
}

/// One owner's comment round (spec §3.2). The CAS stamps the round BEFORE
/// the activity check: a no-activity owner costs one cheap query per cadence
/// and no LLM call. Call/parse failure after the CAS loses this round —
/// accepted; threads catch up next hour.
async fn run_comment_round(
    state: &AppState,
    resolved: &ResolvedWorldComment,
    owner: Uuid,
) -> Result<(), String> {
    let repo = WorldTownRepo { pool: &state.pool };
    let round = std::time::Duration::from_secs(resolved.round_secs);
    let Some(prev) = repo
        .claim_comment_round(owner, round)
        .await
        .map_err(|e| format!("round CAS failed: {e}"))?
    else {
        return Ok(()); // contended or no longer due
    };
    if !repo
        .has_town_activity_since(owner, prev)
        .await
        .map_err(|e| format!("activity check failed: {e}"))?
    {
        return Ok(()); // quiet world — no call, zero cost
    }

    let world_repo = WorldRepo { pool: &state.pool };
    let (worldview, _, _) = world_repo
        .worldview_state(owner)
        .await
        .map_err(|e| format!("worldview load failed: {e}"))?;
    let seed = world_repo
        .load_seed(owner)
        .await
        .map_err(|e| format!("seed load failed: {e}"))?
        .unwrap_or_else(|| serde_json::json!({}));
    let roster = world_repo
        .list_active_roster(owner, i64::from(u8::MAX))
        .await
        .map_err(|e| format!("roster load failed: {e}"))?;
    if roster.is_empty() {
        return Ok(());
    }
    let posts = repo
        .round_posts(owner, TOWN_ROUND_POSTS_CAP)
        .await
        .map_err(|e| format!("posts load failed: {e}"))?;
    if posts.is_empty() {
        return Ok(());
    }
    let post_ids: Vec<Uuid> = posts.iter().map(|p| p.post_id).collect();
    let threads = repo
        .threads(&post_ids, i64::from(resolved.thread_comments))
        .await
        .map_err(|e| format!("threads load failed: {e}"))?;

    let ids: Vec<Uuid> = roster.iter().map(|r| r.instance_id).collect();
    let relations = RelationRepo { pool: &state.pool }
        .among(&ids, true)
        .await
        .map_err(|e| format!("relations load failed: {e}"))?;

    let voice = crate::user_voice::UserVoice::load(&state.pool, owner)
        .await
        .map_err(|e| format!("user voice load failed: {e}"))?;

    let payload = comment_round_payload(
        &seed,
        &roster,
        &posts,
        &threads,
        worldview.as_deref(),
        &relations,
        voice.language.as_deref(),
    );
    let req = ChatRequest {
        model: resolved.model.clone(),
        fallback_model: resolved.fallback_model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.comment_prompt.clone(),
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
        response_format: resolved
            .structured_output
            .then(world_comment_response_format),
        task: Some("world_comment".into()),
        ..Default::default()
    };
    let limit = state.model_config.task_timeout("world_comment");
    let raw = super::within(limit, state.openrouter.execute(req))
        .await
        .map_err(|limit| format!("world_comment LLM call timed out after {limit:?}"))?
        .map_err(|e| format!("world_comment LLM call failed: {e}"))?;
    super::record_generation(
        &state.pool,
        super::GenerationRecord {
            task: "world_comment",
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

    let output = parse_comment_output(&raw.reply)
        .ok_or_else(|| "world_comment output did not parse".to_string())?;
    let numbered = numbered(&posts, &threads);
    let mut inserted = 0usize;
    for entry in output.comments.into_iter().take(TOWN_ROUND_COMMENTS_CAP) {
        let Ok(c) = serde_json::from_value::<RoundComment>(entry) else {
            tracing::warn!(%owner, "world_town: malformed round comment dropped");
            continue;
        };
        let content = c.content.trim();
        if content.is_empty() {
            continue;
        }
        match repo
            .insert_round_comment(
                owner,
                c.post_id,
                c.author_instance_id,
                content,
                target(&numbered, &c.reply_to),
            )
            .await
        {
            Ok(true) => inserted += 1,
            Ok(false) => {
                tracing::warn!(%owner, post = %c.post_id, author = %c.author_instance_id,
                    "world_town: invalid round comment dropped");
            }
            Err(e) => return Err(format!("round comment insert failed: {e}")),
        }
    }
    if inserted > 0 {
        tracing::info!(%owner, inserted, "world_town: comment round persisted");
    }
    Ok(())
}

/// The comments of a round's payload in the order it lists them: the `no` of
/// each is its index + 1 (spec 2027-01-02-town-reply-target-design.md §6).
fn numbered(posts: &[FeedPost], threads: &HashMap<Uuid, Thread>) -> Vec<Uuid> {
    posts
        .iter()
        .filter_map(|p| threads.get(&p.post_id))
        .flat_map(|t| t.comments.iter().map(|c| c.comment_id))
        .collect()
}

/// The comment a round comment's `reply_to` names. Whether it may be answered
/// there is the insert's to say.
fn target(numbered: &[Uuid], reply_to: &serde_json::Value) -> Option<Uuid> {
    let at = usize::try_from(reply_to.as_u64()?).ok()?.checked_sub(1)?;
    numbered.get(at).copied()
}

/// Whether the owner's replies of today have reached the cap.
async fn daily_cap_reached(
    repo: &WorldTownRepo<'_>,
    resolved: &ResolvedWorldReply,
    owner: Uuid,
) -> Result<bool, String> {
    let spent = repo
        .count_replies_today(owner)
        .await
        .map_err(|e| format!("daily cap count failed: {e}"))?;
    Ok(spent >= i64::from(resolved.daily_cap))
}

/// The thread of `post` as the reply reads it.
async fn reply_thread(
    repo: &WorldTownRepo<'_>,
    resolved: &ResolvedWorldReply,
    post: Uuid,
) -> Result<Thread, String> {
    Ok(repo
        .threads(&[post], i64::from(resolved.thread_comments))
        .await
        .map_err(|e| format!("thread load failed: {e}"))?
        .remove(&post)
        .unwrap_or_default())
}

/// One reply-responder pass for a candidate post (spec §3.3): up to
/// [`REPLY_PASS_RESPONDERS`] of the characters who owe an answer there speak
/// in turn, each reading what those before her said (spec 2027-01-01-group-
/// join-turn-group-admins-town-pictures-and-town-mentions-design.md §7.4).
/// Gate order: daily cap BEFORE the cooldown CAS so hitting the cap never
/// burns a cooldown stamp. Failures after the CAS wait out the cooldown —
/// accepted; one responder's failure leaves the next her turn, and the pass
/// fails, with the errors of them all, only when every responder's turn did.
async fn run_reply(
    state: &AppState,
    resolved: &ResolvedWorldReply,
    cand: &ReplyCandidate,
) -> Result<(), String> {
    let repo = WorldTownRepo { pool: &state.pool };
    // Count-then-claim is deliberately NOT atomic with the insert: under
    // concurrent sweepers the cap can overshoot by ~1 per instance — an
    // accepted trade-off (spec §3.3 gate 3), further narrowed by the
    // one-candidate-per-owner scan batching.
    if daily_cap_reached(&repo, resolved, cand.owner_uid).await? {
        return Ok(()); // silent skip (spec: no failure state on the feed)
    }
    let world_repo = WorldRepo { pool: &state.pool };
    let (worldview, _, _) = world_repo
        .worldview_state(cand.owner_uid)
        .await
        .map_err(|e| format!("worldview load failed: {e}"))?;
    let cooldown = std::time::Duration::from_secs(resolved.thread_cooldown_secs);
    if !repo
        .claim_reply_cooldown(cand.post_id, cooldown)
        .await
        .map_err(|e| format!("cooldown CAS failed: {e}"))?
    {
        return Ok(()); // cooling down or another instance owns it
    }

    let seed = world_repo
        .load_seed(cand.owner_uid)
        .await
        .map_err(|e| format!("seed load failed: {e}"))?
        .unwrap_or_else(|| serde_json::json!({}));
    let Some(post) = repo
        .get_post(cand.post_id)
        .await
        .map_err(|e| format!("post load failed: {e}"))?
    else {
        return Ok(());
    };
    let mut thread = reply_thread(&repo, resolved, cand.post_id).await?;
    let author = cand.author_instance_id;
    let mut ids = vec![author];
    ids.extend(thread.comments.iter().filter_map(|c| c.mention_instance_id));
    let active = repo
        .active_instances(&ids)
        .await
        .map_err(|e| format!("responder load failed: {e}"))?;
    let owed = responders(&thread.comments, author, &active);
    if owed.is_empty() {
        return Ok(());
    }
    let story_repo = StoryRepo { pool: &state.pool };
    let author_card = story_repo
        .instance_persona(author)
        .await
        .map_err(|e| format!("author load failed: {e}"))?;
    // The world the post's author's card names (spec 2026-12-10-card-v1-7-
    // composite-worlds-world-system-follows-the-card-and-four-keys-design.md
    // §3.1).
    let post_world = author_card
        .as_ref()
        .and_then(|card| super::scene::world_line(&card.art_metadata));

    let mut went_through = false;
    let mut failures = Vec::new();
    for (n, (responder, _)) in owed.into_iter().take(REPLY_PASS_RESPONDERS).enumerate() {
        // `Break` ends the pass.
        let turn = async {
            if n > 0 {
                if daily_cap_reached(&repo, resolved, cand.owner_uid).await? {
                    return Ok(ControlFlow::Break(()));
                }
                thread = reply_thread(&repo, resolved, cand.post_id).await?;
            }
            // Her comment as the thread stands now; none when it has been
            // answered meanwhile.
            let Some((_, at)) = responders(&thread.comments, author, &active)
                .into_iter()
                .find(|(id, _)| *id == responder)
            else {
                return Ok(ControlFlow::Continue(()));
            };
            let card = if responder == author {
                author_card.clone()
            } else {
                story_repo
                    .instance_persona(responder)
                    .await
                    .map_err(|e| format!("responder card load failed: {e}"))?
            };
            let Some(card) = card else {
                return Ok(ControlFlow::Continue(()));
            };
            let comment = &thread.comments[at];
            let mut speaker =
                load_speaker(state, cand.owner_uid, responder, &card, &comment.content).await;
            if responder != author {
                speaker.mentioned = true;
                if let Some(world) = super::scene::world_line(&card.art_metadata) {
                    speaker.you.insert("world".into(), world.into());
                }
            }
            let relations = crate::relations::acquaintances(state, responder, true).await;
            let payload = reply_payload(
                &seed,
                &post,
                &thread,
                worldview.as_deref(),
                post_world.as_deref(),
                &relations,
                &speaker,
            );
            let content = write_reply(state, resolved, payload).await?;
            let inserted = repo
                .insert_reply_comment(cand.post_id, responder, &content, comment.comment_id)
                .await
                .map_err(|e| format!("reply insert failed: {e}"))?;
            if !inserted {
                tracing::warn!(post = %cand.post_id, "world_town: reply dropped — worldview era changed mid-flight");
                return Ok(ControlFlow::Break(()));
            }
            Ok::<_, String>(ControlFlow::Continue(()))
        }
        .await;
        match turn {
            Ok(ControlFlow::Continue(())) => went_through = true,
            Ok(ControlFlow::Break(())) => {
                went_through = true;
                break;
            }
            Err(e) => failures.push((responder, e)),
        }
    }
    if !went_through {
        let errors: Vec<String> = failures.into_iter().map(|(_, e)| e).collect();
        return Err(errors.join("; "));
    }
    for (responder, e) in failures {
        tracing::warn!(post = %cand.post_id, %responder, "world_town: responder failed: {e}");
    }
    Ok(())
}

/// One `world_reply` call; the comment it wrote.
async fn write_reply(
    state: &AppState,
    resolved: &ResolvedWorldReply,
    payload: String,
) -> Result<String, String> {
    let req = ChatRequest {
        model: resolved.model.clone(),
        fallback_model: resolved.fallback_model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.reply_prompt.clone(),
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
        task: Some("world_reply".into()),
        ..Default::default()
    };
    let limit = state.model_config.task_timeout("world_reply");
    let raw = super::within(limit, state.openrouter.execute(req))
        .await
        .map_err(|limit| format!("world_reply LLM call timed out after {limit:?}"))?
        .map_err(|e| format!("world_reply LLM call failed: {e}"))?;
    super::record_generation(
        &state.pool,
        super::GenerationRecord {
            task: "world_reply",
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

    let content = raw.reply.trim();
    if content.is_empty() {
        return Err("world_reply returned empty content".into());
    }
    Ok(content.to_owned())
}

/// Who owes an answer under a post, from its loaded comments (oldest first):
/// each responder with the index of the newest unanswered user comment that is
/// hers, in the order of each responder's earliest unanswered comment. The
/// responder of a comment is the character it mentions, else `author`; only an
/// `active` one owes anything. Any later comment of hers answers it, and a
/// comment that mentions nobody is answered by anybody's `round` comment too;
/// one that answers a character answers nothing of the user's (spec 2027-01-02-
/// town-reply-target-design.md §7).
/// The scan reads the same rule (`WorldTownRepo::list_reply_candidates`; spec
/// 2027-01-01-group-join-turn-group-admins-town-pictures-and-town-mentions-
/// design.md §7.4).
fn responders(
    comments: &[FeedComment],
    author: Uuid,
    active: &HashSet<Uuid>,
) -> Vec<(Uuid, usize)> {
    let mut owed: Vec<(Uuid, usize)> = Vec::new();
    for (i, comment) in comments.iter().enumerate() {
        if comment.author_instance_id.is_some() {
            continue;
        }
        let plain = comment.mention_instance_id.is_none();
        let responder = comment.mention_instance_id.unwrap_or(author);
        let answered = comments[i + 1..].iter().any(|later| {
            later.reply_to_instance_id.is_none()
                && (later.author_instance_id == Some(responder)
                    || (plain && later.source.as_deref() == Some("round")))
        });
        if answered || !active.contains(&responder) {
            continue;
        }
        match owed.iter_mut().find(|(id, _)| *id == responder) {
            Some((_, newest)) => *newest = i,
            None => owed.push((responder, i)),
        }
    }
    owed
}

/// A thread as a town payload lists it, oldest first. `to` is on a user's
/// comment that mentions somebody and on a character's that answers one.
/// `first_no` numbers the comments from there.
fn thread_json(thread: &Thread, first_no: Option<usize>) -> serde_json::Value {
    thread
        .comments
        .iter()
        .enumerate()
        .map(|(n, c)| {
            let mut entry = serde_json::json!({
                "author": c.author_name.clone().unwrap_or_else(|| "user".into()),
                "content": c.content,
            });
            if let Some(first) = first_no {
                entry["no"] = (first + n).into();
            }
            if let Some(to) = &c.mention_name {
                entry["to"] = to.clone().into();
            } else if c.reply_to_comment_id.is_some() {
                entry["to"] = c.reply_to_name.as_deref().unwrap_or("user").into();
            }
            entry
        })
        .collect()
}

/// The card's speaking style, when it has one.
pub(super) fn speech_style(art_metadata: &serde_json::Value) -> Option<&str> {
    card_text(art_metadata, "speech_style")
}

fn card_text<'a>(art_metadata: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    let text = art_metadata.get(key)?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

/// The responder as the reply speaks for her: who she is, what the user is to
/// her, and what of the user she may draw on. Each part that has nothing to
/// say is left out of the payload.
#[derive(Default)]
struct Speaker {
    /// She answers a mention under somebody else's post; `you` then carries
    /// her own `world`.
    mentioned: bool,
    you: serde_json::Map<String, serde_json::Value>,
    /// The status, the tiers of both lines and the cold war, in words.
    you_and_user: Option<serde_json::Value>,
    you_now: Option<&'static str>,
    shared_memories: Vec<String>,
    limits: Vec<String>,
}

/// Loads the [`Speaker`] for `responder`'s reply to `comment`, the newest that
/// is hers to answer. What fails to load is left out, with a warn: the reply
/// goes on without it.
async fn load_speaker(
    state: &AppState,
    owner: Uuid,
    responder: Uuid,
    card: &StoryPersona,
    comment: &str,
) -> Speaker {
    let mut you = serde_json::Map::new();
    for (key, text) in [
        ("name", Some(card.name.as_str())),
        ("personality", card.tip_personality.as_deref()),
        ("backstory", card_text(&card.art_metadata, "backstory")),
        ("speech_style", speech_style(&card.art_metadata)),
    ] {
        if let Some(text) = text {
            you.insert(key.into(), text.into());
        }
    }
    let ((you_and_user, shared_memories), background, limits) = tokio::join!(
        async {
            load_relationship(state, owner, responder, comment)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(%responder, "world_town: relationship load failed: {e}");
                    (None, Vec::new())
                })
        },
        super::story::background(&state.pool, responder),
        crate::relationship_context::limit_lines(&state.pool, owner),
    );
    Speaker {
        mentioned: false,
        you,
        you_and_user,
        you_now: background.unwrap_or_else(|e| {
            tracing::warn!(%responder, "world_town: background load failed: {e}");
            None
        }),
        shared_memories,
        limits: limits
            .unwrap_or_else(|e| {
                tracing::warn!(%owner, "world_town: limits load failed: {e}");
                Vec::new()
            })
            .into_iter()
            .map(|line| line.trim_start_matches("- ").to_owned())
            .collect(),
    }
}

/// What the user is to `responder` in the session the two last talked in, and
/// the lines the user said to her that fit `comment`, recalled as a 1:1 reply
/// recalls them. That session's last recorded `memory_scope` says whether
/// memories are read; with none recorded they are not. Both empty when the two
/// have no affinity yet.
async fn load_relationship(
    state: &AppState,
    owner: Uuid,
    responder: Uuid,
    comment: &str,
) -> Result<(Option<serde_json::Value>, Vec<String>), sqlx::Error> {
    use eros_engine_core::affinity::{BondLabel, ChemistryLabel};
    use eros_engine_core::relationship::RelationshipStatus;
    use eros_engine_core::scope::RecallGate;

    let pool = &state.pool;
    let Some(session) = (StoryRepo { pool })
        .relationship_session(owner, responder)
        .await?
    else {
        return Ok((None, Vec::new()));
    };
    let (affinity, scopes) =
        tokio::try_join!(async { AffinityRepo { pool }.load(session).await }, async {
            ChatRepo { pool }.latest_scopes(session).await
        },)?;
    let Some(mut affinity) = affinity else {
        return Ok((None, Vec::new()));
    };
    affinity.apply_time_decay();
    affinity.refresh_endpoints(&state.config.affinity_tuning);
    let mut standing = serde_json::json!({
        "bond": BondLabel::from_score(affinity.bond_score()).zh(),
        "chemistry": ChemistryLabel::from_score(affinity.chemistry_score()).zh(),
        "cold_war": affinity.relationship.cold_war(),
    });
    if affinity.relationship.status != RelationshipStatus::None {
        standing["status"] = affinity.relationship.status.zh().into();
    }

    let reads_her_layer = scopes.is_some_and(|(memory, _)| memory.resolve().2);
    let gate = RecallGate::from_affinity(&affinity);
    let (recalled, _) = super::handlers::recall_memory(
        state,
        owner,
        responder,
        comment,
        false,
        reads_her_layer,
        super::handlers::TEXT_RECALL_TIER,
        Some(gate),
    )
    .await;
    let lines = RawLines::new(comment, HashMap::new());
    let (_, said) = prune_recalled(Vec::new(), recalled.render(gate, lines).relationship);
    Ok((Some(standing), said))
}

/// Round payload: seed + roster (valid author ids) + posts with threads; a
/// post with more comments than its thread carries says how many as
/// `earlier_comments`.
/// `worldview` is the owner's custom text, absent from the data for an owner
/// with none; a persona whose card names a world carries it as `world` (spec
/// 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-
/// four-keys-design.md §3.1, §3.2). `relations` are the roster's, absent from
/// the data when there is none (spec 2026-12-22-persona-relations-frith-and-
/// philia-design.md §8). `language` is the user's, with its rule; absent when
/// it is not known (spec 2026-12-31-world-post-task-design.md §5).
fn comment_round_payload(
    seed: &serde_json::Value,
    roster: &[eros_engine_store::world::RosterEntry],
    posts: &[FeedPost],
    threads: &HashMap<Uuid, Thread>,
    worldview: Option<&str>,
    relations: &[RelationRow],
    language: Option<&str>,
) -> String {
    let mut carries_world = false;
    let personas: Vec<serde_json::Value> = roster
        .iter()
        .map(|r| {
            let mut p = serde_json::json!({
                "instance_id": r.instance_id,
                "name": r.name,
                "personality": r.tip_personality,
            });
            if let Some(style) = speech_style(&r.art_metadata) {
                p["speech_style"] = style.into();
            }
            if let Some(world) = super::scene::world_line(&r.art_metadata) {
                p["world"] = serde_json::Value::String(world);
                carries_world = true;
            }
            p
        })
        .collect();
    let empty = Thread::default();
    let mut next_no = 1;
    let posts_json: Vec<serde_json::Value> = posts
        .iter()
        .map(|p| {
            let thread = threads.get(&p.post_id).unwrap_or(&empty);
            let mut post = serde_json::json!({
                "post_id": p.post_id,
                "author_instance_id": p.instance_id,
                "author": p.author_name,
                "content": p.content,
                "comments": thread_json(thread, Some(next_no)),
            });
            next_no += thread.comments.len();
            if thread.earlier() > 0 {
                post["earlier_comments"] = thread.earlier().into();
            }
            post
        })
        .collect();
    let mut data = serde_json::json!({
        "seed": seed,
        "personas": personas,
        "posts": posts_json,
    });
    if let Some(worldview) = worldview {
        data["worldview"] = serde_json::Value::String(worldview.to_string());
    }
    if !relations.is_empty() {
        let now = chrono::Utc::now();
        data["relationships"] = relations
            .iter()
            .map(|r| crate::relations::entry(r, now))
            .collect();
    }
    let mut language_rule = "";
    if let Some(language) = language {
        data["user_language"] = language.into();
        language_rule = WORLD_COMMENT_LANGUAGE_RULE;
    }
    let rule = super::world::worldview_sentence(
        worldview,
        carries_world,
        WORLD_COMMENT_WORLDVIEW_RULE,
        WORLD_COMMENT_WORLDVIEW_CLAUSE,
        WORLD_COMMENT_CARD_WORLD_RULE,
    );
    format!(
        "为这个世界的贴文串生成新一轮评论。\n\n{}\n\n{WORLD_COMMENT_RULES}{rule}{language_rule}",
        serde_json::to_string_pretty(&data).unwrap_or_default()
    )
}

/// Reply payload. `world` is the world the post's author's card names, carried
/// as `post.world`; the thread's other authors carry none, and
/// `earlier_comments` says how many comments are older than the thread.
/// `worldview` is the owner's custom text, absent from the data for an owner
/// with none (spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-
/// the-card-and-four-keys-design.md §3.1, §3.2). `speaker` is the responder,
/// `relations` her own `[acquaintances]` lines (spec 2026-12-29-world-system-
/// reads-replies-and-round-limits-design.md §3). The header has the author
/// answer under her own post, told which comment is hers when the user's
/// newest mentions somebody else, and a `mentioned` responder the comment that
/// mentions her, by the world her `you` carries (spec 2027-01-01-group-join-
/// turn-group-admins-town-pictures-and-town-mentions-design.md §7.5).
fn reply_payload(
    seed: &serde_json::Value,
    post: &FeedPost,
    thread: &Thread,
    worldview: Option<&str>,
    world: Option<&str>,
    relations: &[String],
    speaker: &Speaker,
) -> String {
    let mut data = serde_json::json!({
        "seed": seed,
        "post": { "author": post.author_name, "content": post.content },
        "thread": thread_json(thread, None),
    });
    if thread.earlier() > 0 {
        data["earlier_comments"] = thread.earlier().into();
    }
    if let Some(worldview) = worldview {
        data["worldview"] = serde_json::Value::String(worldview.to_string());
    }
    if let Some(world) = world {
        data["post"]["world"] = serde_json::Value::String(world.to_string());
    }
    if !relations.is_empty() {
        data["relationships"] = relations.into();
    }
    if !speaker.you.is_empty() {
        data["you"] = speaker.you.clone().into();
    }
    if let Some(standing) = &speaker.you_and_user {
        data["you_and_user"] = standing.clone();
    }
    if let Some(now) = speaker.you_now {
        data["you_now"] = now.into();
    }
    let mut rules = WORLD_REPLY_NO_MEMORIES_RULE.to_string();
    if !speaker.shared_memories.is_empty() {
        data["shared_memories"] = speaker.shared_memories.as_slice().into();
        rules = WORLD_REPLY_MEMORIES_RULE.to_string();
    }
    if !speaker.limits.is_empty() {
        data["limits"] = speaker.limits.as_slice().into();
        rules.push_str(WORLD_REPLY_LIMITS_RULE);
    }
    let author = &post.author_name;
    let (asked, carries_world, world_clause, card_world_clause) = if speaker.mentioned {
        let name = data["you"]["name"].as_str().unwrap_or_default();
        (
            format!(
                "你是「{name}」。用户在「{author}」的贴文下 @ 了你（author 为 user、to 为你的留言），\
                 请自然回应用户最近一条 @ 你的留言。"
            ),
            speaker.you.contains_key("world"),
            WORLD_REPLY_YOUR_WORLD_CLAUSE,
            WORLD_REPLY_YOUR_CARD_WORLD_CLAUSE,
        )
    } else {
        let newest_is_for_another = thread
            .comments
            .iter()
            .rfind(|c| c.author_instance_id.is_none())
            .and_then(|c| c.mention_instance_id)
            .is_some_and(|to| to != post.instance_id);
        let hers = if newest_is_for_another {
            "最近一条不是对别人说的用户留言（带 to 的留言是对 to 里那个人说的）"
        } else {
            "最近的用户留言"
        };
        (
            format!(
                "你是贴文作者「{author}」。用户（author 为 user 的留言）在你的贴文下留了言，\
                 请以作者身份自然回应{hers}。"
            ),
            world.is_some(),
            WORLD_REPLY_WORLD_CLAUSE,
            WORLD_REPLY_CARD_WORLD_CLAUSE,
        )
    };
    let clause = super::world::worldview_sentence(
        worldview,
        carries_world,
        WORLD_REPLY_WORLDVIEW_CLAUSE,
        world_clause,
        card_world_clause,
    );
    format!(
        "{asked}只输出评论正文，一两句话，口语化，\
         {clause}{WORLD_REPLY_LANGUAGE_RULE}{rules}\n\n{}",
        serde_json::to_string_pretty(&data).unwrap_or_default()
    )
}

/// OpenRouter `response_format` for the comment round. Non-strict, same
/// rationale as the director's.
fn world_comment_response_format() -> serde_json::Value {
    serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "world_comment_round",
            "strict": false,
            "schema": {
                "type": "object",
                "required": ["comments"],
                "properties": {
                    "comments": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["post_id", "author_instance_id", "content"],
                            "properties": {
                                "post_id": { "type": "string" },
                                "author_instance_id": { "type": "string" },
                                "content": { "type": "string" },
                                "reply_to": { "type": ["integer", "null"] }
                            }
                        }
                    }
                }
            }
        }
    })
}

/// Lenient parse, same two-step as the director's.
fn parse_comment_output(raw: &str) -> Option<CommentRoundOutput> {
    if let Ok(v) = serde_json::from_str::<CommentRoundOutput>(raw) {
        return Some(v);
    }
    let block = super::find_json_block(raw)?;
    serde_json::from_str::<CommentRoundOutput>(block).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path as wm_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn town_test_state(
        pool: sqlx::PgPool,
        mock_uri: &str,
        config_toml: &str,
    ) -> crate::state::AppState {
        let mut state = crate::routes::companion::test_state(pool);
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(config_toml).unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{mock_uri}/api/v1/chat/completions"),
            ),
        );
        state
    }

    async fn seed_town_world(pool: &sqlx::PgPool) -> (Uuid, Uuid, Uuid) {
        let owner = Uuid::new_v4();
        let g1: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Aria','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let author: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(g1)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap();
        let g2: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_genomes (name, system_prompt, art_metadata) \
             VALUES ('Rin','p','{}'::jsonb) RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let commenter: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.persona_instances (genome_id, owner_uid) \
             VALUES ($1,$2) RETURNING id",
        )
        .bind(g2)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_enrollments (owner_uid, town_enabled) VALUES ($1, true)",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_states (owner_uid, seed, digests, worldview_set_at) \
             VALUES ($1, '{\"arc\":\"a\"}'::jsonb, '{}'::jsonb, now() - interval '1 day')",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_worldviews (owner_uid, content) VALUES ($1, '现代都市')",
        )
        .bind(owner)
        .execute(pool)
        .await
        .unwrap();
        (owner, author, commenter)
    }

    const COMMENT_TOML: &str = "[tasks.world_comment]\nmodel=\"w/c\"\nfilter_prompt=\"comment\"\n";
    const REPLY_TOML: &str = "[tasks.world_reply]\nmodel=\"w/r\"\nfilter_prompt=\"reply\"\n";

    #[test]
    fn a_round_of_comments_follows_the_users_language() {
        let read = |language| {
            comment_round_payload(
                &serde_json::json!({}),
                &[],
                &[],
                &HashMap::new(),
                None,
                &[],
                language,
            )
        };
        let p = read(Some("ja"));
        let data: serde_json::Value =
            serde_json::from_str(p.split("\n\n").nth(1).unwrap()).unwrap();
        assert_eq!(data["user_language"], "ja");
        assert!(p.ends_with("5) 评论一律用 user_language 指明的语言写，不管角色设定是什么语言。"));
        assert!(!read(None).contains("user_language"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn comment_round_inserts_valid_and_drops_invalid(pool: sqlx::PgPool) {
        let (owner, author, commenter) = seed_town_world(&pool).await;
        let post: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1,$2,'开店了',now(),now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Old-era post: published before the worldview reset below, so
        // round_posts (era-scoped) must exclude it from the payload.
        sqlx::query(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1,$2,'月下旧集市',now() - interval '2 days',now() - interval '2 days')",
        )
        .bind(owner)
        .bind(author)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE engine.world_states SET worldview_set_at = now() - interval '1 hour' \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();

        let reply = serde_json::json!({
            "comments": [
                { "post_id": post, "author_instance_id": commenter, "content": "恭喜！" },
                // self-reply: dropped by the INSERT validation
                { "post_id": post, "author_instance_id": author, "content": "谢谢自己" },
                // unknown post: dropped
                { "post_id": Uuid::new_v4(), "author_instance_id": commenter, "content": "x" }
            ]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-town", "model": "w/c",
                "choices": [{"message": {"content": reply.to_string()}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;
        let state = town_test_state(pool.clone(), &mock.uri(), COMMENT_TOML);
        let resolved = state.model_config.resolve_world_comment().unwrap();

        run_comment_round(&state, &resolved, owner)
            .await
            .expect("round ok");

        let rows: Vec<(Option<Uuid>, String)> = sqlx::query_as(
            "SELECT author_instance_id, content FROM engine.world_post_comments \
             WHERE post_id = $1 AND source = 'round'",
        )
        .bind(post)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1, "only the valid comment landed");
        assert_eq!(rows[0].0, Some(commenter));
        assert_eq!(rows[0].1, "恭喜！");

        let reqs = mock.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 1);
        let body = String::from_utf8_lossy(&reqs[0].body);
        assert!(body.contains("开店了"), "new-era post reaches the payload");
        assert!(
            !body.contains("月下旧集市"),
            "old-era post must not leak into the round payload"
        );

        // Round is stamped: immediately re-running claims nothing and makes
        // no second LLM call (mock .expect(1) enforces it on drop).
        run_comment_round(&state, &resolved, owner)
            .await
            .expect("noop ok");

        let model: Option<String> = sqlx::query_scalar(
            "SELECT model FROM engine.llm_generations WHERE task = 'world_comment'",
        )
        .fetch_one(&pool)
        .await
        .expect("the sweeper must record its generation");
        assert!(model.is_some());
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_world_reply_past_its_deadline_fails_like_a_transport_error(pool: sqlx::PgPool) {
        let (owner, author, _commenter) = seed_town_world(&pool).await;
        let repo = WorldTownRepo { pool: &pool };
        let post: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1,$2,'新拉花',now(),now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        let inserted = repo
            .insert_user_comment(owner, post, "好看！", None)
            .await
            .unwrap();
        assert!(matches!(
            inserted,
            eros_engine_store::world_town::CommentInsert::Created(_)
        ));
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)))
            .expect(1)
            .mount(&mock)
            .await;
        let toml = format!("{REPLY_TOML}timeout_secs = 1\n");
        let state = town_test_state(pool.clone(), &mock.uri(), &toml);
        let resolved = state.model_config.resolve_world_reply().unwrap();

        let cand = ReplyCandidate {
            post_id: post,
            owner_uid: owner,
            author_instance_id: author,
        };
        let err = run_reply(&state, &resolved, &cand).await.unwrap_err();
        assert_eq!(err, "world_reply LLM call timed out after 1s");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments \
             WHERE post_id = $1 AND source = 'reply'",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn reply_responder_answers_and_respects_daily_cap(pool: sqlx::PgPool) {
        let (owner, author, _commenter) = seed_town_world(&pool).await;
        let repo = WorldTownRepo { pool: &pool };
        let post: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1,$2,'新拉花',now(),now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        let inserted = repo
            .insert_user_comment(owner, post, "好看！", None)
            .await
            .unwrap();
        assert!(matches!(
            inserted,
            eros_engine_store::world_town::CommentInsert::Created(_)
        ));
        sqlx::query(
            "UPDATE engine.world_post_comments SET created_at = now() - interval '3 minutes' \
             WHERE post_id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();

        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-reply", "model": "w/r",
                "choices": [{"message": {"content": "谢谢，下次做给你看～"}}],
            })))
            .expect(1)
            .mount(&mock)
            .await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        let resolved = state.model_config.resolve_world_reply().unwrap();

        let cand = ReplyCandidate {
            post_id: post,
            owner_uid: owner,
            author_instance_id: author,
        };
        run_reply(&state, &resolved, &cand).await.expect("reply ok");
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments \
             WHERE post_id = $1 AND source = 'reply'",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1);

        // At cap with a cooldown-fresh post: silent skip due to daily cap,
        // no LLM call (expect(1) still holds), and the fresh post's last_reply_at
        // remains NULL—proving the cap gate ran BEFORE the cooldown CAS.
        // If gate order were swapped (cooldown checked first), this post would
        // get a cooldown stamp despite being capped, making last_reply_at non-NULL.
        let post2: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1,$2,'月亮圆圆',now(),now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        let cand2 = ReplyCandidate {
            post_id: post2,
            owner_uid: owner,
            author_instance_id: author,
        };
        let mut capped = resolved.clone();
        capped.daily_cap = 1;
        run_reply(&state, &capped, &cand2)
            .await
            .expect("cap skip ok");

        // Verify the second post's cooldown was not burned (spec §3.3 gate 3).
        let last_reply_at: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_reply_at FROM engine.world_posts WHERE id = $1")
                .bind(post2)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            last_reply_at, None,
            "cap skip should not burn cooldown on fresh post"
        );

        let model: Option<String> = sqlx::query_scalar(
            "SELECT model FROM engine.llm_generations WHERE task = 'world_reply'",
        )
        .fetch_one(&pool)
        .await
        .expect("the sweeper must record its generation");
        assert!(model.is_some());
    }

    #[test]
    fn parse_comment_output_lenient() {
        let clean = r#"{"comments":[]}"#;
        assert!(parse_comment_output(clean).is_some());
        let fenced = format!("好的：\n```json\n{clean}\n```");
        assert!(parse_comment_output(&fenced).is_some());
        assert!(parse_comment_output("nope").is_none());
    }

    #[test]
    fn comment_payload_carries_worldview_and_rule() {
        let p = comment_round_payload(
            &serde_json::json!({}),
            &[],
            &[],
            &HashMap::new(),
            Some("武侠江湖"),
            &[],
            None,
        );
        assert!(p.contains("\"worldview\""));
        assert!(p.contains("武侠江湖"));
        assert!(p.contains("必须符合 worldview"), "worldview rule appended");
    }

    fn post_by(author: &str, content: &str) -> FeedPost {
        FeedPost {
            post_id: Uuid::new_v4(),
            instance_id: Uuid::new_v4(),
            author_name: author.into(),
            content: content.into(),
            published_at: chrono::Utc::now(),
            image: false,
        }
    }

    #[test]
    fn reply_payload_carries_worldview() {
        let post = post_by("Aria", "今日比武");
        let p = reply_payload(
            &serde_json::json!({}),
            &post,
            &Thread::default(),
            Some("武侠江湖"),
            None,
            &[],
            &Speaker::default(),
        );
        assert!(p.contains("\"worldview\""));
        assert!(p.contains("武侠江湖"));
        assert!(
            p.contains("须符合 worldview"),
            "reply header carries the rule"
        );
    }

    /// The comment round's rules under a custom worldview, as one line.
    const RULES_UNDER_WORLDVIEW: &str = "规则：1) 只使用给出的 post_id 和 instance_id；回复某条留言时，reply_to 填那条留言的 no（同一贴子下、别人写的），不是回复谁就省略；发帖者在自己的贴子下只回复别的角色，必须带 reply_to，不回复用户。2) 评论要符合 relationships 里的角色关系，没有列出的两人互不相识；留言的 to 是它说话的对象；贴子下有用户（user）或别的角色的留言时，角色可以自然回应它。3) 输出 0 到 N 条评论；没有值得评论的就输出空数组。每条评论一两句话，口语化。4) 评论的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。";

    fn entry(name: &str, art: serde_json::Value) -> eros_engine_store::world::RosterEntry {
        eros_engine_store::world::RosterEntry {
            instance_id: Uuid::new_v4(),
            name: name.into(),
            tip_personality: Some("温柔".into()),
            art_metadata: art,
        }
    }

    fn data_of(payload: &str) -> serde_json::Value {
        serde_json::from_str(payload.split("\n\n").nth(1).unwrap()).unwrap()
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.2: with a custom worldview and no
    /// character carrying a `world`, both town payloads are what they were,
    /// to the byte.
    #[test]
    fn town_payloads_under_a_worldview_and_no_world_are_unchanged() {
        let roster = [
            entry("Aria", serde_json::json!({})),
            entry(
                "Rin",
                serde_json::json!({"setting": "nowhere", "cute": true}),
            ),
        ];
        let post = post_by("Aria", "开店了");
        let comment = eros_engine_store::world_town::FeedComment {
            comment_id: Uuid::new_v4(),
            post_id: post.post_id,
            author_instance_id: None,
            author_name: None,
            content: "恭喜".into(),
            created_at: chrono::Utc::now(),
            mention_instance_id: None,
            mention_name: None,
            source: None,
            reply_to_comment_id: None,
            reply_to_instance_id: None,
            reply_to_name: None,
        };
        let thread = Thread {
            comments: vec![comment],
            total: 1,
        };
        let threads = HashMap::from([(post.post_id, thread.clone())]);
        let seed = serde_json::json!({"arc": "a"});
        let personas: Vec<serde_json::Value> = roster
            .iter()
            .map(|r| {
                serde_json::json!({
                    "instance_id": r.instance_id,
                    "name": r.name,
                    "personality": r.tip_personality,
                })
            })
            .collect();
        let data = serde_json::json!({
            "seed": seed,
            "personas": personas,
            "posts": [{
                "post_id": post.post_id,
                "author_instance_id": post.instance_id,
                "author": "Aria",
                "content": "开店了",
                "comments": [{"author": "user", "content": "恭喜", "no": 1}],
            }],
            "worldview": "现代都市",
        });
        assert_eq!(
            comment_round_payload(
                &seed,
                &roster,
                std::slice::from_ref(&post),
                &threads,
                Some("现代都市"),
                &[],
                None
            ),
            format!(
                "为这个世界的贴文串生成新一轮评论。\n\n{}\n\n{RULES_UNDER_WORLDVIEW}",
                serde_json::to_string_pretty(&data).unwrap()
            )
        );

        let data = serde_json::json!({
            "seed": seed,
            "post": {"author": "Aria", "content": "开店了"},
            "thread": [{"author": "user", "content": "恭喜"}],
            "worldview": "现代都市",
        });
        assert_eq!(
            reply_payload(
                &seed,
                &post,
                &thread,
                Some("现代都市"),
                None,
                &[], &Speaker::default()),
            format!(
                "你是贴文作者「Aria」。用户（author 为 user 的留言）在你的贴文下留了言，请以作者身份自然回应最近的用户留言。只输出评论正文，一两句话，口语化，语气与内容须符合 worldview 描述的世界观。用用户最近那条留言所用的语言回复。除了留言本身，不要声称知道用户的事。\n\n{}",
                serde_json::to_string_pretty(&data).unwrap()
            )
        );
    }

    /// Both town tasks read a post's newest `thread_comments`, in order, and
    /// how many are older.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_long_thread_reaches_the_models_cut(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let post: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1, $2, '新拉花', now(), now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.world_post_comments (post_id, content, created_at) \
             SELECT $1, 'c' || i, now() - make_interval(mins => 10 - i) \
             FROM generate_series(1, 5) i",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "g", "model": "w/r",
                "choices": [{"message": {"content": "{\"comments\": []}"}}],
            })))
            .expect(2)
            .mount(&mock)
            .await;
        let toml = "[tasks.world_comment]\nmodel=\"w/r\"\nfilter_prompt=\"c\"\n\
                    thread_comments=2\n\
                    [tasks.world_reply]\nmodel=\"w/r\"\nfilter_prompt=\"r\"\n\
                    thread_comments=3\n";
        let state = town_test_state(pool.clone(), &mock.uri(), toml);
        let round = state.model_config.resolve_world_comment().unwrap();
        run_comment_round(&state, &round, owner).await.unwrap();
        let reply = state.model_config.resolve_world_reply().unwrap();
        let cand = ReplyCandidate {
            post_id: post,
            owner_uid: owner,
            author_instance_id: author,
        };
        run_reply(&state, &reply, &cand).await.unwrap();

        let reqs = mock.received_requests().await.unwrap();
        let payload = |n: usize| {
            let body: serde_json::Value = serde_json::from_slice(&reqs[n].body).unwrap();
            data_of(body["messages"][1]["content"].as_str().unwrap())
        };
        let said = |cs: &[&str]| -> serde_json::Value {
            cs.iter()
                .map(|c| serde_json::json!({"author": "user", "content": c}))
                .collect()
        };
        let d = payload(0);
        let mut numbered = said(&["c4", "c5"]);
        numbered[0]["no"] = 1.into();
        numbered[1]["no"] = 2.into();
        assert_eq!(d["posts"][0]["comments"], numbered);
        assert_eq!(d["posts"][0]["earlier_comments"], 3);
        let d = payload(1);
        assert_eq!(d["thread"], said(&["c3", "c4", "c5"]));
        assert_eq!(d["earlier_comments"], 2);
    }

    #[test]
    fn the_reply_payload_says_who_she_is_and_what_she_may_use() {
        let post = post_by("Aria", "开店了");
        let seed = serde_json::json!({});
        let payload = |speaker: &Speaker| {
            reply_payload(&seed, &post, &Thread::default(), None, None, &[], speaker)
        };
        let p = payload(&Speaker::default());
        for key in [
            "you",
            "you_and_user",
            "you_now",
            "shared_memories",
            "limits",
        ] {
            assert!(data_of(&p).get(key).is_none(), "{key}");
        }
        assert!(p.contains(WORLD_REPLY_NO_MEMORIES_RULE));
        assert!(!p.contains("limits"));

        let you = serde_json::json!({"name": "Aria", "speech_style": "话少"});
        let standing = serde_json::json!({"status": "伴侣", "cold_war": true});
        let p = payload(&Speaker {
            mentioned: false,
            you: you.as_object().unwrap().clone(),
            you_and_user: Some(standing.clone()),
            you_now: Some("在外地出差"),
            shared_memories: vec!["用户：我怕猫".into()],
            limits: vec!["别叫我全名".into()],
        });
        let d = data_of(&p);
        assert_eq!(d["you"], you);
        assert_eq!(d["you_and_user"], standing);
        assert_eq!(d["you_now"], "在外地出差");
        assert_eq!(d["shared_memories"], serde_json::json!(["用户：我怕猫"]));
        assert_eq!(d["limits"], serde_json::json!(["别叫我全名"]));
        assert!(p.contains(WORLD_REPLY_MEMORIES_RULE));
        assert!(!p.contains(WORLD_REPLY_NO_MEMORIES_RULE));
        assert!(p.contains(WORLD_REPLY_LIMITS_RULE));
    }

    #[test]
    fn the_comment_round_carries_a_speaking_style_and_no_backstory() {
        let roster = [
            entry(
                "Aria",
                serde_json::json!({"speech_style": " 话少 ", "backstory": "咖啡店店主"}),
            ),
            entry("Rin", serde_json::json!({"speech_style": "  "})),
        ];
        let p = comment_round_payload(
            &serde_json::json!({}),
            &roster,
            &[],
            &HashMap::new(),
            None,
            &[],
            None,
        );
        let personas = &data_of(&p)["personas"];
        assert_eq!(personas[0]["speech_style"], "话少");
        assert!(personas[1].get("speech_style").is_none());
        assert!(!p.contains("咖啡店店主"));
    }

    fn vector(dim: usize) -> Vec<f32> {
        let mut v = vec![0.0; 512];
        v[dim] = 1.0;
        v
    }

    /// `state` with an embedding provider that answers `status`.
    async fn embedding(state: &mut AppState, status: u16) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_json(serde_json::json!({ "data": [ { "embedding": vector(1) } ] })),
            )
            .mount(&server)
            .await;
        let cfg = eros_engine_llm::model_config::ModelConfig::from_toml_str(&format!(
            "[providers.mockembed]\nembeddings = \"{}/v1/embeddings\"\n\
             [tasks.embedding]\nmodel = \"mock-embed@mockembed\"\n",
            server.uri()
        ))
        .unwrap();
        state.embed = std::sync::Arc::new(
            eros_engine_llm::embedding::EmbeddingRouter::from_config_with(&cfg, |k| {
                (k == "MOCKEMBED_API_KEY").then(|| "test-key".to_string())
            })
            .unwrap(),
        );
        server
    }

    /// What the town reads of her and the user: her own card, their affinity,
    /// her background, and of what the user said only what they said to her,
    /// while the last recorded scope lets memories into the chat.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_speaker_knows_what_the_user_told_her_alone(pool: sqlx::PgPool) {
        use eros_engine_store::memory::{MemoryLayer, MemoryRepo};

        let (owner, author, other) = seed_town_world(&pool).await;
        let session: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        // A quieter session with nothing recorded is not the one read.
        let older: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.chat_sessions (user_id, instance_id, last_active_at) \
             VALUES ($1, $2, now() - interval '2 days') RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        let card = StoryPersona {
            name: "Aria".into(),
            tip_personality: Some("温柔".into()),
            art_metadata: serde_json::json!({
                "backstory": "咖啡店店主", "speech_style": "话少", "mbti": "INFP",
            }),
        };
        let mut state = town_test_state(pool.clone(), "http://unused", REPLY_TOML);
        let _embed = embedding(&mut state, 200).await;
        let speaker = async |state: &AppState, comment: &str| {
            load_speaker(state, owner, author, &card, comment).await
        };

        // No affinity yet: who she is, and nothing of the user.
        let s = speaker(&state, "你怕猫吗").await;
        assert_eq!(
            serde_json::Value::Object(s.you),
            serde_json::json!({
                "name": "Aria", "personality": "温柔",
                "backstory": "咖啡店店主", "speech_style": "话少",
            })
        );
        assert_eq!((s.you_and_user, s.you_now), (None, None));
        assert!(s.shared_memories.is_empty() && s.limits.is_empty());

        for id in [older, session] {
            sqlx::query(
                "INSERT INTO engine.companion_affinity \
                     (session_id, user_id, instance_id, warmth, trust, intrigue, intimacy, \
                      patience, tension, relationship_status) \
                 VALUES ($1, $2, $3, 0.8, 0.8, 0.8, 0.8, 0.8, 0.8, $4)",
            )
            .bind(id)
            .bind(owner)
            .bind(author)
            .bind(if id == session { "dating" } else { "ex" })
            .execute(&pool)
            .await
            .unwrap();
        }
        let repo = MemoryRepo { pool: &pool };
        for (layer, instance, content, category, domain, dim) in [
            (
                MemoryLayer::Relationship,
                Some(author),
                "我小时候被猫抓过",
                None,
                None,
                1,
            ),
            (
                MemoryLayer::Relationship,
                Some(author),
                "你怕猫吗",
                None,
                None,
                1,
            ),
            (
                MemoryLayer::Relationship,
                Some(other),
                "只告诉Rin的话",
                None,
                None,
                1,
            ),
            (
                MemoryLayer::Profile,
                None,
                "用户养过狗",
                Some("fact"),
                None,
                1,
            ),
            (
                MemoryLayer::Profile,
                None,
                "别叫我全名",
                Some("preference"),
                Some("limit"),
                2,
            ),
        ] {
            let metadata = domain.map(|d: &str| serde_json::json!({ "domain": d }));
            repo.upsert(
                layer,
                session,
                owner,
                instance,
                content,
                &vector(dim),
                category,
                metadata.as_ref(),
            )
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO engine.persona_events \
                 (instance_id, session_id, event_key, kind, started_at, ends_at) \
             VALUES ($1, $2, 'trip', 'short_trip', now(), now() + interval '1 day')",
        )
        .bind(author)
        .bind(session)
        .execute(&pool)
        .await
        .unwrap();

        // Nothing recorded of the chat's scope: no memory.
        let s = speaker(&state, "你怕猫吗").await;
        let standing = s.you_and_user.unwrap();
        assert_eq!(standing["status"], "伴侣");
        assert_eq!(standing["cold_war"], false);
        assert!(standing["bond"].is_string() && standing["chemistry"].is_string());
        assert_eq!(
            s.you_now,
            Some(crate::prompt::event_label(
                eros_engine_core::events::EventKind::ShortTrip
            ))
        );
        assert!(s.shared_memories.is_empty());
        assert_eq!(s.limits, ["别叫我全名"], "a limit is kept in every scope");

        let record = async |scope: &str| {
            sqlx::query(
                "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
                 VALUES ($1, 'assistant', 'x', $2)",
            )
            .bind(session)
            .bind(serde_json::json!({
                "memory_scope": scope,
                "affinity_scope": eros_engine_core::scope::AffinityScope::default(),
            }))
            .execute(&pool)
            .await
            .unwrap();
        };
        record("full").await;
        assert_eq!(
            speaker(&state, "你怕猫吗").await.shared_memories,
            ["我小时候被猫抓过"],
            "not the line itself, another persona's, nor the shared layer's"
        );
        assert!(speaker(&state, "").await.shared_memories.is_empty());
        record("neutral_only").await;
        assert!(speaker(&state, "你怕猫吗").await.shared_memories.is_empty());

        record("relationship_only").await;
        let _down = embedding(&mut state, 500).await;
        let s = speaker(&state, "你怕猫吗").await;
        assert!(s.shared_memories.is_empty());
        assert!(
            s.you_and_user.is_some(),
            "a failed recall costs the rest nothing"
        );
    }

    #[test]
    fn town_payloads_carry_relations() {
        use eros_engine_store::relations::{FrithRow, RelationRow};
        let roster = [
            entry("Aria", serde_json::json!({})),
            entry("Rin", serde_json::json!({})),
        ];
        let row = RelationRow {
            a: roster[0].instance_id,
            b: roster[1].instance_id,
            a_name: "Aria".into(),
            b_name: "Rin".into(),
            frith: Some(FrithRow {
                content: "姐妹".into(),
                kin: true,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            }),
            philia: None,
        };
        let seed = serde_json::json!({});
        let p = comment_round_payload(&seed, &roster, &[], &HashMap::new(), None, &[row], None);
        assert_eq!(
            data_of(&p)["relationships"],
            serde_json::json!([{
                "a": roster[0].instance_id, "b": roster[1].instance_id,
                "frith": "姐妹", "kin": true,
            }])
        );
        let post = post_by("Aria", "开店了");
        let p = reply_payload(
            &seed,
            &post,
            &Thread::default(),
            None,
            None,
            &["Rin：姐妹。".into()],
            &Speaker::default(),
        );
        assert_eq!(
            data_of(&p)["relationships"],
            serde_json::json!(["Rin：姐妹。"])
        );
    }

    /// §3.1, §3.2: the comment round carries each character's `world`, and
    /// rule 4 takes the wording that fits.
    #[test]
    fn comment_payload_carries_each_world() {
        let roster = [
            entry("Aria", serde_json::json!({})),
            entry("Mio", serde_json::json!({"setting": "modern"})),
            entry(
                "Rin",
                serde_json::json!({"setting": ["shang", "unclothed"]}),
            ),
        ];
        let worlds = |p: &str| {
            let d = data_of(p);
            let personas = d["personas"].as_array().unwrap().clone();
            assert!(personas[0].get("world").is_none());
            assert_eq!(personas[1]["world"], "现代");
            assert_eq!(personas[2]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
            assert!(personas[2].get("profile").is_none());
            d
        };
        let seed = serde_json::json!({});

        let p = comment_round_payload(
            &seed,
            &roster,
            &[],
            &HashMap::new(),
            Some("武侠江湖"),
            &[],
            None,
        );
        assert_eq!(worlds(&p)["worldview"], "武侠江湖");
        let rules = format!(
            "{}；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。",
            RULES_UNDER_WORLDVIEW.strip_suffix('。').unwrap()
        );
        assert!(p.ends_with(&format!("\n\n{rules}")), "{p}");

        let head = RULES_UNDER_WORLDVIEW.split("4) ").next().unwrap();
        let by_card = format!(
            "{head}4) 每个角色评论的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。"
        );
        let p = comment_round_payload(&seed, &roster, &[], &HashMap::new(), None, &[], None);
        assert!(worlds(&p).get("worldview").is_none());
        assert!(!p.contains("worldview"), "{p}");
        assert!(p.ends_with(&format!("\n\n{by_card}")), "{p}");
        // Without a custom worldview the wording does not wait for a `world`.
        let p = comment_round_payload(&seed, &roster[..1], &[], &HashMap::new(), None, &[], None);
        assert!(p.ends_with(&format!("\n\n{by_card}")), "{p}");
    }

    /// §3.1, §3.2: the reply carries its author's world as `post.world`, and
    /// the header's last clause takes the wording that fits.
    #[test]
    fn reply_payload_carries_the_authors_world() {
        let post = post_by("Aria", "今日比武");
        let seed = serde_json::json!({});
        const HEAD: &str = "你是贴文作者「Aria」。用户（author 为 user 的留言）在你的贴文下留了言，请以作者身份自然回应最近的用户留言。只输出评论正文，一两句话，口语化，";

        let p = reply_payload(
            &seed,
            &post,
            &Thread::default(),
            Some("武侠江湖"),
            Some("奇幻"),
            &[],
            &Speaker::default(),
        );
        let d = data_of(&p);
        assert_eq!(d["post"]["world"], "奇幻");
        assert_eq!(d["worldview"], "武侠江湖");
        assert!(
            p.starts_with(&format!(
                "{HEAD}语气与内容须符合 worldview 描述的世界观；post.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。用用户最近那条留言所用的语言回复。除了留言本身，不要声称知道用户的事。\n\n"
            )),
            "{p}"
        );

        for world in [Some("酒池肉林的商朝 + 没有衣服存在的纪元"), None] {
            let p = reply_payload(
                &seed,
                &post,
                &Thread::default(),
                None,
                world,
                &[],
                &Speaker::default(),
            );
            let d = data_of(&p);
            assert!(d.get("worldview").is_none());
            assert_eq!(d["post"].get("world").and_then(|w| w.as_str()), world);
            assert!(
                p.starts_with(&format!(
                    "{HEAD}语气与内容须符合 post.world 描述的世界，没有 post.world 就按现代。用用户最近那条留言所用的语言回复。除了留言本身，不要声称知道用户的事。\n\n"
                )),
                "{p}"
            );
            assert!(!p.contains("worldview"), "{p}");
        }
    }

    /// The user message of the `n`th request the mock received.
    async fn user_payload(mock: &MockServer, n: usize) -> String {
        let reqs = mock.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&reqs[n].body).unwrap();
        body["messages"][1]["content"].as_str().unwrap().to_string()
    }

    /// Spec 2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-
    /// card-and-four-keys-design.md §3.3: an owner without a worldview row is
    /// scanned, and its comment round and its reply run on the worlds its
    /// characters' cards name.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn an_owner_without_a_worldview_is_scanned_commented_and_replied(pool: sqlx::PgPool) {
        let (owner, author, commenter) = seed_town_world(&pool).await;
        sqlx::query("DELETE FROM engine.world_worldviews WHERE owner_uid = $1")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine.persona_genomes SET art_metadata = $2 \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(author)
        .bind(serde_json::json!({"setting": ["shang", "unclothed"]}))
        .execute(&pool)
        .await
        .unwrap();
        let repo = WorldTownRepo { pool: &pool };
        let post: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1,$2,'开店了',now(),now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(&pool)
        .await
        .unwrap();
        let inserted = repo
            .insert_user_comment(owner, post, "好看！", None)
            .await
            .unwrap();
        assert!(matches!(
            inserted,
            eros_engine_store::world_town::CommentInsert::Created(_)
        ));
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '3 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();

        // Both scans find the owner.
        assert_eq!(
            repo.list_round_candidates(std::time::Duration::from_secs(3600))
                .await
                .unwrap(),
            vec![owner]
        );
        let hour = std::time::Duration::from_secs(3600);
        let minute = std::time::Duration::from_secs(60);
        let cands = repo
            .list_reply_candidates(hour, minute, hour, 20, 10)
            .await
            .unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].post_id, post);

        let round = serde_json::json!({
            "comments": [{ "post_id": post, "author_instance_id": commenter, "content": "恭喜！" }]
        });
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(wm_path("/api/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "gen-town", "model": "w/c",
                "choices": [{"message": {"content": round.to_string()}}],
            })))
            .expect(2)
            .mount(&mock)
            .await;
        let state = town_test_state(
            pool.clone(),
            &mock.uri(),
            &format!("{COMMENT_TOML}{REPLY_TOML}"),
        );

        let resolved = state.model_config.resolve_world_comment().unwrap();
        run_comment_round(&state, &resolved, owner)
            .await
            .expect("round ok");
        let p = user_payload(&mock, 0).await;
        let d = data_of(&p);
        assert!(d.get("worldview").is_none(), "{p}");
        let personas = d["personas"].as_array().unwrap();
        assert_eq!(personas[0]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
        assert!(personas[1].get("world").is_none());
        assert!(
            p.ends_with("4) 每个角色评论的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。"),
            "{p}"
        );
        let rounds: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments WHERE post_id = $1 AND source = 'round'",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(rounds, 1);
        // The user's comment is the later of the two, so the author owes an
        // answer.
        sqlx::query(
            "UPDATE engine.world_post_comments SET created_at = now() - interval '1 hour' \
             WHERE post_id = $1 AND source = 'round'",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();

        let resolved = state.model_config.resolve_world_reply().unwrap();
        run_reply(&state, &resolved, &cands[0])
            .await
            .expect("reply ok");
        let p = user_payload(&mock, 1).await;
        let d = data_of(&p);
        assert!(d.get("worldview").is_none(), "{p}");
        assert_eq!(d["post"]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
        assert!(d["thread"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c.get("world").is_none()));
        assert!(
            p.contains("语气与内容须符合 post.world 描述的世界，没有 post.world 就按现代。用用户最近那条留言所用的语言回复。除了留言本身，不要声称知道用户的事。\n\n"),
            "{p}"
        );
        let replies: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM engine.world_post_comments WHERE post_id = $1 AND source = 'reply'",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(replies, 1);
    }

    #[test]
    fn a_thread_names_whom_a_comment_is_for() {
        let comment = |author: Option<&str>, content: &str, to: Option<&str>| {
            eros_engine_store::world_town::FeedComment {
                comment_id: Uuid::new_v4(),
                post_id: Uuid::new_v4(),
                author_instance_id: author.map(|_| Uuid::new_v4()),
                author_name: author.map(Into::into),
                content: content.into(),
                created_at: chrono::Utc::now(),
                mention_instance_id: to.map(|_| Uuid::new_v4()),
                mention_name: to.map(Into::into),
                source: author.map(|_| "round".into()),
                reply_to_comment_id: None,
                reply_to_instance_id: None,
                reply_to_name: None,
            }
        };
        let to_user = FeedComment {
            reply_to_comment_id: Some(Uuid::new_v4()),
            ..comment(Some("Rin"), "谢谢", None)
        };
        let to_rin = FeedComment {
            reply_to_comment_id: Some(Uuid::new_v4()),
            reply_to_instance_id: Some(Uuid::new_v4()),
            reply_to_name: Some("Rin".into()),
            ..comment(Some("Mo"), "真的", None)
        };
        let thread = Thread {
            comments: vec![
                comment(None, "你看呢", Some("Rin")),
                comment(None, "好看", None),
                comment(Some("Rin"), "嗯", None),
                to_user,
                to_rin,
            ],
            total: 5,
        };
        assert_eq!(
            thread_json(&thread, None),
            serde_json::json!([
                {"author": "user", "content": "你看呢", "to": "Rin"},
                {"author": "user", "content": "好看"},
                {"author": "Rin", "content": "嗯"},
                {"author": "Rin", "content": "谢谢", "to": "user"},
                {"author": "Mo", "content": "真的", "to": "Rin"},
            ])
        );
        let numbers: Vec<_> = thread_json(&thread, Some(4))
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["no"].as_u64().unwrap())
            .collect();
        assert_eq!(numbers, [4, 5, 6, 7, 8]);
    }

    #[test]
    fn who_owes_an_answer() {
        let [author, b, c, d, e] = [0; 5].map(|_| Uuid::new_v4());
        let comment = |by: Option<(Uuid, &str)>, to: Option<Uuid>| FeedComment {
            comment_id: Uuid::new_v4(),
            post_id: Uuid::new_v4(),
            author_instance_id: by.map(|(id, _)| id),
            author_name: by.map(|_| "她".into()),
            content: "x".into(),
            created_at: chrono::Utc::now(),
            mention_instance_id: to,
            mention_name: to.map(|_| "她".into()),
            source: by.map(|(_, source)| source.into()),
            reply_to_comment_id: None,
            reply_to_instance_id: None,
            reply_to_name: None,
        };
        let user = |to| comment(None, to);
        let round = |who| comment(Some((who, "round")), None);
        let reply = |who| comment(Some((who, "reply")), None);
        let answering = |whom: Option<Uuid>, comment: FeedComment| FeedComment {
            reply_to_comment_id: Some(Uuid::new_v4()),
            reply_to_instance_id: whom,
            ..comment
        };
        let everybody = HashSet::from([author, b, c, d, e]);
        let without = |who| {
            let mut active = everybody.clone();
            active.remove(&who);
            active
        };
        for (case, comments, active, owed) in [
            ("nothing", vec![], &everybody, vec![]),
            (
                "a plain comment",
                vec![round(c), user(None)],
                &everybody,
                vec![(author, 1)],
            ),
            (
                "a plain comment, then a round comment",
                vec![user(None), round(c)],
                &everybody,
                vec![],
            ),
            (
                "a plain comment, then another's reply to a mention",
                vec![user(None), reply(b)],
                &everybody,
                vec![(author, 0)],
            ),
            (
                "a plain comment, then the author's reply",
                vec![user(None), reply(author)],
                &everybody,
                vec![],
            ),
            (
                "a plain comment, then characters answering each other",
                vec![
                    user(None),
                    answering(Some(b), round(c)),
                    answering(Some(c), round(author)),
                ],
                &everybody,
                vec![(author, 0)],
            ),
            (
                "a plain comment, then a round comment to the user",
                vec![user(None), answering(None, round(c))],
                &everybody,
                vec![],
            ),
            (
                "a mention, then her answer to a character",
                vec![user(Some(b)), answering(Some(c), round(b))],
                &everybody,
                vec![(b, 0)],
            ),
            (
                "a mention, then her answer to the user",
                vec![user(Some(b)), answering(None, reply(b))],
                &everybody,
                vec![],
            ),
            (
                "a mention, then another's round comment",
                vec![user(Some(b)), round(c)],
                &everybody,
                vec![(b, 0)],
            ),
            (
                "a mention, then the author's reply",
                vec![user(Some(b)), reply(author)],
                &everybody,
                vec![(b, 0)],
            ),
            (
                "a mention, then a round comment of hers",
                vec![user(Some(b)), round(b)],
                &everybody,
                vec![],
            ),
            (
                "a mention, then a reply of hers",
                vec![user(Some(b)), reply(b)],
                &everybody,
                vec![],
            ),
            (
                "a mention of somebody inactive",
                vec![user(Some(b))],
                &without(b),
                vec![],
            ),
            (
                "a mention of the author after a plain comment",
                vec![user(None), user(Some(author))],
                &everybody,
                vec![(author, 1)],
            ),
            (
                "two mentions of one",
                vec![user(Some(b)), user(Some(b))],
                &everybody,
                vec![(b, 1)],
            ),
            (
                "the order is that of each one's earliest",
                vec![user(Some(b)), user(None), user(Some(b))],
                &everybody,
                vec![(b, 2), (author, 1)],
            ),
            (
                "four mentions",
                vec![user(Some(b)), user(Some(c)), user(Some(d)), user(Some(e))],
                &everybody,
                vec![(b, 0), (c, 1), (d, 2), (e, 3)],
            ),
            (
                "a plain comment to an inactive author",
                vec![user(None), user(Some(b))],
                &without(author),
                vec![(b, 1)],
            ),
        ] {
            assert_eq!(responders(&comments, author, active), owed, "{case}");
        }
    }

    /// A published post of `author`'s, and the characters `names` of the same
    /// town, each with a round comment under it.
    async fn seed_thread(
        pool: &sqlx::PgPool,
        owner: Uuid,
        author: Uuid,
        names: &[&str],
    ) -> (Uuid, Vec<Uuid>) {
        let post: Uuid = sqlx::query_scalar(
            "INSERT INTO engine.world_posts \
                 (owner_uid, instance_id, content, scheduled_at, published_at) \
             VALUES ($1, $2, '新拉花', now(), now()) RETURNING id",
        )
        .bind(owner)
        .bind(author)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut ids = Vec::new();
        for name in names {
            let id: Uuid = sqlx::query_scalar(
                "WITH g AS ( \
                     INSERT INTO engine.persona_genomes \
                         (name, system_prompt, tip_personality, art_metadata) \
                     VALUES ($1, 'p', '话少', '{}'::jsonb) RETURNING id), \
                 i AS ( \
                     INSERT INTO engine.persona_instances (genome_id, owner_uid) \
                     SELECT id, $2 FROM g RETURNING id) \
                 INSERT INTO engine.world_post_comments \
                     (post_id, author_instance_id, source, content, created_at) \
                 SELECT $3, id, 'round', '来了', now() - interval '1 hour' FROM i \
                 RETURNING author_instance_id",
            )
            .bind(name)
            .bind(owner)
            .bind(post)
            .fetch_one(pool)
            .await
            .unwrap();
            ids.push(id);
        }
        (post, ids)
    }

    /// The user's comments under `post`, in order, each mentioning whom it
    /// names, all past the debounce.
    async fn user_says(pool: &sqlx::PgPool, post: Uuid, comments: &[(&str, Option<Uuid>)]) {
        for (n, (content, to)) in comments.iter().enumerate() {
            sqlx::query(
                "INSERT INTO engine.world_post_comments \
                     (post_id, content, mention_instance_id, created_at) \
                 VALUES ($1, $2, $3, now() - interval '30 minutes' + make_interval(secs => $4))",
            )
            .bind(post)
            .bind(content)
            .bind(to)
            .bind(n as f64)
            .execute(pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "UPDATE engine.world_posts SET last_user_comment_at = now() - interval '29 minutes' \
             WHERE id = $1",
        )
        .bind(post)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Has the model answer every call with `嗯`.
    async fn answers(mock: &MockServer) {
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "g", "model": "w/r", "choices": [{"message": {"content": "嗯"}}],
            })))
            .mount(mock)
            .await;
    }

    /// One tick of the reply responder, with the post's cooldown over.
    async fn reply_tick(state: &AppState) {
        sqlx::query("UPDATE engine.world_posts SET last_reply_at = NULL")
            .execute(&state.pool)
            .await
            .unwrap();
        let reply = state.model_config.resolve_world_reply().unwrap();
        run_tick(state, None, Some(&reply)).await;
    }

    /// Who wrote the `reply` comments under `post`, in order.
    async fn repliers(pool: &sqlx::PgPool, post: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT author_instance_id FROM engine.world_post_comments \
             WHERE post_id = $1 AND source = 'reply' ORDER BY created_at, id",
        )
        .bind(post)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    async fn set_card(pool: &sqlx::PgPool, instance: Uuid, art: serde_json::Value) {
        sqlx::query(
            "UPDATE engine.persona_genomes SET art_metadata = $2 \
             WHERE id = (SELECT genome_id FROM engine.persona_instances WHERE id = $1)",
        )
        .bind(instance)
        .bind(art)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_mentioned_character_answers_and_the_author_does_not(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, who) = seed_thread(&pool, owner, author, &["Bea"]).await;
        user_says(&pool, post, &[("你觉得呢", Some(who[0]))]).await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, who);

        let p = user_payload(&mock, 0).await;
        assert!(
            p.starts_with("你是「Bea」。用户在「Aria」的贴文下 @ 了你（author 为 user、to 为你的留言），请自然回应用户最近一条 @ 你的留言。只输出评论正文，一两句话，口语化，语气与内容须符合 worldview 描述的世界观。用用户最近那条留言所用的语言回复。除了留言本身，不要声称知道用户的事。\n\n"),
            "{p}"
        );
        let d = data_of(&p);
        assert_eq!(
            d["post"],
            serde_json::json!({"author": "Aria", "content": "新拉花"})
        );
        assert_eq!(
            d["thread"][1],
            serde_json::json!({"author": "user", "content": "你觉得呢", "to": "Bea"})
        );
        assert_eq!(
            d["you"],
            serde_json::json!({"name": "Bea", "personality": "话少"})
        );

        // She has answered: the next pass has nothing to do.
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, who);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_mention_of_the_author_reads_as_today(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        set_card(&pool, author, serde_json::json!({"setting": "modern"})).await;
        let (post, _) = seed_thread(&pool, owner, author, &["Bea"]).await;
        user_says(&pool, post, &[("好看", Some(author))]).await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, [author]);
        let p = user_payload(&mock, 0).await;
        assert!(
            p.starts_with("你是贴文作者「Aria」。用户（author 为 user 的留言）在你的贴文下留了言，请以作者身份自然回应最近的用户留言。只输出评论正文，一两句话，口语化，语气与内容须符合 worldview 描述的世界观；post.world 是你出身的世界，"),
            "{p}"
        );
        let d = data_of(&p);
        assert_eq!(d["post"]["world"], "现代");
        assert_eq!(d["you"], serde_json::json!({"name": "Aria"}));
        // It is still a mention: the thread says who it was for.
        let said = d["thread"].as_array().unwrap().last().unwrap();
        assert_eq!(said["to"], "Aria", "{d}");
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn three_of_four_mentioned_answer_in_one_pass(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let names = ["Bea", "Cai", "Dor", "Eve"];
        let (post, who) = seed_thread(&pool, owner, author, &names).await;
        let said: Vec<_> = who.iter().map(|id| ("你呢", Some(*id))).collect();
        user_says(&pool, post, &said).await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, who[..3]);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, who);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn two_comments_in_the_debounce_get_one_answer_each_from_their_own_character(
        pool: sqlx::PgPool,
    ) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, who) = seed_thread(&pool, owner, author, &["Bea"]).await;
        user_says(&pool, post, &[("好看", None), ("你呢", Some(who[0]))]).await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, [author, who[0]]);
        let p = user_payload(&mock, 0).await;
        assert!(
            p.starts_with("你是贴文作者「Aria」。用户（author 为 user 的留言）在你的贴文下留了言，请以作者身份自然回应最近一条不是对别人说的用户留言（带 to 的留言是对 to 里那个人说的）。只输出评论正文，一两句话，口语化，语气与内容须符合 worldview 描述的世界观。用用户最近那条留言所用的语言回复。"),
            "{p}"
        );
        let p = user_payload(&mock, 1).await;
        assert!(p.starts_with("你是「Bea」"), "{p}");
        assert_eq!(
            data_of(&p)["thread"],
            serde_json::json!([
                {"author": "Bea", "content": "来了"},
                {"author": "user", "content": "好看"},
                {"author": "user", "content": "你呢", "to": "Bea"},
                {"author": "Aria", "content": "嗯", "to": "user"},
            ])
        );
        assert_eq!(
            targets(&pool, post, "reply").await,
            [
                ("嗯".to_string(), Some("好看".to_string())),
                ("嗯".to_string(), Some("你呢".to_string())),
            ]
        );
    }

    /// The comments of `source` under `post`, in order, each with the content
    /// of the one it answers.
    async fn targets(
        pool: &sqlx::PgPool,
        post: Uuid,
        source: &str,
    ) -> Vec<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT c.content, t.content FROM engine.world_post_comments c \
             LEFT JOIN engine.world_post_comments t ON t.id = c.reply_to_comment_id \
             WHERE c.post_id = $1 AND c.source = $2 ORDER BY c.created_at, c.id",
        )
        .bind(post)
        .bind(source)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// Spec 2027-01-02-town-reply-target-design.md §5: one reply to several
    /// comments of hers names the newest.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_reply_names_the_newest_comment_it_answers(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, _) = seed_thread(&pool, owner, author, &[]).await;
        user_says(&pool, post, &[("好看", None), ("在哪里", None)]).await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(
            targets(&pool, post, "reply").await,
            [("嗯".to_string(), Some("在哪里".to_string()))]
        );
    }

    /// Spec 2027-01-02-town-reply-target-design.md §6: a round comment carries
    /// the target its `no` names, and stays without one when that is no
    /// comment of the post; the author speaks under her own post only to
    /// another character.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_round_comment_carries_the_target_it_names(pool: sqlx::PgPool) {
        let (owner, author, rin) = seed_town_world(&pool).await;
        // The newest post is listed first: 1 and 2 are under `post`, 3 under
        // `older`.
        let (older, _) = seed_thread(&pool, owner, author, &["Cai"]).await;
        let (post, _) = seed_thread(&pool, owner, author, &["Bea"]).await;
        user_says(&pool, post, &[("好看", None)]).await;
        let say = |who: Uuid, content: &str, to: serde_json::Value| {
            serde_json::json!({
                "post_id": post, "author_instance_id": who, "content": content, "reply_to": to,
            })
        };
        let output = serde_json::json!({"comments": [
            say(rin, "回Bea", 1.into()),
            say(rin, "回用户", 2.into()),
            say(rin, "别的贴子", 3.into()),
            say(rin, "没有这条", 4.into()),
            say(rin, "零", 0.into()),
            say(rin, "负数", (-1).into()),
            say(rin, "字符串", "1".into()),
            say(rin, "空", serde_json::Value::Null),
            say(author, "作者回Bea", 1.into()),
            say(author, "作者回用户", 2.into()),
            say(author, "作者自言自语", serde_json::Value::Null),
        ]});
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "g", "model": "w/c",
                "choices": [{"message": {"content": output.to_string()}}],
            })))
            .mount(&mock)
            .await;
        let state = town_test_state(pool.clone(), &mock.uri(), COMMENT_TOML);
        let resolved = state.model_config.resolve_world_comment().unwrap();
        run_comment_round(&state, &resolved, owner).await.unwrap();

        let d = data_of(&user_payload(&mock, 0).await);
        assert_eq!(d["posts"][0]["post_id"], post.to_string());
        assert_eq!(
            d["posts"][0]["comments"],
            serde_json::json!([
                {"author": "Bea", "content": "来了", "no": 1},
                {"author": "user", "content": "好看", "no": 2},
            ])
        );
        assert_eq!(d["posts"][1]["post_id"], older.to_string());
        assert_eq!(d["posts"][1]["comments"][0]["no"], 3);

        let written = targets(&pool, post, "round").await;
        let written: Vec<(&str, Option<&str>)> = written
            .iter()
            .map(|(content, to)| (content.as_str(), to.as_deref()))
            .collect();
        assert_eq!(
            written,
            [
                ("来了", None),
                ("回Bea", Some("来了")),
                ("回用户", Some("好看")),
                ("别的贴子", None),
                ("没有这条", None),
                ("零", None),
                ("负数", None),
                ("字符串", None),
                ("空", None),
                ("作者回Bea", Some("来了")),
            ]
        );
    }

    /// Spec 2027-01-02-town-reply-target-design.md §7: the author's answer to a
    /// character leaves the user's comment to be answered.
    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_author_still_answers_the_user_after_a_character(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, _) = seed_thread(&pool, owner, author, &["Bea"]).await;
        user_says(&pool, post, &[("好看", None)]).await;
        let hers: Uuid = sqlx::query_scalar(
            "SELECT id FROM engine.world_post_comments \
             WHERE post_id = $1 AND author_instance_id IS NOT NULL",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(WorldTownRepo { pool: &pool }
            .insert_round_comment(owner, post, author, "来坐", Some(hers))
            .await
            .unwrap());
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, [author]);
    }

    /// Only the user's newest comment decides which header the author reads.
    #[test]
    fn the_author_is_told_which_comment_is_hers_when_the_newest_is_for_another() {
        let post = post_by("Aria", "开店了");
        let rin = Uuid::new_v4();
        let comment = |by: Option<Uuid>, to: Option<Uuid>| FeedComment {
            comment_id: Uuid::new_v4(),
            post_id: post.post_id,
            author_instance_id: by,
            author_name: by.map(|_| "Rin".into()),
            content: "x".into(),
            created_at: chrono::Utc::now(),
            mention_instance_id: to,
            mention_name: to.map(|_| "她".into()),
            source: by.map(|_| "reply".into()),
            reply_to_comment_id: None,
            reply_to_instance_id: None,
            reply_to_name: None,
        };
        let user = |to| comment(None, to);
        for (case, comments, for_another) in [
            ("plain", vec![user(None)], false),
            (
                "an older mention of another",
                vec![user(Some(rin)), user(None)],
                false,
            ),
            (
                "a mention of the author",
                vec![user(Some(rin)), user(Some(post.instance_id))],
                false,
            ),
            (
                "a newer mention of another",
                vec![user(None), user(Some(rin))],
                true,
            ),
            (
                "a newer mention of another, answered",
                vec![user(None), user(Some(rin)), comment(Some(rin), None)],
                true,
            ),
        ] {
            let thread = Thread {
                total: comments.len() as i64,
                comments,
            };
            let p = reply_payload(
                &serde_json::json!({}),
                &post,
                &thread,
                None,
                None,
                &[],
                &Speaker::default(),
            );
            let asked = if for_another {
                "请以作者身份自然回应最近一条不是对别人说的用户留言（带 to 的留言是对 to 里那个人说的）。只输出"
            } else {
                "请以作者身份自然回应最近的用户留言。只输出"
            };
            assert!(
                p.starts_with(&format!(
                    "你是贴文作者「Aria」。用户（author 为 user 的留言）在你的贴文下留了言，{asked}"
                )),
                "{case}: {p}"
            );
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_pass_whose_every_responder_fails_returns_each_failure(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, who) = seed_thread(&pool, owner, author, &["Bea"]).await;
        user_says(&pool, post, &[("好看", None), ("你呢", Some(who[0]))]).await;
        let mock = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .expect(2)
            .mount(&mock)
            .await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        let cand = ReplyCandidate {
            post_id: post,
            owner_uid: owner,
            author_instance_id: author,
        };
        let resolved = state.model_config.resolve_world_reply().unwrap();
        let err = run_reply(&state, &resolved, &cand).await.unwrap_err();
        assert_eq!(
            err.matches("world_reply LLM call failed").count(),
            2,
            "{err}"
        );
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_daily_cap_stops_a_pass_midway(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, who) = seed_thread(&pool, owner, author, &["Bea", "Cai"]).await;
        user_says(
            &pool,
            post,
            &[("你呢", Some(who[0])), ("你呢", Some(who[1]))],
        )
        .await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let toml = format!("{REPLY_TOML}daily_cap = 1\n");
        let state = town_test_state(pool.clone(), &mock.uri(), &toml);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, who[..1]);
        assert_eq!(mock.received_requests().await.unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn one_failing_responder_does_not_stop_the_next(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, who) = seed_thread(&pool, owner, author, &["Bea", "Cai"]).await;
        user_says(
            &pool,
            post,
            &[("你呢", Some(who[0])), ("你呢", Some(who[1]))],
        )
        .await;
        let mock = MockServer::start().await;
        Mock::given(wiremock::matchers::body_string_contains("你是「Bea」"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock)
            .await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, who[1..]);

        // Hers is still unanswered, and the next pass answers it.
        mock.reset().await;
        answers(&mock).await;
        reply_tick(&state).await;
        assert_eq!(repliers(&pool, post).await, [who[1], who[0]]);
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_mentioned_non_author_reads_her_own_world(pool: sqlx::PgPool) {
        let (owner, author, _) = seed_town_world(&pool).await;
        let (post, who) = seed_thread(&pool, owner, author, &["Bea"]).await;
        set_card(&pool, author, serde_json::json!({"setting": "modern"})).await;
        let hers = serde_json::json!({"setting": ["shang", "unclothed"]});
        set_card(&pool, who[0], hers).await;
        let mock = MockServer::start().await;
        answers(&mock).await;
        let state = town_test_state(pool.clone(), &mock.uri(), REPLY_TOML);
        const HEAD: &str = "你是「Bea」。用户在「Aria」的贴文下 @ 了你（author 为 user、to 为你的留言），请自然回应用户最近一条 @ 你的留言。只输出评论正文，一两句话，口语化，";
        for (n, clause) in [
            "语气与内容须符合 worldview 描述的世界观；you.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。",
            "语气与内容须符合 you.world 描述的世界，没有 you.world 就按现代。",
        ]
        .into_iter()
        .enumerate()
        {
            user_says(&pool, post, &[("你呢", Some(who[0]))]).await;
            reply_tick(&state).await;
            let p = user_payload(&mock, n).await;
            assert!(
                p.starts_with(&format!("{HEAD}{clause}用用户最近那条留言所用的语言回复。")),
                "{p}"
            );
            let d = data_of(&p);
            assert_eq!(d["you"]["world"], "酒池肉林的商朝 + 没有衣服存在的纪元");
            assert_eq!(d["post"]["world"], "现代");

            sqlx::query("DELETE FROM engine.world_worldviews")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM engine.world_post_comments WHERE source = 'reply'")
                .execute(&pool)
                .await
                .unwrap();
        }
    }
}
