# Need System 2.0 and Sleep — Design

- **Date:** 2026-12-20
- **Status:** Approved
- **Type:** Engine change, released as v3.2.0. One migration (`0101`, a
  rename of stored event kinds). Wire changes: four added keys on `needs`
  and a `sleep` object on the effects read (additive, §10); the PDE verdict
  takes `signal` in place of `needs`, and the event kind `asleep` becomes
  `napping` (both breaking, §12). Prompt changes: the judge's `[需求]` line,
  the reply's `此刻的需要` line, a line on a turn that wakes her. Card
  v1.7.4 (one key, `chronotype`).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-10-13-persona-needs-design.md` (needs, where a rating
  is stored, how it is read), `2026-10-28-outing-indulgence-needs-and-habits-design.md`
  (the habit keys), `2026-10-30-give-needs-romantic-choices-and-answer-receipts-design.md`
  §2 (gives move needs; §7.3 here reverses its direction on `indulgence`),
  `2026-11-12-chat-tone-emotional-design.md` and
  `2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-design.md`
  (the tone draws).
- **Ports from:** [Drivesoid](https://github.com/A1batr055/Drivesoid) tag
  `v2.0.0` (MIT), `src/worker.js`. Later versions are CC BY-NC-SA 4.0 and are
  not a source for this work (§3).

## 1. Intent

Affinity tracks how the relationship between the user and the persona moves.
What moves inside the persona herself has had no model. Needs were the first
attempt: four levels the judge re-rates every turn, drifting by the clock in
between. The owner's reading of how that failed *(owner's statement)*: there
was no path from what the user does to a need coming down. `hunger` rested at
`high`, nothing the user did lowered it, so she kept saying she was hungry;
removing `hunger` and `stamina` in v2.7.1 took out the loudest two and left
the loop open. Today a need shows only as one line the reply sees on every
turn it is off `mid`, and the tone of a turn is set by affinity, but for
one factor on the `emotional` draw.

Need system 2.0 closes the loop. Her state becomes a set of continuous
values that the user's words, the user's accepted actions, the things that
happen to her, time and sleep all move, under the dynamics of Drivesoid's
"Emotional dynamics (v2)". The three parts of those dynamics that make the
loop feel right are the reason for the port *(owner's ruling)*: relief
scales with how high the value is (the worse she feels, the more a kind word
does), repeating the same kind of input saturates, and relief calms the
moment without clearing the mood under it.

Sleep joins in the same release *(owner's addition)*. A persona with a
clock sleeps six fixed hours a day. Sleep speeds the recovery of her mood,
which is what Drivesoid's sleep does, and a message in those hours wakes her:
she replies. Sleep never makes a turn go unanswered. The existing `asleep`
life event, which does take her offline, is a nap and is renamed so.

**Goals.**

1. Ten dimensions of her state, continuous inside the engine, read
   everywhere outside it as `low` / `mid` / `high`.
2. Every dimension that reaches a prompt has a path the user can reach that
   brings it down *(owner's acceptance rule)*.
3. The state moves with the user's text (through one label from the PDE
   judge), accepted gestures and gives, life events, time away, and sleep.
4. The state shows. A need is voiced in the reply on a rhythm instead of
   every turn; a feeling colours the reply for as long as it holds, through
   `[mood]`, the reply length and two tone draws.
5. A fixed sleep window per persona with a clock; a woken turn; the nap
   rename; card v1.7.4.
6. The Drivesoid dynamics land first as a faithful, unwired port; the
   engine's own version is built on top of it *(owner's order of work)*.

**Non-goals.** Drivesoid's dimensions outside the ten (§5.1). A classifier
task of its own. Labels on the persona's own replies. Needs in a deployment
with no judge, in group chat, or written by a voice call. Any change to
affinity, goodwill or fame. Any change to when dreaming runs. Need levels
read by ghost rules or picture rules. New factors on the event draw.

**Anti-goals.**

- A number from this state in any prompt, composer input or reply text.
- A dimension the reply can voice that nothing the user does can lower.
- The reply's need line appearing on every turn while a level holds.
- A feeling written where she would state it, or a line from this state
  that says how she feels about the user: that is affinity's to say.
- Sleep causing a turn to get no reply, by rule or through the judge.
- A second stored copy of anything the state is derived from.
- A random term inside the dynamics: the same snapshot and the same inputs
  must give the same state (§8.3).

## 2. What the owner decided

| Decision | Ruling |
|---|---|
| Dimensions | The four needs, Drivesoid's four negative feelings, and two positive ones, `elation` and `play` |
| The four needs | Kept, moved onto the new dynamics, still read as three levels |
| Who labels a turn | The PDE judge, in its verdict; no added LLM call |
| How a need shows | The reply's `此刻的需要` line, on a rhythm |
| How a feeling shows | A standing line in `[mood]`, never said aloud |
| Reply length | One tier shorter while `irritability` or `dejection` is `high` |
| `mean` outside a cold war | High `irritability` with low patience; high `irritability` alone for a `moody` persona |
| Life events | An engine table over a few kinds; the rest move nothing |
| The user's actions | Only an accepted one moves her state |
| Where the state lives | A snapshot on the user message row; folded forward on read |
| A give of what she craves | Lowers `indulgence` (reverses 2026-10-30 §2.1) |
| Sleep window | `normal` 01:00–07:00, `nightowl` 04:00–10:00, on her clock |
| Who sleeps | A persona whose card sets `timezone`; no fallback clock |
| A message in her sleep | She is woken and replies |
| A chat running past her bedtime | Keeps her up; asleep after 30 quiet minutes |
| The mood layer | The six feelings, `social` and `emotional`; not `outing`, not `indulgence` |
| A positive feeling | Leaves the reply length alone; its `[mood]` line gives way to a negative feeling's |
| A wait with more at stake | After a `vulnerable` message only, not an `affectionate` one |
| `social` at `low` | Only from what she accepts and what happens to her; a chat brings it to rest and no further |
| The copy | Fixed in §9.6 |
| `social` over a long absence | Rises to a cap and holds until the user is back |
| The `asleep` event | Renamed `napping`, the wire name included |
| While she sleeps | No event draw, no life-choice ask from her |
| Dreaming | Untouched |

Everything else in this document is the author's call and is listed in §16
so it can be checked.

## 3. Constraints

- **Licence.** Drivesoid `v2.0.0` is MIT; `v2.1.0` onward is CC BY-NC-SA 4.0,
  which this AGPL-3.0 repository cannot take. Port from the `v2.0.0` tag
  only, and do not read later versions for fixes. `v2.0.0..v2.1.0` holds
  only the relicensing commits, so nothing is lost. The ported file keeps
  the MIT copyright line and permission notice of Drivesoid
  (`Copyright (c) 2026 A1batr055`) in its header, and carries
  `SPDX-License-Identifier: AGPL-3.0-only AND MIT`.
- **The model reads ordinals, never numbers.** The judge emits one label
  from a closed list; no confidence value. Prompts carry words.
- **One authority per fact.** The snapshot is the only stored form of the
  state. Levels, the next change time and whether she is asleep are derived.
- **Nothing between turns.** No background tick, no new table. The state at
  any moment is the newest snapshot folded forward.
- **A re-driven turn reads the same state.** A text turn reads the newest
  snapshot strictly before its own user row (the existing rule of
  `ChatRepo::latest_needs`).
- **Core stays pure.** `eros-engine-core` takes state, inputs and times and
  returns state. All reads and writes are in the server and store crates.
- **Public repository.** No product name, no downstream paths, in code,
  docs or the PRs.

## 4. Approaches

Where the continuous state lives and how it moves forward.

- **A. Snapshot on the message row, folded on read (picked).** A turn with
  inputs writes the advanced state to its user row's `metadata.needs`.
  Between snapshots nothing is stored; a read folds in the life events and
  the time since. No table, no tick, and a re-driven turn is unchanged. It
  costs one windowed read of the events table per read, and it rules out
  Drivesoid's random display noise.
- **B. One row per persona instance, updated in place.** The simplest read.
  A re-driven turn would count its label twice unless every write path is
  made idempotent, and every path that moves the state has to remember to
  write the row.
- **C. A ledger of inputs, state by replay.** The best audit. Every input
  it would record already has an authoritative home (the judge audit, the
  stored action answer, the events table), so it stores each fact twice.

The owner picked A.

## 5. The state

### 5.1 Dimensions

Ten values in `0..=1`.

| Dimension | Kind | What `high` is |
|---|---|---|
| `social` | need | wants someone to talk to |
| `emotional` | need | wants to be cared about |
| `outing` | need | wants to go out (`low`: wants to stay in) |
| `indulgence` | need | craves what she is hooked on |
| `anxiety` | feeling | uneasy |
| `dejection` | feeling | low |
| `irritability` | feeling | on edge |
| `fear` | feeling | afraid |
| `elation` | feeling, positive | in high spirits |
| `play` | feeling, positive | in the mood to play |

A **need** rests in the middle and means something at both ends, as today.
A **feeling** rests low and means something only as it rises. Four are
negative, Drivesoid's `NEG_DIMS`; two are positive, its `elation` and
`play`. All six come with Drivesoid's parameters. Where this document says
"negative feeling" it means the four.

Not taken from Drivesoid, and why:

| Left out | Reason |
|---|---|
| `intimacy` | The affinity model already owns closeness |
| `vitality`, `fatigue` | No label moves `vitality`; sleep is modelled in §11 without a fatigue value |
| `longing`, `seeking` | `social` is this, and takes `longing`'s inputs |
| `contentment` | The same thing as `emotional` at `low` |
| `possessiveness`, `protectiveness` | Rise only; nothing lowers them |
| `jealousy` | Nothing raises it |
| `lust`, intention, frustration | Overlaps the `erotic` tone, `sex_addict` and her own asks |

### 5.2 Parameters

Initial values. The feelings' rows are Drivesoid's `DIMS` and `DIM_FLOOR`
verbatim; the needs' rows are the author's.

| Dimension | Temperament | `tau` (hours) | Floor | Mood layer |
|---|---|---|---|---|
| `social` | 0.50 | 6 | 0.10 | yes |
| `emotional` | 0.50 | 8 | 0.10 | yes |
| `outing` | 0.50 | 8 | 0.10 | no |
| `indulgence` | by habits, below | by habits | 0.10 | no |
| `anxiety` | 0.20 | 5 | 0.02 | yes |
| `dejection` | 0.15 | 8 | 0 | yes |
| `irritability` | 0.15 | 3 | 0 | yes |
| `fear` | 0 | 7 | 0 | yes |
| `elation` | 0.20 | 3 | 0.02 | yes |
| `play` | 0.25 | 3 | 0.03 | yes |

**The mood layer** *(owner's ruling)*. The six feelings and the two needs
that are about people, `social` and `emotional`, run on Drivesoid's two
timescales: a slow `mood` under the fast `base` (§6). The two appetites,
`outing` and `indulgence`, run on one: their `mood` is their temperament
and never moves, so `base` returns straight to temperament by `tau`. With a
mood layer, one accepted give would pull the mood down with it and the
craving would take days to return.

`indulgence` keeps today's rule that more habits bring the urge back sooner
(`Habits::count_true`, the twelve keys):

| Habits that are `true` | Temperament | `tau` (hours) |
|---|---|---|
| 0 | 0.50 | 8 |
| 1 | 0.70 | 12 |
| 2 | 0.70 | 8 |
| 3 or more | 0.70 | 4 |

After one accepted give at rest, the craving is back at `high` in about 25,
17 and 8.5 hours for one, two, and three or more habits, close to today's
24, 16 and 8.

### 5.3 Levels

The level of a dimension is read from its `base` value.

| Kind | `low` | `mid` | `high` |
|---|---|---|---|
| need | below 0.35 | 0.35 to 0.65 | above 0.65 |
| feeling | below 0.45 | 0.45 to 0.65 | above 0.65 |

No hysteresis. A persona with one habit or more rests with `indulgence` at
`high`, as she does today; §9.2 keeps that from being said every turn and
§7.3 lets a give bring it down.

## 6. Dynamics, ported from Drivesoid

The port is a pure module in `eros-engine-core`. It keeps Drivesoid's
constants and the shape of its functions. Named by their place in
`src/worker.js` at `v2.0.0`:

| Mechanism | Drivesoid | Kept as |
|---|---|---|
| Three-level anchor chain | `decayBaseTo`, the `MOOD_*` constants | `base` decays to `mood` by the dimension's `tau`; `mood` follows `base` at a speed gated by their distance, and returns to temperament over 72 h, three times faster asleep. A dimension without the mood layer (§5.2) holds `mood` at temperament |
| State-dependent impact | `applyDeltas` | A rise scales with `2·(1−x)`, a fall with `2·x`; a fall on a negative feeling stops at `min(x, mood)`; nothing goes under its floor |
| Habituation | `recentLabels`, `HABITUATION_FACTOR` | The same label inside 15 minutes counts ×0.7 per earlier repeat; the eight most recent labels are kept |
| Context valence | `contextValence`, `NEG_CTX_LABELS` | The recent labels read as `positive`, `negative` or `unknown` |
| Structural message effect | `MSG_CONTACT`, `MSG_SOOTHE`, the two `*_COMP` constants | §7.2 |
| Timing signals | `MSG_QUICK_REPLY*`, `MSG_HOT_CONV*` | §7.2 |
| Time away | `accumulateTime`, `TIME_PER_HOUR`, `TIME_CAPS`, `DEJECTION_THRESHOLD_H` | Not ported for the feelings; `social` has a rule of its own (§7.5) |
| Unanswered milestones | `checkUnansweredMilestones`, `UNANSWERED`, `ANXIETY_UNANSWERED_CAP` | §7.5 |
| Fear cap | `FEAR_LABEL_CAP` | The `fear` a run of `fear_*` labels can add is capped at 0.60 per run of messages (a run ends after 15 minutes of silence) |
| Label delta clamp | the `clamp(…, -0.25, 0.25)` in `processEvents` | A label's delta on one dimension stays within ±0.25 after habituation |
| Sleep interrupt | the `sleep_interrupt` case | §11.3 |

Negativity bias is not a separate mechanism: it is the negative feelings'
longer `tau` values and the mood floor on their relief.

Not ported: the circadian offsets (`gaussianOffset`), the AR(1) display
noise (`stepNoise`), whims (`maybeFireWhim`), the display couplings in
`buildDisplay`, fatigue (`fatigueBase`), lust intention and frustration,
`CALENDAR_DELTAS` (§7.4 replaces it), the worker loop, the event file, the
HTTP server, the dashboard and the history log. With no display stage, the
level is read straight from `base`.

## 7. Inputs

### 7.1 The judge's label

The PDE verdict's `needs` object is replaced by one key:

```json
"signal": "reassuring"
```

`signal` is one label for the user's message this turn, or `null` when the
judge abstains. The strict `response_format` lists it as required, an enum
or `null`. A value outside the list reads as `null` and never fails the
verdict. A `needs` key from a judge on an older prompt is ignored.

Fourteen labels: Drivesoid's sixteen without `intimate_reference` and
`intimate_event`, which move only dimensions left out. Their meanings are
Drivesoid's (`SYSTEM_PROMPT` in `src/classifier.js`), written into the
reference judge prompt in `examples/model_config.toml` in Chinese.

What each label does, as nominal deltas. The negative feelings' columns
and `play`'s are Drivesoid's `LABEL_DELTAS` verbatim. `social` takes
Drivesoid's `longing` column. The `emotional` column is the author's.

| Label | `anxiety` | `dejection` | `irritability` | `fear` | `social` | `emotional` | `elation` | `play` |
|---|---|---|---|---|---|---|---|---|
| `affectionate` | −0.18 | | | −0.08 | −0.10 | −0.20 | +0.10 | |
| `playful` | | | −0.10 | | | −0.08 | +0.08 | +0.20 |
| `vulnerable` | +0.12 | +0.08 | | | | | | |
| `reassuring` | −0.25 | | | −0.15 | | −0.25 | | |
| `cold` | +0.15 | +0.12 | | | +0.10 | +0.15 | | |
| `conflict` | +0.20 | +0.15 | +0.15 | | | +0.15 | | |
| `distant` | +0.12 | +0.10 | | | +0.12 | +0.12 | | |
| `struggling` | +0.12 | +0.12 | | | | | | |
| `hostile` | +0.18 | +0.22 | +0.12 | | | +0.18 | | |
| `fear_separation` | +0.15 | +0.10 | +0.08 | +0.20 | +0.15 | | | |
| `fear_death` | +0.30 | | +0.20 | +0.35 | | | −0.10 | −0.15 |
| `fear_concern` | +0.20 | | | +0.28 | +0.12 | | | |
| `fear_general` | +0.10 | | | +0.20 | | | | |
| `neutral` | −0.05 | | | | −0.04 | | | |

**`elation` and `play` are kept apart** *(owner's ruling)*. In Drivesoid
one label, `playful`, gives the two nearly the same rise (+0.18 and +0.20),
and what told them apart there (calendar events, whims, the hour of day) is
not ported, so taken as they are the two would be one curve under two
names. Here playing moves `play` and good things happening move `elation`:
`playful` gives `elation` +0.08, an `affectionate` message gives it +0.10,
and the rest of what raises it is in §7.2 to §7.4.

No label moves `outing` or `indulgence`. Drivesoid multiplies a label's
deltas by the classifier's confidence; here the factor is 1.

The label reaches the judge's audit payload in place of the rated needs.

### 7.2 The message itself

Every 1:1 text turn that reaches the judge stage, whatever the label and
also when the judge fails:

- **Contact:** `social` −0.06. A fall in `social` that a message brings
  (this one, a label's, a hot conversation's) stops at its temperament:
  company answers the want for it and does not turn it into wanting to be
  left alone. Without the stop, three or four messages of any chat would
  take `social` to `low`. What she accepts (§7.3) and what happens to her
  (§7.4) can still take it lower.
- **Soothing, unless the context valence is `negative`:** `dejection`
  −0.08, `anxiety` −0.025, `irritability` −0.020.
- **After an `affectionate`, `playful` or `reassuring` label:** `anxiety`
  −0.075 and `irritability` −0.060, each times the label's habituation.

Timing signals carry no direction of their own; they take it from the
context valence and do nothing when it is `unknown`:

| Signal | When (author's definition) | Positive context | Negative context |
|---|---|---|---|
| Quick reply | The user's message is sent within 60 seconds of her previous reply | `anxiety` −0.10, `elation` +0.10 | `anxiety` +0.05, `irritability` +0.05 |
| Hot conversation | This is the sixth user message or later within 10 minutes | `social` −0.20, `play` +0.12, `elation` +0.10 | `anxiety` +0.06, `irritability` +0.06 |

A turn can carry both.

### 7.3 Accepted gestures and gives

Only an action whose effective response this turn is accept moves anything.
A refusal by the judge, by a rule or by a roll moves nothing here; it is
already counted on the affinity lines and on fame.

| Accepted action | Deltas |
|---|---|
| A comforting gesture: `hug`, `hug_from_behind`, `kiss`, `french_kiss`, `pat` | `anxiety` −0.15, `dejection` −0.10, `emotional` −0.15 |
| A give of `cigarette`, `alcohol`, `herb`, `cuisine`, `dessert`, `ice_treat` | `social` +0.15, `indulgence` −0.30, `elation` +0.10 |
| A give of `medicine`, `coffee` | `social` −0.15, `indulgence` −0.15 |
| A give of anything else, and a `gift` | `emotional` −0.08, `elation` +0.12 |

A give's quantity is ignored, as today. A together action that counts as a
give of an item today (`UserAction::consumed`) does not use this table: its
event row carries its effect (§7.4), so it is counted once.

`needs::after_give` and the judge-versus-baseline merge of 2026-10-30 §2.2
go away: the judge no longer rates levels, so there is nothing to merge.

### 7.4 Life events

An event moves her state once, at its `started_at`, by its kind. A kind not
listed moves nothing.

| Kinds | Deltas |
|---|---|
| `want_quarrel` and its three variants, the `scolded_by_*` kinds | `irritability` +0.20, `dejection` +0.10 |
| The `got_hit_by_*` kinds | `irritability` +0.20, `dejection` +0.10, `fear` +0.15 |
| `irritable` | `irritability` +0.25 |
| `ex_message`, `ex_wants_back` | `anxiety` +0.12, `emotional` +0.15 |
| `unwell`, `sick`, `hospitalized`, `post_surgery` | `dejection` +0.12, `emotional` +0.15 |
| `period_scare`, the pregnancy scare | `fear` +0.25, `anxiety` +0.20 |
| `got_lost`, `missed_ride` | `anxiety` +0.10, `irritability` +0.10 |
| `want_to_quit_job`, `pondering_life` | `dejection` +0.10 |
| `want_to_go_out` | `outing` +0.25 |
| `want_to_go_home` | `outing` −0.25 |
| `bros_gathering`, `sis_gathering` | `social` −0.20, `elation` +0.10 |
| `flash_of_inspiration` | `elation` +0.20 |
| `on_a_date`, `traveling_together` | `outing` −0.25, `social` −0.15, `emotional` −0.10, `elation` +0.20 |
| `having_sex_together`, `asleep_together` | `emotional` −0.15, `anxiety` −0.10 |
| A together kind in the outdoor group | `outing` −0.25, `social` −0.10, `elation` +0.10 |
| A together kind that stands for a give of an item | The give's row in §7.3, and `social` −0.10 |
| Any other together kind, `quarreling_together` excepted | `social` −0.10 |

A kind takes the first row it matches, reading down. The together kinds are
written when either side's ask is accepted, so this one table covers the
user's accepted together action, an accepted date and the user's yes to her
own ask.

While a date is on, the engine places no together event (the existing
rule), so a together action accepted during a date moves nothing of its
own: the date's own row has already moved her state. That holds for the
together actions that stand for a give as well.

This replaces the rule that events reach needs only through the judge
(2026-10-28): the judge no longer rates needs, so that path is gone. The
judge still reads `[近期事件]` for everything else it decides.

### 7.5 Time and sleep

Between a snapshot and a read, with the snapshot's time as the start of the
absence:

- **Decay** runs the anchor chain of §6 over the span.
- **Time away does not move the feelings.** Drivesoid has rows for it
  (`TIME_PER_HOUR`: `anxiety`, `dejection`, an `irritability` row while
  unanswered, each capped per absence by `TIME_CAPS`), and they are not
  ported. In Drivesoid as it runs, the caps are never reset once a state
  exists (the reset in `accumulateTime` compares two timestamps that are
  equal after every user message), so each row is spent once in a state's
  lifetime. Ported as written, per absence, they keep `anxiety` raised
  through an ordinary day of four messages, to `mid` by the end of a week,
  which Drivesoid's own quiet-week scenario rules out. What an absence does
  to a feeling is the unanswered milestones below, and nothing else.
- **Time away, `social`** *(owner's ruling: the longer away the higher, up
  to a cap, and it holds)*. This one leaves Drivesoid: its `longing` peaks
  some hours into an absence and then fades, so that a week away reads as
  less lonely than an evening. Here the term is `+0.017` per awake hour up
  to `+0.35`, computed from the whole absence and added once, at the read,
  on top of the folded value. It takes no part in the decay, so it holds
  until the user is back. From rest, `social` reads `high` after about
  nine awake hours and is at its cap after about twenty. The next turn's
  snapshot takes it in, and the message's contact effect starts bringing
  it down.
- **Unanswered milestones**, awake only, Drivesoid's table verbatim. She is
  waiting on an answer when the snapshot's turn ended with her speaking: a
  turn the judge ghosted leaves no thread, since the silence is hers. The
  snapshot records which (`replied`, §8.1). The thread starts at the
  snapshot's time. Its stakes are `high` when the snapshot's recent labels
  hold `vulnerable`, else `normal` *(owner's ruling: Drivesoid also counts
  `affectionate`, and where affectionate messages are the ordinary ones
  that has her uneasy after most of them)*. Normal: at 1 h `anxiety` +0.04 and `irritability` +0.03, at 2 h
  `anxiety` +0.03, `anxiety` capped at +0.10 in all. High: at 30 min
  `anxiety` +0.12 and `irritability` +0.08, at 1 h `anxiety` +0.10, at 2 h
  `anxiety` +0.08, capped at +0.28.
- **Sleep** (§11.1): across a sleep interval, `mood` returns to temperament
  three times faster, and time away does not run. Falling asleep ends the
  wait for an answer, as Drivesoid's `sleep_start` does: a milestone that
  has not landed by then never does, and the `irritability` row stops for
  the rest of the absence.

From rest, no feeling reaches `high` on absence alone. After a
`vulnerable` message, `anxiety` does read `mid` from about an hour to about
four hours into the silence.

## 8. Storage and folding

### 8.1 The snapshot

The state is stored where a rating is stored today: the user row's
`metadata.needs`, with the existing partial index. Its new shape:

```json
{
  "v": 2,
  "base": { "social": 0.61, "emotional": 0.44, "outing": 0.50, "indulgence": 0.70,
            "anxiety": 0.31, "dejection": 0.15, "irritability": 0.22, "fear": 0.0,
            "elation": 0.20, "play": 0.25 },
  "mood": { "…": "the same ten keys" },
  "labels": [ { "label": "reassuring", "at": "2026-12-20T03:04:05Z" } ],
  "fear_run": 0.0,
  "voiced": { "social": 2 },
  "replied": true,
  "woke_at": null
}
```

`woke_at` is when a message last woke her at the cost of §11.3, or `null`.

`labels` is the habituation window (at most eight). `fear_run` is what
`fear_*` labels have added in the current run of messages. `voiced` is the
count of §9.2. `replied` is whether the turn's verdict has her speak (text
or a picture) and not ghost; it is known when the snapshot is written.
Levels are not stored.

A row in the old shape (levels only) reads as a seed: each of the four
needs at 0.25, 0.50 or 0.75 for `low`, `mid`, `high`; the feelings at
temperament; `mood` at temperament; no labels. No backfill.

With no snapshot at all, the state starts at temperament. The first judged
turn writes the first snapshot.

A read passes over a row whose `v` is a later version's, and uses the
newest snapshot it understands: an image rolled back onto rows a newer one
wrote keeps her state instead of resetting it.

### 8.2 Who writes

Every 1:1 text turn that reaches the judge stage, in a deployment with a
judge configured, writes one snapshot, awaited before the reply is built,
as the needs write is today. That includes a turn the judge failed on and a
turn with `signal: null`: the message itself is an input (§7.2). A failed
write is logged and the turn goes on with the state it meant to write.

Nothing else writes: a turn silenced before the judge (an offline kind, a
goodwill ghost), group chat, voice, proactive messages, the events route,
the life-choice routes. A deployment with no judge has no needs anywhere,
as today.

### 8.3 Folding

One pure function advances a state from one time to a later one through a
time-ordered list of inputs and a list of sleep intervals. Two uses:

**A read** (the effects route, an event draw, a voice bootstrap, the start
of a text turn). Take the newest snapshot of the instance across its
sessions; for a text turn, the newest strictly before its own user row.
Read the instance's events whose `started_at` is after the snapshot row's
`sent_at` and no later than the read time. Fold: decay, time away and
milestones between inputs, each event's deltas at its `started_at`. The
read time is the one each reader uses today (the turn's own `sent_at`, the
call time, or the first turn of a voice call).

**A turn**, after the judge and before the reply. Start from the state the
read gave, which is also the state the judge's `[需求]` line showed. Apply,
at the row's `sent_at`, in this order: the wake (§11.3), contact, soothing,
the timing signals, the label, the accepted gesture or give. Then roll the
voicing of §9.2 and write the snapshot. The reply reads the state as
written.

The function has no clock and no randomness. The voicing roll is the only
random step and it sits outside the function, in the turn.

A BYOC persona's card is open only inside a turn. Outside one, her
`indulgence` moves as with no habits (today's rule) and she does not sleep.

## 9. How it shows

### 9.1 The judge

The `[需求]` line stays on every judged turn, with levels in words:
`社交欲`, `情感需求`, `外出` always; `享受` only when `high`; a feeling
only when it is `mid` or `high`, under the words `焦虑`, `低落`, `烦躁`,
`害怕`, `兴奋`, `玩心`. Before the first snapshot it reads
`[需求] 尚未判定`. The reference prompt no longer asks the judge to re-rate
needs; it describes the line as her present state and asks for `signal`.
Habits stay out of the judge's brief.

The two kinds reach the reply by two different channels *(owner's ruling)*.
A need is a want: she can say it, and it is voiced on a rhythm (§9.2). A
feeling is a mood: she does not say it, and it colours how she writes for
as long as it holds (§9.3). The split is what makes the loop readable: when
the user soothes her, the feeling's line is gone on that turn, and nothing
about it is left to a roll.

Today the tone of a reply comes from affinity: the standing blocks
`[mood]`, `[feelings]` and `[reply_length]`, and the drawn tones, of which
only the `emotional` draw reads a need. §9.3 to
§9.5 are where her own state joins them. The rule that keeps the two apart:
affinity is her attitude to him, this state is her own condition. A line
from this state never says how she feels about the user.

### 9.2 Needs: the reply line

`- 此刻的需要：…` in `[character_state]` carries the four needs only, and
no longer appears on every turn its levels hold. A need is **up** when it
is `low` or `high` (`indulgence` only when `high`, naming one habit as
today). On a turn, for each need that is up:

- Its level differs from its level in the previous snapshot: it is voiced,
  and its count becomes 1.
- Otherwise it is voiced with probability `0.7^count`, and the count rises
  by one when it is.

A need that is not up drops its count. The line carries the voiced needs
joined with `；`; with none, the line is absent. A turn on which she does
not speak (a ghost, a picture alone) says nothing and counts nothing as
said: a need that arrived on it is said by her next reply. A re-driven turn rolls
again, as the tone draws do. The words for the four needs stay as they are.

A voice call keeps what it does today: the levels of the call's first turn,
frozen, rendered whole, the four needs only. The rhythm applies to text
turns only.

### 9.3 Feelings: a standing line in `[mood]`

A feeling at `mid` or `high` puts one directive in `[mood]`, beside the
ones affinity puts there and under the same header (never to be mentioned
in the reply). One line per feeling and level, twelve in all (§9.6). The
line is there on every turn the level holds and absent on the first turn it
does not: no roll, no count.

A negative feeling comes first *(owner's ruling)*: while any of the four is
at `mid` or above, the lines of `elation` and `play` are left out, so the
block never asks for two opposite things. They are back on the first turn
no negative feeling holds, if their own levels still do.

These lines are not gated by the affinity scope, which gates what affinity
says about him. `[mood]` renders when either source has a line. The lines
appear wherever `[mood]` does, so a tone built on the `emotional` template
does not carry them.

A line says how she sounds and never how long she writes: length is
`[reply_length]`'s alone. A feeling is never written into `此刻的需要`.

### 9.4 Reply length

When `irritability` or `dejection` is `high`, `[reply_length]` drops one
tier, as it does on the judge's `listen`. The two reasons do not stack: a
turn with `listen` and a high feeling drops one tier, and the lowest tier
stays the lowest.

A positive feeling does not change the length *(owner's ruling)*: how much
she may write stays affinity's to set, and a joke does not lift that bar.

### 9.5 The tone draws

- **`emotional`.** The needs factor (×3, once) holds when `emotional` or
  `indulgence` is `high`, as today, or when `anxiety`, `dejection` or
  `fear` is `high`. The positive feelings are not read.
- **`mean`.** `mean` is a tone aimed at the user, so her own irritability
  alone does not draw it, with one exception *(owner's ruling)*. The draw
  is made, at the chance `tones.mean`, when any of these holds:
  1. The session's cold war is on (today's rule).
  2. `irritability` is `high` and her patience with him is already low:
     the same reading that puts the impatient directive in `[mood]`
     (`patience` in scope and under 0.35).
  3. `irritability` is `high` and the card says `moody = true`: a moody
     persona takes it out on him whatever her patience.

  At `tones.mean = 0` the tone stays off. Outside a cold war the message
  carries a line of its own in place of the cold-war line, one for case 2
  and one for case 3 (§9.6); when both hold, case 2's. On a `mean` turn,
  whatever drew it, the `irritability` line of `[mood]` is left out: that
  line says the fire is not aimed at him, and this turn's says it is.

The order among the tone draws is unchanged.

### 9.6 The words

Fixed copy. The `[mood]` lines:

| Feeling | `mid` | `high` |
|---|---|---|
| `anxiety` | 你心里有点不踏实，话里会多一点确认 | 你心里发慌，定不下神：语气发紧，容易多想 |
| `dejection` | 你有点提不起劲，语气淡淡的 | 你心情很低落：没什么兴致，也不强撑着热情 |
| `irritability` | 你有点烦，耐心比平时少 | 你心里很烦：语气冲，但不是冲着对方 |
| `fear` | 你心里有点怕，想有人陪着说说话 | 你很害怕，没有安全感：话里发紧，想要有人在 |
| `elation` | 你心情不错，话里带着轻快 | 你正高兴着，藏不住：语气上扬，爱接话 |
| `play` | 你有点想逗人，话里带点玩笑 | 你玩心很重：爱开玩笑、接梗、故意逗对方 |

The other lines:

| Where | Line |
|---|---|
| A turn that wakes her (§11.3) | 现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意 |
| `mean`, case 2 | 你本来就对对方没什么耐心，现在又正烦着：话里带刺，回得冷淡简短 |
| `mean`, case 3 | 你烦得很，谁来都没好脸色，对方也一样：话里带刺，回得短 |
| The nap, on waking (§11.5) | 小睡了一会儿，对方那时发来的消息你现在才看到 |
| The nap, under way or as a recent event | 小睡（约…后结束） · 小睡（…前结束，期间对方的消息你没有回） |

## 10. Wire

- **`needs`** on the `body_state` frame, on `GET …/effects` and in a voice
  snapshot gains `anxiety`, `dejection`, `irritability`, `fear`, `elation`
  and `play`, each `low` / `mid` / `high`. A stored value without them
  reads them as `low`. With a judge configured, a text turn always sends
  the `body_state` frame: her levels are known from her first judged turn
  on, so the frame is there also when no effect is at work and every level
  is at rest.
- **`GET …/effects`** gains `sleep`: `{ "asleep": bool, "until": timestamp }`
  for a persona who sleeps, `asleep` by the rule of §11.1 and `until` the
  next moment it changes by the clock and the quiet rule (the end of her
  window, the moment she falls asleep, or the start of the next window);
  `null` for one who does not. `changes_at` also
  counts the next level change of any of the ten dimensions and the next
  sleep boundary. The next level change has no closed form; step the fold
  forward to find it.
- **The PDE verdict** takes `signal` and drops `needs` (§7.1).
- **Events:** the kind `asleep` is `napping` everywhere a kind is named
  (§11.5).
- **Event draw factors** (`needs_factor`, `indulgence_factor`) read the
  derived levels and are otherwise unchanged.

## 11. Sleep

### 11.1 Who sleeps and when

A persona sleeps when her card sets `timezone` to a valid IANA zone. The
fallbacks her clock has elsewhere (the request's `user_timezone`, then
`Asia/Singapore`) do not apply: without a zone on the card she does not
sleep, and everything is as today.

Card v1.7.4 adds `chronotype`:

| `chronotype` | Asleep, on her clock |
|---|---|
| `normal`, or absent | 01:00 to 07:00 |
| `nightowl` | 04:00 to 10:00 |

The window is the same every day and is computed from the clock; no row
records it. Sleep does not depend on a judge being configured.

**She does not fall asleep in the middle of something** *(owner's ruling)*.
Inside her window she is **asleep** at a moment when both hold:

- no user message reached her in the 30 minutes before it, and
- no incident is under way (a date and anything the two are doing together
  are incidents; a background such as a trip or an illness does not keep
  her up).

Otherwise she is awake, in the window or out of it. A chat that runs past
the hour keeps her up; she is asleep once it has been quiet for 30 minutes.
All of this is derived from the clock, the message times and the events
table. Nothing is stored.

### 11.2 What sleep does to her state

§7.5, over the spans she is asleep: her mood recovers three times faster
and time away does not run, and falling asleep ends the wait for an answer. For the fold, the
spans are her window from 30 minutes after the snapshot's message, less any
incident.

### 11.3 A message while she sleeps

A 1:1 text turn whose user message arrives while she is asleep wakes her.
She replies; the turn runs as any other.

- **The woken line.** The reply's prompt carries one line saying a message
  woke her (§9.6). It is on the waking turn and on the turns that
  follow it in the same run of messages (each within 30 minutes of the one
  before, still inside the window), so the reply keeps knowing what hour it
  is for her. A run that began before the window, or while she was up, has
  no such line.
- **The cost.** The first waking turn of a window adds `irritability`
  +0.12 (Drivesoid's `sleep_interrupt`). The snapshot records when
  (`woke_at`, §8.1); a second waking in the same window adds nothing.
- **The judge is not told.** Its decision to reply, ghost or send a picture
  rests on what it rested on before, so sleep adds no path to silence.

No tone is added: `drowsy` stays what it is, a turn after waking beside the
user.

### 11.4 What stops while she sleeps

- The events route draws nothing inside her window, by the clock alone,
  and answers as it does when nothing is drawn.
- She raises no life-choice ask on a turn that carries the woken line. A
  turn that kept her up past the hour is an ordinary turn.

An incident or a background already under way runs on. `/open`, group chat
and voice are unchanged.

### 11.5 The nap

`EventKind::Asleep` becomes `EventKind::Napping`, wire name `napping`. Its
rule (weight, cooldown, one to four hours, an offline kind) is unchanged;
its words change from having been asleep to having napped. Migration `0101`
renames stored rows: `engine.persona_events` rows of kind `asleep` become
`napping`. There is no alias: `asleep` in a caller's `kinds` or a card's
`prefer_events` is an unknown name and is treated as one is today.
`asleep_together` keeps its name.

## 12. Compatibility and migration

- **Judge prompt.** A deployment's judge prompt must ask for `signal` from
  this version on. One that still returns `needs` moves her state by
  messages, actions, events and time only.
- **Stored needs.** Old rows seed the new state (§8.1). An earlier image
  reads a v2 snapshot as no rating.
- **`napping`.** Breaking for a caller that names or renders `asleep`. An
  earlier image does not know `napping`; roll back the image before the
  migration is relied on, or expect those rows to be skipped.
- **Give direction.** A give of a habit item now lowers `indulgence`.
- **Deploy order.** Run `0101`, then start the image.

A migration guide in `docs/migrating/` covers these (English).

## 13. Delivery

One pull request at a time, into `dev`.

1. **The port.** The pure dynamics module in `eros-engine-core` with its
   scenario tests (§14), and this document. Nothing calls it; no behaviour
   changes.
2. **Needs 2.0.** The ten dimensions and their tables, `signal`, the
   snapshot and the fold, the judge line, the reply line's rhythm, the two
   tone draws, the wire keys. The builder may split it in two (state and
   wire, then expression) if it reads better.
3. **Sleep.** The window, the woken turn, the paused draw and asks, the
   effects `sleep` object, `napping` and `0101`, card v1.7.4.
4. **Docs.** `life-events-needs`, `api-reference`, `model-config`,
   `llm-audit`, the card document, each with its translation; the migration
   guide.
5. **A new migration baseline.** Before the release, the migration chain is
   squashed into a new baseline so that v3.2.0 installs from nothing, as
   v2.5.0 did *(owner's addition)*. It has a design document of its own
   and is not specified here. Migration `0101` of this document lands
   before that squash and is folded into it.
6. **Release** v3.2.0 by the repository's release checklist.

The downstream web client needs the new `needs` keys, `napping`, the
`sleep` object and the judge prompt change. That is an issue filed on its
repository, not work in this plan.

## 14. Testing

The port's tests are Drivesoid's acceptance scenarios
(`scripts/simulate.js`) rewritten over the dimensions kept, asserting the
shape of a curve and not a tuned number:

- A fight then making up: `anxiety` rises through the fight, falls after,
  and a residue stays in `base` and in `mood` two hours on.
- Affection repeated inside the window: each repeat moves less; the value
  does not pin.
- A week of quiet days: no ratchet, no drift; the feelings end near
  temperament.
- Coldness then a kind word: relief is real and is not total.
- A high-stakes message left unanswered: `anxiety` climbs by steps and
  stays under its cap.
- A timing signal with no context: no change.
- A fear raised before sleep is lower on waking than it would be awake.

The engine's own:

- She craves; an accepted give of the item brings `indulgence` under
  `high`; it returns sooner with more habits.
- Hours away bring `social` to `high`; a week away leaves it there; a few
  messages bring it back.
- A give moves the `mood` of neither `indulgence` nor `outing`.
- A chat that crosses the start of her window stays ordinary; after 30
  quiet minutes the next message wakes her.
- The same snapshot and inputs fold to the same state, and a re-driven turn
  reads the same state before its own row.
- An old-shape row seeds the state.
- A feeling at `mid` or `high` puts its line in `[mood]` on every turn it
  holds and on none after; no feeling appears in `此刻的需要`.
- `[reply_length]` drops one tier on high `irritability` or `dejection`,
  and one tier, not two, when `listen` holds as well.
- `mean` outside a cold war is drawn in the two cases of §9.5 and in no
  other.
- A turn in her window gets a reply and the woken line; a second one in the
  same window adds no `irritability`.
- No draw and no ask inside her window; a persona with no `timezone` never
  sleeps.

No test asserts on wording or on how a reply reads.

## 15. Left open

Nothing is left to the owner: the copy is fixed in §9.6.

**To the builder.**

- File and type names; how the ten dimensions are held in Rust.
- The exact `UserAction` and `EventKind` members behind the families in
  §7.3 and §7.4, read from the enums with the stated intent.
- The step and the horizon of the search for the next level change.
- How an invalid `chronotype` word is read, following the card's existing
  convention for a word outside a list.
- Whether pull request 2 is one or two.

## 16. The author's calls

For the owner to check while reading. Each can be overturned without
touching the rest.

**The state and its inputs**

1. No confidence value on the label; the factor is 1.
2. `intimate_reference` and `intimate_event` are not labels here.
3. The `emotional` column of §7.1, the `elation` column apart from
   `fear_death`, and every row of §7.3 and §7.4.
4. The needs' parameters and the level thresholds (§5.2, §5.3).
5. `indulgence` returns through its temperament and `tau`, set by the habit
   count, and so still rests at `high` for a persona with a habit.
6. The definitions of a quick reply and a hot conversation (§7.2); `pat`
   among the comforting gestures and a `gift` read as a give of anything
   else (§7.3).
7. Together actions move her state through their event rows, not through
   the turn, so the turn that starts one does not yet show it. One accepted
   during a date moves nothing of its own.
8. A turn the judge ghosted starts no unanswered thread.
9. The rate of `social`'s time-away term (0.017 per awake hour), set so
   that `high` comes at about nine hours, the figure the owner was shown.
   Drivesoid's rate, 0.04, would bring it at about four.
10. Not ported: circadian offsets, display noise, whims, display couplings,
    and the time-away rows of the feelings (§7.5).
11. A fall in `social` from a message stops at its temperament (§7.2).

**How it shows**

12. The rhythm of the need line is `0.7^count`, reset when the level
    changes. A feeling's `[mood]` line starts at `mid`.
13. A feeling's line renders wherever `[mood]` does and is not gated by the
    affinity scope.
14. `listen` and a high feeling drop the reply length one tier between
    them, not two.
15. "Low patience" in §9.5 is the reading `[mood]` already uses (in scope
    and under 0.35); the owner's 情绪化 is read as the card key `moody`.
16. The judge still reads the feelings on its `[需求]` line and may write
    them into its `inner_state` sentence; that second, softer channel is
    left as it is.
17. Voice keeps its frozen, whole line, the four needs only.
18. The six feelings are added to the wire `needs`, and `sleep` to the
    effects read.

**Sleep**

19. The judge is not told she was woken.
20. The cost of being woken is taken once per window; no sleep debt.
21. The events route stops by the clock alone; her asks stop only on a
    turn with the woken line.
22. `chronotype` as the card key's name.
23. No alias for `asleep`.
