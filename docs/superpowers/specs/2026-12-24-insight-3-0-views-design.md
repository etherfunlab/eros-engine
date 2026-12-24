# Insight 3.0: Views — Design

- **Date:** 2026-12-24
- **Status:** Approved by the owner, 2026-12-24. Ships in v3.3.
- **Type:** Pipeline, store, HTTP surface and model-config change for v3.3.
  Breaking: the fact ledger, the user profile and the per-relationship user
  profile are removed with their tasks, routes and export streams.
- **Owner:** enriquephl (sole dev)
- **Target:** `crates/eros-engine-core/src/views.rs` (new),
  `crates/eros-engine-store/src/user_view.rs` (new),
  `crates/eros-engine-server/src/pipeline/view_extraction.rs` (new),
  `crates/eros-engine-server/src/pipeline/{post_process,handlers,voice,press_habits}.rs`,
  `crates/eros-engine-server/src/routes/{user_rows,svc,companion,insight}.rs`,
  `crates/eros-engine-server/src/{prompt,backfill,state,main}.rs`,
  `crates/eros-engine-llm/src/model_config.rs`,
  `crates/eros-engine-store/src/{user_metadata,erasure,session_archive,row_deletion}.rs`,
  migrations, `examples/`, `docs/insights*.md` and the docs that name the
  removed tables.
- **Builds on:** `2026-10-26-insights-2-fact-ledger-design.md` (what is
  retired), `2026-12-23-action-press-counts-design.md` (the press counts,
  kept), `2026-10-27-affinity-gated-profile-recall-design.md` (the gate).
- **Sibling designs of the same release:**
  `2026-12-24-memory-3-0-design.md`,
  `2026-12-24-pde-2-0-and-reasoning-readiness-design.md`,
  `2026-12-24-v3-3-migration-baseline-design.md`.

## 1. Why

The engine runs roleplay. What a user types to a persona is played, and the
profile built from it asked for things roleplay does not hold and could not
check: an occupation, a home town, a family. On a production deployment the
social fields stay empty however much a user talks (occupation in 23% of
profiles, education in 4%) while views on love are present for 98% of the
users with a long ledger. The ledger behind the profile restates the chat
turn by turn: one new row per extraction call, 58% of rows labelled roleplay,
5% labelled lasting.

Two things in the old design cannot be made to work:

- **Telling roleplay from fact.** Two labels written by the same scan
  disagree on it about half the time, and a reader who does not know the user
  cannot settle it either. There is no answer key, so there is no test.
- **One turn as the unit.** A turn shows an act. A view shows across scenes.

Insight 3.0 describes one thing: how the user regards people and things, as
far as their play shows it. Everything typed is treated as roleplay. How far
a view is trusted comes from how many different scenes show it, counted by
the engine.

## 2. Goals, non-goals, anti-goals

Goals:

- A capped list of views per user, each pointing at the user's own lines.
- A confidence level that the engine computes from scenes, never the model.
- The chat and voice prompts read views in place of the profile.
- The user can list every view, see where it came from, and delete it.
- The ledger and both profiles are gone from the schema and the surface.

Non-goals: social information of any kind (it belongs to memory, see the
Memory 3.0 design); personality traits and an MBTI guess (*owner's ruling*:
no longer extracted); matching; a consent flow for exporting views; converting
stored profiles or ledger rows into views.

It has failed if a persona recites a view back to the user or agrees with
everything because of one; if views read as verdicts on the user; if a
category is filled by inference from who the user is; or if one scene is
counted as several to raise a level sooner.

## 3. Approaches

1. **Keep the ledger, add a consolidation layer over it.** The unit stays the
   turn and the labels stay unverifiable; the layer inherits both.
2. **Fold views into the relationship scan.** The scan runs per relationship
   and cannot see that a tendency holds across personas, which is the whole
   signal. It already produces three things in one call.
3. **A per-user reader over the user's own lines, operations out, confidence
   in the engine.** Chosen. One writer, one cursor, a bounded list. It was
   replayed on a production deployment's history (38 accounts, four rounds):
   at every level, views recur in held-out scenes more often than another
   user's views of the same level do, and more often the higher the level.

Storage *(owner's ruling)*: one table carries `user_id`; evidence hangs off
it by foreign keys; cursor and claim live on `engine.user_metadata`.
Confidence is not stored.

## 4. Decisions

Marked *(owner)* where the owner ruled; the rest is the author's call.

1. *(owner)* Seven categories and no other: `values`, `love`, `life`,
   `friendship`, `world`, `kink`, `taste`. No sub-label is stored.
2. *(owner)* No roleplay / fact label anywhere. Sexual content is extracted
   as tendencies like any other.
3. *(owner)* The confidence algorithm of §7. Every number in it is a required
   config key; the engine carries no default for any of them.
4. *(owner)* Three strengths: `weak`, `strong`, `stated`. The model never
   judges whether a line is out of character; `stated` only says the line
   states a position outright.
5. *(owner)* No exception for limits. A limit the user states is a statement
   and belongs to shared memory, in a domain of its own that is injected
   every turn (Memory 3.0 design §4, §7.2); a limit that only shows as a
   tendency is a `kink` or `love` view like any other.
6. *(owner)* The ledger, the profile and the per-relationship user profile
   are deleted in this release, not kept behind a switch.
7. A scene's day is the UTC date of the line.
8. Voice lines are read. Lines on the `product_qa` channel and image-edit
   instructions are not.
9. Archiving a relationship deletes the evidence that came from it.
10. Unread lines are counted from the messages when needed; no pending
    counter is stored.

## 5. Schema

Migration `0106_user_views.sql`.

```sql
CREATE TABLE engine.user_views (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL,                 -- attribution; no foreign key
    category   text NOT NULL CHECK (category IN
               ('values','love','life','friendship','world','kink','taste')),
    statement  text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX user_views_user_idx    ON engine.user_views (user_id);
CREATE INDEX user_views_updated_idx ON engine.user_views (updated_at, id);

CREATE TABLE engine.user_view_evidence (
    view_id    uuid NOT NULL REFERENCES engine.user_views(id)    ON DELETE CASCADE,
    message_id uuid NOT NULL REFERENCES engine.chat_messages(id) ON DELETE CASCADE,
    stance     text NOT NULL CHECK (stance   IN ('support','oppose')),
    strength   text NOT NULL CHECK (strength IN ('weak','strong','stated')),
    PRIMARY KEY (view_id, message_id, stance)
);
CREATE INDEX user_view_evidence_message_idx ON engine.user_view_evidence (message_id);

ALTER TABLE engine.user_metadata
    ADD COLUMN views_read_through timestamptz,
    ADD COLUMN views_claimed_at   timestamptz,
    ADD COLUMN views_failures     smallint NOT NULL DEFAULT 0;

CREATE TABLE engine.view_extraction_events (
    id               bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    run_id           uuid NOT NULL,
    kind             text NOT NULL CHECK (kind IN ('run','backfill')),
    status           text NOT NULL CHECK (status IN ('ok','empty','parse_error','failed')),
    first_message_id uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    last_message_id  uuid REFERENCES engine.chat_messages(id) ON DELETE SET NULL,
    lines            integer NOT NULL,
    applied          jsonb NOT NULL,          -- counts by operation
    rejected         jsonb NOT NULL,          -- counts by reason
    evicted          integer NOT NULL DEFAULT 0,
    generation_id    text REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL,
    created_at       timestamptz NOT NULL DEFAULT now()
);
-- one index per foreign-key column
```

- **Evidence stores no text, no persona and no date.** The message gives all
  three: its session gives the persona, its `sent_at` the day. A scene's
  persona key is the session's `instance_id`, or the session's own id for a
  group session, which has none.
- **Evidence follows its message.** A deleted message takes its evidence with
  it and the level moves on the next read. Archiving a relationship deletes
  the evidence whose message sits in that relationship's sessions, in the
  archive's transaction.
- **The audit table has no user column and no payload.** It is attributed
  through the message pointers and holds counts only, so an erase has nothing
  to blank in it. The raw reply of a failed parse is kept nowhere; the run
  logs its length and `finish_reason`.
- **`updated_at` moves whenever a view's evidence or statement does**: every
  applied operation touches the views it changes. The archive's delete of
  evidence and a cascade from a deleted message do not, so an exported level
  can lag until the view is next touched; the list route always computes from
  the evidence and does not lag.
- `row_deletions.kind` becomes `('memory','view')`; stored `fact` tombstones
  are deleted with the ledger.
- Erase: `user_views` joins the erase's derived tables (evidence cascades);
  `user_metadata` is already there.

## 6. Extraction

### 6.1 The task

`[tasks.view_extraction]`. Absent: no extraction, nothing injected, and the
list route answers with `level: null` (§9). Present: `filter_prompt` and every
key below are required, and boot is refused when one is missing.

| Key | Meaning |
|---|---|
| `batch_lines` | lines read by one call |
| `idle_secs`, `idle_min_lines` | the idle trigger |
| `max_views` | the cap on a user's list |
| `statement_max_chars` | longest statement accepted |
| `context_chars` | how much of the persona's previous line is shown |
| `scenes_per_persona` | scenes one persona may add to one side |
| `mid_from`, `high_from` | net scenes a level starts at |
| `high_strong_share` | share of supporting scenes that must be strong for high |
| `stated_floor` | the level one stated scene reaches: `low`, `mid` or `high` |
| `prompt_chars` | budget of the views group in a chat prompt |
| `only_users` | optional list of user ids; when set, nobody else is read |

Boot also refuses `idle_min_lines` over `batch_lines`, `high_from` under
`mid_from`, a `high_strong_share` of 0, and a `prompt_chars` under
`statement_max_chars` + 5.

The example config carries the set that was replayed (60 lines, 60 views, 60
characters, 2 scenes per persona, mid from 2, high from 4 with half strong)
and says it is a starting point; its `stated_floor`, `context_chars`,
`idle_secs`, `idle_min_lines` and `prompt_chars` were not part of the replay
and say so. `timeout_secs` applies as for every task
(reasoning-readiness design §6).

### 6.2 What a line is

A row of `chat_messages` with `role = 'user'` and non-blank `content`, in any
session of the user, except:

- a row of an archived session;
- a row on the `product_qa` channel;
- an image-edit instruction. Such a row is stored like a typed line and tells
  an image model how to change a picture. From this release
  `insert_instruction_row` and `insert_instruction_turn` write
  `"image_edit": true` into its metadata, and the migration marks the stored
  ones: a user row that quotes a message and has no `client_msg_id`.

A row with an action and typed text is a line; a press with no text is not.
Text inside an action's own fields is not read.

### 6.3 Triggers and the claim

- **Inline.** After a turn's post-processing, when the user has
  `batch_lines` unread lines, one run. The count is a bounded read of the
  user's lines after `views_read_through`.
- **Idle.** A sweeper (`VIEW_EXTRACTION_{DISABLED,TICK_SECS,BATCH}`, tick 300
  s) takes users whose newest session activity is after their cursor and
  older than `idle_secs`, and runs those with `idle_min_lines` unread.
- **Claim.** `views_claimed_at` is the token, taken by one upsert whose
  conflict arm re-checks it, stale after 600 s. The third failure in a row
  moves the cursor past the failed batch and the streak restarts, as the
  relationship scan does.

A run reads the oldest `batch_lines` unread lines, so a user whose history
predates the task is read from the start, one batch per turn, until the
cursor catches up. `backfill-views` (§10) does the same at once or skips it.

### 6.4 Input

```
【已有观念】
1 [love] 用户…
2 [kink] 用户…

【用户新打的字】
〔AI：…〕
[1] 2026-12-24 角色A 用户：…
[2] 2026-12-24 角色A（AI 刚拒绝了用户） 用户：…

【按钮习惯】
[61] 和 AI 舌吻：提出 9 次，分 4 天；AI 答应 7 次，没答应 2 次；最近 2026-12-20
```

- Existing views appear under a bare number. A prefixed id was copied by the
  model without quotes and broke the JSON.
- A persona is a letter, by first appearance in the batch. `〔AI：…〕` is the
  persona's line before the user's, cut to `context_chars`; it appears once,
  before the first user line that follows it.
- `（AI 刚拒绝了用户）` marks a line whose preceding user row, typed or
  pressed, was answered with a refusal (`metadata.action.response`).
- `【按钮习惯】` holds the lines of `press_habits::habits`, numbered on
  from the typed lines, and is absent when there is none (§8).

### 6.5 Output

```json
{"ops":[
 {"op":"support","view":1,"strength":"strong","lines":[3,7]},
 {"op":"revise","view":2,"merge":null,"statement":"…","strength":"weak","lines":[9]},
 {"op":"oppose","view":1,"strength":"weak","lines":[12]},
 {"op":"add","category":"taste","statement":"…","strength":"stated","lines":[15]}
]}
```

The model gives no level and no roleplay label. `strength`:

- `weak`: carried along by what the persona said.
- `strong`: raised by the user, kept up, or unchanged after a refusal.
- `stated`: the user says the position outright, in or out of the scene.

### 6.6 Checks

Each operation is checked alone; a bad one is dropped and counted by reason,
the rest apply.

| Reason | Rejected when |
|---|---|
| `unknown_op` | `op` is not one of the four |
| `strength` | not one of the three |
| `lines` | empty, not an integer, or outside the batch |
| `statement` | `add` / `revise` with none, or longer than `statement_max_chars` |
| `category` | `add` outside the seven |
| `view` / `merge` | the number names no view, or `merge` names the same one |
| `full` | `add` at `max_views` with nothing to evict |
| `duplicate` | `add` of a sentence the category already holds |

- **Eviction.** At `max_views` an `add` removes the view whose level is low
  or past and whose newest evidence is oldest. With none, the `add` is
  rejected. An evicted view leaves a tombstone like a deleted one.
- **`revise` with `merge`** moves the merged view's evidence onto the kept
  one and deletes the merged one, with a tombstone.
- A cited line of `【按钮习惯】` expands to the presses behind it (§8).
- The cursor moves to the batch's last line whether or not anything applied,
  in the same transaction as the writes, guarded by the claim.
- The current model almost never revises (8 times in 632 replayed calls) and
  duplicates stay between 4% and 7%. Nothing here depends on `revise`.

## 7. Confidence

`eros_engine_core::views::confidence(evidence, rule) -> Level`, pure. Read
from the evidence whenever a level is needed; never stored.

- **A scene** is one persona on one UTC day. Ten lines in a scene count once,
  at the strongest of them (`stated` over `strong` over `weak`).
- **A persona adds at most `scenes_per_persona` scenes** to each side, its
  strongest first.
- **Net** = supporting scenes minus opposing scenes, each after the cap.

| Level | When | Use |
|---|---|---|
| past | net ≤ 0 | not injected, listed |
| low | net ≥ 1, below `mid_from` | kept, not injected |
| mid | net ≥ `mid_from`; or net ≥ `high_from` with too few strong | injected, as a guess |
| high | net ≥ `high_from` and strong ≥ `high_strong_share` of supporting scenes | injected, stated plainly |

A `stated` scene counts as strong. A view with net ≥ 1 and at least one
supporting `stated` scene is at least `stated_floor`.

What the replay does and does not show: levels are ordered (low, mid and high
views recurred in 16%, 33% and 56% of cases against 6%, 17% and 31% for
another user's views). High stays under the 70% first hoped for, on one set
of held-out scenes used four times. `friendship` is not told apart from the
control, and four categories have too few views to read. `stated` and
`stated_floor` were not replayed.

## 8. Counted presses

`press_habits` keeps its rule (an action pressed often enough, on enough
days, inside its window). Its lines enter the extraction input instead of the
retired kinks call. When an operation cites one, the engine writes evidence
on the press rows behind it, the first press of each persona and day,
strength `weak` whatever the operation says. The scene count then treats
presses like typed lines, and presses alone cannot make a view high: that
takes strong scenes, which only typed lines give.

## 9. Reading

### 9.1 Chat and voice

The views group replaces the profile group at the head of `[user_profile]`:

```
他的观念（用来理解他；不要复述，也不要为了迎合而附和）：
- 用户…
- 似乎：用户…
```

High views first, then mid, each newest evidence first, within
`prompt_chars`; a line that does not fit is skipped and the next one tried.
Mid views carry `似乎：`. Low and past views never appear.

| Category | `memory_scope` | Gate |
|---|---|---|
| `values`, `life`, `friendship`, `world`, `taste` | neutral and full | none |
| `love` | full | chemistry tier 2 |
| `kink` | full | chemistry tier 4 |

This is the gate `love_values`, `kinks`, `ideology` and `social_pattern` had.
Tones that send no `[user_profile]` today send no views. Voice freezes the
group in the session's bootstrap on the first turn and re-gates each turn by
that turn's scope and affinity. The judge reads no views (PDE 2.0 design §4).

### 9.2 Routes

- `GET /v2/comp/user/{id}/views`: every view with `level`, `net`, and its
  scenes (`instance_id` or group `session_id`, day, strongest strength,
  stance). `level` is null without the task section.
- `DELETE /v2/comp/user/{id}/views/{view_id}`: deletes it, writes a `view`
  tombstone. The cursor only moves forward, so the view cannot grow back from
  lines already read; shown again in a later scene, it starts at low.
- `GET /svc/v1/views/changes`: views ordered by `(updated_at, id)` with their
  level, behind `VIEWS_EXPORT_SECRET` (`x-views-export-secret`), unmounted
  without it or a master secret. `world` holds political and religious
  positions, which the old profile stream left out on purpose; hence a stream
  and a secret of its own.
- `GET /svc/v1/views/deletions`: the user-erasure stream, under the views
  secret, as `/svc/v1/facts/deletions` served it under the facts secret.
- `GET /svc/v1/rows/deletions` also opens to the views secret and serves
  `view` tombstones.

## 10. Backfill

`eros-engine backfill-views [--user <id>]… [--dry-run] [--skip-history]`

- Default: for each chosen user, runs batches until fewer than `batch_lines`
  unread lines remain, under the same claim, `kind = 'backfill'`.
- `--dry-run`: prints users, unread lines and the calls it would make.
- `--skip-history`: sets the cursor to now and reads nothing.

Stored profiles and ledger rows are not converted: they do not record which
scenes they came from, so no level can be computed for them.

## 11. What is removed

- **Tables:** `human_facts`, `human_insights`, `human_insights_events`,
  `human_insights_snapshot`, `human_profile_state`, `user_insights`,
  `user_insights_events`, `user_insights_snapshot`. Migration
  `0107_retire_ledger_and_profiles.sql` drops them with the function
  `engine.fact_norm`; the data is not kept.
- **Tasks:** `insight_extraction`, `profile_rebuild`,
  `user_insight_extraction`, `user_insight_structuring`. A config that still
  has one of these sections boots, with a notice from the existing
  retired-task list (`retired_notices`).
- **Background work:** the profile-rebuild sweeper, the fact-group sweeper,
  the daily profile snapshot, with their environment variables.
- **Routes:** `GET /comp/user/{id}/profile`; `/v2/comp/user/{id}/facts` and
  `/fact-groups` (list and delete); `GET /v2/comp/instance/{id}/insight/user`;
  `/svc/v1/insights/changes`, `/svc/v1/facts/changes`,
  `/svc/v1/facts/deletions`, and `FACTS_EXPORT_SECRET`.
  `INSIGHTS_EXPORT_SECRET` stays as the gate of `/svc/v1/memories/changes`
  and of the user-erasure stream `/svc/v1/insights/deletions`, both
  unchanged.
- **Code:** the store modules `human_fact`, `human_insight`, `profile_state`,
  `insight`, `user_insight`; `profile_rebuild.rs`, `fact_groups.rs`,
  `snapshot.rs`; the built-in rebuild and structuring prompts.

`character_insights` goes in the same migration; its reasons are in the
reasoning-readiness design §1.3 and §8.

## 12. Rollout

Each step is one pull request into `dev`.

1. Views: schema, core rule, store, task, triggers, press lines, backfill.
   Nothing reads them yet.
2. Reading: the prompt group, voice, the routes, the export stream, erase and
   archive. The profile group stops rendering here.
3. Retirement (§11), after the PDE 2.0 and Memory 3.0 code is in.
4. Docs, in a pull request of their own: `docs/insights*.md` rewritten,
   `README*` positioning, `api-reference`, `llm-audit`, `model-config`,
   `architecture`, `deploying`, `.env.example`, `examples/`
   (`insights.toml` and `user_insights.toml` replaced by `views.toml`), and
   `docs/migrating/v3-3-insight-3-0.md`.

A deployment upgrading to v3.3 loses the profile group at once and has views
only after extraction has read enough; the guide says to run
`backfill-views --dry-run`, then the backfill, after `migrate` and before the
first traffic, or right after it. A deployment cannot return to a v3.2 image
once `0107` has run: the guide tells it to back up the dropped tables first,
and to move every instance that shares the database in one step, since a v3.2
instance fails on the first query against a dropped table.

## 13. Tests

- Core: the confidence table row by row; the cap per persona; a scene's
  strongest line; `stated` counted as strong and lifting to the floor;
  opposing scenes; a group session as its own persona key.
- Checks: each rejection reason; eviction order; `merge`; a cited press line.
- Store: evidence follows a deleted message; archive deletes a
  relationship's evidence and leaves the others; erase; the claim under two
  workers; the cursor moves on an empty reply.
- Lines: an image-edit instruction, a `product_qa` row and a blank press are
  not lines; a voice line is; the migration's marking of stored instructions.
- Reading: order, the `似乎：` mark, the budget, each gate, both scopes.
- Config: the section without one required key refuses boot; `only_users`.
- Vocabulary: no Insight category is a Memory domain and the reverse, pinned
  in one test (Memory 3.0 design §11).
- Routes: list, delete, tombstone, the export gate, `level: null` when off.

## 14. Not in this design

Windows other than the replayed one and a second extraction model; drift of
wording over a whole account; a list of tendencies to leave out because
nearly everyone has them; views for the tones that send no profile; matching
and any consent it needs.

## 15. Left to the builder

The exact text of the example prompt beyond §6.4 and §6.5; index choices
beyond those named; how the bounded unread count is written; the shape of the
list route's scene objects; whether the sweeper's candidate read needs an
index on session activity.
