# PDE 2.0 and Reasoning Readiness — Design

- **Date:** 2026-12-24
- **Status:** Approved by the owner, 2026-12-24. Ships in v3.3.
- **Type:** Pipeline, model-config and store change for v3.3. The judge's
  contract changes behind a switch whose default is the new contract.
  Breaking: `character_insights` is removed with its tasks and routes.
- **Owner:** enriquephl (sole dev)
- **Target:** `crates/eros-engine-core/src/{pde,drives,ghost}.rs`,
  `crates/eros-engine-server/src/pipeline/{stream,post_process,handlers,wardrobe,scene,reaction,activity}.rs`,
  `crates/eros-engine-server/src/{prompt,history_window}.rs`,
  `crates/eros-engine-llm/src/{model_config,openrouter}.rs`,
  `crates/eros-engine-store/src/{chat,generation,decision}.rs`, migrations,
  `examples/`, `docs/{model-config,deploying,llm-audit,ghost-mechanics}*.md`.
- **Builds on:** `2026-12-20-need-system-2-0-design.md` (the turn's state and
  the label), `2026-12-13-water-group-and-goodwill-design.md` and
  `2026-12-19-fame-design.md` (the rolls before the judge),
  `2026-12-14-tone-body-rules-and-reply-reasoning-design.md` (body rules),
  `2026-09-02-echo-cancellation-plus-design.md` (the history ladder).
- **Sibling designs of the same release:**
  `2026-12-24-insight-3-0-views-design.md`,
  `2026-12-24-memory-3-0-design.md`,
  `2026-12-24-v3-3-migration-baseline-design.md`.

## 1. Why

### 1.1 The judge thinks for a model that can think

The judge was built when the reply model had a small window and no
reasoning: another model read the chat first and handed over a mood and a
way to answer. That is now upside down. The judge runs without reasoning and
reads eight rows; the reply model can reason, and on most turns reads three
rows and the judge's paragraph. When the judge misreads the chat, the reply
model has nothing to correct it with.

Meanwhile the judge's real decisions were taken away one by one: tiers are
computed, clothing has a steward, places have a director, needs are computed,
and rolls on habit, taste, goodwill and fame settle many actions before it is
asked. On a production deployment, six in ten judged turns carried no action
and no picture, so nothing was left to rule on; `reply_mode` came back empty
in eight of ten; the judge never once chose silence. And a turn whose action
a rule or roll has already settled still calls the judge, then overwrites its
answer.

Terms used below: a **ruling** is something the engine must know before the
reply, because it changes the relationship, her state or whether a picture is
made. **Pre-reasoning** is another model deciding her mood and her way of
answering before the reply model writes. PDE 2.0 keeps rulings and drops
pre-reasoning.

### 1.2 Reasoning will not stay optional

Of the text models listed by one large router, the share that cannot turn
reasoning off went from about a fifth of those released in the first half of
2026 to about half of those released in its last quarter. A deployment that
cannot run with reasoning on cannot adopt new models. Every call before the
reply is one more wait in front of the user once it reasons, and several
calls have a hard-coded deadline that a reasoning model overruns, which
throws its answer away.

The rule for this design: **every task must work with reasoning on.** That is
not "every task reasons": where a model can turn it off and the task is
latency-sensitive, a deployment may.

### 1.3 A table that only sizes the history

`character_insights` was built to unlock facts about the persona over time
and later asked to keep her state. Neither happened: its columns are
overwritten and never expire, and place has belonged to the scene director
since. What it still does is decide how many rows of history the reply model
sees, by counting how many of its columns are filled. Two of its ten columns
reach the prompt, filled in a quarter and a sixth of relationships on a
production deployment, and its two calls are a fifth of all task calls there.

## 2. Goals, non-goals, anti-goals

Goals:

- No judge call on a turn that has nothing to rule on.
- The reply model reads the material and writes; no model thinks for it.
- Who settled an action is on record.
- Any LLM task can be given a deadline and a per-model request body.
- How long a call took to its first word is in the database.
- The history sent to the reply model is a config value.

Non-goals: the scene director and the wardrobe steward (unchanged, a later
step); the group director; proactive and app-open turns; widening the history
(a deployment's choice once it has measured repetition with reasoning on);
raising any tone's reasoning level; a turn-timing table.

It has failed if a persona who used to refuse starts agreeing because nobody
decided for her; if replies turn accommodating at low patience; or if a
deployment cannot return to the old contract by changing one line.

## 3. Decisions

Marked *(owner)* where the owner ruled; the rest is the author's call.

1. *(owner)* PDE 2.0 is the default and the old contract stays reachable by a
   switch for one release.
2. *(owner)* The judge does not read views. For `propose` and `break_up` it
   reads the relationship's arc and latest episodes.
3. *(owner)* The label on the user's message moves to a call after the reply;
   mood moves one turn later.
4. *(owner)* Silence on an ordinary turn is the engine's: the ghost score
   qualifies a turn, then a roll at a configured chance decides. The chance
   defaults to 0.
5. *(owner)* Whether to attach a picture to an ordinary turn stays a call
   before the reply, asking only that.
6. *(owner)* Call timing is two columns on the generation record, not a
   per-turn table.
7. *(owner)* `character_insights` is deleted in this release.
8. *(owner)* The reply's history is a config value whose default is three
   rows.
9. A settled action does not call the judge.
10. Who settled an action is stored beside the answer, on the user's row.
11. `product_qa` exists only under the old contract.

## 4. The turn under PDE 2.0

`[tasks.pde_decision] mode = "decisions"` (default) or `"legacy"`. Under
`legacy` the turn is today's, unchanged, including §4.5's label. The legacy
path is removed in v3.4.

```
user's message
  │
  ├─ rules and rolls (engine), in today's order
  ├─ silence: offline, goodwill, then the score roll on an ordinary turn
  │
  ├─ action not settled above ──────────→ judge: accept / refuse
  ├─ no action, a picture is possible ──→ judge: attach a picture?
  │
  ▼
reply model: persona, state, views, memory, history, the ruling's outcome
  │
  ▼
after the reply: label the user's message (one call, nobody waits)
```

### 4.1 Rules and rolls

Unchanged, in order: offline and goodwill silence; the give roll on habit;
the refusals by romance, together-rules, world, vehicle and period; the date
and status rules; the taste roll; the goodwill and fame roll. `propose` and
`break_up` are settled before the judge only by the status rule.

### 4.2 Silence

- The offline and goodwill rules are unchanged.
- On a text turn with no action, that she owes no reply and that goodwill did
  not just carry past her offline ghost, `ghost::decide` says whether the turn
  qualifies, as it does today with the judge off: a score above 0.65, or
  above 0.85 once the session has ghosted, with its vetoes (fewer than 10
  messages, two ghosts in a row, one within the hour). The score is a fixed
  threshold with no randomness of its own.
- A qualifying turn is then rolled against `[tasks.pde_decision]
  ghost_chance`, a probability, default 0. She stays silent only when the
  roll passes.
- `ghosting = false` on the task turns this off whatever the chance, as it
  turns ghosting off today.

With the default, an ordinary turn is never left unanswered by score, which
is what a deployment with the judge on sees today: the judge had the choice
and did not use it. A deployment sets the chance to get silence.

The mode applies with or without a judge prompt, so a deployment that runs
with the judge off stops going silent on the score at the default;
`ghost_chance = 1.0` restores it.

### 4.3 When the judge is called

| Turn | Judge |
|---|---|
| an action a rule or roll settled | not called |
| an action still open | asked accept or refuse |
| no action, picture possible, not forced by the caller | asked whether to attach one |
| no action, no picture possible | not called |
| a turn the engine left unanswered | not called |

"Picture possible" is `image_capability_available`. A deployment that offers
pictures on every turn therefore still waits for the judge on every ordinary
turn; the call asks one thing and reads a short prompt.

Reply schema, the same object in both cases:

```json
{"action_response": "accept" | "refuse" | null,
 "picture": {"alone": false, "image_ref": "…", "aspect_ratio": "…"} | null}
```

`picture: null` is no picture. `alone` chooses between a picture with a text
reply and a picture as the whole reply, the two answers the judge has today.
`image_ref` and `aspect_ratio` take today's values.

`read_at` on the user's row, which the judge's start stamps today, is stamped
at the same point of the turn whether or not the judge is called: after the
offline rule, before the score rule. A message she leaves unanswered by score
or goodwill is read; one that arrives while she is offline is not.

- The user payload keeps what the judge reads today (the persona brief, the
  relationship buckets and status, her state, the eight-row transcript, the
  action line) and ends with the question being asked. It no longer carries
  the product-QA lines.
- For `propose` and `break_up` it also carries the arc and the latest three
  episodes: two relationships at the same tier, one after a quarrel and one
  after a promise, should not get the same answer.
- The judge reads no views and no shared memory. Knowing that the user needs
  to lead would tilt it toward yielding, and a refusal would stop meaning
  anything. The reply model may know it: she can understand why he is upset
  and still refuse.
- A failed or timed-out call: an open action is accepted, as now; no picture
  is attached.
- On an action turn the judge is not asked about pictures. An accepted
  picture action still forces one, as now.

`filter_prompt` is the deployment's and must be rewritten for this contract;
the example prompt shrinks to the two questions. A deployment that keeps its
old prompt sets `mode = "legacy"`.

### 4.4 What the reply model no longer gets

| Old output | Under 2.0 |
|---|---|
| `inner_state` | gone; `[inner_state]` is not rendered |
| `reply_mode` | gone; the engine's per-turn roll, which ran when it was empty, runs on every eligible turn |
| `clothing` | gone; with the wardrobe steward off nothing supplies it |
| `reason` | gone |
| `ghost` as a choice | gone (§4.2) |
| `product_qa` as a choice | gone; `chat_product_qa` is reachable only under `legacy` |

The outcome of a ruling reaches the reply model as it does now: a line
stating the result, with no mood and no wording attached. The rolls stay:
they supply randomness, which a model does not.

### 4.5 The label after the reply

`[tasks.turn_signal]`, absent by default: with no section there is no label,
and needs move with time and with the message itself.

- Runs in the post-reply join, beside the affinity evaluation. Reads the
  judge's eight-row transcript and the user's message; answers
  `{"signal": <label> | null}` with today's label set.
- The engine applies the label to the state stored on the user's row
  (`drives::apply_label`, the label part of `apply_turn` taken out on its
  own) and writes the state back.
- Before the reply, the turn's state is computed as now with no label, under
  the condition it has today (the judge task is configured).
- The section is read only under `mode = "decisions"`. Under `legacy` the
  judge labels and the section is ignored.
- If the user's next message is already stored when the label arrives, the
  label is dropped: that turn has read the state.
- A button-only turn, a turn whose user line is blank and a turn left
  unanswered are not labelled. The section does nothing without a judge
  prompt: no state is stored then.

So a cold message changes `[mood]` from the next turn on. The message is in
front of the reply model this turn; the label exists to carry the effect
forward.

### 4.6 Who settled it

`metadata.action` on the user's row gains `decided_by` beside `response`,
written in the same statement, under both modes:

`rule` · `habit_roll` · `period_roll` · `taste_roll` · `goodwill_roll` ·
`judge` · `default`

The first that holds in this order: rule, period, habit, taste, goodwill,
judge, default.

`default` is an acceptance with no judge answer (off, failed, timed out).

The decision-event row carries readings nothing else stores: the snapshot of
the inputs, the rolls and their chances, the per-turn roll. Under 2.0 it is
written for every turn that reaches §4.3, judge or not. A turn with no judge
call has `status = 'not_asked'`, a value migration 0104 adds to the column's
check, and no `generation_id`; a judged turn's payload is the short verdict.
A score ghost writes a `not_asked` row with action `ghost`, so the roll is on
record. Offline and goodwill ghosts write none, as now.

## 5. Per-model request bodies

`[[providers.<name>.body]]` rules gain `models`, a list of model ids. A rule
applies when the provider, `tasks`, `tones` and `models` all match; an empty
or absent list matches every model. The id compared is the bare one in the
request being sent (no `@provider` suffix), so a fallback attempt is matched as
itself.

Providers name their reasoning levels differently (the middle level is
`medium` on one model and `high` on another of the same provider), so a rule
scoped by task and tone alone cannot give each model its middle level.

## 6. Deadlines

`timeout_secs` is read on every LLM task. Defaults are today's values:

| Task | Default | Applies to |
|---|---|---|
| judge | 15 s | each attempt |
| scene director | 15 s | the whole chain |
| wardrobe steward, reaction, output rewrite, input filter, vision, image compose | 15 s | each attempt |
| scene secretary | 30 s | each attempt |
| affinity evaluation, feeling summary | 30 s | the chain |
| activity settlement | 45 s | the call |
| video prompt compose | 120 s | as now |
| dreaming scan, arc rewrite, view extraction, turn signal | 120 s | the call, fallbacks included; these had none |
| reply (`chat_companion`) | 120 s | the whole stream; `open_timeout_secs` (default 20) is the wait for the response to open |
| world and story director | 100 s | the call |
| any other task | its present constant | as now |

Boot refuses a deadline that would outlive the claim its job runs under.

`[tasks.pde_wardrobe] wait_secs` (default 2) is how long a text reply waits
for the steward's answer before going on without it.

The docs advise a deployment to leave reasoning on from v3.3, to size
`max_tokens` for reasoning tokens, and to raise a deadline before raising a
level. The example config leaves reasoning off for every task but the group
director and carries, commented out, a rule that turns the reply's on at the
lowest level for two tones that read history.

## 7. Timing and reasoning tokens

Migration `0104_generation_timing.sql`:

```sql
ALTER TABLE engine.llm_generations
    ADD COLUMN first_token_ms integer,
    ADD COLUMN duration_ms    integer;
```

- `first_token_ms`: from sending the request to the first token of the
  answer's body, not of its reasoning. Streamed calls only.
- `duration_ms`: from sending the request to its end.
- Both describe the attempt that produced the row.
- The streamed usage block keeps the provider's token details instead of
  dropping them, so reasoning tokens reach `llm_generations.usage` as they
  already do for non-streamed calls.

How long a user waited is still derived: the queue row's time, the judge's
and director's rows, the reply's row.

## 8. `character_insights` and the history

### 8.1 Removal

In `0107_retire_ledger_and_profiles.sql` (Insight 3.0 design §11): the tables
`character_insights`, `character_insights_events`,
`character_insights_snapshot`; the tasks `character_insight_extraction` and
`character_insight_structuring`; the routes
`GET /comp/instance/{id}/profile` and
`GET /v2/comp/instance/{id}/insight/character`; the store module.

`[character_state]` loses the lines that came from the table: occupation and
the people she mentioned, and, on a deployment without the scene director,
place and current situation. Her card remains the source for who she is; her
place is the scene director's.

### 8.2 The window

`[tasks.chat_companion] history_rows`, default 3, at most 60: the size of the
window of rows sent to the reply model, the current one included. The reply's
fetch is the larger of the value and 20. The current row, the previous
exchange (as far as the fetch holds it) and at least two rows before the
current one are kept whatever the number, so more rows can be sent. From
twenty up, a row the leading-sentence strip emptied has no replacement. The
ladder that widened the window for an empty table is
removed with the table.

- A new relationship gets 3 rows where it got 17.
- Group turns keep their own window. The tones that send only the driving
  message are unchanged. First-sentence stripping and duplicate removal are
  unchanged and apply to whatever window is configured.
- `CHAT_NOISE_CANCELLATION_DISABLED` keeps its meaning: no stripping, and the
  twenty newest rows instead of `history_rows`.

Three rows is what most turns of an established relationship get today.
Whether a wider window brings repetition back when the reply reasons has not
been measured; the value is a deployment's to raise.

## 9. Rollout

Each step is one pull request into `dev`.

1. **Plumbing** (§5, §6, §7): `models` on body rules, `timeout_secs`
   everywhere, the steward's wait, the two generation columns, usage details,
   and the `not_asked` status of §4.6 in the same migration.
   No behaviour changes with an unchanged config.
2. **PDE 2.0** (§4): the mode switch, the short contract, the silence roll,
   the picture question, the turn signal, `decided_by`.
3. **Retirement** (§8), in the pull request that retires the ledger.
4. Docs, in the release's documentation pull request: `model-config`,
   `deploying`, `llm-audit`, `ghost-mechanics`, `api-reference`, the example
   judge prompt and `turn_signal` section, and
   `docs/migrating/v3-3-pde-2-0.md`.

A deployment upgrading with its old judge prompt must either rewrite it or
set `mode = "legacy"`; the guide leads with that.

## 10. Tests

- The table of §4.3, row by row: which turns call the judge. A settled action
  makes no call and stores its answer.
- `decided_by` for each source, under both modes.
- Silence: no ghost at the default chance; at chance 1 a qualifying turn
  ghosts and a non-qualifying one does not; each veto; `ghosting = false`;
  never on an action turn.
- The picture question: asked only when possible and unforced; both values
  of `alone`; a failed call attaches none.
- `read_at` is stamped on a turn with no judge call and on a score ghost,
  and not on an offline one.
- A turn with no judge call writes a `not_asked` decision row with its
  inputs and rolls.
- `propose` and `break_up` payloads carry the arc and episodes; no payload
  carries a view.
- Under 2.0 no `[inner_state]` is rendered and the per-turn roll runs; under
  `legacy` the judge's payload, `[inner_state]` and the `reply_mode` rules
  render as they did in v3.2.2 for a fixed input.
- The label: applied to the stored state; dropped when a later user row
  exists; absent section leaves the state as computed.
- Body rules: `models` alone, with `tasks`, with `tones`, on a fallback
  attempt.
- Deadlines: each default equals its old constant; an overridden one is
  honoured; a scan call past its deadline fails the run.
- Generation rows: both columns on a streamed call, `duration_ms` alone
  otherwise; reasoning-token details survive a streamed call.
- History: 3 by default, a configured value, the previous exchange kept
  whole, the upper bound.

## 11. Risks

1. **A reply model left to itself may accommodate more.** The judge's prompt
   carried the rules against lecturing and for impatience at low patience;
   the deployment moves what it needs into the reply prompt. `legacy` is the
   way back and needs no image change.
2. **Reasoning adds time before the first word.** The time saved on the judge
   may be spent there. §7 records it.
3. **Mood is one turn late** (§4.5), and a fast next message loses a label.
4. **Ordinary turns on a picture-capable deployment still wait for a judge.**
5. **Downstream deployments use the judge too.** The contract change is
   breaking for their prompt; the switch and the guide cover it.

## 12. Not in this design

Folding the label into the affinity evaluation; moving the scene director
behind the reply; a memory of what the persona said about herself; the group
director's own pre-reasoning; reasoning levels per tone.

## 13. Left to the builder

The wording of the example judge and signal prompts; how the question is
phrased at the end of the judge's payload; where `apply_label` splits from
`apply_turn`; whether the fetch for the reply's history shares the constant
the other readers of the window use.
