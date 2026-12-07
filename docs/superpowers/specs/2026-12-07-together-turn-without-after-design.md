# A turn that starts a together event keeps no place from before it

## 1. Intent

On the turn where she accepts a together action and its event starts, the
picture shows that activity. Today it can show the activity of the turn
before, and the turn after then shows the right one.

The cause is the scene the turn is given. The scene director runs beside the
judge, so it answers twice: `now`, where she is and what she is doing as the
turn begins, and `after`, where an accepted action takes her. The turn's
scene is `after` when the action is accepted and `after` is not empty, and
`now` otherwise. A director that leaves `after` empty on an accepted
together action hands the turn the scene from before the action. That scene
is the reply's `此刻所在`, the composer's and the steward's `[此刻所在]`, the
place written to the scene state, and the secretary's `[本轮场景]`.

Read on a production deployment: one account, five characters, 2026-11-21 to
2026-12-07, the director on from 2026-12-04; code read at `v2.10.3`. The
picture counts are keyword matches over a few dozen rows, not rates.

- The director wrote `after` on 4 of 80 accepted action turns.
- 34 pictures are of an accepted together action that followed a different
  one within 45 minutes.

| | before the director | with the director |
|---|---|---|
| pictures | 22 | 12 |
| `[最近场景]` names the previous activity | 22 | 12 |
| `[此刻所在]` names the previous activity | no such section | 8 |
| the composer's subject names the previous activity | 1 | 6 |

- All 6 are among the 8 whose `[此刻所在]` names it. The composer prompt in
  use carries the built-in rule that `[此刻状态]` wins where the two disagree.
- After those 12 turns the secretary's note names only the previous activity
  on 3, so the turn after can start from the same place again.
- The same happens inside one kind. Of 12 pictures of an accepted
  `sex_together` that carry `[此刻所在]`, 4 start it, 6 name another act than
  the one under way, and 2 repeat the act under way. On the 6, `now`
  describes the act before.

Of the two sources #643 lists, `[此刻所在]` is the one that carries the
previous activity into the picture. `[最近场景]` held it on every one of the
34 turns and no picture followed it alone before the director.

## 2. Goals, non-goals

Goals
- On a turn that starts a together event, no place from before the action
  reaches the picture.
- The reply still reads where she just was.
- The fix does not depend on a deployment's director or composer prompt.

Non-goals
- No change to when the director is asked, to what it reads, to the example
  prompt, or to how often a model writes `after`. A turn whose `after` is
  written is unchanged.
- No change to `[最近场景]`, `[此刻状态]` or `[对方最新消息]` on such a turn.
- No change to a turn that sends again the together action already under
  way, to an accepted action that places no event (a hug, a give, a `photo`,
  an `ask_wear`), to a refused action, or to a turn with no action.
- A reply that goes along with an action the judge refused. On the same
  deployment 7 of 52 refused turns read that way. The verdict sentence is in
  each of those prompts, and neither the template, the reply model, the
  action nor an event under way separates the 7. Left as it is.

## 3. Owner's rulings

- The fix is a fallback for a missing `after`, not a change to the director.
- On such a turn the picture reads no place, and the reply reads the
  director's `now` as `刚才所在`.
- An action continues the event under way only when the kind and the words
  both match. A `sex_together` naming another act starts a new one.
- The reply to a refused action is not changed.

## 4. Design

### 4.1 The turn in question

A turn **starts a together event** when the event it counts as starting,
the one its accepted together action places, is not the one already under
way: the slot its kind takes holds nothing, or an event of another kind, or
one of the same kind with other words. The words are the ones the action
carries onto its event: a `custom_together`'s text, a `sex_together`'s act,
a dance's style.

An action that places the kind and the words already under way continues
it: the same action sent again. On those turns `now` already describes the
activity, and they are unchanged. Each action type places a kind of its own,
so another type always starts a new event (a `hot_spring_naked_together`
during a hot spring).

### 4.2 What each reader gets

On a turn that starts a together event, when the director's `after` is
empty:

| Reader | Today | With this change |
|---|---|---|
| The turn's scene | `now` | none |
| Reply prompt | `此刻所在：{now}` | `刚才所在：{now}`, no `此刻所在` |
| Composer, steward | `[此刻所在]` with `now` | neither `[此刻所在]` nor `[刚才所在]` |
| Picture row `inputs` | `place` | `place` and `last_place` both empty |
| Scene state | `now` written as her place | nothing written by the turn |
| Secretary | `[本轮场景]` with `now` | `[本轮场景]` `（无）` |

The composer's and the steward's payloads on such a turn are the ones a
deployment without a director sends. The secretary's `[上次所在]` and what
its note does to the stored place are unchanged.

When the director gives no answer on such a turn, the reply carries the
stored place in its window as `刚才所在`, as today, and the picture reads
neither section. *(My call: that place is from before the action as well.)*

### 4.3 The director's row

The row of such a turn has `status = 'ok'`, an empty `scene` (`''`, as a
secretary row that noted nothing; `NULL` stays the row without an answer),
and in its payload `now`, an empty `after` and `used: "before"`: `now` was
read as where she was before the action. *(My call.)*

### 4.4 An example

The turn before was a shower together. This turn accepts a sauna together
and the director answers `{"now": "在浴室里和对方淋浴", "after": ""}`.

```
composer, steward
  [此刻状态]
  和对方一起蒸桑拿
  (no [此刻所在], no [刚才所在])

reply
  - 刚才所在：在浴室里和对方淋浴
  - 正在经历：和对方一起蒸桑拿（刚开始）
```

## 5. Approaches

1. **The picture reads no place; the reply reads `now` as `刚才所在`.**
   Picked. The picture's inputs are the ones measured before the director,
   and the reply keeps the place, which the templates that send no history
   have no other source for. Cost: one read that differs between the reply
   and the picture.
2. Neither reads a place. The picture is the same. The reply of that turn
   has `正在经历` and nothing about where.
3. Both read it as `刚才所在`: the turn is treated as one the director gave no
   scene for. The smallest change. The built-in composer prompt lets
   `[此刻状态]` and the recent scene win over `[刚才所在]`; it already lets the
   state win over `[此刻所在]`, and under that rule 6 of 8 pictures followed
   the place.

Asking the director again once the verdict is known adds a call to every
such turn. Rewording the example prompt so `after` is always written rests
on a model's compliance and does not reach a deployment's own prompt; the
fallback is needed either way.

Neither approach 1 nor approach 3 has been replayed against the 12 composer
payloads. The counts above are the only measurement behind the choice.

## 6. Left to the builder

- Where the rule lives. `scene::chosen` returns the scene and the `used`
  word; `TurnFacts` carries `scene` and `last_scene` and is what the reply
  and both picture entrances read; `picture_scene` and `picture_state` are
  the existing picture-only reads.
- The words under way. A stored `custom_together` and a stored dance carry
  theirs on the event as read; a stored `having_sex_together` carries none,
  and its act is on the user's message the row points at.
- Tests, on a turn that accepts a together action with the director
  answering an empty `after`:
  - nothing under way, and another kind under way: the reply has
    `刚才所在` with `now` and no `此刻所在`; the composer's and the steward's
    payloads have neither section; the picture row has neither input; the
    stored place is untouched before the secretary; the secretary's payload
    has `[本轮场景]\n（无）`; the director's row is as §4.3.
  - the same kind and words under way: every payload byte-identical to
    today's.
  - the same kind under way with other words (a `sex_together` naming
    another act, a `custom_together` with another text): as the first case.
  - the director giving no answer, a stored place in its window: the reply
    carries it, the picture reads neither section.
- Unchanged, byte-identical to today's: `after` written; a refused action;
  an accepted action that places no event; a turn with no action.

## 7. Sequencing

One code PR with this spec; it references #643. The docs go in a PR of their
own: `model-config` (the turn's scene) and `llm-audit` (the director row's
`scene` and `used`), both languages.
