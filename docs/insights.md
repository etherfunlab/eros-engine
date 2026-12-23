# Insights

[English](insights.md) · [中文](insights.zh.md)

The insights pipeline builds what the engine knows about the real user from conversation, in two layers. A **fact ledger** (`engine.human_facts`) records atomic facts the extraction call mines from each turn, one row per distinct fact with recurrence counters; **fact groups** gather the rows that say the same thing in other words. A **profile** (`engine.human_insights`, one row per user) is derived from the ledger on a schedule, not per turn; the chat prompt, the voice opener, the profile route and the profile export read it. Every LLM call leaves an audit row in `engine.human_insights_events`. The owner can delete one fact, one fact group or one extracted memory at a time, a user's data can be erased in one call, and exports carry both kinds of deletion to downstream mirrors.

The per-relationship chains `character_insights` and `user_insights` are separate pipelines with their own tables; see [llm-audit.md](llm-audit.md#character-and-user-insights-experimental). Upgrade steps for deployments coming from v2.3.1 or earlier are in [migrating/v2-4-0-insights-2-0.md](migrating/v2-4-0-insights-2-0.md) and [migrating/v2-4-1-insights-cleanup.md](migrating/v2-4-1-insights-cleanup.md).

```
user message + assistant message
   │
   ├─ insight_extraction   system = filter_prompt (deployment-owned)
   │   → {"facts": [{content, category, domain, …}]}      audit row  stage='facts'
   │
   ├─ ledger upsert        engine.human_facts   (exact-match dedup, recurrence counters)
   │   ├─ pending_facts += N      engine.human_profile_state
   │   └─ fact-group sweeper (a minute by default): embed the new rows, put each
   │        into the group of an earlier fact it restates           group_id
   │
   └─ pending_facts ≥ 20, or untouched for the idle period (sweeper; an hour by default)
        └─ profile_rebuild   two calls: the selected reality facts, and what bears on kinks
            → each replaces its half of the engine.human_insights row   audit rows  stage='profile'
```

## The fact ledger

`engine.human_facts` holds one row per distinct fact per user. The ledger records and never adjudicates: "user is single" and a later "user has a partner" are two rows, each with its own timestamps. Judging what is currently true belongs to the derived profile and to downstream consumers.

| Column | Meaning |
|--------|---------|
| `id` | Row id. |
| `user_id` | Whose fact. No foreign key. |
| `content` | The fact as a sentence, as the first occurrence wrote it. |
| `category`, `domain`, `evidence_type`, `temporality`, `persistence`, `confidence` | The six labels of the first occurrence; a recurrence does not relabel. Vocabularies [below](#vocabularies). |
| `occurrences` | Number of extraction runs that emitted the fact. |
| `session_count` | Number of sessions it was seen in (see the counting rule below). |
| `first_seen_at`, `last_seen_at` | Timestamps of the first and latest occurrence. |
| `first_session_id`, `first_message_id`, `last_session_id`, `last_message_id` | Where the first and latest occurrence came from. Foreign keys, `ON DELETE SET NULL`. |
| `first_run_id`, `last_run_id` | Correlation ids of the extraction runs (the `run_id` of the audit rows). Not references. |
| `roleplay`, `content_hash` | Generated: `evidence_type = 'roleplay_expression'`, and `md5(engine.fact_norm(content))`. |
| `group_id` | The row's [fact group](#fact-groups). Every row starts as a group of its own. No foreign key: a group is the set of rows sharing the id. |
| `embedding` | The fact's vector, `NULL` until the fact-group sweeper places the row. |

**Dedup.** A fact is the same fact when the user, the evidence class and the normalized text match: a unique index on `(user_id, roleplay, content_hash)`. `engine.fact_norm` applies NFKC, lower-cases, and removes whitespace and punctuation (ASCII and the common CJK marks). Dedup is exact-match only, with no embedding or paraphrase merging, so a negated, hedged, conditional or reworded variant is its own row. `roleplay_expression` facts never merge with any other evidence type. Rewordings are put in one [fact group](#fact-groups) instead, which merges nothing.

**One occurrence is one extraction run** that emitted the fact. A 1:1 turn that produces several assistant messages makes one run per message; a group turn makes one run. Duplicates inside a single run's array count once, the first of them winning.

**On a dedup hit** the row keeps its text and labels, and `occurrences` goes up by one; `last_seen_at` and the `last_*` pointers move to the new run; `session_count` goes up by one only when the new run's session differs from the stored `last_session_id`. That approximation can overcount a fact that alternates between two sessions, but it detects "ever seen in two or more sessions" exactly, which is all the tier needs.

**Recurrence tier**, derived from the counters and exported as `recurrence`:

| Tier | Condition |
|------|-----------|
| `once` | `occurrences = 1` |
| `repeated_in_session` | `occurrences > 1` and `session_count = 1` |
| `repeated_across_sessions` | `session_count > 1` |

The tier is used alongside the `persistence` label, never instead of it: `persistence` separates "on the subway right now" from a durable trait, which the counters cannot.

## Fact groups

A fact group is a user's ledger rows that state the same thing in other words: "用户喜欢爬山" and "用户很喜欢爬山" are two rows in one group. Rows are never merged or rewritten; the group is a view over them, for listing and deleting what the engine knows about a user one fact at a time instead of one wording at a time. Real facts and roleplay expressions never share a group.

**Placement.** A new row starts as a group of its own, with no vector. A sweeper in `serve` places the rows: every `FACT_GROUPING_TICK_SECS` (60 by default) it takes the oldest unplaced rows, `FACT_GROUPING_BATCH` at a time (500 by default), embeds them in one call with the [write embedder](model-config.md#tasksembedding--active), and places each in turn:

- Each group's **first fact** is its earliest member. Among the same user's placed rows of the same evidence class (roleplay or not), the sweeper finds the first fact nearest to the new row.
- If their cosine similarity is at least `FACT_GROUPING_THRESHOLD`, the row joins that group. Otherwise it stays a group of its own and becomes the first fact of that group.
- A row is compared with first facts only, never with later members, so a group cannot grow by a chain of near neighbours: every member is within the threshold of the group's first fact.

A full batch starts the next one at once, so a backlog drains in minutes; a batch in which a placement failed, or that placed nothing, waits for the next tick. A failed placement also holds back the same user's later rows until then, so each user's rows are always placed oldest first. Rows already in the ledger when grouping arrived go through the same queue.

**The threshold.** `0.96`, the default, is the measured bar for voyage-4-lite, the engine's default write model. Measured on a production deployment's ledger, voyage-4-large reaches the same quality at `0.94`: there it caught every pair two independent judges both called a duplicate, while about one in nine of the pairs it joins differ in a detail (one side says more), and no threshold separates those pairs from true paraphrases. At `0.96`, voyage-4-large joins half as many such pairs and misses about one duplicate in twenty. Other models are unmeasured.

**What a group shows.** The representative is the member seen most often, ties going to the earliest. `occurrences` and `session_count` are sums over the members, so a run or a session that saw two of them counts twice; `recurrence` is derived from the sums; `first_seen_at` is the earliest member's, `last_seen_at` the latest's.

**What uses groups.** Only the owner's [group routes](#deleting-one-fact-or-memory) and the `group_id` on the owner's fact list. The derived profile reads rows, the facts export carries no `group_id` (a row is placed after it first appears in that stream, and placement does not move `last_seen_at`), and erasure removes rows with their vectors as before.

## Fact extraction

`[tasks.insight_extraction]` supplies the model, fallback, temperature, `max_tokens` and sampling knobs. Its `filter_prompt` is the system message and belongs to the deployment; the engine has no built-in extraction prompt. The user message is built by `prompt::facts_user_message`:

```
用户: {user message}
AI:   {assistant message}
```

### When it runs

The run is part of post-process, spawned after the reply and never blocking it. `memory_scope` gates prompt injection only; it does not gate extraction.

- **1:1 text turn** (`post_process::run`): one run for each produced assistant message with non-empty text, pairing the user's message with that message's text. When the user's turn carries an action, the user text is prefixed with its action marker. A **button-only turn** makes no run: the turn carries an action, the user typed no text, and the action holds no words of theirs (the text of a `custom` or `custom_together`, a typed `name`, a `gift`'s name, a `date`'s place and content). Its user line would be the marker the engine itself built, which says nothing about the user. The other readers of the turn (the memory write, the affinity evaluation, the scene secretary) still read the marker.
- **Group turn** (`post_process::run_group`): one run per turn. The assistant side is every non-empty reply as `{speaker name}：{reply}` lines. See [group-chat.md](group-chat.md#what-reaches-11).
- **Voice turns** never run it.
- A run is skipped when the session is already archived or the user text is blank.

### Output contract

The reply is one JSON object whose `facts` is an array of objects: `content` plus the six labels. The shipped `examples/model_config.toml` prompt shows the exact shape and asks for at most 12 facts, `{"facts":[]}` when there is nothing new, facts about the real user only (never the AI's lines or persona), roleplay expressions marked `roleplay_expression`, and no geography and no third-party names.

What the engine does with the reply:

- Parses it as JSON, the whole text first and then the first balanced `{…}` block. No parseable JSON ends the run (audit status `parse_error`).
- Reads `facts` as an array and keeps the items that are objects whose `content` is neither blank nor a placeholder (`string`, `null`, `unknown`, `n/a`, `未知`, `无`, or a `<…>` / `「<…>」` slot). Any other item is ignored, and a run that ignored any logs one warning with the count. A prompt still on a string-array contract therefore writes nothing to the ledger and warns on every run.
- Folds labels into the vocabularies below; a missing or unlisted label never rejects a fact.
- Ends the run when no usable fact remains (audit status `empty`).
- Writes the usable facts to the ledger in one statement, so a failed write changes nothing and a retry cannot count a fact twice.

### Vocabularies

The engine owns the vocabularies and validates every label against them. `content` is trimmed; blank or placeholder `content` is skipped.

| Field | Values | Fallback |
|-------|--------|----------|
| `evidence_type` | `explicit_statement`, `explicit_agreement`, `observed_behavior`, `roleplay_expression`, `legacy_profile`, `unknown` | `unknown` |
| `category` | `fact`, `preference`, `aversion`, `goal`, `value`, `habit`, `skill`, `event`, `emotion`, `relation`, `communication_style`, `roleplay_tendency`, `constraint`, `other` | `other` |
| `domain` | `basic_profile`, `career`, `education`, `technology`, `finance`, `family`, `friendship`, `romance`, `sexuality`, `kink`, `health`, `mental_health`, `lifestyle`, `hobby`, `ideology`, `personality`, `communication`, `other` | `other` |
| `temporality` | `atemporal`, `current`, `past`, `future`, `unknown` | `unknown` |
| `persistence` | `stable`, `ongoing`, `transient`, `one_off`, `unknown` | `unknown` |
| `confidence` | `high`, `medium`, `low`, `unknown` | `unknown` |

`politics` and `religion` arriving in `domain` map to `ideology`; every other unlisted value, `location_culture` included, becomes `other`. `legacy_profile` marks the facts the upgrade seeded from pre-2.0 profile values; the example prompt does not offer it. A deployment whose prompt uses a richer vocabulary than these lists loses that granularity to `other` and `unknown`; this is by design, not an error.

## The derived profile

`engine.human_insights` holds one row per user, keyed on `user_id` (no foreign key). The profile is global to the user: facts come from every persona the user talks to, and no column records which persona heard what. A rebuild writes it; nothing else does.

| Column | Type | Meaning |
|--------|------|---------|
| `occupation` | `TEXT` | Job and work status with industry, level or daily detail. |
| `mbti_guess` | `TEXT` | A self-reported type verbatim; otherwise a hedged guess, worded as one, from patterns recurring in the ledger. |
| `love_values` | `TEXT` | Attitude toward and expectations of romantic relationships; at most three propositions. |
| `emotional_needs` | `TEXT` | What emotional support the user needs; at most three propositions. |
| `life_rhythm` | `TEXT` | Sleep and daily routine as a concrete pattern. |
| `interests` | `TEXT[]` | Hobbies; each item a concrete short phrase with a real detail. |
| `personality_traits` | `TEXT[]` | Traits; each item a concrete phrase grounded in a situation. |
| `deal_breakers` | `TEXT[]` | Things the user cannot accept in real life; complaints about the AI's style or in-scene reactions do not qualify. |
| `education` | `TEXT` | School, major, studying or graduated. |
| `education_level` | `TEXT` | One of `secondary_or_below`, `associate`, `bachelor`, `master`, `doctorate`. |
| `education_status` | `TEXT` | `enrolled` or `graduated`. |
| `family` | `TEXT` | Family structure: marital and parental status, members, relations. |
| `relationship_history` | `TEXT` | Past relationships: how the last one ended, how long single. |
| `social_pattern` | `TEXT` | Solitude or gathering tendency, online and offline habits. |
| `future_plans` | `TEXT` | Near-term goals and life direction. |
| `finance_status` | `TEXT` | Income clues and spending habits; only when stated. |
| `kinks` | `TEXT[]` | Concrete play and roles; items sourced from roleplay say so inside the phrase. |
| `ideology` | `TEXT` | Political, religious and social-values stance; hedged wording when inferred from behavior, never from who the user is. |
| `mental_health` | `TEXT` | User self-report only, no diagnosis. |

That is 19 fields (`education_level` and `education_status` count as two) plus `user_id` and `updated_at`. Unknown means absent: an empty field is `NULL` (or `[]`), never a stored placeholder. The row has no geography, gender-preference or age-range columns (`city`, `location`, `hometown`, `nationality`, `preferred_gender`, `age_min`, `age_max`); a deployment that needs them for matching should collect them from the user directly.

Indexes: GIN on `interests` and `personality_traits` and a btree on `(updated_at, user_id)` (the export keyset). Row-level security is enabled with no policy, and the `anon` and `authenticated` roles are revoked where they exist.

### State and triggers

`engine.human_profile_state` keeps one row per user with facts:

| Column | Meaning |
|--------|---------|
| `pending_facts` | Ledger facts written or bumped since the last settled rebuild. |
| `last_fact_at` | When the counter last moved (or a failure last pushed it back). |
| `last_rebuilt_at` | When a rebuild last settled. |
| `rebuild_failures` | Consecutive failed rebuilds. |
| `claimed_at` | Set while a rebuild is in flight; its value is the claim's token. |
| `rebuild_due` | Set by a fact deletion: the next sweeper tick rebuilds this user. |

After each extraction run that wrote or bumped N ≥ 1 ledger rows, `pending_facts` grows by N and `last_fact_at` is set to now. A rebuild starts in one of two ways:

- **Count.** When `pending_facts` reaches 20 after a run, that run's post-process task rebuilds inline. It is already off the reply path.
- **Sweeper.** A sweeper wakes every `PROFILE_REBUILD_TICK_SECS` and claims up to `PROFILE_REBUILD_BATCH` users with `pending_facts > 0` that are either idle (`last_fact_at` older than `PROFILE_REBUILD_IDLE_SECS`) or due after a [fact deletion](#deleting-one-fact-or-memory). Due users come first, then the longest-waiting; it rebuilds them one after another. With the sweeper off, only the count trigger fires, and a due user waits for it.

A rebuild first claims the state row, so overlapping turns and the sweeper never rebuild one user twice. A claim older than 600 seconds is taken as a dead worker's and can be claimed again; the sweeper refreshes each claim right before that user's rebuild, so a long batch does not age its own tail into re-claimable claims. The claim is a token: the rebuild writes the profile and settles the state row only while `claimed_at` still holds the value its claim wrote. A rebuild whose claim was released (a fact deletion releases it) or taken over writes nothing and settles nothing.

### What a rebuild reads

The user's ledger and nothing else: **never the previous profile.** Rewriting the old profile is what makes output grow and truncate, and the ledger already holds everything the profile is a summary of.

**One line per fact group.** The ledger is read as its [fact groups](#fact-groups). A group renders as one line: the representative's wording and evidence type (the member with the most `occurrences`, the earliest on a tie), the strongest `persistence` among the members (`stable` > `ongoing` > `unknown` > `transient` > `one_off`, omitted when `unknown`), the recurrence tier with the counts summed over the members, the latest last-seen date, and the member count when the group holds more than one fact:

```
## hobby
- 爱爬山（证据: explicit_statement；持续性: stable；复现: repeated_across_sessions，×5，4 个会话；最近 2026-10-25；组内 3 条）
```

The labels are printed as their literal codes because the prompts' rules name them. Lines sit under `## <domain>` headers, the domain being the representative's.

**Two calls, each with its own input.** A group is a roleplay group when its facts are `roleplay_expression`, a reality group otherwise; a group never mixes the two.

| Call | Reads | Budget | Writes |
|------|-------|--------|--------|
| Reality | The reality groups. | 16,000 characters | Every field but `kinks`. |
| Kinks | Two blocks: the reality groups of the `kink` and `sexuality` domains (what the user stated or did), and the roleplay groups. A third when there is something to count: [action presses](#action-presses). | 4,000 and 8,000 characters, each block on its own | `kinks`. |

A reality group of the `kink` or `sexuality` domain is read by both calls. No roleplay group is ever in the reality call's input.

**Selection.** Each input is filled in order while its text, headers included, stays within the budget. A group that does not fit is passed over and the walk goes on to the next.

- *Reality call:* `stable` groups, then `ongoing` ones (most sessions first, then most recent). Then a floor: every domain but `other`, one slot at a time across the domains in alphabetical order, is brought up to three groups, from its `unknown` groups and its `transient` / `one_off` groups seen in more than one session. Then the rest of `unknown`, then `transient` and `one_off`, each by sessions, occurrences and recency.
- *Kinks call, stated block:* `stable`, `ongoing`, `unknown`, then `transient` / `one_off`; inside each by sessions, occurrences and recency.
- *Kinks call, roleplay block:* by sessions, occurrences and recency.

A group left out stays in the ledger and is left out of that rebuild only. When an input left groups out, its prompt says that it is a selection and not the whole ledger.

**Which calls are made.** A call is made when one of the facts it would read can support a field (it is not a `transient` fact that never recurred across sessions) and something fits its budget. A ledger of reality facts alone makes one call; so does a ledger of roleplay alone. A counted habit is enough for the kinks call, as long as the ledger holds any fact at all: an empty ledger clears the profile and nothing is counted.

#### Action presses

A [button-only turn](#when-it-runs) is not extracted, and one press says little. A habit of pressing does, so the engine counts it from `engine.chat_messages` when the rebuild runs, and the kinks call reads the count as a line in fixed wording:

```
- 和 AI 舌吻：提出 12 次，分 5 天；AI 答应 9 次，没答应 3 次；没答应后在同一会话里又提出 2 次；最近 2026-12-20
```

- **Counted:** the actions that need a romance-compatible pair: `touch`, `lick`, `french_kiss`, `tease`, `ask_massage`, `strip`, `ask_strip`, `ask_wear` in `lingerie` or `sexy_pajamas`, `sex_together` (which also says how many were asked without protection), `body_wash_together` and `hot_tub_together`. Everyday actions and the other naturism actions are not.
- **A habit** is at least 5 presses of one action on at least 2 UTC days within the last 60 days, over every session of the user, with or without typed text.
- "Asked again" counts the declined presses that the user followed, in the same session, with a later press of the same action.
- A press is a request. The line keeps accepted and declined ones apart, and the prompt says that a request is not something that happened and that what the user said comes first.
- The reality call never reads it. Nothing is stored: no table, no endpoint. A press moves no counter, so it starts no rebuild.

### What a rebuild writes

Each call returns one JSON object in its own schema (the schemas use `<…>` placeholders only, never example values that could be copied back): the reality schema lists every field but `kinks`, the kinks schema lists `kinks` alone. Rules the prompts carry:

- Fill only fields the listed facts clearly support; omit the rest.
- The array fields carry at most 12 items each, picked by occurrence and recency, with no duplicates, verbatim or reworded.
- `transient` facts stay out of every field unless they recur across sessions.
- In `kinks`, an item whose evidence is `roleplay_expression` says so inside the phrase (「角色扮演中」); a stated preference is written as it is.
- `mental_health` is the user's self-report; `ideology` may rest on behavior shown in the facts, with hedged wording.
- `education_level` is an object `{"level", "status"}`; `{}` when nothing is writable.
- The reply is one compact JSON object, no indentation or newlines.

Before writing, the engine projects each object onto the columns and drops what carries no information: a scalar must be a JSON string, an array keeps only its string items — the first occurrence of each, at most 12 (`PROFILE_LIST_MAX_ITEMS`), so a reply that ignored the cap or looped on the same batch still writes a bounded row — and a value that is blank, `string`, `null`, `unknown`, `N/A` (any case), `未知`, `无`, or a `<…>` / `「<…>」` slot left unfilled is dropped. `education_level.level` and `.status` are each kept only when they are one of the codes in the table above. Wrong types and unknown keys are ignored.

**A reply writes its own half and nothing else**, whatever the model returned: `kinks` in the reality call's reply is dropped, and only `kinks` is read from the kinks call's reply. Roleplay evidence therefore cannot reach a real-life field: it is not in the reality call's input, and the call that reads it can write one field. One ledger-aware guard remains on the reality half: `mental_health` is dropped unless the ledger holds a reality fact of the `health` or `mental_health` domain.

**Each half on its own.** The profile row is two halves, every field but `kinks` and `kinks`, written in one statement under the claim:

| The call | Its half |
|----------|----------|
| Not made | Cleared. |
| Replied with something writable | Replaced whole: a field the reply omits becomes empty. |
| Replied with an object that leaves nothing writable (including `{}`) | Cleared. |
| No reply, or a reply that is not a JSON object | Left as stored. |

`updated_at` moves whenever the row is written, which is what moves the row through `GET /svc/v1/insights/changes`.

### Outcomes

| Outcome | When | Profile row | Counter |
|---------|------|-------------|---------|
| `ok` | No call failed and at least one half was replaced. | Each half as the table above says. | `pending_facts = 0`, `last_rebuilt_at = now`, `rebuild_failures = 0`. |
| `empty` | The user has no ledger rows, or no call is owed (only `transient` facts that never recurred across sessions, and no [counted habit](#action-presses)), or every reply left nothing writable. No call is made in the first two cases: the correct reply is always `{}`. | Cleared, when the user has one: every field `null` or `[]`, `updated_at` moved. A user with no row still has none. | Settled like `ok`: the batch is accepted as a residual, and the user's next facts arm the trigger again. |
| `failed` | The read of the ledger or of the action presses failed, a call returned no reply or one that is not a JSON object, or the write failed. | The half of a failed call is untouched and keeps serving; the other half is written as its own call says. | `pending_facts` is kept and `last_fact_at = now`, so the next try waits another full idle period (`PROFILE_REBUILD_IDLE_SECS`, one hour by default), a due one included; `rebuild_failures` goes up by one. The retry makes both calls again. The third consecutive failure instead zeroes `pending_facts`, `rebuild_failures` and `rebuild_due`; when the rebuild was due after a deletion, it first clears the profile as `empty` does. |

A half is cleared because the same ledger always gives the same answer: a profile the ledger no longer supports would otherwise keep serving for good. The row is cleared rather than deleted so that `GET /svc/v1/insights/changes` carries the cleared profile to a mirror. A model reply of `{}` for a rich ledger therefore empties that half until the next rebuild.

A user with an unrebuildable ledger therefore costs at most three rebuilds, of up to two calls each, per burst of activity, never a call per tick. The claim is released in every outcome.

## Readers

### Chat prompt

The reply handler loads the row and renders it with `human_insights_to_bullets` under the label `基础画像`, as the first group of the `[user_profile]` section, ahead of the memory-category groups. How much is rendered follows the request's `memory_scope` through `InsightMode`:

| `memory_scope` | `InsightMode` |
|----------------|---------------|
| `full` | Full |
| `neutral_and_relationship` (default) | Neutral |
| `relationship_only` | Off |
| `neutral_only` | Neutral |
| `insights_only` | Full |
| `none` | Off |

Off reads nothing. The renderer emits a bullet only for a non-blank value:

| Tier | Fields (label) |
|------|----------------|
| Neutral and Full | `occupation` (`职业`), `education` (`教育`), `education_level` with `education_status` (`学历`, e.g. `学历：本科·在读`), `mbti_guess` (`MBTI`), `ideology` (`意识形态`), `life_rhythm` (`作息`), `social_pattern` (`社交模式`), `personality_traits` (`性格特质`), `future_plans` (`未来计划`) |
| Full only (the intimate fields) | `love_values` (`感情观`), `relationship_history` (`感情经历`), `interests` (`兴趣`), `emotional_needs` (`情感需求`), `family` (`家庭`), `finance_status` (`经济状况`), `kinks` (`性癖`), `mental_health` (`心理健康`) |
| Never rendered | `deal_breakers` |

A bullet is `{label}：{value}`, with array values joined by `、`. The order is fixed: `职业`, `教育`, `学历`, `MBTI`, `意识形态`, then the Full-only fields in the order of the table, then `作息`, `社交模式`, `性格特质`, `未来计划`. A failed read is logged and yields no bullets. See [memory-layers.md](memory-layers.md#retrieval-and-injection).

**Affinity gate.** Under Full, each intimate field also has to clear the relationship's affinity: it reads one line and renders only from a minimum tier on that line (tiers 1–5 of the time-decayed affinity, see [affinity-model.md](affinity-model.md); a pair with no affinity row is tier 1 on both lines). The other line never unlocks it, so building friendship does not surface romance-side fields.

| Field (label) | Line | From tier |
|---------------|------|-----------|
| `love_values` (`感情观`) | chemistry | 2 (flirtation) |
| `relationship_history` (`感情经历`) | chemistry | 3 (crush) |
| `kinks` (`性癖`) | chemistry | 4 (lover) |
| `interests` (`兴趣`) | bond | 2 (friend) |
| `emotional_needs` (`情感需求`) | bond | 3 (close_friend) |
| `family` (`家庭`) | bond | 3 (close_friend) |
| `finance_status` (`经济状况`) | bond | 4 (confidant) |
| `mental_health` (`心理健康`) | bond | 4 (confidant) |

The gate filters rendered bullets by their leading `{label}：`, and only ever removes: the neutral fields are never gated, and nothing outside `memory_scope` is added. The same table routes profile-layer memories by domain ([memory-layers.md](memory-layers.md#affinity-gate)).

### Voice

On a voice session's first turn the bootstrap snapshot renders the same bullets with the same function, under `[关于他]`. The tier comes from that first turn's `memory_scope` (Neutral when omitted), and the snapshot is frozen into `chat_sessions.metadata.voice_bootstrap`, so later changes to the row do not reach that call. Each turn passes the frozen bullets through the affinity gate above with that turn's tiers, so the stored marker never changes but what reaches the prompt follows the pair's affinity. A failed read is not swallowed: the snapshot is not frozen and the next turn retries. See [memory-layers.md](memory-layers.md#voice-turns).

### Profile route

`GET /comp/user/{user_id}/profile` returns the row as `ProfileResponse`: `user_id`, the 19 fields (all of them, the sensitive three included, since it is the user's own data) and `updated_at`. The path `user_id` must equal the JWT's user (403 otherwise). A user with no row gets 200 with `updated_at: null`, `null` scalars and `[]` arrays. See [api-reference.md](api-reference.md#get-compuseruser_idprofile).

### Daily snapshot

`pipeline::snapshot::sweeper` runs on a cron schedule (default 23:00 `Asia/Singapore`) and inserts one row per `human_insights` row into `engine.human_insights_snapshot`, with the whole row as JSONB and a `captured_at` shared by all rows of one fire. There is no LLM call, no dedupe and no filter. `SNAPSHOT_DISABLED`, `SNAPSHOT_CRON` and `SNAPSHOT_TZ` configure it; see [deploying.md](deploying.md#operational-notes).

## Exports and deletions

Four sub-trees of `/svc/v1/*`, each mounted only when its own secret is set, so a consumer holds only the credential for the routes it calls. Admission compares the header with the secret in constant time; missing or wrong is 403, decided before the query string is validated. A sub-tree whose secret is unset answers like any unknown path (never 403, never 200). A secret is trimmed, blank counts as unset, and fewer than 32 bytes refuses to boot.

| Secret | Header | Routes |
|--------|--------|--------|
| `INSIGHTS_EXPORT_SECRET` | `x-insights-export-secret` | `GET /svc/v1/insights/changes`, `GET /svc/v1/memories/changes`, `GET /svc/v1/insights/deletions` |
| `FACTS_EXPORT_SECRET` | `x-facts-export-secret` | `GET /svc/v1/facts/changes`, `GET /svc/v1/facts/deletions` |
| either of the two above | either header | `GET /svc/v1/rows/deletions` |
| `USER_ERASE_SECRET` | `x-user-erase-secret` | `POST /svc/v1/users/{user_id}/erase` |
| `GENOME_WRITE_SECRET` | `x-genome-write-secret` | `POST /svc/v1/genomes`, `PUT /svc/v1/genomes/{id}` ([API reference](api-reference.md#post-svcv1genomes)) |

The genome-write sub-tree creates and overwrites persona genomes and exports nothing; the rest of this section is about the other three.

`rows/deletions` carries ids only, so either read secret opens it. It is mounted when at least one of the two is set, and each header is compared only with its own secret.

All streams are keyset-paged with `since`, a tie-break id, and `limit` (default 500, clamped to 1..=1000); `next` is present only when the page is full and `null` means the walk is complete. Request and response shapes and polling guidance are in [api-reference.md](api-reference.md#service-endpoints).

- **Profile export.** `GET /svc/v1/insights/changes` walks `human_insights` by `(updated_at, user_id)`. A row carries `user_id`, `updated_at` and every profile field **except `kinks`, `ideology` and `mental_health`: those three are never exported.**
- **Facts export.** `GET /svc/v1/facts/changes` walks the ledger by `(last_seen_at, id)`. A row carries `id`, `user_id`, `content`, the six labels, `occurrences`, `session_count`, `recurrence`, `first_seen_at` and `last_seen_at`; the session, message and run pointers stay inside the engine. A repeat moves `last_seen_at`, so a row reappears in the stream each time its counters change. `first_seen_at` and `last_seen_at` are stamped by the ledger write itself (`now()`, and a recurrence never moves `last_seen_at` backwards), so a stamp precedes its commit by one short statement; a resuming poller overlaps by a few seconds.
- **Memories export.** `GET /svc/v1/memories/changes` walks the extracted profile-layer memories by `(created_at, id)`.
- **User erasures.** `GET /svc/v1/insights/deletions` and `GET /svc/v1/facts/deletions` are the same stream, one route per secret: user-level tombstones `{user_id, erased_at}` from `engine.user_erasures`, keyset-paged by `(erased_at, user_id)`. A mirror drops everything it holds for each user it reads here.
- **Row deletions.** `GET /svc/v1/rows/deletions` walks `engine.row_deletions` by `(deleted_at, id)`: one tombstone `{kind, id, deleted_at}` per memory (`kind: memory`) or fact (`kind: fact`) its owner [deleted](#deleting-one-fact-or-memory). A mirror drops the row with that id and keeps the id, so a changes page fetched before the delete that arrives after its tombstone does not bring the row back.

**A consumer that mirrors profiles, memories or facts must honor both deletion streams**: none of the changes feeds can report a row that is gone.

## Deleting one fact or memory

The owner can list and delete their ledger facts and their extracted profile memories, one row at a time, through four routes in the JWT tree (the path's `user_id` must be the token's, else 403):

- `GET /v2/comp/user/{user_id}/facts` and `GET /v2/comp/user/{user_id}/memories` list the rows that `facts/changes` and `memories/changes` export, newest first by `first_seen_at` and `created_at`.
- `DELETE /v2/comp/user/{user_id}/facts/{fact_id}` and `DELETE /v2/comp/user/{user_id}/memories/{memory_id}` delete one row: `204`, or `404` for an id that is not such a row of this user, a repeat included.

Two more list and delete [fact groups](#fact-groups):

- `GET /v2/comp/user/{user_id}/fact-groups` lists one item per group, with the rows behind it, newest first by the group's earliest fact. A row not placed yet is a group of its own.
- `DELETE /v2/comp/user/{user_id}/fact-groups/{group_id}` deletes every row in the group as the call runs, including a row placed into it after the listing was read: `204`, or `404` when no fact of this user has that group id. A one-row group whose fact has since joined another group no longer exists, so its delete is a `404`; reload the list to find the fact in its new group.

Shapes are in [api-reference.md](api-reference.md#get-v2compuseruser_idfacts). Each delete runs in one transaction that removes the rows and writes one tombstone per row to `engine.row_deletions` (`kind`, the row's old `id`, `deleted_at`; no `user_id`, and erasure leaves the table alone), so a group delete reaches mirrors as one `fact` tombstone per member. A fact delete and a group delete take the user's fact-group lock first, so no row is placed into a group while it is being deleted. The same statement extracted again later is a new row with a new id.

A fact or group deletion also hands the profile to the next rebuild, without calling the model itself. In the same transaction, before the ledger row goes, it upserts the user's `human_profile_state` row: `claimed_at` cleared, so a rebuild in flight that read the old ledger [writes nothing](#state-and-triggers); `pending_facts` up by one; `last_fact_at = now`; `rebuild_failures = 0`; `rebuild_due = true`. The sweeper rebuilds the user on its next tick (every five minutes by default), and several deletes before that tick cost one rebuild. If what is left supports no profile, the rebuild [clears it](#outcomes).

Deleting a memory needs nothing more: recall reads the table, and nothing is derived from it.

What a deletion does not reach:

- A fact's wording also sits in the extraction audit (`human_insights_events.payload`) and in the daily snapshots (`human_insights_snapshot`). Only an erase removes those.
- The world director reads recent extracted memories into its prompt; what it wrote before the delete can still restate the memory.
- The raw-turn memory row, which holds the user's message verbatim, is not listed or deletable here, and can still be recalled. Neither are the relationship layer's rows. See [memory-layers.md](memory-layers.md#archive-and-erasure).
- A memory that cascades away with a hard-deleted session gets no tombstone.

## Erasure

`POST /svc/v1/users/{user_id}/erase`, mounted only under `USER_ERASE_SECRET` or `SUPER_SECRET`, removes everything in `engine.*` the engine derived about the user. It is separate from the export secrets so that erasure works on a deployment that never enables an export. One call runs in two transactions: the tombstone first, committed on its own, then the deletes, the blanks, and the move of `erased_at`.

**Deleted** (rows removed):

| Table | Scope |
|-------|-------|
| `human_profile_state` (first: it is the lock that serializes the erase against an in-flight rebuild write), `user_metadata` (the user's [fame](affinity-model.md#fame)), `human_facts`, `human_insights`, `human_insights_snapshot`, `companion_insights_snapshot` | `user_id` |
| `companion_memories` | `user_id` (profile and relationship layers) |
| `world_memories`, `world_states`, `world_enrollments`, `world_posts` (comments go with their post), `persona_story_insights`, `persona_story_memories`, `persona_story_events` | `owner_uid` |
| `persona_philia_events`, `persona_philias`, `persona_friths` ([relations between her personas](world-system.md#relations-between-personas)) | the user's persona instances |
| `user_insights`, `user_insights_snapshot`, `character_insights`, `character_insights_snapshot`, `chat_scene_state` (her stored place and outfit) | the user's persona instances (`persona_instances.owner_uid`) |
| `relationship_scan_state` (first of the four: the relationship scan's writes check it under a row lock, so a write in flight lands before the deletes that remove it, and a later one writes nothing), `relationship_episodes`, `relationship_arcs`, `relationship_journal` | the user's persona instances |

**Blanked** (rows kept with ids and timestamps, content cleared):

| Table | Cleared |
|-------|---------|
| `human_insights_events` | `payload` |
| `companion_decision_events` | `payload` |
| `chat_images_events` | `inputs`, `subject`, `caption`, `composed_prompt`, `last_failure` |
| `chat_vision_events` | `vision`, `image_url`, `last_failure` |
| `chat_video_events` | `inputs`, `prompt`, `last_failure` (scoped through the messages of the user's sessions) |
| `user_insights_events`, `character_insights_events` | `payload` (scoped through the user's persona instances) |
| `chat_scene_events` | `scene`, `payload` (scoped through the user's persona instances); the row keeps its failure columns |
| `companion_affinity` | `feeling_clause`, `feeling_clause_at`; the numbers are the relationship, not the person |
| `companion_affinity_events` | `context` |

**Written:** an upsert into `engine.user_erasures (user_id, erased_at)`, which feeds both deletion streams and marks the user as gone (below).

The response is `{user_id, erased_at, deleted: {table: n}, blanked: {table: n}}`; every table above is listed, with 0 when it had nothing to do. `blanked` counts only rows that still carried content.

- **Idempotent.** A repeat reports what it still found, 0 everywhere when nothing is left, and moves `erased_at` forward, which re-announces the erasure on the deletion streams for a mirror that missed the first.
- **Order.** Call it **before** deleting the user's sessions or persona instances. The insight chains and the relationship scan's tables key on the instance alone, so they are reachable only while the instance row exists.
- **The erasure holds.** A user in `engine.user_erasures` is gone. From the first call on, the engine writes no fact, profile, memory, per-relationship insight, relationship scan, fame, stored place or stored outfit for that user and creates no affinity row, and the dreaming backfill leaves their chat history unread. A deployment that keeps the chat history therefore does not get the erased data back, whenever the backfill or a sweeper next runs. A turn the user still sends is answered; its post-processing derives nothing and makes no model call. That turn's audit rows (`companion_decision_events`, the scene director's `chat_scene_events` row, the image and vision events) are written as for any turn, and a repeat call blanks them. A scene secretary whose chain was running when the tombstone committed writes no row. The [video prompt routes](api-reference.md#post-v2compsessionsession_idmessagemessage_idvideocompose) start no job for an erased user (`404`), and a job that was running does not close its row.
- **Permanent.** No route undoes an erasure. Readmitting a user is an operator deleting their row from `engine.user_erasures`.
- **Writes in flight.** A guarded write that holds its session lock finishes before the deletes, which then take what it left. A rebuild in flight cannot write a profile back: it writes under the state row's lock, which the erase takes first, and then finds the user gone. What stays open is one statement wide: a write whose check began just before the tombstone committed. Stopping the user's traffic first avoids it, and a repeat call removes such a row; nothing can write another.
- **A failed call.** If a call fails after its first transaction, the tombstone is already in place: repeat the call to complete the erasure.
- **Not touched.** Chat history (`chat_messages`, sessions, instances) belongs to the caller's own deletion flow. `relationship_scan_events` holds counts and ids only and is left as it is.

A table added later that carries a user attribution joins the erase in the change that adds it.

## Audit

Each LLM call that returned a response writes one row to `engine.human_insights_events`, append-only.

| Column | Meaning |
|--------|---------|
| `run_id` | One per extraction run, and a fresh one per rebuild: the rows of a rebuild's two calls share it, so rebuilds are counted by `run_id`. It is also the `first_run_id` / `last_run_id` of the ledger rows the run touched. |
| `user_id` | Whose profile the run was for. No foreign key. |
| `session_id`, `message_id` | The session and the produced assistant message (the turn's last one, for a group). `NULL` on a `profile` row: a rebuild is not a turn. Foreign keys, `ON DELETE SET NULL`. |
| `stage` | `facts` or `profile`. |
| `status` | `ok`, `empty` or `parse_error`. |
| `payload` | See below. |
| `generation_id` | Join key into `engine.llm_generations`, `ON DELETE SET NULL`. `NULL` when the ledger write degraded. |

| `stage` | `status` | `payload` |
|---------|----------|-----------|
| `facts` | `ok` | `{"facts": [...]}`: the array exactly as the model emitted it, items the engine ignored included. |
| `facts` | `empty` | The same shape with no usable fact. |
| `facts` | `parse_error` | `NULL`. |
| `profile` | `ok` | The model's JSON object as returned, off-schema keys included, plus `_half` (below). The call's half was replaced. |
| `profile` | `empty` | The model's JSON object, with nothing writable in it, plus `_half`. The call's half was cleared. |
| `profile` | `parse_error` | `{"raw": "<first 2000 characters of the reply>"}`, plus `finish_reason` when the provider reported one (`"length"`: truncated at `max_tokens`), plus `_half`. The call's half was left as stored. |

A rebuild writes one `profile` row per call that returned a response, so up to two, sharing a `run_id`. `_half` is a key the engine adds to the payload: `"reality"` for the call that writes every field but `kinks`, `"kinks"` for the other. The rows are written after the profile write and only while the rebuild's claim held; a rebuild whose claim was gone writes none.

Rows with `stage = 'structured'` (and `facts` payloads of the form `{"facts": [...], "details": [...]}`) are history written by the previous pipeline; nothing writes them now. A transport error writes no row, and a rebuild for a user whose ledger is empty — or holds only `transient` facts that never recurred across sessions — makes no call and writes none.

Model and token usage are not on the event row. The extraction call is recorded in `llm_generations` as task `insight_extraction`, the rebuild as `profile_rebuild` with a `NULL` `session_id`:

```sql
SELECT e.run_id, e.stage, e.status, g.task, g.model, g.usage
FROM engine.human_insights_events e
LEFT JOIN engine.llm_generations g ON g.generation_id = e.generation_id
WHERE e.user_id = $1
ORDER BY e.created_at DESC, e.stage;
```

See [llm-audit.md](llm-audit.md#llm-generations-ledger). Payloads hold extracted facts and profile values about the user verbatim; an erase blanks them.

## Configuration

| Setting | Effect |
|---------|--------|
| `[tasks.insight_extraction]` present | Extraction runs. `filter_prompt` is required and must be a plain string: blank refuses to boot, and a variant shape (array or table) refuses to boot. |
| `[tasks.insight_extraction]` absent | Extraction is off: no calls, no audit rows, no ledger writes. Existing rows are still served by the readers, and rebuilds already queued still run. |
| `[tasks.profile_rebuild]` present | Supplies the rebuild's `model`, `fallback`, `temperature`, `max_tokens` and sampling knobs. A `filter_prompt` in any shape, blank included, refuses to boot: the prompt is engine-owned. |
| `[tasks.profile_rebuild]` absent | The rebuild runs on `[tasks.insight_extraction]`'s parameters, not on the global defaults. With both absent it falls to the global defaults. |
| `[tasks.insight_structuring]` present | Ignored. |
| Tier blocks under `[tasks.profile_rebuild]` | Refuse to boot. |
| `[[providers.<name>.body]]` rules scoped with `tasks` | Match on the exact task name: `insight_extraction` for extraction, `profile_rebuild` for the rebuild. |

| Variable | Default | Effect |
|----------|---------|--------|
| `PROFILE_REBUILD_DISABLED` | unset | `1` or `true` stops the idle-flush sweeper. The count trigger still rebuilds. |
| `PROFILE_REBUILD_TICK_SECS` | `300` | Sweeper interval. `0` also stops the sweeper; an unparseable value keeps the default. |
| `PROFILE_REBUILD_IDLE_SECS` | `3600` | How long a user's last new fact must have sat before the sweeper rebuilds. |
| `PROFILE_REBUILD_BATCH` | `20` | Users rebuilt per tick, at least 1. |
| `FACT_GROUPING_DISABLED` | unset | `1` or `true` stops the [fact-group](#fact-groups) sweeper. Nothing is placed, and every row lists as a group of its own. |
| `FACT_GROUPING_TICK_SECS` | `60` | Sweeper interval. `0` also stops it; an unparseable value keeps the default. |
| `FACT_GROUPING_BATCH` | `500` | Rows per batch and per embedding call, clamped to 1..=1000. Set it at or under the cap of an embedding backend that takes fewer inputs per request, or every batch fails. |
| `FACT_GROUPING_THRESHOLD` | `0.96` | Cosine similarity a row needs to its group's first fact to join it. A value outside (0, 1] keeps the default. `0.94` for a deployment that writes with voyage-4-large. |
| `INSIGHTS_EXPORT_SECRET`, `FACTS_EXPORT_SECRET`, `USER_ERASE_SECRET`, `GENOME_WRITE_SECRET` | unset | Mount their sub-trees, [above](#exports-and-deletions). |
| `SNAPSHOT_DISABLED`, `SNAPSHOT_CRON`, `SNAPSHOT_TZ` | | The daily snapshot. |

The count (20) and the 600-second claim staleness are constants, not settings. See [model-config.md](model-config.md#task-names) and [deploying.md](deploying.md#operational-notes).

## Operator notes

- **The upgrade backfills the ledger and queues one rebuild per profile row.** The backfill migration reports its counts as a Postgres `NOTICE` of the form `events=<n> seeds=<n> pending=<n>`. `events` is the number of ledger rows built from audit events; `seeds` is the number of rows seeded from current profile values (evidence type `legacy_profile`); `pending` is the number of users queued for a rebuild. Only users that currently have a profile row are touched, so a deployment with none backfills nothing.
- **The rebuild drain costs one LLM call per queued user**, so expect `pending` calls after the deploy, drained by the idle sweeper at `PROFILE_REBUILD_BATCH` users per `PROFILE_REBUILD_TICK_SECS`. Until a user's first rebuild their previous profile row keeps serving injection. With the sweeper off, each queued user is rebuilt at their next extraction run, since the queue is seeded at the count threshold. Size `[tasks.profile_rebuild]` before the deploy: with extraction turned off and no `[tasks.profile_rebuild]` block, the drain runs on the global default model. `PROFILE_REBUILD_DISABLED=1` keeps the drain from running, and with extraction off nothing else triggers a rebuild.
- **Domain reclassification is the deployment's.** Backfilled rows keep the old `sexuality` and `health` domains; the split into `kink` and `mental_health` applies to new facts. The engine ships no reclassifier: an operator who wants old rows split runs an offline pass that updates `engine.human_facts.domain`, which needs nothing beyond `UPDATE` access. A relabel does not queue a rebuild; the corrected domains are read at the user's next rebuild. To queue one by hand, set `pending_facts` above 0 and `last_fact_at` older than the idle period on the user's `human_profile_state` row.
- **A deployment that mirrors profiles, memories or facts must consume both deletion streams**, and call erase before deleting a user's sessions.
- **The upgrade to fact groups places the existing ledger by embedding it once.** After migration `0090` every existing row is unplaced and a group of its own; the sweeper places them oldest first, batch after batch. A ledger of 40,000 short rows takes about 80 embedding calls and roughly 0.6M tokens. Until a row is placed, it lists as a group of its own.
- **Changing the write embedding model means regrouping.** Vectors from another model are not comparable. To regroup every fact from scratch with the new model, run `UPDATE engine.human_facts SET embedding = NULL, group_id = gen_random_uuid();` and let the sweeper place the rows again. Group ids change, so a client holding an old one gets `404`.

## Known limits

- Counts are per extraction run, and a turn that produces several assistant messages runs extraction once per message over the same user message, so one statement can count more than once and read as `repeated_in_session`.
- A fact group can hold facts that differ in a detail (about one pair in nine at the measured thresholds), and a group delete removes every member; the group list shows them first.
- A rewording close to a later member of a group but not to its first fact starts a group of its own.
- A new fact is a group of its own until the next sweep.
- An insert that commits after a younger fact of the same user was already placed can become its group's first fact, letting one later fact join through it.
- A group delete and an extraction run that bumps two of that group's facts at the same instant can deadlock; PostgreSQL aborts one, so either the delete fails or that run's facts are not recorded.
- Deleting a group's earliest fact alone moves the group in the newest-first order, so a page walk at that moment can skip or repeat it.
- Several instances with the fact-group sweeper on can each embed the front of the queue: the groups come out the same, the embedding spend does not.
- `session_count` can overcount a fact that alternates between two sessions.
- A fact keeps the first occurrence's labels even when a later occurrence would label it differently.
- The profile is as fresh as its last rebuild: after the last new fact, up to the idle period.
- A ledger larger than the budgets feeds each rebuild a selection: every long-term reality fact where they fit, then the most repeated of the rest.
- A profile is rebuilt only when its user has new facts: a change to how rebuilds select does not reach a user who has stopped writing.
- A rebuild that returns nothing writable accepts its batch as a residual rather than retrying, and clears the profile.
- Deleting facts does not delete [action presses](#action-presses): `kinks` can still name a preference whose facts are gone while the presses are within the 60 days.
- Deleting a fact leaves its wording in the audit and the snapshots until an erase.
- No code path prunes `engine.human_insights_snapshot` or `engine.human_insights_events`.

## Source

- `crates/eros-engine-store/src/human_fact.rs` — vocabularies, `FactInput`, `HumanFactRepo::upsert_run`, the recurrence tier
- `crates/eros-engine-store/src/profile_state.rs` — `REBUILD_K`, `MAX_REBUILD_FAILURES`, `bump`, `claim`, `claim_due`, `refresh_claim`, `finish_ok`, `finish_failed` (all token-guarded)
- `crates/eros-engine-store/src/human_insight.rs` — the 19 fields, `project_profile`, `is_placeholder`, `write_halves_if_claimed`, `clear_profile_if_claimed`, `list_changes`
- `crates/eros-engine-store/src/erasure.rs` — `erase_user`, the deleted and blanked table lists, the deletion stream
- `crates/eros-engine-store/src/row_deletion.rs` — `engine.row_deletions`, the row-deletion stream
- `crates/eros-engine-store/src/insight.rs` — `InsightEventRepo`
- `crates/eros-engine-server/src/pipeline/post_process.rs` — `extract_insights`, `extract_facts`, `parse_fact_objects`, `record_facts`
- `crates/eros-engine-server/src/pipeline/profile_rebuild.rs` — `select_reality`, `select_stated`, `select_roleplay`, `rebuild_user`, the sweeper, the three budgets
- `crates/eros-engine-server/src/pipeline/press_habits.rs` — `habit_lines`, the counted actions, the window and the threshold
- `crates/eros-engine-server/src/prompt.rs` — `facts_user_message`, `REALITY_PROFILE_SCHEMA`, `KINKS_PROFILE_SCHEMA`, `reality_rebuild_prompt`, `kinks_rebuild_prompt`
- `crates/eros-engine-server/src/pipeline/handlers.rs` — `human_insights_to_bullets`
- `crates/eros-engine-server/src/pipeline/voice.rs` — bootstrap snapshot
- `crates/eros-engine-server/src/pipeline/snapshot.rs` — snapshot sweeper
- `crates/eros-engine-server/src/routes/svc.rs` — the three `/svc/v1/*` sub-trees and `rows/deletions`; `routes/mod.rs` mounts each under its secret
- `crates/eros-engine-server/src/routes/user_rows.rs` — the owner's fact and memory lists and deletes
- `crates/eros-engine-server/src/routes/companion.rs` — `GET /comp/user/{user_id}/profile`
- `crates/eros-engine-llm/src/model_config.rs` — `resolve_insight_extract`, `resolve_profile_rebuild`, `validate_structuring_prompt_unset`
- `crates/eros-engine-store/migrations/0000_baseline.sql`
- `examples/model_config.toml` — `[tasks.insight_extraction]` and `[tasks.profile_rebuild]`
- Design: [2026-10-26-insights-2-fact-ledger-design.md](superpowers/specs/2026-10-26-insights-2-fact-ledger-design.md), [2026-11-10-row-deletion-and-deletion-stream-design.md](superpowers/specs/2026-11-10-row-deletion-and-deletion-stream-design.md), [2026-12-23-action-press-counts-design.md](superpowers/specs/2026-12-23-action-press-counts-design.md)
