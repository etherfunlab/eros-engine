# The water group and goodwill — Design

- **Date:** 2026-12-13
- **Status:** Approved
- **Type:** Engine change. One migration (`0099`, an additive column).
  Additive wire change: `goodwill` on the affinity read. Behaviour changes:
  goodwill rolls before the judge on action turns, on text turns while she
  is offline, and on text turns that may ghost (§5).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-11-27-together-action-groups-design.md` (the groups),
  `2026-11-28-dance-styles-design.md` §7 (the taste roll),
  `2026-10-16-life-events-offline-and-scares-design.md` §4.2 (the offline
  ghost), `2026-08-16-affinity-40-design.md` (judge levels and endpoints).

Two independent parts, one spec: §2 the water group, §3–§7 goodwill.

## 1. Intent

**Water group.** The everyday water activities done together get a group of
their own, so the docs and the clients can show them together. It is a
label: nothing the engine decides changes. The engine sends no group on the
wire (`ActionGroup` is not serialized), so a client learns the group from
the docs; the web issue says so.

**Goodwill.** The relationship lines (bond, chemistry) say how she and the
user stand. Goodwill says what she makes of the user as a person: their
character, read from how they treat her. It is per relationship (each
persona has her own view of them), continuous in −1..=1, starts at 0, and is
moved by the affinity judge's verdict with no judge of its own. It changes
probabilities only: how easily the user's actions are accepted, whether she
answers while offline, how readily she ghosts. It never reaches any prompt
text, the image composer or the reply's content. *(Owner's rulings.)*

## 2. The water group

`ActionGroup` gains `Water`. Its four actions and their kinds:

| action | kind | was |
|---|---|---|
| `swim_together` | `swimming_together` | general |
| `scuba_dive_together` | `scuba_diving_together` | thrill |
| `surf_together` | `surfing_together` | thrill |
| `windsurf_together` | `windsurfing_together` | thrill |

The naturism group does not change: `skinny_dip_together`,
`free_dive_together` and `surf_naked_together` stay there. Hot spring and
sauna stay general. *(Owner's rulings: membership, naturism untouched.)*

**Nothing the engine decides changes** *(owner's ruling: label only)*. Every
reader of the group keeps today's outcome for these four kinds:

- **Taste.** Already read per action ahead of the group (`taste_of`,
  `pde.rs`): surf, windsurf and scuba read `sea_activities` then `risky`;
  swim reads `water`. The group arm (`Thrill → risky`) is never reached for
  them. Unchanged.
- **Refusal cost** (`UserAction::refusal_lines`): swim keeps chemistry;
  scuba, surf and windsurf keep bond. The thrill arm no longer covers the
  three, so an explicit arm keeps them on bond.
- **fkk** (`undressed_by_fkk`), **emotional tone** (`tone.rs`), **story
  director**, **chemistry-drop end**, **clothing in the picture**,
  **is_wet**: water reads as general and thrill already did for these four
  (half undressed with a naturism counterpart, not emotional, reaches the
  story director, not ended by a chemistry drop, engine-written swimwear,
  wet). Every `match` on `ActionGroup` treats `Water` like `General` unless
  a reader needs otherwise; the builder checks each.

The docs' group table (`life-events-needs.md` and its translations) gains
the water row, and the four leave the general and thrill rows. The refusal
table stays as it is.

## 3. Goodwill: the value

- A `double precision` in `[-1, 1]`, on `engine.companion_affinity`, default
  `0`. One row per session, so per relationship *(owner's ruling: per
  persona, not shared across a user's personas)*.
- **Approach A** *(owner's choice)*: a stored column, updated inside the
  existing row-locked affinity commit. Approach B (re-folding every judged
  event's `state_after` each turn, no column) was rejected: unbounded reads
  per turn, a clamped running sum that SQL cannot aggregate, and history
  before the grade snapshot reads as level 2, so it would credit only falls.
- **No decay** over time and no reset on a status change. A value nobody
  moves stays where it is.

## 4. Goodwill: how it moves

The rule reads the **judge's levels**, not the derived endpoints. The
request's wording was "warmth > 0.5 rises, patience < 0.5 falls"; read on
the derived `warmth`/`patience` it fails both ways:

- the derived values fold in the chemistry and bond lines (`endpoint_value`,
  `affinity.rs`), the relationship goodwill is meant to stand apart from;
- at the judge's level 2, "the vast majority of turns" by its prompt,
  derived patience is at most 0.5, so `patience < 0.5` holds on nearly every
  ordinary turn and goodwill would sink through normal conversation.

So, per committed affinity evaluation:

```
step = 0.0
if warmth level == 3: step += STEP_UP
if patience level == 1: step -= STEP_DOWN
goodwill = clamp(goodwill + step, -1, 1)
```

- `STEP_UP = 0.01`, `STEP_DOWN = 0.05`: one cold or offended turn weighs
  five warm ones *(owner's ruling)*. The two signals are far apart in
  frequency: on a production deployment over 30 days the judge read warmth
  3 on 70 % of its turns and patience 1 on 3 %. Replayed over those turns,
  sessions of 30 turns or more end with goodwill at 0.17 / 0.35 / 0.73
  (quartiles) and 6 of 31 reach 1; at a symmetric 0.05, 25 of 31 reach 1 in
  a median of 28 turns.
- A level the judge omitted, or a skipped eval, moves nothing.
- Where: the shared `write_graded` helper (`eros-engine-store/src/affinity.rs`,
  beside the `w.levels` overwrite), which both `persist_with_event`
  (`Grading::Turn`) and `persist_activity_in_tx` (`Grading::Activity`) call. A date's settlement counts as one step, from its own
  judge levels.
- A turn decided before the judge still runs the judge for affinity, so its
  levels move goodwill as any other turn's do. A turn that ghosts without
  the judge (offline, §5.3's ghost) moves nothing.
- The event row's `state_before` / `state_after` snapshot carries `goodwill`
  (the readout for replay).

## 5. Goodwill: what it changes

All rolls are uniform `r ∈ [0, 1)`, drawn in the engine, and each is
independent of the others. With `g` the session's goodwill as read at the
start of the turn:

### 5.1 Action acceptance

A new roll right after the taste roll (`stream.rs`, the `taste_roll` site),
reached only when no rule refused and the taste roll left the turn to the
judge:

- `g > 0` and `r < ACCEPT_SCALE · g` → accepted before the judge;
- `g < 0` and `r < REFUSE_SCALE · |g|` → refused before the judge;
- otherwise the judge decides, as today.

`ACCEPT_SCALE = REFUSE_SCALE = 0.3`: at `g = 1`, 30 % of the turns the
judge would have decided are accepted outright.

It joins the taste roll's outcome path: the result feeds
`decided_before_judge`, so the judge is told the outcome as it is told the
taste roll's (the outcome, never goodwill), and `apply_forced_accept` /
`apply_forced_refusal` hold it. A goodwill refusal costs what a taste-roll
refusal costs.

Applies to every action that reaches the judge, together actions and
gestures alike, except two, which the judge alone decides:

- `break_up`: "more easily accepted" would mean the better she thinks of
  the user, the more readily she lets them go *(engine's call)*;
- `propose`: an accept before the judge would make her engaged with no
  judge reading the moment *(owner's ruling)*.

`bluff`, `threaten` and `trick` roll like any other action (accepted, she
falls for it), and so do the passion actions, `strip`, `ask_strip` and a
passion-group `ask_wear`, behind their compatibility rules *(owner's
rulings)*.

### 5.2 Replying while offline

Today a text turn while her foreground event is offline ghosts without the
judge (`stream.rs`, the `offline_now` branch). New: before that branch,

- `g > 0` and `r < OFFLINE_REPLY_SCALE · g` → the turn skips the offline
  ghost and runs as a normal turn (judge, reply, which may itself ghost).

`OFFLINE_REPLY_SCALE = 0.5`. Her offline event stays in her context as it
does for an action turn while offline today, so the reply knows she is
busy; goodwill itself is not mentioned anywhere.

### 5.3 Ghosting

On a text turn (no action, no forced image) with ghosting on and not on a
date, before the judge:

- `g < 0`, `ghost::ghost_permitted` passes, and `r < GHOST_SCALE · |g|` →
  the turn ghosts without the judge.

It is not rolled on a turn she owes a reply: one that answers her pending
ask (the turn `convert_ignored_ask` settles), or one meant to speak of an
offline stretch, a false alarm or a check-in. So the roll sits after those
reads, and such a turn goes to the judge as today *(engine's call)*.

`GHOST_SCALE = 0.3`. Unlike the offline ghost this one is her choice, so it
goes through the ghost accounting (`record_ghost`: `ghost_streak`,
`last_ghost_at`, `total_ghosts`), which keeps the hard-safety protections
(message floor, no third in a row, one-hour cooldown) binding on it and on
the judge's own ghosts after it. The judge's own ghost proposals are
unchanged.

### 5.4 Not touched

Proactive messages, her life choices and asks, group chat turns (no
actions, no ghost roll there), voice, dreaming. Goodwill is read in no
prompt and no composer input.

## 6. Constants, wire, migration

- The six constants (`STEP_UP`, `STEP_DOWN`, `ACCEPT_SCALE`, `REFUSE_SCALE`,
  `OFFLINE_REPLY_SCALE`, `GHOST_SCALE`) are code constants in
  `eros-engine-core`, not config knobs. Each roll is a pure function in core
  taking `g` and `r`, like `taste_roll`.
- Migration `0099`: `ALTER TABLE engine.companion_affinity ADD COLUMN
  goodwill double precision NOT NULL DEFAULT 0` with a `CHECK` on
  `[-1, 1]`. Additive: an older image ignores the column and its inserts
  take the default. Rollback: run the previous image; the column stays.
- The affinity read the clients use carries `goodwill`. Clients decide
  whether to show it.

## 7. Goals, non-goals, anti-goals

**Goals.** The water group as a label; goodwill stored, moved by the
judge's levels, and changing the four probabilities of §5.

**Non-goals.** Any change to the judge's prompt or schema; a goodwill
judge; sharing goodwill across a user's personas; any new rule for the
water group; decay.

**Anti-goals.** Goodwill appearing in any prompt, composer input or reply
text; the water group changing any outcome for its four actions.

## 8. Left to the builder

Where in `UserAction` / `EventKind` the arms go; how the roll outcomes are
recorded beside the taste roll's for replay (one is required, §4's
snapshot covers the value, not the rolls); which affinity DTO gains the
field; the docs pass (`affinity-model.md`, `life-events-needs.md`,
`api-reference.md` and their translations) in a separate docs PR; a web
issue for the water group label and the new field.
