# Insights

[English](insights.md) · [中文](insights.zh.md)

The engine reads **views** from what a user types: how the user regards people and things, as far as their play shows it. A view is one sentence, such as "用户看重说到做到". A model reads the user's lines in batches and answers with operations on the user's list of views. The engine checks the form of every operation, stores which lines support or oppose each view, and computes from them how far the view is trusted.

- Every line [the reader reads](#what-is-read) is treated as roleplay. What is meant is not sorted from what is played; how someone chooses to play is itself what a view describes.
- The model gives no level. A level is computed from the evidence on every read and is stored nowhere.
- **A view belongs to the user, not to a persona.** A view drawn from what the user typed to one persona can be used by any persona of that user, within the [gates](#chat-prompt) and, where a deployment sets it, [the sources a view needs](#chat-prompt).

What the user said about their own situation (work, family, health, what is going on) is not a view. It is [memory](memory-layers.md). No field for occupation, education, personality traits or MBTI is extracted anywhere.

```
the user's typed lines, across every persona, since the reader's cursor
   │
   ├─ view_extraction     system = filter_prompt (deployment-owned)
   │   → {"ops": [support | oppose | add | revise, …]}      audit row  engine.view_extraction_events
   │
   ├─ checks              each operation on its own; a bad one is dropped and counted
   │
   ├─ writes              engine.user_views           category, statement
   │                      engine.user_view_evidence   view, message, stance, strength
   │
   └─ on every read       evidence → scenes → net → level: past, low, mid, high
         ├─ chat prompt and voice    mid and high
         ├─ the owner's list         every level, with the scenes
         └─ export                   every level
```

Reading is off unless the configuration has a `[tasks.view_extraction]` section. Without it nothing is read and no view enters a prompt. With it, each user's history is read from the beginning, in paid model calls, unless the cursor is moved first ([Backfill](#backfill)).

## Views and evidence

`engine.user_views` holds one row per view:

| Column | Meaning |
|--------|---------|
| `id` | Row id. |
| `user_id` | Whose view. No foreign key. |
| `category` | One of the seven categories below. |
| `statement` | The view, one sentence. |
| `created_at`, `updated_at` | `updated_at` moves when the statement changes or evidence is added. |

`engine.user_view_evidence` records which messages each view rests on: their ids, the side and the strength, and no text. It is keyed by `(view_id, message_id, stance)`:

| Column | Meaning |
|--------|---------|
| `view_id` | The view. `ON DELETE CASCADE`. |
| `message_id` | The user's message in `engine.chat_messages`. `ON DELETE CASCADE`. |
| `stance` | `support` or `oppose`. |
| `strength` | `weak`, `strong` or `stated`. |

The evidence holds no text, no persona and no date; the message gives all three. Neither table holds a level. Row-level security is enabled on both with no policy.

The categories are fixed in the engine:

| Category | About |
|----------|-------|
| `values` | What matters more, and what is given up for it. |
| `love` | What an intimate relationship should be. |
| `life` | What makes a life good; work, success, freedom, risk. |
| `friendship` | How to treat other people. |
| `world` | How society and people work, political and religious positions included. |
| `kink` | Sexual preferences and views on sex. |
| `taste` | What the user finds beautiful or ugly in people, pictures, words and stories. |

The names are the engine's. What each one covers is told to the model by the deployment's prompt; the descriptions above follow the example prompt.

## How far a view is trusted

Evidence is counted in **scenes**. A scene is one persona on one UTC day. A group session has no persona; each one counts as a persona of its own, so its lines of one day are one scene.

- However many lines of a scene support a view, the scene counts once, at its strongest line (`stated` over `strong` over `weak`). The same holds for the opposing side.
- One persona adds at most `scenes_per_persona` scenes to each side, its strongest first.
- **Net** is the supporting scenes minus the opposing scenes, after that cap.
- A scene is **strong** when its strength is `strong` or `stated`.

| Level | Condition |
|-------|-----------|
| `past` | Net is 0 or less. |
| `low` | Net is at least 1 and below `mid_from`. |
| `mid` | Net is at least `mid_from`, and the view is not `high`. |
| `high` | Net is at least `high_from`, and strong scenes are at least `high_strong_share` of the supporting ones. |

A view with net 1 or more and a supporting `stated` scene is at least at `stated_floor`.

Three cases under the example values (`scenes_per_persona = 2`, `mid_from = 2`, `high_from = 4`, `high_strong_share = 0.5`, `stated_floor = "mid"`):

| Evidence | Supporting | Opposing | Net | Level |
|----------|------------|----------|-----|-------|
| **The cap.** Persona A supports on three days (`strong`, `weak`, `weak`), persona B on one (`weak`). | 3: A's third day is over the cap | 0 | 3 | `mid`. Four days of support, but net 4 is not reached. |
| **An opposing scene.** A supports on two days (`strong`, `strong`), B on two (`strong`, `weak`), and C opposes on one (`weak`). | 4, of them 3 strong | 1 | 3 | `mid`. Without C's scene, net 4 with 3 of 4 strong is `high`. |
| **A stated line.** A supports on one day, and one line of that day says the position outright (`stated`). | 1 | 0 | 1 | `mid`. The count alone gives `low`; `stated_floor` lifts it. With one opposing scene from B, net is 0 and the level is `past`: the floor needs a net of 1. |

In a replay on a production deployment, `low`, `mid` and `high` views showed up again in held-out scenes in 16%, 33% and 56% of cases, against 6%, 17% and 31% for the views of another user. The levels are in the right order, and `high` is far from certain. `friendship` views were not told apart from the control in that replay, and `stated` lines and `stated_floor` were not part of it.

## Extraction

One reader works per user, across every persona. Its state is four columns of the user's `engine.user_metadata` row: `views_read_through` (the cursor, a timestamp), `views_claimed_at` (the run in flight), `views_failures` (failed runs in a row) and `views_presses_after` (when the owner last deleted a view, `NULL` if never). Unread lines are counted from the cursor; no count is stored.

### What is read

A line is a `role = 'user'` row with non-blank text in any session of the user that is not archived: text, voice, group, and the messages of a date.

| Message | Read |
|---------|------|
| An action sent with typed text | Yes, as a line. |
| An action sent without text | No. A repeated one can reach the reader as a [button habit](#button-habits). |
| Text inside an action's own fields | No. |
| A question answered by product QA (before v3.4) | No. |
| An image-edit instruction (`metadata.image_edit = true`) | No. |
| A line in an archived session | No. |

Migration `0106` sets `metadata.image_edit` on the stored instructions: the user rows that quote a message and have no `client_msg_id`.

### When it runs

- **Inline.** The last step of the post-processing of a 1:1 text turn and of a group turn. When `batch_lines` lines are unread, it makes one run. It is off the reply path.
- **Idle.** A sweeper wakes every `VIEW_EXTRACTION_TICK_SECS` and takes up to `VIEW_EXTRACTION_BATCH` users who have been idle for `idle_secs`, have been active since their cursor, and hold at least `idle_min_lines` unread lines. The longest idle come first, with one run each.

A voice turn, a turn she leaves unanswered and a message she sends on her own start no inline run. Lines from the first two wait for the user's next text or group turn, or for the sweeper.

A run reads the oldest `batch_lines` unread lines, and every further line that shares the last one's timestamp. A user whose history is older than the task is therefore **read from the beginning**, one batch per trigger, until the cursor catches up.

### What the reader sees

`filter_prompt` is the system message. The engine builds one user message, here with invented lines:

```
【已有观念】
1 [love] 用户在亲密关系里看重坦白
2 [life] 用户觉得工作只是谋生

【用户新打的字】
〔AI：你今天怎么这么晚才来？〕
[1] 2026-12-20 角色A 用户：加班，不过我不想拿这个当借口
〔AI：先别急，今天我想先聊聊天。〕
[2] 2026-12-20 角色A（AI 刚拒绝了用户） 用户：好，那我等你愿意的时候
〔AI：周末你真的会来吗？〕
[3] 2026-12-21 角色B 用户：答应了就要做到

【按钮习惯】
[4] 和 AI 舌吻：提出 12 次，分 5 天；AI 答应 9 次，没答应 3 次；没答应后在同一会话里又提出 2 次；最近 2026-12-20
```

- `【已有观念】` holds the user's stored views, numbered, oldest first, without their levels. `（还没有）` stands there when there are none.
- `【用户新打的字】` holds the lines, numbered, with the UTC date and a letter per persona that is only valid within the message.
- `〔AI：…〕` is the last thing said to the user in that session before the line, cut to `context_chars`. Every line whose previous reply differs gets one. Lines with no reply between them share it, before the first. It is context, not evidence.
- `（AI 刚拒绝了用户）` marks a line whose previous user message in that session, typed or pressed, was refused. In the example that message is a press between lines 1 and 2, which is not a line itself.
- `【按钮习惯】` continues the numbering of the lines. The block is absent when there is no habit.

### Button habits

A press of an action button without text is not a line, and one press says little. Repeated presses are counted into one line per action in fixed wording.

- **Counted actions:** `touch`, `lick`, `french_kiss`, `tease`, `ask_massage`, `strip`, `ask_strip`, `ask_wear` in `lingerie` or `sexy_pajamas`, `sex_together`, `body_wash_together`, `hot_tub_together`.
- **A habit** is at least 5 presses of one action on at least 2 UTC days, over every session of the user. Presses sent with text count too.
- **The window** starts 60 days back, or at the moment the owner last [deleted a view](#deleting-a-view-a-message-a-relationship), whichever is later. A press at or before that moment is not counted. The delete restarts the count of every habit of that user, not only of the one behind the view.
- Habits are counted again for every run within that window. The cursor does not apply to them.
- A habit whose presses all lie in archived sessions is not shown.
- An operation that cites a habit gets evidence on the first press of each persona and day, always `weak`, whatever strength the model gave. Presses alone never make a view `high`.

### Operations and checks

The reply is one JSON object:

```json
{"ops": [
  {"op": "support", "view": 1, "strength": "strong", "lines": [3]},
  {"op": "revise", "view": 2, "merge": null, "statement": "用户觉得工作只是谋生，但答应的事会做完", "strength": "weak", "lines": [1]},
  {"op": "oppose", "view": 1, "strength": "weak", "lines": [1]},
  {"op": "add", "category": "values", "statement": "用户看重说到做到", "strength": "stated", "lines": [3]}
]}
```

| Operation | Effect |
|-----------|--------|
| `support` | The cited lines are stored as supporting evidence of the view. |
| `oppose` | The cited lines are stored as opposing evidence. |
| `add` | A new view, with the cited lines as its support. |
| `revise` | The view gets a new statement, and the cited lines as support. With `merge`, the evidence of the named view moves to this one, except what rests on messages of an archived session, and the named view is deleted. |

Each operation is checked on its own. A bad one is dropped and counted under its reason; the others apply.

| Reason | Rejected when |
|--------|---------------|
| `unknown_op` | `op` is not one of the four. |
| `strength` | `strength` is not `weak`, `strong` or `stated`. |
| `lines` | `lines` is empty, or holds something that is not the number of a line or a habit. |
| `statement` | The statement of an `add` or a `revise` is blank, longer than `statement_max_chars`, or holds control characters. |
| `category` | The category of an `add` is not one of the seven. |
| `duplicate` | The sentence of an `add` is already held in that category. |
| `view` | The number names no stored view. |
| `merge` | The number names no stored view, or the view itself. |
| `full` | An `add` at `max_views` when no view may be evicted for it ([below](#operations-and-checks)). |

When one line is cited twice for one side of a view, the stronger strength stays. A line whose session was archived while the run was in flight becomes no evidence, and an `add` left with nothing to cite is not written. A `revise` whose cited lines all fell away is not applied either, nor is its `merge`.

**Eviction.** With `max_views` views on the list, an `add` has to find room, in this order:

1. The `low` or `past` view whose newest evidence is oldest is removed, whatever its category.
2. When every view is `mid` or `high`, the list is counted by category, views added earlier in the same reply included. If the category of the `add` holds at least two views fewer than the largest category, the largest gives up its view of the lowest level, and among those the one whose newest evidence is oldest. When several categories are the largest, the choice is made across all of them.
3. Otherwise the `add` is rejected as `full`.

"At least two fewer" means that after the exchange the smaller category is still not the larger, so two categories of nearly equal size do not evict each other in turn. The evidence of a removed view goes with it. A view added earlier in the same reply can be the one removed.

These checks cover form. Whether a sentence is a fair reading of the lines it cites is the model's judgement.

### Failures

A run fails when the call fails or times out, when the reply has no `ops` array, when the reply was cut for length (`finish_reason = "length"`), or when the writes fail. The cursor stays where it was, and the next trigger reads the batch again.

**The third failure in a row moves the cursor past the batch**, and the count restarts. Those lines were sent to the model in the failed runs and are not tried again.

The text of a reply that could not be used is kept nowhere. A warning in the log gives its length and `finish_reason`.

### One run per user

A run claims its user through `views_claimed_at` before it reads, so two triggers never work on one user at once. The claim is refreshed just before the model call, and one older than 600 seconds can be taken over. The writes, the cursor and the release are one transaction, made only while the run still holds its claim.

## Where views are read

### Chat prompt

Views stand first in the `[user_profile]` section, ahead of the shared memories:

```
他的观念（用来理解他；不要复述，也不要为了迎合而附和）：
- 用户看重说到做到
- 似乎：用户觉得工作只是谋生
```

Only `high` and `mid` views are sent. A `mid` view opens with `似乎：`. The views the turn may use are taken by category in turn: a first round takes the first view of every category, a second round the second, until no category has one left. Within a category, and among the views of one round, `high` comes before `mid`; within a level the newest evidence comes first, then the later created, then the larger id. The lines stand in the prompt in the order taken. They share a budget of `prompt_chars` characters. A line that does not fit is skipped and the next one is tried.

The request's `memory_scope` decides which set of categories a turn may use:

| `memory_scope` | Views |
|----------------|-------|
| `full` | Full |
| `neutral_and_relationship` (default) | Neutral |
| `relationship_only` | None |
| `neutral_only` | Neutral |
| `insights_only` | Full |
| `none` | None |

Within the set, `love` and `kink` also wait for the chemistry line of this relationship ([affinity-model.md](affinity-model.md)):

| Category | Set | Affinity |
|----------|-----|----------|
| `values`, `life`, `friendship`, `world`, `taste` | Neutral and Full | No gate |
| `love` | Full | Chemistry tier 2 |
| `kink` | Full | Chemistry tier 4 |

**By source and by chance (opt-in).** [`[tasks.view_extraction.injection]`](model-config.md#tasksview_extractioninjection--views-by-source-and-by-chance-opt-in) adds a condition before the lines are chosen and a roll after.

*The sources a view needs.* A view is eligible for a persona when that persona is one of its sources, or when it has at least `min_sources` of them.

- A source is a persona instance, or a group session, with evidence on the supporting side. It counts once, whatever the number of days. The opposing side adds none.
- A seat replying in a group session is among the sources of a view that session is a source of. In the same persona's 1:1 chat the session is a source like any other, and not the persona's own.
- A view that is not eligible takes no turn among the categories and no part of the budget.

*The roll.* Each line chosen for a turn is shown with a probability. Every line has a roll of its own, made anew for every reply in a text chat, a group seat's included, and every message she sends on her own, and once for a whole [voice call](#voice). A line that loses is left out and nothing takes its place. The probability is

```
min(1, base_max × i / 6 + lift_max × max(goodwill, 0))
```

where `i` counts the rungs of the chemistry line from the lowest, so the base rises in equal steps from `0` to `base_max`. A pair with no affinity row is on tier 1. With `base_max = 0.5`, the value in the example configuration:

| Chemistry tier | −2 | −1 | 1 | 2 | 3 | 4 | 5 |
|----------------|----|----|---|---|---|---|---|
| `i` | 0 | 1 | 2 | 3 | 4 | 5 | 6 |
| Base | 0 | 0.083 | 0.167 | 0.25 | 0.333 | 0.417 | 0.5 |

- `goodwill` is the relationship's [goodwill](affinity-model.md#goodwill). Below `0` it takes nothing off the base.
- When the lines chosen all lose, the prompt still does not say she has just met him. A user with no view to choose from, because none is eligible, reads as a user with no view.

Without the table a view reaches every persona the scope and the affinity admit it to, and every chosen line is shown.

A reply in the `emotional`, `erotic` or `drowsy` tone has no `[user_profile]` section and carries no views. A seat in a group reads views by its own affinity with the user. The judge that runs before the reply reads no views.

### Voice

The first turn of a voice session freezes the views into `chat_sessions.metadata.voice_bootstrap`: the ordered lines that turn's `memory_scope` admits, and the budget. With [`[tasks.view_extraction.injection]`](#chat-prompt) the roll is made here, once for the call: the lines chosen for that turn, from the views eligible for the call's persona, are rolled with that turn's chemistry tier and goodwill, and only those that win are frozen. The same snapshot holds the situation and health lines, the limits, the relationship's arc, the tail of the previous call's transcript, and her lingering effects and needs. Each turn of the call then sends those of the frozen views, under `[关于他]`, that its own `memory_scope` and the affinity at that moment admit, with no further roll. A snapshot frozen without the table is sent without a roll or a check of sources, also when the table is added during the call. The limits, the situation lines and the arc are not checked again: every later turn sends them as frozen, whatever its scope ([memory-layers.md](memory-layers.md#voice-turns)).

The frozen views do not follow later changes. A view revised or deleted during a call is still sent as it was frozen until the call ends. The copy stays in the session's metadata after the call, also when a view or a memory in it is deleted or the relationship is archived. Only an [erase](#erasure) removes it.

### The owner's list

`GET /v2/comp/user/{user_id}/views` lists the user's own views. The path's `user_id` must be the token's, else 403. Every level is listed, newest created first, in one response without paging:

```json
{
  "views": [
    {
      "id": "7d0f3c52-3c1e-4a7e-9a53-0f6f5a1c2b10",
      "category": "values",
      "statement": "用户看重说到做到",
      "level": "mid",
      "net": 2,
      "created_at": "2026-12-18T09:12:44.120331Z",
      "updated_at": "2026-12-21T21:40:03.518204Z",
      "scenes": [
        {"instance_id": "b2a1c9de-6f0e-4d0c-8a55-2f1f0c7e9d31", "session_id": null, "day": "2026-12-21", "strength": "strong", "stance": "support"},
        {"instance_id": null, "session_id": "4c8e7f10-91ab-4c6d-b0e2-6a7d3f5e8c02", "day": "2026-12-17", "strength": "weak", "stance": "support"}
      ]
    }
  ]
}
```

`scenes` holds every scene, newest day first, without the cap per persona, so `net` can be smaller than a count of the list. A scene in a group carries `session_id` in place of `instance_id`. `level` and `net` are both `null` when the configuration has no `[tasks.view_extraction]` section.

`DELETE /v2/comp/user/{user_id}/views/{view_id}` deletes one view; see [below](#deleting-a-view-a-message-a-relationship). Both routes are in [api-reference.md](api-reference.md#get-v2compuseruser_idviews).

## The bio

One short paragraph per user says what kind of person they are, for readers that have never met them. It is off unless the configuration has a [`[tasks.auto_bio]`](model-config.md#tasksauto_bio--a-short-bio-of-the-user-opt-in) section.

**What it is written from.** The newest 60 shared [memories](memory-layers.md), in the [recalled domains](memory-layers.md#recall) where the deployment lists them, and up to 40 views, the `high` ones before the `mid` ones. Limits, situation and health are never in it. Neither are `kink` views, unless the deployment names that category: a bio is one paragraph, and each of its readers gets all of it.

**It is written whole every time**, from the rows as they are. The model is not shown the previous text, so nothing the user deleted can come back out of it.

**When.** A sweeper looks at each user at most once a day, and asks the model only when the material or the prompt changed since the last one. A user with fewer than `min_sources` pieces (default 8) has no bio. A failed call keeps the old text and is tried again the next day.

**A delete clears it.** When the user deletes a shared memory or a view, the bio goes in the same transaction, and the next sweep writes a new one, usually within minutes. A text that was being written at that moment is thrown away.

**Who reads it.** The [world director](world-system.md#the-director-round), as background for choosing what would speak to this user, and a downstream service through [`GET /svc/v1/bios/changes`](api-reference.md#get-svcv1bioschanges). Chat replies do not read it.

It is stored on the user's `engine.user_metadata` row: `bio`, `bio_sources` (a digest of what it was written from), `bio_changed_at` (when it was last written or cleared) and `bio_tried_at` (the last look, which is also the claim of a run). An [erasure](#erasure) removes it with the row.

## Exports and deletions

`/svc/v1/*` is split into sub-trees, each with a secret and a header of its own:

| Secret | Header | Routes |
|--------|--------|--------|
| `VIEWS_EXPORT_SECRET` | `x-views-export-secret` | `GET /svc/v1/views/changes`, `GET /svc/v1/views/deletions`, `GET /svc/v1/bios/changes` |
| `INSIGHTS_EXPORT_SECRET` | `x-insights-export-secret` | `GET /svc/v1/memories/changes`, `GET /svc/v1/insights/deletions` |
| either of the two above | its own header | `GET /svc/v1/rows/deletions` |
| `USER_ERASE_SECRET` | `x-user-erase-secret` | `POST /svc/v1/users/{user_id}/erase` ([Erasure](#erasure)) |
| `GENOME_WRITE_SECRET` | `x-genome-write-secret` | [API reference](api-reference.md#post-svcv1genomes) |

A secret is trimmed, blank counts as unset, and fewer than 32 bytes refuses to boot. A sub-tree without a key answers 404 like any unknown path. On a mounted one, a missing or wrong secret is 403.

**`SUPER_SECRET` and `ADMIN_SECRET` open the views sub-tree as well.** A deployment that has either of them set serves the views routes with `VIEWS_EXPORT_SECRET` unset. The caller sends the master secret in the same header.

Views have a secret of their own because `world` holds political and religious positions. The export carries all seven categories and all four levels.

- **Views export.** `GET /svc/v1/views/changes` walks `user_views` by `(updated_at, id)`. A row carries `id`, `user_id`, `category`, `statement`, `level` and `updated_at`. The scenes and `net` stay inside the engine. `level` is `null` without the `[tasks.view_extraction]` section.
- **Memories export.** `GET /svc/v1/memories/changes` walks the extracted shared memories ([memory-layers.md](memory-layers.md)).
- **Bio export.** `GET /svc/v1/bios/changes` walks the [bios](#the-bio) by `(bio_changed_at, user_id)`; `bio: null` is a cleared one.
- **User erasures.** `GET /svc/v1/views/deletions` and `GET /svc/v1/insights/deletions` are one stream under two secrets: `{user_id, erased_at}` for every erased user. A mirror drops everything it holds for that user.
- **Row deletions.** `GET /svc/v1/rows/deletions` carries tombstones `{kind, id, deleted_at}`. A `view` one is written when its owner deletes a view and when the reader evicts one or merges it into another. A `memory` one is written when its owner deletes a memory, and was written by migration `0105` for each extracted memory it moved to the private layer or deleted. An erase and the archiving of a relationship write none. The stream is not filtered by secret. A mirror skips a `kind` it does not hold. For a kind it does hold it keeps every `id` as deleted, also one it has no row for, so that a page of changes fetched earlier cannot bring the row back.

**A mirror of views must honour both deletion streams.** The changes stream cannot report a row that is gone, and an erasure writes no row tombstones: it is announced on the user stream alone.

**An exported `level` can lag.** `updated_at` moves when a statement changes or evidence is added. It does not move when evidence goes, through a deleted message or an archived relationship, or when the level rule changes. The mirrored level then stays as it was until the view is next touched. The cure is to walk the stream again from the start. Do so after changing a threshold and after adding or removing the task section. The prompt and the owner's list compute the level as they read and do not lag.

`updated_at` is the start of the writing transaction, so a resuming poller starts a few seconds before the last row it saw. Paging and shapes are in [api-reference.md](api-reference.md#service-endpoints).

## Deleting a view, a message, a relationship

| What goes | The evidence | The view |
|-----------|--------------|----------|
| The owner deletes a view | Deleted with it | Deleted. A `view` tombstone is written. |
| A message is deleted | The message's evidence goes | Stays |
| A relationship is archived | The evidence of its sessions goes | **Stays** |
| A group is dissolved | **Stays, and keeps counting** | Stays |
| The user is [erased](#erasure) | Deleted with the views | Deleted. The user's own tombstone is written, and none per view. |

**Deleting a view** answers `204`, or `404` for an id that is not a view of this user, one already deleted included. The chat lines behind it stay. The delete also stamps `views_presses_after`, which restarts the count of [button habits](#button-habits). An eviction, a merge, an archive and a deleted message do not.

| After the delete | Can it bring the view back? |
|---|---|
| Lines typed after the delete | Yes |
| Lines typed before the delete and not read yet | Yes. They are still read. |
| Presses made after the delete | Yes, once there are enough of them to make a habit. |
| Lines already read | No. The cursor does not move back. |
| Presses made before the delete | No. They are not counted again. The exception is a run already under way when the owner deletes: it has read the older presses and can still apply what it built from them. |

A view that comes back is a new row with a new id. A voice call in progress keeps sending the deleted view until it ends ([Voice](#voice)). The deleted sentence also stays in the metadata of every voice session that froze it, finished ones included, until the user is erased.

**Archiving a relationship does not remove what was learned in it.** The prompt and the owner's list compute their levels from the evidence that is left. The sentence stays: a view that rested on that relationship alone is listed as `past` (with `level` and `net` `null` when the task is not configured) and enters no prompt assembled from then on; a voice call in progress keeps what it froze. It remains in the owner's list and in the export until the owner deletes it, it is evicted or merged away, or the user is erased. New evidence can raise its level again. A view that other personas support stays in use at whatever level they give it. Evidence on the lines of a group session is not touched by archiving a relationship.

**Dissolving a group is not the same as archiving a relationship.** `DELETE /v2/comp/group/{group_id}` only marks the group's session as archived. The evidence its lines gave stays, and the levels stay as they were. Its lines that had not been read yet are never read. That evidence goes when the group's messages are deleted. A merge does not carry it over, since a merge leaves behind what rests on messages of an archived session: when the view it supports is merged into another, it goes with that view.

Neither a deleted message nor an archive moves `updated_at`, so an [exported level](#exports-and-deletions) lags in both cases.

## Erasure

`POST /svc/v1/users/{user_id}/erase`, mounted only under `USER_ERASE_SECRET` or `SUPER_SECRET`, deletes the derived tables listed below, blanks the content of the audit and state rows listed after them, and leaves the rest to the caller ([what it leaves](#what-an-erase-leaves)). It is separate from the export secrets so that erasure works on a deployment that never enables an export. One call runs in two transactions: the tombstone first, committed on its own, then the deletes, the blanks, and the move of `erased_at`.

**Deleted** (rows removed):

| Table | Scope |
|-------|-------|
| `user_metadata` (the user's [fame](affinity-model.md#fame), their [bio](#the-bio) and the views reader's state; first, because this delete waits for a views run that is writing), `user_views` (the evidence goes with its view) | `user_id` |
| `companion_memories` | `user_id` (shared and private layers) |
| `world_memories`, `world_states`, `world_enrollments`, `world_posts` (comments go with their post), `persona_story_insights`, `persona_story_memories`, `persona_story_events` | `owner_uid` |
| `persona_philia_events`, `persona_philias`, `persona_friths` ([relations between her personas](world-system.md#relations-between-personas)) | the user's persona instances |
| `chat_scene_state` (her stored place and outfit) | the user's persona instances (`persona_instances.owner_uid`) |
| `persona_event_beats`, then `persona_event_scripts` ([the scripts of her events](life-events-needs.md#the-script-of-an-event)) | the events of the user's persona instances |
| `relationship_scan_state` (first of the four: the relationship scan's writes check it under a row lock, so a write in flight lands before the deletes that remove it, and a later one writes nothing), `relationship_episodes`, `relationship_arcs`, `relationship_journal` | the user's persona instances |

**Blanked** (rows kept with ids and timestamps, content cleared):

| Table | Cleared |
|-------|---------|
| `companion_decision_events` | `payload` |
| `chat_images_events` | `inputs`, `subject`, `caption`, `composed_prompt`, `last_failure` |
| `chat_vision_events` | `vision`, `image_url`, `last_failure` |
| `chat_video_events` | `inputs`, `prompt`, `last_failure` (scoped through the messages of the user's sessions) |
| `chat_scene_events` | `scene`, `payload` (scoped through the user's persona instances); the row keeps its failure columns |
| `companion_affinity` | `feeling_clause`, `feeling_clause_at`; the numbers are the relationship, not the person |
| `companion_affinity_events` | `context` |
| `chat_sessions` | The `voice_bootstrap` key of `metadata`: the snapshot a voice session froze, with views, situation lines, limits, the relationship's arc, the tail of the previous call's transcript, and her lingering effects and needs. The rest of the row stays. |

**Written:** an upsert into `engine.user_erasures (user_id, erased_at)`, which feeds both user-erasure routes and marks the user as gone (below).

The response is `{user_id, erased_at, deleted: {table: n}, blanked: {table: n}}`; every table above is listed, with 0 when it had nothing to do. `blanked` counts only rows that still carried content.

- **Idempotent.** A repeat reports what it still found, 0 everywhere when nothing is left, and moves `erased_at` forward, which re-announces the erasure on the deletion streams for a mirror that missed the first.
- **Order.** Call it **before** deleting the user's sessions or persona instances. The scene state, the relations between personas and the relationship scan's tables key on the instance alone, so they are reachable only while the instance row exists.
- **The erasure holds.** A user in `engine.user_erasures` is gone. From the first call on, the engine writes no view, memory, relationship scan, fame, stored place, stored outfit, event script or voice bootstrap for that user and creates no affinity row, and the two backfills (`backfill-dreaming`, `backfill-views`) leave their chat history unread. A deployment that keeps the chat history therefore does not get the erased data back, whenever a backfill or a sweeper next runs. A turn the user still sends is answered; its post-processing derives nothing and makes no model call. A voice turn is answered from the bootstrap it built in memory, which is not stored. That turn's audit rows (`companion_decision_events`, the scene director's `chat_scene_events` row, the image and vision events) are written as for any turn, and a repeat call blanks them. What the turn writes on its own message row, such as the description of a picture the user sends when `[tasks.chat_vision]` is configured, is chat history and [stays](#what-an-erase-leaves). A scene secretary or an event scriptwriter whose chain was running when the tombstone committed writes no row. The [video prompt routes](api-reference.md#post-v2compsessionsession_idmessagemessage_idvideocompose) start no job for an erased user (`404`), and a job that was running does not close its row.
- **Permanent.** No route undoes an erasure. Readmitting a user is an operator deleting their row from `engine.user_erasures`. The user is then read like a new one: with `[tasks.view_extraction]` present, whatever chat history was kept is read from the beginning.
- **Writes in flight.** A guarded write that holds its session lock finishes before the deletes, which then take what it left. A views run in flight cannot write a view back: it writes only while the user's `user_metadata` row carries its claim, and the erase deletes that row before the views. A voice turn that reaches the write of its bootstrap after the tombstone stores none. What stays open is one statement wide: a write whose check began just before the tombstone committed. Stopping the user's traffic first avoids it, and a repeat call removes what it wrote; nothing can write more.
- **A failed call.** If a call fails after its first transaction, the tombstone is already in place: repeat the call to complete the erasure.

### What an erase leaves

The erase does not touch these tables. Some of them hold text. Most go by their foreign keys when the caller deletes the session, the message or the persona instance they hang from, which it does after the erase.

| Table | Holds | Goes when |
|-------|-------|-----------|
| `chat_sessions` (apart from the `voice_bootstrap` key) | The session and its metadata | The caller deletes it, or its persona instance |
| `chat_session_members` | Which member sessions a group seats: two session ids and `joined_at`, no text | Either session is deleted |
| `chat_messages` | The chat history, with what a turn wrote on the row, such as the description of a picture the user sent | The caller deletes it, or its session |
| `activities` | A date, with its `place` and `content` | Its session is deleted |
| `life_choices` | What she asked, and how it ended | Its session is deleted |
| `chat_turn_queue` | A queued turn, with its request in `params` | Its session or its user message is deleted |
| `chat_message_reactions` | Reactions to a message | Its message is deleted |
| `persona_instances` | The user's persona instances | The caller deletes it |
| `persona_events` | Her life events, without their scripts | Her instance is deleted. Deleting a session or a message only clears the pointer. |
| `persona_instance_items` | Her items and clothes, with their names | Her instance is deleted. Deleting the message only clears the pointer. |
| `world_worldviews` | The owner's own worldview text | The caller deletes it. It has no foreign key, and the engine only reads it. |
| `llm_generations` | Model, usage and timing of each call, no text | Never. Deleting its session clears `session_id`. |
| `relationship_scan_events`, `view_extraction_events` | Counts and ids | Never. A pointer to a session, message or instance is cleared when that target is deleted; `generation_id` stays. |
| `row_deletions` | Ids of deleted rows | Never |

## Audit

`engine.view_extraction_events` holds one row per extraction call.

| Column | Meaning |
|--------|---------|
| `run_id` | The run. |
| `kind` | `run` (inline or idle) or `backfill`. |
| `status` | `ok` (at least one operation passed), `empty` (none did), `parse_error` (no usable `ops`, or a reply cut for length), `failed` (the call or the writes failed). |
| `first_message_id`, `last_message_id` | The first and last line of the batch. `ON DELETE SET NULL`. |
| `lines` | Lines in the batch. |
| `applied` | Operations that passed the checks, counted by `op`. |
| `rejected` | Operations dropped, counted by reason. |
| `evicted` | Views evicted. |
| `generation_id` | Join key into `engine.llm_generations`, `ON DELETE SET NULL`. `NULL` when no response arrived. |
| `created_at` | When the row was written. |

The table has no user column and no text; a row leads to its user through its first and last message, or through the session of its generation. The call is recorded in `llm_generations` as task `view_extraction`:

```sql
SELECT e.created_at, e.kind, e.status, e.lines, e.applied, e.rejected, e.evicted,
       g.model, g.usage
FROM engine.view_extraction_events e
JOIN engine.chat_messages m ON m.id = e.last_message_id
JOIN engine.chat_sessions s ON s.id = m.session_id
LEFT JOIN engine.llm_generations g ON g.generation_id = e.generation_id
WHERE s.user_id = $1
ORDER BY e.created_at DESC;
```

See [llm-audit.md](llm-audit.md#reading-it).

## Configuration

`[tasks.view_extraction]` turns the reader on. **The engine has no default for any key in this table.** With the section present, `filter_prompt` and every other key but `only_users` and `injection` is required, and boot is refused with the name of the first one missing or out of range. The model, its fallback, temperature, `max_tokens` and `timeout_secs` are set as on any task ([model-config.md](model-config.md#task-names)).

The example values are starting points. Those marked "replayed" were run on a production deployment's history as one set; the others were not tested that way.

| Key | Example | Replayed | Meaning |
|-----|---------|----------|---------|
| `filter_prompt` | see the file | | The system message. A blank one refuses boot. |
| `batch_lines` | `60` | yes | Lines read by one call, and the unread lines that start an inline run. At least 1. |
| `max_views` | `99` | no | The most views a user's list holds. At least 1. |
| `statement_max_chars` | `60` | yes | The longest statement accepted, in characters. At least 1. The example prompt names the same number. |
| `scenes_per_persona` | `2` | yes | The most scenes one persona adds to each side of a view. At least 1. |
| `mid_from` | `2` | yes | The net from which a view is `mid`. At least 1. |
| `high_from` | `4` | yes | The net from which a view can be `high`. At least `mid_from`. |
| `high_strong_share` | `0.5` | yes | The share of supporting scenes that must be strong for `high`. Above 0, at most 1. |
| `stated_floor` | `"mid"` | no | The lowest level of a view with a supporting `stated` scene and a net of at least 1: `low`, `mid` or `high`. |
| `context_chars` | `60` | no | Characters shown of the persona's previous line. |
| `idle_secs` | `86400` | no | Seconds without activity before the sweeper reads a user. At least 1. |
| `idle_min_lines` | `20` | no | Unread lines the sweeper needs. At least 1, at most `batch_lines`. |
| `prompt_chars` | `400` | no | Budget of the views in a chat prompt, in characters. At least `statement_max_chars` + 5. |
| `only_users` | unset | | Optional list of user ids. Only these users are read. |
| `injection` | unset | | Optional table: the sources a view needs and the chance a line is shown ([model-config.md](model-config.md#tasksview_extractioninjection--views-by-source-and-by-chance-opt-in)). |

`only_users` limits the reading and nothing else: views already stored still enter prompts and are still listed. A misspelled key is ignored like any unknown key, so with `only_users` misspelled everybody is read, and boot does not log the resolved settings. `eros-engine backfill-views --dry-run` prints how many users would be read, without calling a model; check that number before starting `serve`.

The example configuration has this section live. A deployment that runs on it as shipped starts reading every user's history.

To stop all reading, remove the section. The stored views stay, are listed and exported with `level` `null`, and enter no prompt.

These variables set the sweeper:

| Variable | Default | Effect |
|----------|---------|--------|
| `VIEW_EXTRACTION_DISABLED` | unset | `1` or `true` stops **the sweeper only**. The inline run after a turn still happens. |
| `VIEW_EXTRACTION_TICK_SECS` | `300` | Seconds between sweeps. `0` also stops the sweeper. |
| `VIEW_EXTRACTION_BATCH` | `20` | Users per sweep, at least 1. |

## Backfill

```
eros-engine backfill-views [--user UUID]... [--dry-run] [--skip-history]
```

The subcommand handles the history a deployment already has when it adds the section. It needs the current schema and the section in its configuration. `serve` never starts it, and it does not read `VIEW_EXTRACTION_DISABLED`.

| Command | What it does | Model calls |
|---------|--------------|-------------|
| `backfill-views --dry-run` | Prints totals: `users: N; unread lines: N; calls: N (at most N for one user)`. | None |
| `backfill-views` | Reads each user batch by batch until less than a full batch is left, and makes at most the calls it planned at the start. | **Paid**, one per batch |
| `backfill-views --skip-history` | Moves the cursor to the present and reads nothing. Of the typed lines, only later ones are read; [button habits](#button-habits) have a window of their own, which the cursor does not touch. | None |
| `backfill-views --skip-history --dry-run` | Prints how many users' cursors would move. | None |

- To keep the history unread, run `--skip-history` before `serve` starts with the section in place.
- `--dry-run` and `--skip-history` need no API key.
- `--user` limits a run to the users named and can be repeated. One that is not in `only_users` is named on stderr and left out.
- A run takes the same claim as the live reader. A user who is being read at that moment is left to the next run, and a failed batch stops that user until the next run.
- An unknown flag, or a configuration without the section, exits with status 2.

## Known limits

- **A view crosses personas.** What the user shows to one persona shapes how the others treat them, within the scope and affinity gates and [the sources a view needs](#chat-prompt) where a deployment sets them. The owner's list shows which personas each view rests on.
- **What a view may contain is up to the deployment's prompt.** The example prompt asks for no occupation, education, family, home or property and no inference from them. The engine does not check a statement for its content.
- A view can be wrong. The engine counts how often a reading recurs, not whether it is true.
- The third failure in a row moves the cursor past a batch, and its lines are not tried again.
- `duplicate` compares exact sentences. The same view in other words becomes a second view unless the model supports or merges the first.
- An archived relationship leaves its sentences on the list. A dissolved group leaves its evidence too.
- An exported `level` lags after evidence goes and after a change of the rule, until the mirror walks the stream again.
- One trigger makes one run, so a long history catches up slowly without a backfill.
- A voice call keeps the views its first turn froze until it ends. Deleting a view does not reach a call in progress.
- A deleted view can come back from lines that were typed before the delete and had not been read yet.

## Source

- `crates/eros-engine-core/src/views.rs` — the vocabulary, `confidence`, `check`
- `crates/eros-engine-core/src/scope.rs` — `memory_scope` and the affinity gate
- `crates/eros-engine-core/src/chance.rs` — the probability a line is shown with
- `crates/eros-engine-store/src/user_view.rs` — `UserViewRepo`: lines, claim, cursor, writes, reads
- `crates/eros-engine-store/src/session_archive.rs` — what an archive does to evidence
- `crates/eros-engine-store/src/erasure.rs` — `erase_user`, the deleted and blanked table lists, the user-erasure stream
- `crates/eros-engine-store/src/row_deletion.rs` — `engine.row_deletions`, the row-deletion stream
- `crates/eros-engine-llm/src/model_config.rs` — `ViewSettings`, the boot checks of the section
- `crates/eros-engine-server/src/pipeline/view_extraction.rs` — the run, the inline trigger, the sweeper
- `crates/eros-engine-server/src/pipeline/press_habits.rs` — the counted actions, the window and the threshold
- `crates/eros-engine-server/src/view_context.rs` — the lines of a chat prompt, their budget, the sources and the roll
- `crates/eros-engine-server/src/pipeline/voice.rs` — the voice bootstrap
- `crates/eros-engine-server/src/routes/user_rows.rs` — the owner's list and delete
- `crates/eros-engine-server/src/routes/svc.rs` — the `/svc/v1/*` sub-trees
- `crates/eros-engine-server/src/backfill.rs` — `backfill-views`
- `crates/eros-engine-store/src/chat.rs` — `set_voice_bootstrap`, `action_presses`
- `crates/eros-engine-store/migrations/0000_baseline.sql`: `user_views`, `view_extraction_events` and the `views_*` columns of `user_metadata`; `0111_user_bio.sql`: the bio columns
- `examples/model_config.d/views.toml` — `[tasks.view_extraction]`
- Design: [2026-12-24-insight-3-0-views-design.md](superpowers/specs/2026-12-24-insight-3-0-views-design.md); the sources a view needs and the roll: [2026-12-26-injection-by-chance-and-view-sources-design.md](superpowers/specs/2026-12-26-injection-by-chance-and-view-sources-design.md); the order of the lines in a prompt and room on a full list: [2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md](superpowers/specs/2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md)
