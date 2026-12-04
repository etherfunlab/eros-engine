# The turn's facts and the scene state — Design

- **Date:** 2026-12-04
- **Status:** Approved
- **Type:** Engine change, in two parts. Part 1 changes how a 1:1 turn hands
  its facts to the reply and the picture: no migration, no new LLM call.
  Prompt: the reply's outfit line and `正在经历` line read more; the
  composer's and the steward's payloads gain one section (`[刚才所在]`) and
  the image description in the user's line. Audit, additive: one key in
  `chat_images_events.inputs`. Part 2 adds one table
  (`engine.chat_scene_state`, migration `0093`) and moves four reads onto it.
  No new route, frame, action, event kind, card key or config key.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-11-28-wardrobe-steward-design.md` (§5.1 who dresses
  her, §5.3 the last picture's clothing, §6 the carried line),
  `2026-12-01-ask-wear-design.md` (§8 how an accepted ask dresses a picture,
  §9 the carried outfit, §10 the outfit kept into the water),
  `2026-12-03-scene-director-and-secretary-design.md` (§4 the director, §6
  the secretary, §7.2 the note read, §8 the carried note),
  `2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-custom-together-design.md`
  §5 and `2026-11-27-swim-outfit-ladder-and-fish-together-design.md` §4, §5
  (what she wears in the water or naked),
  `2026-11-27-passion-group-design.md` §7.2 (her clothing in a passion act),
  `2026-11-20-together-actions-state-in-picture-and-genome-routes-design.md`
  §5 (an accepted together action counts as live in the picture).

## 1. Intent

A 1:1 turn settles a handful of facts: where she is, what she is doing,
what she has on, what the user said and sent. Six LLM roles read them: the
judge, the scene director, the reply, the wardrobe steward, the image
composer and the scene secretary.

The plan used to be what they shared. One call of the judge settled the
action, her clothing, her inner state and the context hints, and the reply
and the composer both read the `ActionPlan`: one version by construction.
The wardrobe steward and the scene director then took facts out of the
judge's hands, and those facts got no home in its place. The steward's
answer is a local variable of the picture entrance; the engine's clothing
for an event and an accepted `ask_wear` are worked out only for a turn that
draws; each is passed by position to the builder that needs it, and each
reader gets the version that existed when it ran. Only the director's scene
was designed to feed the reply and the picture from one variable. The reply
and the picture of one turn therefore disagree in known ways:

- An accepted together action is live in the picture's `[此刻状态]` and
  missing from the reply's `正在经历`.
- What the engine dresses her in for the water, naturism or a passion act
  reaches the composer only; the reply's outfit line carries something else
  or nothing.
- On the turn that accepts an `ask_wear`, the picture has the new outfit
  and the reply's outfit line has the old one.
- When the director gives no scene, the reply falls back to the last known
  place and the picture has no place at all.
- When the user sends a picture, the reply reads its description and the
  composer and the steward do not.

Across turns, where she is and what she has on have no store of their own.
They are read back from two audit tables, `chat_scene_events` and
`chat_images_events`. The place is written by the secretary in a detached
task after the turn, so a quick next message misses it; the director's own
answer is never read back; a carried outfit follows only the newest
picture; and both reads change with how the audit rows are kept.

This design does two things. **Part 1** gathers the turn's facts into one
object, built once after the plan and the scene are settled, that the reply
and the picture both render from: what the director's scene already does,
for the rest. **Part 2** gives the place and the outfit
one state row per persona instance, written inside the turn and read once
at the turn's start.

A later change will reorder the calls on a turn's critical path. This
design does not reorder anything; §7 says what it leaves ready for that.

## 2. Goals, non-goals, anti-goals

**Goals**

- The reply and the picture of one turn read the same value for: what she
  is doing, what she has on (as far as no LLM decides it), the fallback
  place, and the picture the user sent.
- One function decides her clothing for a turn; the reply and the composer
  both call it.
- The next turn reads the place the director gave this turn without waiting
  for the secretary.
- A turn reads the cross-turn state in one query at its start.
- Archive and erasure clear the cross-turn state by a statement of their
  own.

**Non-goals**

- Reordering calls, adding timeouts, moving the steward, trimming the
  judge's schema: the later change.
- The steward's answer reaching the reply of the turn it is called in. The
  steward spec's ruling stands: in the turn it is called, its answer goes to
  the composer only.
- The judge and the director reading the filtered user text. They run
  before the input filter.
- Serialising two turns of one session on the stream entrance.
- A place for her own messages: they still ask neither the director nor the
  secretary.
- A place line on a date turn, or when the director gave none and the
  stored place is older than the window.
- The picture and the text of a `reply_text_image` turn knowing of each
  other's content.

**Anti-goals**

- A second place a fact is stored. The state row is the one store of the
  place and the outfit across turns; the audit tables stay audit.
- An earlier turn reading what a later turn wrote.
- A carried outfit that survives an undress: a strip rung or a named outfit
  still ends it.

## 3. Approaches

**Part 1: where the turn's facts live.**

- *A. Keep the locals, fix each mismatch where it is.* Pass
  `picture_state` to the reply builders, evaluate the overrides on every
  turn, add a place argument to the picture entrance. Smallest diff. The
  picture entrance goes from 14 positional arguments to 16, and the next
  fact added repeats the problem.
- *B. One object.* **Chosen.** `PictureTurn` already carries part of the
  turn to the picture entrance (the moment, the driving message, the
  accepted ask, the kept outfit, the scene). It grows into the turn's facts
  and the reply builders read the same object. Every entrance that builds a
  reply or a picture builds one; the 1:1 turn fills all of it, the others
  what they have.
- *C. One object, and move the steward ahead of the reply in the same
  change.* Closes the last clothing mismatch, at the cost of a serial call
  before the first delta and against a standing ruling. Out of scope.

**Part 2: where the state is written.**

- *A. At the end of the turn, from the object.* One write site. Misses
  group pictures and event pictures, which feed the carried outfit today,
  and needs the steward's answer carried out of the picture task.
- *B. Where each value is produced.* **Chosen.** The place where the turn
  ends (the director's scene) and where the secretary answers; the outfit at
  the shared picture entrance, beside the audit row, which every picture
  that records its clothing passes through (1:1, group, event message; an
  edited picture and the standalone compose route record none).

**Part 2: what a turn reads when the row was written by a later turn.**
The async queue runs a session's newest message first. The owner's ruling:
the row reads as absent for that turn (§6.3). Reading the present value
lets a later message leak into an earlier turn; falling back to the audit
tables keeps two read paths.

## 4. Part 1: the turn's facts

### 4.1 The object

A new module, `pipeline/turn.rs`, holds `TurnFacts`. It replaces
`wardrobe::PictureTurn` and takes over what the reply builders receive as
`body_state`, `needs` and `event: Option<&EventLines>`, and what the picture
entrance receives as `latest_user_msg`, `body_state`, `current_state`,
`partner_gender`, `clothing_override`, `intimacy` and `turn`.

| fact | today | read by |
|---|---|---|
| the moment and the driving message | `PictureTurn.now`, `.driving_message` | the picture entrance, the steward |
| the scene of the turn | `turn_scene`, after the director's join | reply `此刻所在`; composer and steward `[此刻所在]`; secretary `[本轮场景]` |
| the place carried from before | `carried_note`, read only for the reply | reply `刚才所在`; composer and steward `[刚才所在]` (§4.3) |
| what she is doing, an accepted together action included | `picture_state` | composer and steward `[此刻状态]`; reply `正在经历` (§4.2) |
| the reply's other event lines (`刚才`, `约会`) | `EventLines` | reply |
| body state, needs | locals | reply; body state also the composer |
| the partner's gender, the passion section | locals | composer |
| the engine's clothing (§4.5) and the `wear` of an outfit kept into the water | `clothing_override`, `inherited`; evaluated only for a turn that draws | reply outfit line; composer; steward |
| the accepted `ask_wear` | `asked`; evaluated only for a turn that draws | reply outfit line; picture entrance; steward |
| the user's text as the reply model reads it | `effective_user_msg` | composer, steward |
| the picture the user sent, described or not | the vision run's outcome, written to the message row only | composer, steward, secretary (§4.4) |
| the user's action and her answer | `user_msg.action`, `plan.action_response` | composer, steward |

It is built in the reply arm once the director is joined, before any
builder runs. The user's text and the sent picture are set on it when the
image describe and the input filter finish, before it is handed to the
composer task or a reply builder. It is `Clone`, owns its strings, and
borrows nothing from the turn, so a spawned task takes a copy.

**The object sits beside the plan and does not replace it.** The plan stays
the judge's verdict: the action, her answer, the plan's clothing. The
object holds what is settled after the verdict and is not the judge's to
decide. `plan.clothing` stays on the plan; the resolver of §4.5 reads it
there. `EventLines` stays the type the prompt renderers take; the object
produces it.

### 4.2 What changes for the reply

- **`正在经历` counts the event this turn starts.** The line is rendered
  from the same kinds the picture's `[此刻状态]` uses (`picture_kinds`), so
  an accepted together action takes its slot. Its length is rolled when the
  event is stored, after `final`, so it has no end to show: it reads
  「{label}（刚开始）」 where a stored event reads 「{label}（约 3 小时后
  结束）」. On a date the rule of the picture holds: the kind is her state
  for that turn only.
- **The outfit line reads the resolver of §4.5** in place of
  `plan.clothing` alone. The engine's clothing is evaluated on every reply
  turn (`reply_text`, `reply_image`, `reply_text_image`), not only on one
  that draws. The reads behind it run only while an event that needs them
  is under way: `passion_scene` reads a message's action when the stored
  foreground is `having_sex_together`; `water_clothing_for` reads the kept
  outfit for a wet general together event and her sex history when it can
  change the swimsuit.
- **The accepted `ask_wear` is evaluated on accept**, with or without a
  picture (a deployment with no image executor answers in text only).

### 4.3 What changes for the picture

- **The place carried from before reaches the picture.** When the director
  is on and gave no scene, the composer's and the steward's payloads carry
  the place the reply carries as `刚才所在`, in a section of their own,
  `[刚才所在]`, after where `[此刻所在]` would sit. The two are never both
  present. The picture's audit row records it as `inputs.last_place`, the
  empty string when absent.
- The built-in composer prompt names the section, as it names
  `[此刻所在]`: one sentence saying a `[刚才所在]` section, when present,
  says where she was a short while ago, and to set the picture there unless
  `[此刻状态]` or the recent scene says she has moved. The example steward
  prompt and the comment for a custom composer prompt in
  `examples/model_config.toml` gain the same line.
- **The four 1:1 call sites pass the object.** `build_delegated_image_prompt`
  and its two siblings take `&TurnFacts` in place of the seven arguments
  listed in §4.1; none chooses which user text to send.

### 4.4 The user's line and the picture she was sent

The composer's and the steward's `[对方最新消息]` is the user's line of the
turn, built by one function on the object from the sent picture, the action
marker, the effective text and the outcome sentence. It is
`composer_user_text` of today with the image preamble in front, the
preamble `model_facing_user_text` writes for the reply: the description when
the image was described, the "could not be recognised" placeholder when it
was not. No new section and no prompt change: the text arrives inside a
section both prompts already read.

The secretary's `[用户消息]` gets the same preamble; `SecretaryTurn` carries
the sent picture.

A `reply_image` turn does not run the image describe (it never reaches the
text path), so its picture has no description, as today.

### 4.5 Clothing: one resolver

One function on the object answers "what does she have on in this turn",
given the plan and, optionally, the steward's answer. It returns the line
and who dressed her (`engine`, `plan`, `steward`). The order is the one the
picture entrance uses today:

1. the engine's clothing: an accepted `ask_wear`'s engine line (and, with
   the steward off, its words); else her clothing in a passion act; else,
   for a turn in the water or naked, the outfit kept into the water or the
   water's line;
2. the plan's clothing: an accepted strip rung, a named outfit, the judge's
   clothing with the steward off;
3. the steward's answer, when one is passed;
4. an accepted `ask_wear`'s words, with the steward on.

A set value that is blank wins, as today.

- **The composer** calls it with the steward's answer. The steward is asked
  when 1 and 2 give nothing, as today. A blank winner is the slot's
  `（无）`.
- **The reply** calls it with no steward answer. When it gives nothing, the
  outfit line is the carried outfit (§6.4), as today, with one exception:
  on a turn with an accepted `ask_wear` the old outfit is not carried, so a
  reply that cannot name the new outfit names none. A blank winner writes
  no line and carries nothing.

What the reply reads on an `ask_wear` turn, with the steward on: the
engine's line for `swimsuit` and `towel`; the style's words for a named
style and `custom`, while the picture wears the steward's answer; no line
for `favorite` and an ask without a style.

**The tier-1 swimsuit coin is the event's, not the picture's.** The swim
ladder picks one of two garments at random on tier 1. The reply now names
the garment on every text turn of the event, so the pick is taken from the
stored event (stable for its length) instead of rolled per call. A swimsuit
from an accepted `ask_wear` is rolled once, on that turn.

### 4.6 The other entrances

The group pipeline, her own messages (`proactive.rs`) and the text reply
sent with an edited picture call the same builders, so they pass the same
type. Each hands the reply builder and the picture entrance the values it
hands them today: §4.2 and the reply's use of the resolver are the 1:1
turn's. A group reply's outfit line stays the plan's clothing or the
carried outfit while its picture wears the engine's line; an event
message's `正在经历` stays the stored events while its picture counts the
event the message starts. Whether such an entrance builds one object or one
for each side is the builder's.

One prompt changes outside the 1:1 turn: an event message's picture gets
`[刚才所在]` when its text gets `刚才所在`.

## 5. What Part 1 does not settle

- The steward's answer of the turn it is called in still reaches only the
  picture: the steward runs inside the picture task, beside the reply.
- The judge and the director read the user's text before the input filter.
- Everything across turns: Part 2.

## 6. Part 2: the scene state

### 6.1 The table

```sql
CREATE TABLE engine.chat_scene_state (
    instance_id    uuid PRIMARY KEY
                   REFERENCES engine.persona_instances(id) ON DELETE CASCADE,
    place          text,
    place_at       timestamptz,
    place_turn_at  timestamptz,
    outfit         text,
    outfit_source  text,
    outfit_wear    text,
    outfit_at      timestamptz,
    outfit_turn_at timestamptz
);
```

One row per persona instance, two facts. For each: the value, when it was
written (the database clock), and the **turn stamp**: the `sent_at` of the
user message the writing turn answers, or the write time for a writer that
answers no message. The two facts are written at different sites, so each
has its own stamp.

- `place`: where she is. `NULL` until first written.
- `outfit`: the clothing slot of her last picture as the composer was sent
  it; the empty string for a `wear` picture whose slot was left to the
  composer. `outfit_source` is who dressed her (`engine`, `plan`,
  `steward`), `outfit_wear` the style of an accepted `ask_wear` or of an
  outfit kept into the water, `NULL` without one.

The table is subordinate state: a foreign key to the instance, `ON DELETE
CASCADE`; the primary key is its only index. Supabase lockdown as in
`0092`. The same migration drops `idx_chat_scene_events_notes`, the partial
index of the note read this design removes.

### 6.2 What is written, and when

Every write is an upsert guarded by the turn stamp: it lands when the row
has no stamp for that fact or one not later than the writer's. Every write
checks, in the same transaction, that the instance's own 1:1 session is
live, as the secretary's row does today (`lock_live_session`): the session
of the turn, and for a group picture the speaker's member session, not the
group's, which an archive of the relationship leaves live. Every write is
fail-open: a failure is warned and the turn goes on.

**The place**

- *In the turn.* When the turn has a scene from the director, it is written
  once the reply is generated and before the `final` frame, on the text
  path and on the picture-only path, awaited under `AUDIT_WRITE_TIMEOUT`.
  A turn that has no scene, is ghosted, goes to product Q&A, ends in an
  error frame or produces no message writes nothing.
- *The secretary.* In the post-process, an answer with a place is written
  under the same guard, in the transaction that appends its audit row. With
  the same stamp as the turn's own write, it replaces the director's scene:
  the secretary has read the reply. When a later turn has written, the
  guard refuses it and the answer stays in the audit row only. An answer of
  `（无）` and a chain without an answer write nothing and leave the place
  as it is.

**The outfit**, at the shared picture entrance, beside the audit row and
with the same values, for every picture that passes through it (1:1, group,
event message):

| the picture | the row's outfit |
|---|---|
| carries `wear` (an accepted `ask_wear`, or an outfit kept into the water) | written, clothing as sent, even when empty |
| dressed by the steward | written |
| dressed by the plan (a strip rung, a named outfit, the judge's clothing with the steward off) | written |
| dressed by the engine without `wear` (the water's line, naturism, a passion act) | left as it is |
| an empty slot and no `wear` | left as it is |

The fourth row is the one rule that differs from the audit read it
replaces: what she wears for an event sits over her outfit and does not
replace it. The engine's clothing is worked out again each turn from the
event under way (§4.5) and stops when the event does.

### 6.3 The read

One query per turn, at the turn's start, before the director is started.
It takes the instance, the driving message and the clock, and returns, for
each fact, the value and its age at the turn's moment. The turn's moment is
the driving message's `sent_at`, or the clock when the turn answers none.

**A fact whose turn stamp is not earlier than the turn's moment reads as
absent.** That covers a later turn the queue ran first, and the turn's own
writes: a turn never reads its own picture or its own scene, as today.

A failed read is warned and reads as nothing stored.

"How long a value lasts" is one function over the age the read returns,
with the window of 45 minutes (`WINDOW_MINUTES`) as its one constant:

| reader | lasts |
|---|---|
| the director's and the secretary's `[上次所在]` | no limit; the age is shown |
| the reply's `刚才所在`, the picture's `[刚才所在]` | 45 minutes |
| the reply's carried outfit, the steward's `[上次穿着]` | 45 minutes |

### 6.4 Who reads it

The values go onto the turn's facts and are read from there; nothing
re-reads the row during the turn.

- **The director's `[上次所在]`**: the place and its age, handed to
  `direct`, which no longer reads inside its budget.
- **The secretary's `[上次所在]`**: the same value, carried to the
  post-process on `SecretaryTurn`. It is the place before the turn; the
  row, by then, may hold the turn's own scene.
- **The reply's `刚才所在`** and the picture's `[刚才所在]`: the place, when
  the director is on, gave no scene, and the place is inside the window.
- **The reply's carried outfit**: the outfit, when inside the window, not
  empty, and either it has `wear` or the steward dressed it and the steward
  is on. The rule of today, on the row.
- **The steward's `[上次穿着]`**: the outfit, whoever dressed her, when
  inside the window and not empty.

Her own messages, a group member's reply and the pictures of those paths
read the row the same way, once per message, with the clock as the moment
where they answer no message.

### 6.5 Archive and erasure

- `archive_relationship` deletes the instance's row in its transaction,
  with the other relationship state. A new session starts with no place and
  no outfit.
- `erase_user` deletes the rows of the user's instances, in its derived
  deletes.

A write that lands after either finds the instance's 1:1 session not live
and writes nothing (§6.2).

### 6.6 What still reads the picture audit rows

Two reads name one particular picture and stay on
`ImageComposeEventRepo::last_worn`: the outfit kept into the water, read at
the message that placed the event, and the lower half of a `topless` ask,
read from the turn's last picture.

`SceneEventRepo::last_note` and `LastNote` are removed. Both audit tables
are written exactly as today.

### 6.7 What changes in behaviour

- The director's scene of a turn is the next turn's `[上次所在]`, whether
  or not the secretary has answered, and when its chain is exhausted.
- A carried outfit outlasts an event picture: after a hot spring, a reply
  inside the window carries the outfit she had before it, and the steward's
  `[上次穿着]` reads that outfit, not the water's line.
- A turn the queue runs after a later one reads no place and no outfit,
  where today it reads the ones from before both.
- Archiving a relationship ends the carried place and outfit.
- The 45 minutes of an outfit are measured from the write to the turn's
  moment, as today.
- For an erased user who keeps chatting, nothing is carried: the picture
  audit rows are written unguarded and are read back today; the state row
  is not written once the session is not live.

### 6.8 Rollout

- Migrate `0093` before the image starts. The table starts empty: the first
  turn of each instance reads no place and no outfit, and the director
  works from the transcript. No backfill.
- Rolling back to the previous image needs nothing: it reads the audit
  rows, which this design keeps writing, and ignores the table.
- The store crate loses `SceneEventRepo::last_note` and `LastNote` and
  gains the state repo; the migrating guide says so.

## 7. What this leaves ready

The later change reorders the turn's calls. Nothing here does that; these
are the properties it will rely on:

- **A bounded wait for the director.** With no scene, the reply and the
  picture now both carry the stored place, and that place is the previous
  turn's own scene. Cutting the wait short loses less.
- **The steward ahead of the reply.** The resolver takes the steward's
  answer as an argument and the reply passes none; the steward reads its
  `[上次穿着]` from the turn's facts, not from a query of its own. Moving
  the call needs no new read. It does need the steward spec's ruling
  lifted: in the turn it is called, its answer goes to the composer only.
- **The image describe and the input filter side by side, or ahead of the
  judge.** Both results are set on the object when they arrive; no builder
  takes them as arguments.

No slot, timeout or flag is added for these now.

## 8. Rules this design replaces

- `2026-11-26-…-design.md` §5 and `2026-11-27-swim-outfit-ladder-…` §4, §5:
  "only the composer's slot". The engine's clothing for the water and
  naturism now also fills the reply's outfit line. `plan.clothing` and her
  wardrobe are untouched, as before.
- `2026-11-27-swim-outfit-ladder-…` §4: the tier-1 pick is per event, not
  per picture.
- `2026-11-28-wardrobe-steward-design.md` §5.3, §5.4, §6: the last
  picture's clothing is read from the state row; an event picture dressed
  by the engine no longer ends the carried outfit. The 45 minutes, the
  filter on who dressed her and "the carried outfit never joins the plan"
  stand.
- `2026-12-01-ask-wear-design.md` §9: the carried outfit and its `wear` are
  read from the state row. §10 stands.
- `2026-12-03-scene-director-and-secretary-design.md` §7.2, §8: the
  secretary's rows are no longer the store of the place; the note read is
  the state read.

The BYOC documents say today that the engine reads the clothing slot back
from the picture audit rows. After Part 2 they say: the state row holds her
place and her last outfit line for a bring-your-own-character instance as
for any other; the audit rows are read back only for the two reads of §6.6.

## 9. Tests

Part 1:

- An accepted together action is in the reply's `正在经历` on the turn that
  accepts it, as 「…（刚开始）」.
- A text turn during a hot spring, a swim, a naked ride and a passion act
  carries the engine's line as the reply's outfit line; a turn with no such
  event reads as before.
- The reply and the composer of one `reply_text_image` turn get the same
  clothing when the engine or the plan dresses her.
- An accepted `ask_wear`: the reply's outfit line by style, steward on and
  off; the old outfit is not carried on that turn.
- The tier-1 swimsuit is the same across the turns of one event.
- Director on, no scene: the composer's and the steward's payloads carry
  `[刚才所在]`, the audit row `inputs.last_place`; with a scene, neither.
- A turn with a described image: the composer's and the steward's
  `[对方最新消息]` and the secretary's `[用户消息]` carry the preamble; an
  undescribed one, the placeholder.
- The existing prompt snapshots of group, proactive and edit turns do not
  change, but for `[刚才所在]` on an event picture: a group reply during a
  water event keeps its outfit line, an event message its `正在经历`.

Part 2, with fixed timestamps aligned to the microsecond:

- The director's scene is on the row before `final`; the next turn's
  director reads it with no secretary row written.
- The secretary's place replaces the turn's own; a secretary that answers
  after a later turn wrote leaves the row and writes its audit row.
- A turn whose driving message is older than the row's stamp reads nothing,
  for the place and for the outfit separately.
- A turn does not read the outfit its own picture wrote.
- The outfit table of §6.2, row by row; a strip picture ends the carry; an
  event picture does not.
- The carried outfit and the carried place stop at 45 minutes; the
  director's `[上次所在]` does not.
- Archive and erasure delete the row; a write after either writes nothing.
- A group picture and an event picture write the outfit; a 1:1 reply reads
  it.

## 10. Order of work

Three pull requests, one at a time:

1. Part 1: the turn's facts. Code, the built-in composer prompt, the
   example config's two prompt lines.
2. Part 2: the scene state. Migration `0093`, the store repo, the writes,
   the read, the four readers.
3. Documents: the migrating guide (the new section a custom composer or
   steward prompt should name, the migration order, the store crate's
   change), the scene and wardrobe pages, the BYOC wording.

## 11. Decisions

Owner's rulings:

- Do Part 1 and Part 2; leave the reordering for later and leave it ready.
- A fact written by a later turn reads as absent for an earlier one.
- Archiving a relationship deletes the row.
- The table is `engine.chat_scene_state`.

My calls, open to the owner:

- The object grows out of `PictureTurn` and is built by every entrance, not
  only the 1:1 turn.
- Outside the 1:1 turn the reply and the picture keep the values they get
  today; the one change there is `[刚才所在]` on an event message's
  picture.
- The state writes are guarded by the instance's 1:1 session, a group
  picture's by the speaker's member session.
- The carried place is a section of its own in the picture's payloads,
  named `[刚才所在]`, with a sentence in the built-in composer prompt.
- The sent picture reaches the composer, the steward and the secretary
  inside the user's line, not in a new section.
- A just-accepted together action reads 「…（刚开始）」 in `正在经历`.
- On an accepted `ask_wear` turn the reply does not carry the old outfit.
- The tier-1 swimsuit pick is per event.
- The outfit is written at the picture entrance, the place at the turn's
  end and by the secretary; each fact has its own turn stamp.
- The row keeps the last outfit whoever dressed her, with its source, so
  the steward's `[上次穿着]` and the reply's carried line keep their
  different filters; only the engine's event clothing is left off it.
- No source column for the place; no backfill; the notes index is dropped.
- The director's and the secretary's `[上次所在]` stay without a limit; the
  45 minutes stay where they are.
- No secretary run after her own messages: it would add a paid call to
  each.

## 12. Left to the builder

- The fields of `TurnFacts` and how `EventLines` is produced from it.
- How the tier-1 pick is derived from the stored event.
- Whether the state read joins the turn's other entry reads or runs
  alone.
- The names in the store repo, and whether the secretary's audit insert
  and its state write share one function.
- How the entrances other than the 1:1 turn fetch the state once per
  message.
- The exact sentence in the built-in composer prompt and the two example
  lines.
