# Injection by chance, and the sources a view needs

Status: Approved by the owner, 2026-12-26. Ships in v3.3.2.

## 1. Intent

Two groups of a chat prompt carry what the user's other personas learned:
the shared memories a turn recalls, and the user's views. Both are filled
whenever something matches: a recalled row is always shown, and the views
group is filled to its budget on every turn.

The shared `everyday` domain can still grow without bound, and changing what
the scan extracts risks extracting too little. So the tightening is done on
the read side, and for views with it:

- A persona who is closer to the user reads more of what is shared, and a
  recalled row is shown only some of the time.
- A persona whose chemistry with the user is higher reads more of the user's
  views. Views are held lower than shared memories on purpose: fewer lines,
  and less of the same view repeated into every reply, where it steers how
  the persona behaves.
- A view reaches a persona only when that persona is among the ones it came
  from, or when it came from enough personas to be about the user and not
  about one relationship.

## 2. Goals, non-goals, anti-goals

- Goal: each shared memory a turn would show is shown with a probability
  that rises with the bond tier and with the user's fame.
- Goal: each view line a turn would show is shown with a probability that
  rises with the chemistry tier and with the relationship's goodwill.
- Goal: a view is eligible for a persona only by its sources (§5.3).
- Goal: every number is the deployment's, in the configuration.
- Non-goal: any change to what the scan or the view reader writes.
- Non-goal: any change to `[limits]`, the private layer (situation, health),
  the relationship's raw lines, the arc, the episodes, the journal, or the
  world director's read.
- Non-goal: replacing a gate that exists. The scope, the tier ramp of shared
  recall, the `love` and `kink` thresholds, the level a view needs, the
  rotation by category and the budget all stay; this adds to them.
- Anti-goal: a default. With a configuration that does not carry the new
  tables, every prompt is what it is without this design.
- Anti-goal: refilling. A row or line the roll leaves out is not replaced by
  the next candidate; that would keep the count where it was.

## 3. Constraints

- Ships in v3.3.2, a patch: no migration, no new required configuration
  key, no change to a request or response shape.
- The public repository names no downstream.
- A turn gains no sequential round trip: what the roll needs is read
  beside what the turn already reads.

## 4. Approaches

1. A pure function in core from tier and lift to a probability, and the
   rolls drawn in the server at the two points of selection (chosen). It is
   how every other roll of the engine is built: core takes the roll as a
   number, the server draws it.
2. Filtering in SQL with `random()`. The rule would live in two places and
   could not be tested without a database.
3. A roll derived from the message id, so that a retried turn shows the
   same rows. No other roll of the engine is reproducible, and a retried
   turn already differs in its other rolls.

## 5. Design

### 5.1 The probability

One rule, used twice. A line of affinity has its rungs in order, lowest
first; the base probability rises in equal steps from 0 on the lowest rung
to `base_max` on the highest:

| Line | Rungs, lowest first | Step |
|---|---|---|
| bond | −3, −2, −1, 1, 2, 3, 4, 5 | `base_max` / 7 |
| chemistry | −2, −1, 1, 2, 3, 4, 5 | `base_max` / 6 |

The lift is `lift_max` times the positive part of a value in −1..=1: at 0
or below it adds nothing, at 1 it adds `lift_max`. The probability is base
plus lift, never above 1.

The tier is the signed tier of the turn's affinity (`bond_tier_signed`,
`chem_tier_signed`), the affinity the turn's recall gate is built from. A
relationship with no affinity yet is on rung 1.

With the numbers the owner gave:

| | −3 | −2 | −1 | 1 | 2 | 3 | 4 | 5 | lift at 1 |
|---|---|---|---|---|---|---|---|---|---|
| shared memory, by bond (`base_max` 0.7) | 0 | 0.1 | 0.2 | 0.3 | 0.4 | 0.5 | 0.6 | 0.7 | +0.3, by fame |
| view, by chemistry (`base_max` 0.5) | | 0 | 0.083 | 0.167 | 0.25 | 0.333 | 0.417 | 0.5 | +0.3, by goodwill |

### 5.2 Shared memories

After a turn's recall has chosen the shared rows it would show (the
categorised rows `Recalled::render` keeps: gated, within the floors, within
K), each of those rows is rolled once, on its own, against the probability
of §5.1 by the bond tier and the user's fame. A row that loses is left out.
Nothing takes its place.

- The roll is new on every turn.
- It covers the shared layer's categorised rows only. The relationship's raw
  lines, the situation lines and `[limits]` are not rolled.
- A turn whose rows all lose still reads as a turn whose search found rows:
  the prompt does not say she has just met him.
- The existing ramp stays in front of it: at a higher tier of 1 no shared
  row is chosen, at 2 half of K, whatever the probability says.
- Fame is the user's, one value for all their personas, read beside the
  turn's other reads; a failed read is fame 0.
- It applies at every site that recalls through `recall_memory`: 1:1 text
  replies of every kind, group seats, voice.

### 5.3 The sources a view needs

A view is eligible for a persona when either holds:

- the persona is one of its sources; or
- it has at least `min_sources` sources.

A source is a persona on the supporting side of the view's evidence: an
instance, or a group session, which counts as one source of its own. Days
do not multiply sources, and the opposing side adds none.

A seat replying in a group session is among the sources of a view that
group session is a source of: it was there. In that persona's 1:1 chat the
group session is a source like any other, and the persona is among the
sources only through its own 1:1 evidence.

Eligibility is decided before the lines are chosen: an ineligible view takes
no part in the rotation and none of the budget.

### 5.4 Views

After a turn has chosen its view lines (level, scope and tier gate,
eligibility by §5.3, rotation by category, budget), each chosen line is
rolled once against the probability of §5.1 by the chemistry tier and the
relationship's goodwill. A line that loses is left out and nothing takes its
place.

- The roll is new on every turn of a text chat.
- A turn whose chosen lines all lose still reads as a turn that had lines:
  the prompt does not say she has just met him. A turn with no eligible view
  to choose reads as it does today with no view to show.
- Goodwill is the relationship's, read with its affinity.
- It applies at every site that builds the views group: 1:1 text replies,
  group seats (each seat by its own relationship), voice. In voice the roll
  is made once, when a call freezes its views on its first turn: the lines
  chosen for that turn are rolled, the ones that win are frozen, and every
  turn of the call sends them under its own scope and gate. The prompt's
  prefix stays byte-stable across the call.

### 5.5 Configuration

Two optional tables. Each is all or nothing: absent, the roll (and for
views the source rule) does not exist; present, every key of it is required.

```toml
[tasks.embedding.recall_chance]
base_max = 0.7   # at bond tier 5; 0 at the lowest bond tier
lift_max = 0.3   # added at fame 1; nothing at fame 0 or below

[tasks.view_extraction.injection]
base_max = 0.5     # at chemistry tier 5; 0 at the lowest chemistry tier
lift_max = 0.3     # added at goodwill 1; nothing at goodwill 0 or below
min_sources = 3    # a view from this many personas reaches every persona
```

- `base_max` and `lift_max`: each from 0 to 1 inclusive. The engine does
  not require their sum to stay under 1; the probability is capped at 1.
- `min_sources`: at least 1.
- A value outside its range, a missing key in a present table, or either
  table on another task refuses the boot, naming the key.
- `[tasks.view_extraction.injection]` without `[tasks.view_extraction]` is
  refused: there are no views to inject.

The example configuration shows both tables commented out, with the numbers
above.

### 5.6 What is logged

The shared-memory roll is logged on a line of its own beside the recall line:
how many rows were chosen, how many the roll kept, and the probability. The
views roll is logged on the views line: how many views were eligible, how many
lines were chosen, how many the roll kept, and the probability. In voice that
line is written once per call, at the freeze. No table, no column.

### 5.7 Documents

`docs/memory-layers.md` and `docs/insights.md` with their `.zh.md`,
`docs/model-config.md` and `.zh.md` for the two tables, and the v3.3.2
migrating guide, which gains both tables under what is opt-in.

## 6. What a production deployment showed

Read-only aggregates, the day after its upgrade to v3.3.

| | |
|---|---|
| Relationships active in the last 7 days | 82 |
| Of them, chemistry tier 1 or below / bond tier 1 or below | 49 / 36 |
| Users whose fame is between 0 and 0.1 | 147 of 148 |
| Relationships whose goodwill is between 0 and 0.1 | 1,854 of 1,883 |
| Views at `mid` or `high` from one persona / two / three or more | 627 / 403 / 275 of 1,306 |
| Eligible views per active relationship, before and after §5.3 | median 12, then 6 |

The lift is near nothing today: what a deployment sees at first is the base.

## 7. Who decided what

**The owner:**

- The roll for shared memories by bond with a lift by fame, 0 to 0.7 and 0
  to 0.3; for views by chemistry with a lift by goodwill, 0 to 0.5 and 0 to
  0.3; why the two differ.
- The base rises from the lowest negative tier, in equal steps.
- The roll is made after the selection, and nothing is refilled.
- A view needs the persona among its sources, or three sources.
- Extraction is not changed.
- It ships in v3.3.2.

**The author's, open to change:**

- Each row and each line is rolled on its own, anew on every turn.
- The lift is the positive part only: fame or goodwill below 0 takes nothing
  off the base.
- A source is a persona on the supporting side; a group session is one
  source.
- The existing ramp of shared recall (none at tier 1, half at 2) stays in
  front of the roll, so a bond tier of 1 reads shared rows only when the
  chemistry tier is 2 or more.
- Rows that all lose the roll still count as found, and so do view lines
  that all lose it; a user with no eligible view reads as one with no view.
- A seat in a group session counts among the sources of what that group
  session is a source of; in its own 1:1 chat it does not.
- The tables' names and places; each table all or nothing; no required sum.
- In voice the roll is made once per call, at the freeze, so the prefix stays
  byte-stable.
- The counts go to the log only.

**Left to the builder:**

- Where the rolls are drawn and how the pure functions take them (one number
  per row, in the existing manner of `roll: f64`), and the seam the tests
  use to fix them.
- How fame reaches `Recalled::render` without a sequential round trip.
- How eligibility is computed from a view's scenes, and where in the voice
  bootstrap.
- The split into pull requests, documents apart from code.
