// SPDX-License-Identifier: AGPL-3.0-only
//! The posts of a World Town (spec 2026-12-31-world-post-task-design.md): one
//! `[tasks.world_post]` call per owner, made once the director's round is
//! stored, and the schedule both writers' posts go through. A failed call costs
//! that round's posts and nothing else.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde::Deserialize;
use uuid::Uuid;

use eros_engine_llm::model_config::ResolvedWorldPost;
use eros_engine_llm::openrouter::{ChatMessage, ChatRequest};
use eros_engine_store::relations::{RelationRepo, RelationRow};
use eros_engine_store::world::{PostInsert, RosterEntry};
use eros_engine_store::world_town::WorldTownRepo;

use super::world::{call_director, worldview_sentence, Clock, WORLD_AUDIT_USER};
use crate::state::AppState;

const POST_TASK: &str = "world_post";
/// How many of a character's own posts she is shown.
const RECENT_POSTS: i64 = 5;

/// The floor under the operator's `filter_prompt`, which carries the voice.
const WORLD_POST_RULES: &str = "规则：\
1) posts 每条含 instance_id、content（贴文正文，第一人称）、publish_at。只使用给出的 instance_id。\
不是每个角色都要发；没有合适内容就输出空数组。\
2) material 是她这一期的近况，只当素材：从里面挑一件小事、一个念头来写，不复述经过，不概括剧情。\
3) 任意两条贴文不写同一件事，不同角色的也一样；不重复 recent_posts 里写过的内容。\
4) 绝不编造用户做过的事或说过的话；material 里没有写到的用户的事，一概不提。";

/// Rule 5 under a custom worldview; the three wordings are
/// [`worldview_sentence`]'s.
const WORLD_POST_WORLDVIEW_RULE: &str = "\
5) 贴文的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。";

/// What rule 5 ends with when a character of the payload carries a `world`.
const WORLD_POST_WORLDVIEW_CLAUSE: &str =
    "；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。";

/// Rule 5 for an owner with no custom worldview.
const WORLD_POST_CARD_WORLD_RULE: &str = "\
5) 每个角色贴文的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。";

/// What the stored round leaves the post writer.
pub(super) struct Round<'a> {
    pub owner: Uuid,
    pub roster: &'a [RosterEntry],
    /// What each character lived through this round, by instance.
    pub material: HashMap<Uuid, serde_json::Value>,
    pub worldview: Option<&'a str>,
    /// The hash the round stamped.
    pub worldview_hash: &'a str,
    pub clock: &'a Clock,
}

#[derive(Debug, Deserialize)]
struct PostsOutput {
    posts: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct Post {
    instance_id: Uuid,
    content: String,
    #[serde(default)]
    publish_at: serde_json::Value,
}

/// Write the round's posts. Comes back with how many were scheduled.
pub(super) async fn run(
    state: &AppState,
    resolved: &ResolvedWorldPost,
    round: Round<'_>,
) -> Result<usize, String> {
    let repo = WorldTownRepo { pool: &state.pool };
    let ids: Vec<Uuid> = round.roster.iter().map(|r| r.instance_id).collect();
    let recent = repo
        .recent_posts(&ids, RECENT_POSTS)
        .await
        .map_err(|e| format!("recent posts load failed: {e}"))?;
    let relations = RelationRepo { pool: &state.pool }
        .among(&ids, true)
        .await
        .map_err(|e| format!("relations load failed: {e}"))?;
    let req = ChatRequest {
        model: resolved.model.clone(),
        fallback_model: resolved.fallback_model.clone(),
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: resolved.post_prompt.clone(),
            },
            ChatMessage {
                role: "user".into(),
                content: payload(&round, &recent, &relations),
            },
        ],
        temperature: resolved.temperature as f32,
        max_tokens: resolved.max_tokens,
        sampling: resolved.sampling,
        user: Some(WORLD_AUDIT_USER.into()),
        response_format: resolved.structured_output.then(response_format),
        task: Some(POST_TASK.into()),
        ..Default::default()
    };
    let (output, _) = call_director(
        state,
        POST_TASK,
        req,
        state.model_config.deadline(POST_TASK),
        super::parse_llm_json::<PostsOutput>,
    )
    .await?;
    let posts = schedule(
        &output.posts,
        &ids.into_iter().collect(),
        round.clock,
        round.owner,
    );
    if posts.is_empty() {
        return Ok(0);
    }
    let kept = repo
        .insert_posts(round.owner, &posts, round.worldview_hash)
        .await
        .map_err(|e| format!("posts insert failed: {e}"))?;
    if !kept {
        return Err("the town was turned off or the world changed meanwhile".into());
    }
    Ok(posts.len())
}

/// The user message: each character with what she has to write from, the
/// relations among them, and the rules. Nothing of the user's own is in it.
fn payload(
    round: &Round<'_>,
    recent: &HashMap<Uuid, Vec<String>>,
    relations: &[RelationRow],
) -> String {
    let mut carries_world = false;
    let personas: Vec<serde_json::Value> = round
        .roster
        .iter()
        .map(|r| {
            let mut p = serde_json::json!({
                "instance_id": r.instance_id,
                "name": r.name,
                "personality": r.tip_personality,
            });
            if let Some(style) = super::world_town::speech_style(&r.art_metadata) {
                p["speech_style"] = style.into();
            }
            if let Some(world) = super::scene::world_line(&r.art_metadata) {
                p["world"] = world.into();
                carries_world = true;
            }
            if let Some(material) = round.material.get(&r.instance_id) {
                p["material"] = material.clone();
            }
            if let Some(posts) = recent.get(&r.instance_id) {
                p["recent_posts"] = posts.as_slice().into();
            }
            p
        })
        .collect();
    let mut data = serde_json::json!({ "personas": personas });
    round.clock.put(&mut data, true);
    if let Some(worldview) = round.worldview {
        data["worldview"] = worldview.into();
    }
    if !relations.is_empty() {
        let now = Utc::now();
        data["relationships"] = relations
            .iter()
            .map(|r| crate::relations::entry(r, now))
            .collect();
    }
    let world_rule = worldview_sentence(
        round.worldview,
        carries_world,
        WORLD_POST_WORLDVIEW_RULE,
        WORLD_POST_WORLDVIEW_CLAUSE,
        WORLD_POST_CARD_WORLD_RULE,
    );
    format!(
        "为这些角色写接下来一个周期的社交动态。\n\n{}\n\n{WORLD_POST_RULES}{world_rule}6) {}",
        serde_json::to_string_pretty(&data).unwrap_or_default(),
        round.clock.post_rule(),
    )
}

/// The schema of a `posts` array, the director's and this task's.
pub(super) fn posts_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "array",
        "items": {
            "type": "object",
            "required": ["instance_id", "content", "publish_at"],
            "properties": {
                "instance_id": { "type": "string" },
                "content": { "type": "string" },
                "publish_at": { "type": "string" }
            }
        }
    })
}

/// Non-strict, as the director's.
fn response_format() -> serde_json::Value {
    serde_json::json!({
        "type": "json_schema",
        "json_schema": {
            "name": "world_posts",
            "strict": false,
            "schema": {
                "type": "object",
                "required": ["posts"],
                "properties": { "posts": posts_schema() }
            }
        }
    })
}

/// The posts of `raw` that can go out, each with its moment in the interval
/// of `clock` (§4). An entry that is malformed, blank or of nobody
/// in the roster is dropped with a warn. A time without an offset is read on
/// the user's clock. One outside the interval keeps its time of day on the
/// first day that puts it inside; one that has no such day, cannot be read, or
/// is another post's already is spread over the interval with the others like
/// it.
pub(super) fn schedule(
    raw: &[serde_json::Value],
    roster: &HashSet<Uuid>,
    clock: &Clock,
    owner: Uuid,
) -> Vec<PostInsert> {
    let (now, interval) = (clock.start, clock.interval);
    let mut taken = HashSet::new();
    let mut placed: Vec<(PostInsert, bool)> = Vec::new();
    for entry in raw {
        let Ok(post) = Post::deserialize(entry) else {
            tracing::warn!(%owner, "world: malformed post entry dropped");
            continue;
        };
        let content = post.content.trim();
        if !roster.contains(&post.instance_id) || content.is_empty() {
            tracing::warn!(%owner, instance = %post.instance_id, "world: post of nobody here, or a blank one, dropped");
            continue;
        }
        let at = post
            .publish_at
            .as_str()
            .and_then(|text| moment(text, clock.zone))
            .and_then(|at| within(at, now, interval))
            .filter(|at| taken.insert(*at));
        placed.push((
            PostInsert {
                instance_id: post.instance_id,
                content: content.to_string(),
                scheduled_at: at.unwrap_or(now),
            },
            at.is_some(),
        ));
    }
    let stray = placed.iter().filter(|(_, timed)| !timed).count() as i32;
    let mut slot = 0;
    for (post, _) in placed.iter_mut().filter(|(_, timed)| !timed) {
        slot += 1;
        post.scheduled_at = now + interval * slot / (stray + 1);
    }
    placed.into_iter().map(|(post, _)| post).collect()
}

/// A written time: with its own offset, or on the user's clock.
fn moment(text: &str, zone: Option<Tz>) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Some(at.with_timezone(&Utc));
    }
    let naive = [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())?;
    let local = zone.unwrap_or(Tz::UTC).from_local_datetime(&naive);
    Some(local.earliest()?.with_timezone(&Utc))
}

/// `at`, or the first moment from `now` on at the same time of day, when that
/// is inside the interval.
fn within(at: DateTime<Utc>, now: DateTime<Utc>, interval: Duration) -> Option<DateTime<Utc>> {
    let until = now + interval;
    if (now..=until).contains(&at) {
        return Some(at);
    }
    let day = Duration::days(1).num_seconds();
    let ahead = (at - now).num_seconds().rem_euclid(day);
    let at = now + Duration::seconds(ahead);
    (at <= until).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::super::world::tests::{clock, enrolled_persona, generations};
    use super::*;
    use crate::user_voice::UserVoice;
    use serde_json::json;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    /// The moments `times` go out at, by one character, from 12:00 in Taipei.
    fn moments(times: &[&str], interval_hours: u32) -> Vec<String> {
        let her = Uuid::new_v4();
        let raw: Vec<serde_json::Value> = times
            .iter()
            .map(|t| json!({"instance_id": her, "content": "c", "publish_at": t}))
            .collect();
        let voice = UserVoice {
            timezone: Some(chrono_tz::Asia::Taipei),
            language: None,
        };
        let clock = Clock::new(voice, at("2026-12-31T04:00:00.700Z"), interval_hours);
        schedule(&raw, &HashSet::from([her]), &clock, Uuid::new_v4())
            .into_iter()
            .map(|p| p.scheduled_at.format("%m-%d %H:%M").to_string())
            .collect()
    }

    #[test]
    fn a_time_inside_the_interval_stays() {
        assert_eq!(
            moments(
                &[
                    "2026-12-31T20:30:00+08:00",
                    // No offset: the user's clock.
                    "2026-12-31T20:40:00",
                    "2026-12-31 20:50",
                    "2027-01-01T04:00:00Z",
                    // The time it was told is now.
                    "2026-12-31T12:00:00+08:00",
                ],
                24
            ),
            [
                "12-31 12:30",
                "12-31 12:40",
                "12-31 12:50",
                "01-01 04:00",
                "12-31 04:00"
            ]
        );
    }

    #[test]
    fn a_wrong_date_keeps_the_time_of_day() {
        assert_eq!(
            moments(
                &[
                    "2025-06-01T08:00:00+08:00",
                    "2025-06-01T13:15:00+08:00",
                    "2025-06-02T21:40:00+08:00",
                    "2027-03-05T21:50:00+08:00",
                ],
                24
            ),
            ["01-01 00:00", "12-31 05:15", "12-31 13:40", "12-31 13:50"]
        );
    }

    #[test]
    fn times_with_no_place_are_spread_apart() {
        // A round of 6 hours has no 08:00, and "tonight" is no time at all.
        assert_eq!(
            moments(
                &[
                    "2025-06-01T08:00:00+08:00",
                    "tonight",
                    "2026-12-31T13:00:00+08:00",
                    ""
                ],
                6
            ),
            ["12-31 05:30", "12-31 07:00", "12-31 05:00", "12-31 08:30"]
        );
    }

    #[test]
    fn one_time_for_every_post_is_spread_apart() {
        assert_eq!(
            moments(&["2025-06-01T12:00:00+08:00"; 4], 24),
            ["12-31 04:00", "12-31 10:00", "12-31 16:00", "12-31 22:00"]
        );
    }

    #[test]
    fn malformed_blank_and_strange_posts_are_dropped() {
        let her = Uuid::new_v4();
        let clock = clock();
        let now = clock.start;
        let raw = [
            json!({"instance_id": her, "content": " 去了海边 "}),
            json!({"instance_id": her, "content": "回来了", "publish_at": null}),
            json!({"instance_id": her, "content": "  ", "publish_at": now.to_rfc3339()}),
            json!({"instance_id": Uuid::new_v4(), "content": "x", "publish_at": now.to_rfc3339()}),
            json!({"content": "x"}),
            json!("x"),
        ];
        let posts = schedule(&raw, &HashSet::from([her]), &clock, Uuid::new_v4());
        let got: Vec<_> = posts
            .iter()
            .map(|p| (p.content.as_str(), (p.scheduled_at - now).num_hours()))
            .collect();
        assert_eq!(got, [("去了海边", 8), ("回来了", 16)]);
    }

    #[test]
    fn the_payload_has_each_characters_material() {
        let entry = |name: &str, art| RosterEntry {
            instance_id: Uuid::new_v4(),
            name: name.into(),
            tip_personality: Some("温柔".into()),
            art_metadata: art,
        };
        let roster = [
            entry(
                "Aria",
                json!({"speech_style": "短句", "setting": "fantasy", "backstory": "店主"}),
            ),
            entry("Mio", json!({})),
        ];
        let [aria, mio] = [roster[0].instance_id, roster[1].instance_id];
        let clock = clock();
        let round = |worldview| Round {
            owner: Uuid::new_v4(),
            roster: &roster,
            material: HashMap::from([(aria, json!({"digest": "近况"}))]),
            worldview,
            worldview_hash: "",
            clock: &clock,
        };
        let recent = HashMap::from([(mio, vec!["昨天的".to_string()])]);
        let p = payload(&round(None), &recent, &[]);
        let data: serde_json::Value =
            serde_json::from_str(p.split("\n\n").nth(1).unwrap()).unwrap();
        assert_eq!(
            data,
            json!({
                "current_time": "2026-12-31T12:00:00+08:00",
                "until": "2027-01-01T12:00:00+08:00",
                "personas": [
                    {"instance_id": aria, "name": "Aria", "personality": "温柔",
                     "speech_style": "短句", "world": "奇幻", "material": {"digest": "近况"}},
                    {"instance_id": mio, "name": "Mio", "personality": "温柔",
                     "recent_posts": ["昨天的"]},
                ],
            })
        );
        assert!(p.contains("5) 每个角色贴文的语气与内容必须符合她自己的 world"));
        assert!(p.contains("6) publish_at"));
        let under = payload(&round(Some("武侠江湖")), &recent, &[]);
        assert!(under.contains("\"worldview\": \"武侠江湖\""));
        assert!(under.contains("；角色自带的 world 是她出身的世界"));
    }

    /// A town of one whose director is `w/m` and whose post task, when
    /// `with_task`, is `p/m`; each answers with what it is given.
    async fn town(
        pool: &sqlx::PgPool,
        with_task: bool,
        director: impl Fn(Uuid) -> serde_json::Value,
        writer: impl Fn(Uuid) -> String,
    ) -> (AppState, wiremock::MockServer, Uuid) {
        use wiremock::matchers::body_partial_json;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let (owner, her) = enrolled_persona(pool).await;
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = true")
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO engine.chat_messages (session_id, role, content, metadata) \
             SELECT id, 'user', '私密的一句原话', $2 FROM engine.chat_sessions WHERE user_id = $1",
        )
        .bind(owner)
        .bind(json!({"user_language": "ja", "user_timezone": "Asia/Tokyo"}))
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO engine.companion_memories (session_id, user_id, content, category, embedding) \
             SELECT id, user_id, '用户怕高', 'fact', $2::vector FROM engine.chat_sessions \
             WHERE user_id = $1",
        )
        .bind(owner)
        .bind(format!("[{}]", vec!["0"; 512].join(",")))
        .execute(pool)
        .await
        .unwrap();
        let mock = MockServer::start().await;
        for (model, content) in [("w/m", director(her).to_string()), ("p/m", writer(her))] {
            Mock::given(body_partial_json(json!({ "model": model })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": format!("gen-{model}"), "model": model,
                    "choices": [{"message": {"content": content}}],
                })))
                .mount(&mock)
                .await;
        }
        let mut config =
            String::from("[tasks.world_director]\nmodel=\"w/m\"\nfilter_prompt=\"direct\"\n");
        if with_task {
            config.push_str("[tasks.world_post]\nmodel=\"p/m\"\nfilter_prompt=\"share\"\n");
        }
        let mut state = crate::routes::companion::test_state(pool.clone());
        state.model_config = std::sync::Arc::new(
            eros_engine_llm::model_config::ModelConfig::from_toml_str(&config).unwrap(),
        );
        state.openrouter = std::sync::Arc::new(
            eros_engine_llm::openrouter::OpenRouterClient::with_base_url(
                "k".into(),
                format!("{}/api/v1/chat/completions", mock.uri()),
            ),
        );
        (state, mock, owner)
    }

    fn director_says(her: Uuid) -> serde_json::Value {
        json!({
            "seed": {"arc": "一"},
            "personas": [{"instance_id": her, "digest": "在筹备开店", "script_fragments": []}],
            "posts": [{"instance_id": her, "content": "导演写的", "publish_at": "2020-01-01T09:00:00Z"}],
        })
    }

    fn writer_says(her: Uuid) -> String {
        json!({"posts": [
            {"instance_id": her, "content": "她自己写的", "publish_at": "2020-01-01T09:00:00Z"},
        ]})
        .to_string()
    }

    /// Runs one tick: rounds done, the seed's arc, the posts waiting.
    async fn tick(state: &AppState) -> (usize, serde_json::Value, Vec<String>) {
        let resolved = state.model_config.resolve_world_director().unwrap();
        let done = super::super::world::run_round(state, &resolved)
            .await
            .unwrap();
        let arc = sqlx::query_scalar("SELECT seed -> 'arc' FROM engine.world_states")
            .fetch_one(&state.pool)
            .await
            .unwrap();
        let posts =
            sqlx::query_scalar("SELECT content FROM engine.world_posts WHERE published_at IS NULL")
                .fetch_all(&state.pool)
                .await
                .unwrap();
        (done, arc, posts)
    }

    async fn bodies(mock: &wiremock::MockServer) -> Vec<serde_json::Value> {
        mock.received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| r.body_json().unwrap())
            .collect()
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn the_task_writes_the_posts_and_the_director_does_not(pool: sqlx::PgPool) {
        let (state, mock, _) = town(&pool, true, director_says, writer_says).await;
        assert_eq!(
            tick(&state).await,
            (1, json!("一"), vec!["她自己写的".into()])
        );
        assert_eq!(generations(&pool, POST_TASK).await, ["p/m"]);

        let sent = bodies(&mock).await;
        assert_eq!(sent.len(), 2);
        let director = sent[0].to_string();
        assert!(!director.contains("posts"), "{director}");
        assert!(director.contains("current_time") && director.contains("用户怕高"));
        let writer = sent[1].to_string();
        assert!(
            writer.contains("在筹备开店") && writer.contains("+09:00"),
            "{writer}"
        );
        assert!(
            writer.contains("\\\"user_language\\\": \\\"ja\\\""),
            "{writer}"
        );
        for private in ["用户怕高", "私密的一句原话"] {
            assert!(!writer.contains(private), "{private}");
        }
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn without_the_task_the_director_writes_them(pool: sqlx::PgPool) {
        let (state, mock, _) = town(&pool, false, director_says, writer_says).await;
        assert_eq!(
            tick(&state).await,
            (1, json!("一"), vec!["导演写的".into()])
        );
        let sent = bodies(&mock).await;
        assert_eq!(sent.len(), 1);
        assert!(sent[0].to_string().contains("user_language"));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_failed_post_call_leaves_the_round_stored(pool: sqlx::PgPool) {
        let (state, _mock, owner) = town(&pool, true, director_says, |_| "not json".into()).await;
        assert_eq!(tick(&state).await, (1, json!("一"), vec![]));
        let (failed, claimed): (i32, bool) = sqlx::query_as(
            "SELECT failed_rounds, claimed_at IS NOT NULL FROM engine.world_states \
             WHERE owner_uid = $1",
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((failed, claimed), (0, false));
    }

    #[sqlx::test(migrations = "../eros-engine-store/migrations")]
    async fn a_town_that_is_off_makes_no_call(pool: sqlx::PgPool) {
        let (state, mock, _) = town(&pool, true, director_says, writer_says).await;
        sqlx::query("UPDATE engine.world_enrollments SET town_enabled = false")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(tick(&state).await, (1, json!("一"), vec![]));
        assert_eq!(bodies(&mock).await.len(), 1);
    }
}
