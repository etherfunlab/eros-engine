# The scene director and the scene secretary — Design

- **Date:** 2026-12-03
- **Status:** Approved
- **Type:** Engine change. One migration: a table (`engine.chat_scene_events`).
  Config, additive: two tasks (`[tasks.pde_scene]`,
  `[tasks.scene_extraction]`). Prompt, additive: one line under the reply
  prompt's `[now]`, one section in the composer's and the wardrobe steward's
  payloads. Audit, additive: one key in `chat_images_events.inputs`. No new
  route, frame, action, event kind or card key. With both tasks unset,
  nothing changes.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-11-28-wardrobe-steward-design.md` (a sibling task of
  the judge, its resolver, its fail-open chain, the 45-minute carried line,
  the upper bound on a turn's reads; §1 of that design states the
  one-reader rule this design makes an exception to),
  `2026-10-15-life-events-v2-design.md` §8.2 (the events lines the reply and
  the judge read), `2026-11-20-together-actions-state-in-picture-and-genome-routes-design.md`
  §7 (the composer's `[此刻状态]`), `2026-09-02-echo-cancellation-plus`
  §4.5 (the `[character_state]` lines read from `character_insights`),
  `2026-11-12-activity-sub-session-design.md` §5.2 (a date's own place).

## 1. Intent

Nothing in the engine holds where she is. Each reader guesses it from what
it happens to be shown:

- the reply prompt reads the labels of the events under way (`正在经历`)
  and the history, and is free to say she is working late;
- the event draw is dice over needs, tier, card traits and event history;
  it does not read the conversation, so it draws `shopping` a minute after
  she said she was at the office;
- an accepted together action places a foreground event whose label joins
  the others;
- the image composer reads the same labels (`[此刻状态]`) and the recent
  transcript (`[最近场景]`).

So a turn where she said she was working late, an event says she is
shopping, and the user sends "hike together" produces a reply and a
picture that each pick their own place.

An earlier attempt had the character-insight extractor write `location`
and `current_situation`, read back into the reply prompt's
`[character_state]`. It did not work: a prompt that extracts facts does
not also keep a role-play scene well, the columns are only ever
overwritten and never lapse, they carry no time of their own, and only
the text reply reads them. *(Owner's account.)*

This design gives the scene two tasks of its own:

- **The scene director** (`pde_scene`), a sibling of the judge and of the
  wardrobe steward. Before the reply, it reads where she was last, what is
  under way, the time, the user's action and the recent conversation, and
  says where she is in this turn. Its answer goes to this turn's reply and
  this turn's picture.
- **The scene secretary** (`scene_extraction`), a sibling of the affinity
  evaluation. After the reply, it writes down where she now is, for the
  next turn's director.

The division of work before the reply: the judge decides whether an action
is accepted and how she responds; the steward decides what she wears; the
director decides where she is. *(Owner's ruling.)*

## 2. Goals, non-goals, anti-goals

**Goals.**

- A task `[tasks.pde_scene]` that, when set, decides the scene of every
  1:1 chat turn, called at the same time as the judge (§4).
  *(Owner's ruling.)*
- Its answer has two parts, where she is now and where an accepted action
  takes her; the engine takes one by the judge's verdict (§4.4).
  *(Owner's ruling.)*
- The turn's scene reaches the reply prompt, the image composer and the
  wardrobe steward of that same turn (§5). *(Owner's ruling for the first
  two; the steward reading it follows from its ruling that the steward
  stays where it is and gains the scene as an input.)*
- A task `[tasks.scene_extraction]` that, when set, records after each 1:1
  chat turn where she is (§6). *(Owner's ruling.)*
- A table `engine.chat_scene_events` holding one row per call of either
  task; the newest secretary row is where she is (§7).
  *(Owner's ruling, the name included.)*
- The messages she sends on her own carry the secretary's last note, so
  she can bridge from it (§8). *(Owner's ruling: the event draw stays
  dice, and the event message bridges.)*
- With the director on, the reply prompt no longer renders
  `character_insights.location` and `current_situation` (§9).
  *(Owner's ruling.)*
- With both tasks unset, today's behaviour exactly.

**Non-goals.**

- Any change to the event draw. It stays dice and does not read the scene.
  *(Owner's ruling.)*
- The scene in the judge's context, on any turn: neither the director's
  answer (they run together) nor the secretary's note. A judge that knows
  she is at work refuses actions it accepts today.
- The wardrobe steward's timing. It stays after the judge, on a turn that
  draws a picture. *(Owner's ruling.)*
- Group chat. Each member is somewhere of her own; a director there is a
  call per member per turn.
- A date's own session. The date carries its place (`约会` line).
- The voice turn, the standalone compose endpoint, the image-edit endpoint.
- A scene for the picture of a message she sends on her own. The event's
  own label is that picture's scene, as today.
- A card key for her places.
- Stopping the character-insight chain from writing `location` and
  `current_situation`. The columns, the profile route and the history
  window's fill count are untouched; a deployment may take the two fields
  out of its extraction prompt.
- A configurable carried window. It is the wardrobe's constant.

**Anti-goals.**

- A second store of where she is. The secretary's rows are the only one;
  nothing copies the note into a column of another table.
- A scene that sticks: a note carried into a prompt past its window, or
  renewed by anything but a new secretary row.
- A director call that the turn waits on when it ends without a reply or a
  picture (a ghost).
- A reply held up by the director beyond one filter deadline.
- The secretary on the reply path.

## 3. Approaches

The two tasks, their places before and after the reply, and what each is
for are the owner's design. What was open:

**Where the note is kept.**

1. **A table of its own** *(taken; owner's ruling)*. One row per call,
   with the message, the session and the time. The newest secretary row
   of the persona instance is where she is. The same shape as
   `chat_images_events` and `character_insights_events`.
2. The assistant message's `metadata`. No new table, and a deleted
   message takes its scene with it; but it rewrites a message row from a
   detached task, and "the newest note of this instance, in any session"
   becomes a scan over JSON. Rejected.
3. `character_insights.location`. No time of its own, no history, and the
   insight chain writes the same column. Rejected.

**The action not yet judged.** The director runs beside the judge, so it
does not know whether the user's action is accepted.

1. **Two parts in one answer** *(taken; owner's ruling)*. The director
   writes where she is now and where an accepted action takes her; the
   engine picks by the verdict. The calls stay parallel.
2. The director after the judge on an action turn. One part, but every
   action turn waits one more call. Rejected.
3. The director decides only where she is before the action; where an
   accepted action goes is left to the action's label, as today. The
   place before and the action after then sit side by side with nothing
   reconciling them. Rejected.

**The events.** Whether the draw should avoid kinds that do not fit where
she is.

1. **The draw stays dice; the event message bridges** *(taken; owner's
   ruling)*. Her event message reads the secretary's note and connects the
   two herself; the next turn's director settles the scene.
2. The secretary also writes a place class and the draw excludes kinds
   that do not fit it. A class vocabulary and a classification of every
   kind, to narrow something not yet measured. Rejected.

**The one-reader rule.** The wardrobe design ruled that a task called in a
turn feeds that turn's chat or that turn's picture, never both. The
director is an exception by purpose: agreeing the reply and the picture
of one turn is what it is for. *(My reading, stated to the owner.)*

## 4. The director

### 4.1 The task

`[tasks.pde_scene]`, declared and resolved as `pde_wardrobe` is: `model`,
`fallback`, `retry_depth`, `temperature`, `max_tokens`, the sampling
knobs, a plain `filter_prompt`. No tiers.

- **On** when the block is present and its `filter_prompt` is not blank.
  It does not depend on the judge, the composer or the secretary. Without
  the secretary it has no last place to read and works from the
  conversation alone.
- **The director being on is the one switch** for everything a prompt
  gains or loses in this design (§5, §8, §9).

The task name joins the engine's list of known task names.

### 4.2 When it is called

On a 1:1 chat turn that answers a user message, outside a date's session.
It is started where the judge's context is built, once the rule-decided
outcomes are known (the habit roll, the rule-outs, the taste roll), and
runs while the judge runs. A turn with the judge unset starts it at the
same point.

It is joined once the turn's plan is settled and before the reply prompt
is built or the picture entrance is started. A turn that ends before that
point (a ghost, an error) drops the call unjoined, which aborts it; no
row is written for it.

**One deadline.** The whole chain, every attempt of it, runs under one
`FILTER_TIMEOUT` from its start. At the deadline the director has no
answer (§4.5). The reply is never held longer than that for it.

Each answered attempt is recorded in `engine.llm_generations` under the
task name `pde_scene`.

The shared transcript the judge, the input filter and the composer read
is built on any turn the director runs, in addition to today's
conditions.

### 4.3 What it reads

System message: the `filter_prompt`. User message: these sections in this
order, each as the composer's payload writes its own (`[label]`, a
newline, the body, a blank line):

| Section | Body |
|---|---|
| `[角色]` | Her name, gender and age as the judge's `[角色人格]` head line gives them, and her world setting when the card names one |
| `[上次所在]` | The secretary's newest note and its age, `{scene}（{age}前）` (§7.2); `（无）` when there is none |
| `[此刻状态]` | The events under way at the turn, as the composer's `[此刻状态]` words them; the section is absent when none is |
| `[刚才]` | The reply prompt's `刚才` line, verbatim; absent when the reply has none |
| `[此刻时间]` | Her local date, weekday and time, as the steward's `[此刻时间]` |
| `[用户动作]` | The judge's `[用户动作]` line, verbatim, with the outcome a rule already decided; absent on a turn with no action |
| `[最近对话]` | The shared transcript; `（无）` when empty |
| `[用户最新消息]` | The user's message |

The age is in minutes under an hour and in the reply prompt's span
wording from there. The note has no cut-off here: an old note reads as
old, and the director has the time.

### 4.4 Its answer

A JSON object with two string fields:

- `now`: where she is and what she is doing as this turn begins, with the
  note, the events, the time and the conversation reconciled into one
  line.
- `after`: where she is if the user's action is accepted, when accepting
  it moves her. Empty or absent otherwise, and on a turn with no action.

Each is sanitized as the judge's prose is and trimmed. An answer whose
`now` is empty is no answer and the chain moves on.

**The turn's scene** is `after` when the plan's action response is an
accept and `after` is not empty; otherwise `now`. A rule-decided refusal
is in the director's payload already, so `after` is normally empty there;
the rule above holds either way.

### 4.5 Fail-open

A chain that ends without an answer, or the deadline, leaves the turn
with no scene from the director. The reply prompt then carries the
secretary's note under the carried rule of §8, if one is in its window;
the composer and the steward get no scene section. The turn is never
blocked.

The director's failed attempts are kept on its row (§7.1) and join the
turn's failures, so they reach the turn's `final` frame under the task
name `pde_scene`, as the steward's do.

## 5. Where the turn's scene goes

In the turn the director was called:

- **The reply prompt.** One line under `[now]`, the first of the event
  lines, before `正在经历`: `- 此刻所在：{scene}`. On a turn that sends
  only a picture there is no reply prompt and the line has no place.
- **The image composer.** A section `[此刻所在]` with the scene, right
  after `[此刻状态]` (after `[身体状态]` when that one is absent). The
  payload is byte-identical without a scene. `[此刻状态]` and
  `[最近场景]` are unchanged.
- **The wardrobe steward.** The same section, in the same place in its
  payload.

It goes nowhere else: not the judge, not the input or output filter, not
the affinity evaluation, not the insight chains.

The events lines stay as they are. A reply prompt can read both
`此刻所在` and `正在经历`; the director has seen the events and its line
is written to agree with them.

## 6. The secretary

### 6.1 The task

`[tasks.scene_extraction]`, declared and resolved as `pde_wardrobe` is. A
plain `filter_prompt`; no built-in prompt.

- **On** when the block is present and its `filter_prompt` is not blank.
  It does not depend on the director. Alone, it writes its rows and no
  prompt reads them: a deployment can turn it on first and look at what
  it writes.

### 6.2 When it is called

In the chat turn's post-process, beside the affinity evaluation and the
insight chains, under that task's own entry checks (a live session, a
user not erased). It runs on a 1:1 chat turn that produced a reply or a
picture, outside a date's session. It does not run for a group turn, a
message she sent on her own, or the image-edit endpoint's turn.

One attempt per model down the chain, each under 30 seconds, the affinity
evaluation's limit. Each answered attempt is recorded in
`engine.llm_generations` under the task name `scene_extraction`.

### 6.3 What it reads

| Section | Body |
|---|---|
| `[角色]` | As the director's |
| `[上次所在]` | As the director's, read with the same bound (§7.2): what the turn began from |
| `[本轮场景]` | The turn's scene (§4.4); `（无）` when the director is off or gave none |
| `[此刻状态]` | The events under way after the turn, an event the turn placed included; absent when none is |
| `[此刻时间]` | As the director's |
| `[用户消息]` | The user's message with its action marker, as the affinity evaluation reads it |
| `[她的回复]` | Her reply; on a turn that sent only a picture, the picture's caption |

### 6.4 Its answer

Plain text: one line saying where she is and what she is doing now that
the turn is over. No JSON. Sanitized and trimmed as the steward's answer
is; an empty result is no answer and the chain moves on.

A chain that ends without an answer writes its row with no scene (§7).
The last note then stays the newest one. The secretary's failed attempts
are kept on its row and reach no frame: the turn is over.

## 7. The rows

### 7.1 The table

`engine.chat_scene_events`, one row per call of either task that ran to
an end:

| Column | |
|---|---|
| `id` | `uuid`, primary key |
| `instance_id` | `uuid NOT NULL`. The row's attribution; no foreign key, as `character_insights_events.instance_id` has none |
| `session_id` | `uuid`, references `chat_sessions`, `ON DELETE SET NULL` |
| `message_id` | `uuid`, references `chat_messages`, `ON DELETE SET NULL`: the user message the turn answers, for either role |
| `role` | `text NOT NULL`: `director` or `secretary` |
| `status` | `text NOT NULL`: `ok`, or `exhausted` when the chain or the deadline gave no answer |
| `scene` | `text`: a director row's is the turn's scene; a secretary row's is her place after the turn. `NULL` without an answer |
| `payload` | `jsonb`: the request's sections as sent, the empty string for `（无）`; on a director row also `now`, `after` and `used` (`now` or `after`) |
| `generation_id` | `text`, references `llm_generations`, `ON DELETE SET NULL`: the answering attempt's, or the last attempt that answered |
| `llm_attempts`, `gateway_errors` | `jsonb`: the call's failed attempts, as `chat_images_events` and `companion_decision_events` keep theirs; `NULL` when none failed |
| `created_at` | `timestamptz NOT NULL DEFAULT now()` |

Indexes: `(instance_id, created_at DESC)` for the instance's rows;
the same key, partial to the rows that are notes (`role = 'secretary'`,
`status = 'ok'`, a non-empty `scene`), for the read of §7.2;
`session_id`, `message_id` and `generation_id` for their foreign keys.

The table has no `user_id`: the engine adds no column of outside
identity, and the instance attributes the row.

The director's row is written once the turn's scene is chosen, spawned
and not awaited. The secretary's row is written when its chain ends,
and only while the turn's session is still live, checked in the same
transaction as the insert: a session archived, or a user erased, while
the chain ran gets no fresh note. Both writes are fail-open: a failed
insert is warned.

**Erasure.** The table joins the rows an erasure blanks, by instance:
`scene` and `payload` are cleared, the row stays, and the two failure
columns are left as `chat_images_events`' are. A blanked row is not a
note.

**Archive.** An archived session's rows stay, as the other audit tables'
do, and are still read: where she is belongs to the persona instance,
across sessions, as the carried outfit does.

### 7.2 The read

One read gives the director's `[上次所在]`, the secretary's `[上次所在]`
and the carried line (§8).

- **The turn's moment** is the `sent_at` of the user message the turn
  answers, or the present for a message she sends on her own.
- **The read**: from `engine.chat_scene_events`, the newest row of this
  persona instance with `role = 'secretary'`, `status = 'ok'` and a
  `scene`, created before the turn's moment, in any session. It gives the
  scene and its `created_at`.

The upper bound keeps the read to earlier turns, and a later message the
queue ran first does not leak into an earlier turn.

The secretary of one turn may not have finished when the next turn
starts. That turn's director then reads the note before it, with its
age, and the conversation, which holds the turn in between. Accepted.

A failed read is warned and reads as no note.

## 8. The carried line

A reply prompt that has no scene from a director carries the secretary's
note instead, when all of these hold:

- the director is on;
- the read of §7.2 gives a note;
- the note was created within the carried window before the turn's
  moment. The window is the wardrobe's 45-minute constant, one value for
  both.

The line is `- 刚才所在：{scene}`, in the place of §5's line. It says
where she was, not where she is: the reply connects it to whatever
started since.

It applies to:

- the messages she sends on her own: an opening, an event message, a life
  choice, a cold-war message, a check-in. An event message drawn while
  the note says she is at the office reads `刚才所在` beside the event
  and bridges the two herself. *(Owner's ruling.)*
- a 1:1 chat turn whose director gave no answer (§4.5).

It does not apply to a group member's reply, a date turn, or the text
sent with an edited picture, and it reaches no composer and no steward.

No secretary call follows a message she sends on her own. The next chat
turn's director reads the note, the events and that message, and settles
the scene.

## 9. The character-insight lines

With the director on, the reply prompt's `[character_state]` does not
render `现在的状况` (`current_situation`) and `人在哪` (`location`), in
any reply prompt that renders them today. `在做的工作` and `提过的人`
are unchanged. *(Owner's ruling.)*

The switch is the deployment's, not the turn's: the two lines are absent
on turns the director is not called for as well, so no prompt holds a
place the director does not own.

Nothing else about `character_insights` changes: the chain writes the
columns, the profile route returns them, the history window counts them.

With the director off, the two lines render as today.

## 10. Audit

- `engine.chat_scene_events` holds each call's whole request and answer
  (§7.1), so a call can be replayed against another prompt.
- `chat_images_events.inputs` gains `place`: the composer's `[此刻所在]`
  as sent, the empty string when the section was absent. The steward's
  audit object needs nothing more: the row holds the section.
- The reply prompt's line is in the main reply's prompt log with the rest
  of the prompt. Neither task writes to the raw-prompt disk log.

## 11. Example prompts

Shipped commented out: the director after the `pde_wardrobe` block in
`examples/model_config.d/decision.toml`, the secretary in
`examples/model_config.d/affinity.toml`, and both in
`examples/model_config.toml`. The wording is a draft for the owner to
read; a deployment writes its own.

```toml
# ── 场景主管 (pde_scene) ───────────────────────────────────────────────────
# OPT-IN。配了 filter_prompt 就由它在每个 1:1 聊天轮决定角色此刻在哪，
# 与判官同时调用；结论进本轮的聊天提示词和画图提示词。
# 配了之后，[character_state] 不再带「现在的状况」「人在哪」两行。
#[tasks.pde_scene]
#model       = "anthropic/claude-haiku-4.5"
#temperature = 0.3
#max_tokens  = 200
#filter_prompt = """
#你是角色的"场景主管"。读她上次所在、此刻状态、时间、对方的动作和最近的对话,
#裁决她这一轮人在哪、在做什么。只输出 JSON:{"now":"…","after":"…"}。
#  now:这一轮开始时她所在的地方和正在做的事,一句话。
#    [上次所在] 括号里是多久之前:刚不久就沿用,隔得久了按 [此刻时间] 和她的作息重新定;
#    [此刻状态] 是正在发生的事,和 [上次所在] 对不上时,以正在发生的事为准,并把来龙去脉接上;
#    对话里她刚说过自己在哪,以对话为准。
#  after:只有 [用户动作] 存在、且答应之后她会换地方时才写——答应之后她在哪、在做什么;
#    其余情况留空字符串。写着"这次你不会答应"时留空。
#  纯描述,不写理由,不写对白,不写方括号小节名。
#"""
```

```toml
# ── 场景秘书 (scene_extraction) ────────────────────────────────────────────
# OPT-IN。配了 filter_prompt 就在每个 1:1 聊天轮结束后记下角色此刻在哪,
# 供下一轮的场景主管读取。
#[tasks.scene_extraction]
#model       = "anthropic/claude-haiku-4.5"
#temperature = 0.2
#max_tokens  = 120
#filter_prompt = """
#你是角色的"场景秘书"。读这一轮开始前她所在的地方、这一轮的场景、对方的消息和她的回复,
#记下这一轮结束后她人在哪、在做什么。只输出一句话:纯描述,不写理由,不写方括号小节名。
#  她的回复里说了去哪、到哪、在做什么,以她说的为准;
#  这一轮没有提到地点变化,就沿用 [本轮场景];[本轮场景] 写着（无）就沿用 [上次所在];
#  都没有就按对话能确定的写,确定不了就写"不确定"。
#"""
```

## 12. Tests

- The resolvers: each on with a prompt, off without the block or with a
  blank prompt; each independent of the other, of the judge and of the
  composer.
- A director request is sent on a 1:1 chat turn, with the judge on and
  with it unset; none on a date turn, a group turn, a message she sends
  on her own, the image-edit turn, or with the task off.
- The director's payload: each section present and in order; `[上次所在]`
  from an earlier secretary row with its age; `[用户动作]` carrying a
  rule-decided outcome; `（无）` and absent sections where a section has
  nothing.
- The turn's scene: `now` on a turn with no action; `after` on an
  accepted action with `after` set; `now` on a refused action, and on an
  accepted one whose `after` is empty.
- The scene reaches the reply prompt's `[now]` as `此刻所在` before
  `正在经历`, the composer's `[此刻所在]` and the steward's; the judge's
  context holds neither the scene nor the note. With the task off, the
  reply prompt, the composer's payload and the steward's are
  byte-identical to today's.
- A ghost turn awaits no director call and writes no row.
- Fail-open: an exhausted chain and an expired deadline both leave the
  turn with the carried line or none, no composer section, a director row
  with `status = 'exhausted'`, and the failures on the `final` frame.
- The secretary: runs after a 1:1 chat turn that produced a reply, and
  after one that sent only a picture; not on a date turn, a group turn,
  the image-edit turn, or for an erased user; its payload carries the
  turn's scene and the event the turn placed; its answer is the row's
  `scene`; an exhausted chain writes a row with no scene and the earlier
  note stays the newest.
- The read: the newest secretary `ok` row of the instance, in any
  session; a director row, an exhausted row and a blanked row are not
  notes; a row created after the turn's moment is not read.
- The carried line: an event message 10 minutes after a note carries
  `刚才所在`; at 46 minutes there is none; with the director off there is
  none; a 1:1 turn with a director answer carries `此刻所在` and no
  `刚才所在`.
- `[character_state]`: with the director on, `现在的状况` and `人在哪` are
  absent and `在做的工作` and `提过的人` are present, on a 1:1 turn and
  on a group member's reply; with it off, all four as today.
- Erasure blanks the table's `scene` and `payload` by instance and keeps
  the rows; a repeat call reports nothing left.
- `chat_images_events.inputs.place` holds the section as sent, and the
  empty string without one.

Timestamps in these tests are fixed and aligned to the microsecond.

No test asserts on the wording of the example prompts or on what a model
answers.

## 13. Order of work

1. Code, one PR: the two tasks and their resolvers, the director's call
   and join, the three readers of the turn's scene, the secretary in the
   post-process, the table's migration and its erasure entry, the read
   and the carried line, the two `[character_state]` lines, the audit
   key, the example config blocks.
2. Docs, a PR of their own after it: `model-config` (the two tasks, the
   `[now]` lines, the composer's and the steward's section, the two
   `[character_state]` lines), `llm-audit` (the table, the `inputs` key),
   `api-reference` (which character-insight fields the reply reads back),
   `deploying` (the migration before the image), the erasure document
   (the table), `byoc` (the rows keep her name, gender and age from the
   card), in both languages where a document has both.

## 14. Left to the builder

- How the turn's scene travels from the join to the reply prompt, the
  picture entrance and the post-process.
- The module layout; a `scene.rs` beside `wardrobe.rs` is the obvious
  one.
- How the director's JSON is requested and parsed, following the judge's
  lenient parsing.
- The migration's number (the next free one) and the names of its
  constraints and indexes.

## 15. Decisions

Owner's rulings:

- Two tasks: a director before the reply, at the judge's and the
  steward's level; a secretary after it, at the affinity evaluation's.
- The judge decides actions and the response, the steward the clothing,
  the director the scene.
- The director runs at the same time as the judge and writes two parts;
  the engine picks by the verdict.
- The event draw stays dice; the event message reads the secretary's note
  and bridges.
- The steward's timing is unchanged; it gains the scene as an input.
- The note is kept in a table of its own, `engine.chat_scene_events`.
- With the director on, the reply prompt drops `现在的状况` and `人在哪`.

My calls, open to the owner:

- The task names `pde_scene` and `scene_extraction`.
- Each is on with a `filter_prompt` of the deployment's own; neither
  depends on the other; the director being on is the one switch for every
  prompt change.
- The director's answer reaches this turn's reply and this turn's
  picture, an exception to the wardrobe design's one-reader rule.
- Neither the director's answer nor the secretary's note reaches the
  judge.
- The director is called on 1:1 chat turns only: not in a date's session,
  not in group chat, not for a message she sends on her own.
- The whole director chain runs under one `FILTER_TIMEOUT`.
- What each task reads (§4.3, §6.3), `[角色]` being her name, gender, age
  and world setting and no more of the card.
- The director's read of the note has no cut-off; the carried line uses
  the wardrobe's 45 minutes.
- The carried line is worded `刚才所在`, the director's `此刻所在`.
- A director without an answer falls back to the carried line; the
  composer and the steward then get no scene.
- The picture of a message she sends on her own gets no scene.
- The secretary does not run after a message she sends on her own, nor on
  the image-edit endpoint's turn.
- The two `[character_state]` lines are dropped deployment-wide while the
  director is on, group and date turns included.
- One table for both roles, attributed by `instance_id` with no foreign
  key and no `user_id`; erasure blanks it.
- Each row keeps its call's failed attempts (`llm_attempts`,
  `gateway_errors`).
- The audit key `inputs.place`.
- The wording of the example prompts (§11).
