# Affinity 5.1: negative tiers — Design

- **Date:** 2026-12-08
- **Status:** Approved
- **Type:** Engine change. One migration (the two generated line columns on
  `engine.companion_affinity` are redefined). Wire: line scores, the four line
  axes and both tier fields can be negative; three label keys and seventeen
  composed-relation keys are added.
- **Owner:** enriquephl (sole dev)
- **Builds on:**
  `2026-08-16-affinity-40-design.md` and `2026-08-17-affinity-41-design.md`
  (the two lines, tiers 1–5, the grade pipeline, endpoint derivation),
  `2026-10-05-chat-user-actions-design.md` (a refused action drops a line one
  tier),
  `2026-11-12-activity-sub-session-design.md` (a date moves a line at most one
  tier),
  `2026-11-23-affinity-50-design.md` (relationship status, cold war, the
  composed relation).

Marks: *(owner's ruling)* was decided by the owner in the design
conversation. *(my call)* was filled in by the author and is open to
correction.

## 1. Intent

A line's score stops at `0`. A refused action drops its line one tier, and a
line already in tier 1 goes to `0`; refused again, nothing happens. The judge's
negative grades on an axis at `0` vanish the same way. So the persona has no
way to hold anything against the user below "just met".

5.1 lets both lines go below zero. Bond gains three tiers under tier 1,
chemistry gains two. The persona can dislike the user, hate them, or resent
them, and a pair with a negative bond and a high chemistry is a love–hate pair
for the first time.

On a production deployment, over 60 days and 649 sessions:

| Downward force that the zero floor absorbed | Count | Sessions |
|---|---|---|
| A refused action on a line in tier 1 | 123 drops (55 on a line already at `0`) | 32 |
| A negative bond grade on an axis at `0` | 605 turns | 199 |
| A negative chemistry grade on an axis at `0` | 473 turns | 152 |

## 2. How it stands

- The four line axes (`trust`, `intrigue`, `intimacy`, `tension`) are clamped
  to `0..=1` on every write (`Affinity::apply_deltas`,
  `crates/eros-engine-core/src/affinity.rs`). A line is the mean of its two
  axes, clamped to `0..=1`, in code (`bond_score`, `chemistry_score`) and in
  the `bond` / `chemistry` generated columns.
- `tier_index(score) -> u8` maps a score to tier 1–5 with cuts at `0.15`,
  `0.35`, `0.62`, `0.90`. Tier 1 is `[0, 0.15)`; a new session sits at `0`.
- `tier_drop_target` puts a refused line one tier down at the same relative
  position, tier 1 going to `0`. `drop_line_tier` scales both axes of the line
  by one ratio. `tier_raise_target` and `cap_line_shift` hold a date to one
  tier either way.
- `apply_time_decay` cools `intrigue` and `tension` per day, stopping at `0`.
- `warmth` and `patience` are derived from the judge's level and the
  counterpart line (`endpoint_value`).
- The chat prompt carries the pair's standing as the composed relation of the
  two tiers (`relationship_ground` in `crates/eros-engine-server/src/prompt.rs`,
  table in `crates/eros-engine-core/src/relationship.rs`). `[feelings]` and
  both judges see each axis only as 低 / 中 / 高 (`axis_band_label`).

## 3. Goals, non-goals, anti-goals

**Goals.**

- Both lines can go below zero, through the forces that already move them:
  the judge's per-turn grades and the one-tier drop of a refusal.
- Negative tiers are named and reach the persona's prompt through the
  composed relation.
- The way back up is ordinary positive turns.

**Non-goals.**

- No change to tiers 1–5, their cuts, the starting score of a new session,
  the grade units, or the affinity judge's prompt. *(owner's ruling)*
- Cold war, break-up, life events and tones do not move bond or chemistry
  directly. *(owner's ruling)*
- No new gate on any action, event or ask. *(my call)*
- No change to the PDE judge's context. *(my call)*
- Relationship status does not read the negative tiers: a pair can be
  `dating` at bond tier −3, and her break-up ask still reads patience.
  *(my call)*
- No backfill of existing rows.
- Web work lives in the web client's own issue.

**Anti-goals.**

- One slip turning her against a new user. The first tier under tier 1 is a
  buffer for this reason (§4.2).
- A negative tier that cannot be left. Growth below zero runs at tier 1's
  full rate (§5.3).

## 4. Tiers

### 4.1 The ladder

Tiers are numbered without a zero: `…, −2, −1, 1, 2, …`. `0` is a score, not
a tier; a line at `0` is in tier 1, as today. *(owner's ruling)*

| Score | Bond | Chemistry |
|---|---|---|
| `[0.90, 1.00]` | 5 | 5 |
| `[0.62, 0.90)` | 4 | 4 |
| `[0.35, 0.62)` | 3 | 3 |
| `[0.15, 0.35)` | 2 | 2 |
| `[0.00, 0.15)` | 1 | 1 |
| `[−0.15, 0.00)` | −1 | −1 |
| `[−0.35, −0.15)` | −2 | −2, closed at `−0.35` |
| `[−0.62, −0.35)` | −3, closed at `−0.62` | none |

Bond has three negative tiers and chemistry two. *(owner's ruling)* The
owner's reason: dislike and hatred between friends are easy to tell apart,
while resentment in love is one muddled feeling between the two that needs no
finer scale.

The negative cuts mirror the positive ones, so the tiers widen going down as
they widen going up. The cuts are constants beside `TIER1_HI`..`TIER4_HI`, not
environment knobs. *(my call)*

The line floors are `−0.62` (bond) and `−0.35` (chemistry).

### 4.2 Names

| Tier | Bond | Chemistry |
|---|---|---|
| −1 | no name of its own | no name of its own |
| −2 | 讨厌 `dislike` | 怨 `resentment` |
| −3 | 恨 `hatred` | none |

Tier −1 is a buffer with no feeling attached. *(owner's ruling)* Everything
that speaks about the pair reads tier −1 as tier 1: the label
(`acquaintance` / `spark`), the composed relation, every prompt line. Only the
tier number differs. The label keys at tier −1 staying `acquaintance` /
`spark` is *(my call)*, following from that ruling.

The three keys `dislike`, `hatred`, `resentment` are *(my call)*. The Chinese
names are the owner's.

### 4.3 Pace under these cuts

From a new session (both lines at `0`), with the default tuning:

- **Refusals.** One tier each. A line at `0` lands at the bottom of each tier
  in turn: three refusals take bond to its floor (tier −3), two take chemistry
  to its floor (tier −2).
- **The judge, bond.** One grade step down on one axis moves the line
  `−0.059`. A turn graded `−2` on both `trust` and `intrigue` moves it
  `−0.236`, into tier −2 in one turn. About six axis-steps reach tier −3.
- **The judge, chemistry.** One grade step down on one axis moves the line
  `−0.020`. About eight axis-steps reach tier −2.
- **Back up.** One grade step up on one axis moves bond `+0.039` and
  chemistry `+0.013` (tier 1's rate). Down stays 1.5× faster than up.

## 5. Mechanics

### 5.1 Axis and line ranges

- `trust`, `intrigue`: `−0.62..=1`. `intimacy`, `tension`: `−0.35..=1`. Each
  axis takes its line's floor. *(my call)*
- `bond_score` and `chemistry_score` clamp to `[line floor, 1]`.
- `warmth` and `patience` stay `0..=1`.
- The signed tier never reads `0`. One ladder serves both lines: chemistry
  cannot score below `−0.35`, so it never reads tier −3.

A consequence above zero: a negative grade on an axis sitting at `0` now
lowers its line even when the other axis keeps the line positive. Today it
vanishes.

### 5.2 Refusal drop and the date cap

- A refused line still lands one tier down at the same relative position.
  Tier 1 lands in tier −1 (a line at `0.10` goes to `−0.05`); the bottom tier
  of a line goes to that line's floor, as tier 1 goes to `0` today.
- `tier_raise_target` mirrors it: tier −1 rises into tier 1.
- `cap_line_shift` keeps holding a date to one tier either way, across zero
  too.
- The rule that a chemistry tier fall ends an intimate event in progress
  reads tier −1 as tier 1, like every other reader (§5.6). A move from tier 1
  to tier −1 ends nothing, whether a refusal or a grade caused it, as a
  tier-1 line dropping to `0` ends nothing today. A fall into tier −2 ends
  the event. *(my call)*
- Life-choice declines use the same drop.

### 5.3 The grade pipeline

- A line at tier 1 or below takes tier 1's positive damping
  (`AFFINITY_TIER_DECAY`'s first entry, default `1.0`). The table keeps five
  entries.
- Negative raw scores stay undamped. The cross-line penalty formula is
  unchanged; a counterpart at or below its start (`0.35`) charges nothing.
- Cold-war halving of positive growth applies below zero as above.
- `pending_deltas` and the threshold gate are unchanged.

### 5.4 Time

`intrigue` and `tension` still cool per day, and still stop at `0`. A negative
axis does not move with time: absence neither deepens nor heals it.
*(my call)*

### 5.5 Derived endpoints

`endpoint_value` is unchanged. A negative counterpart line damps the endpoint
further through the same boost line:

| Counterpart line | Boost | Level 2 reads | Level 3 reads |
|---|---|---|---|
| `0` (new session) | `0.731` | `0.244` | `0.487` |
| `−0.35` (chemistry floor) | `0.462` | `0.154` | `0.308` |
| `−0.62` (bond floor) | `0.254` | `0.085` | `0.169` |

So a resented user meets a colder `warmth` and a hated one a thinner
`patience`, with no new rule. The level-1 floor (`φ · counterpart`) is
negative below zero and never wins; level 1 reads `0`.

### 5.6 Who reads a negative tier

The rule: **a reader that branches on the tier number reads a negative tier
as tier 1**, unless listed here.

| Reader | Below zero |
|---|---|
| Labels (`bond_label`, `chemistry_label`) | §4.2 |
| Composed relation | §6 |
| API snapshot, event `state_after`, stored `bond_tier` / `chem_tier` | the real signed tier |
| Gates of the form `tier >= N` (her asks, tones, dates, wear ladders) | fail on their own; no change |
| `leading_line` | compares the real tiers |
| Intimacy rung | rung 1 while the further line is in tier 1 or below |
| Recall gate | tier 1's gating |
| `[mood]`, `[feelings]`, both judges' axis bands | unchanged: a negative axis is below every cold threshold and reads 低 |
| `[reply_length]` (`length_score`) | unchanged formula; its two composites already clamp to `0..=1` |
| Ghost score | reads `intrigue` and `tension` no lower than `0`, so silence gets no more frequent than at `0` *(my call)* |
| `mean_line`, `erotic_line`, `drowsy_line` | tier 1's line |
| Voice relationship line | §6.3 |
| Group director, story director | the new label keys, as they receive the others |
| Intimate event ended by a chemistry tier fall | tier −1 reads as tier 1; see §5.2 |
| Relationship journal | no `tier_reached` row for `dislike`, `hatred` or `resentment`, and none for `acquaintance` or `spark` when a line climbs back to them; a falling line still takes back the fresh rows it fell below *(my call)* |

## 6. The persona's prompt

### 6.1 The composed relation table

The owner's ruling: every new cell gets its own name. The table grows from
5 × 5 to 7 bond rows × 6 chemistry columns, with tier −1 folded into tier 1
on both sides:

| bond \ chemistry | −2 | 1 (and −1) | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|---|
| **−3** | new | new | new | new | new | new |
| **−2** | new | new | new | new | new | new |
| **1 (and −1)** | new | none | as today | as today | as today | as today |
| **2** | new | as today | … | … | … | … |
| **3** | new | as today | … | … | … | … |
| **4** | new | as today | … | … | … | … |
| **5** | new | as today | … | … | … | … |

Seventeen new cells: bond −3 and −2 across all six columns, and chemistry −2
down bond 1–5. The twenty-four existing names do not change.

The love–hate cells are bond −3 / −2 with chemistry 3–5.

A pair that is not romance-compatible still reads the chemistry-1 column in
the prompt, so its chemistry −2 is never named there; its negative bond is.
The API key stays the real cell, as in 5.0.

### 6.2 The names and the line

The seventeen names are the owner's to pick, in one naming round before the
code merges. The round's brief:

- The 5.0 naming principle holds: idioms, allusions and specific terms over
  descriptive phrases, each with its source and native meaning, since the
  term's own connotation comes with it.
- **Mutual terms only.** Hatred runs one way, and a name that fixes the
  direction can read backwards (眼中钉 says the user hates her). Terms like
  冤家 name the pair, not a side.
- No status words (伴侣、伙伴、同事、前任、未婚、床伴), and none of the four
  quadrant nouns `relationship_ground` falls back to.
- Unique snake_case keys across all forty-one cells.

A cell with a negative tier is worded as a statement about the pair in both
positions: `论感情，你们现在是{名}` after a status line, as today, and
`你们现在是{名}` without one, where the positive cells keep `你是用户的{名}`.
*(my call; final wording belongs to the naming round)*

No `[mood]` line is added for the negative tiers. The name, the colder
derived endpoints and the `[feelings]` clause carry it. *(my call)* If the
prompt log shows the name alone is too weak, a `[mood]` line is the next
step.

### 6.3 Voice

The voice prompt's relationship line has one English sentence per label. It
gains three: `dislike`, `hatred`, `resentment`. Drafted in the naming round,
approved by the owner.

### 6.4 Names

Picked by the owner from one naming round (three candidates each). The keys
are *(my call)*, taken from each name's English rendering.

| Bond | Chemistry | Key | Name |
|---|---|---|---|
| −3 | −2 | `estranged_couple` | 怨偶 |
| −3 | 1 | `arch_enemies` | 宿敌 |
| −3 | 2 | `dangerous_rivals` | 危情宿敌 |
| −3 | 3 | `love_hexed_enemies` | 情蛊宿敌 |
| −3 | 4 | `tormented_lovers` | 孽侣 |
| −3 | 5 | `life_and_death_foes` | 生死冤家 |
| −2 | −2 | `rift_marred_pair` | 嫌怨之交 |
| −2 | 1 | `incompatible_company` | 话不投机之人 |
| −2 | 2 | `bantering_mock_foes` | 打情骂俏之人 |
| −2 | 3 | `fated_nemeses` | 天生克星 |
| −2 | 4 | `bickering_sweethearts` | 欢喜冤家 |
| −2 | 5 | `lifelong_exasperating_loves` | 老冤家 |
| 1 | −2 | `one_meeting_grudge` | 一面之怨 |
| 2 | −2 | `piqued_friends` | 薄怨之友 |
| 3 | −2 | `resentful_close_friends` | 怀怨故交 |
| 4 | −2 | `brooding_confidants` | 耿耿于怀的知己 |
| 5 | −2 | `aching_kindred_souls` | 意难平的灵魂至交 |

The `[relationship]` line for a cell with a negative tier:

- without a status line: `你和用户目前的关系是{名}`;
- after a status line: `论感情，你们现在是{名}`, as for every other cell.

The voice relationship line's three new sentences:

| Label | Sentence |
|---|---|
| `dislike` | You two do not get along; keep your tone cool, curt, and noticeably short on patience. |
| `hatred` | You two harbor deep hostility toward each other; speak with cold contempt, a cutting edge, and no patience for niceties. |
| `resentment` | Whatever romantic feeling once existed between you has turned sour, leaving an unsettled knot. Speak with a cool, faintly bitter undertone — prickly around tenderness, yet restrained rather than explosive. |

## 7. Storage and wire

### 7.1 Migration

One migration redefines the two generated columns with the new lower bounds:

```
bond      = LEAST(1, GREATEST(-0.62, (trust + intrigue) / 2))
chemistry = LEAST(1, GREATEST(-0.35, (intimacy + tension) / 2))
```

Drop and re-add, since `ALTER COLUMN … SET EXPRESSION` needs Postgres 17 and
CI runs 16. Nothing depends on either column on the production deployment
checked (no view, no index). `bond_tier` and `chem_tier` are `smallint` with
no range check and need no change. No backfill.

### 7.2 Deploy and rollback

- Run the migration, then replace every previous-image machine at once: a
  cached `SELECT *` on `companion_affinity` errors after the column change
  until its connection recycles (the same note as migration `0088`).
- A previous image reading a row with negative axes clamps them to `0` on its
  next write of that row. Nothing errors; the negative standing of rows it
  touches is lost.

### 7.3 Wire

Every affinity snapshot, event `state_after`, life-choice answer and date
close:

- `trust`, `intrigue`, `intimacy`, `tension`, `bond`, `chemistry` can be
  negative, down to the floors in §5.1.
- `bond_tier` is one of `−3, −2, −1, 1, 2, 3, 4, 5`; `chem_tier` one of
  `−2, −1, 1, 2, 3, 4, 5`. Neither is ever `0`.
- `bond_label` adds `dislike`, `hatred`; `chemistry_label` adds
  `resentment`. Tier −1 reports `acquaintance` / `spark`.
- `composed_relation` adds seventeen keys; it is `null` when both tiers are
  `1` or `−1`.
- `label_changes` records label moves only, so a move between tier 1 and
  tier −1 writes nothing there. The signed tiers in `state_after` show it.

The OpenAPI schema declares the signed ranges.

## 8. Behaviour that changes for existing play

Listed so the tests that pin today's behaviour change on purpose:

- A refused action on a tier-1 line lands in tier −1 instead of at `0`.
- A negative grade on an axis at `0` lowers the axis.
- A date's verdict can carry a tier-1 line into tier −1.
- A chemistry line can now fall below tier 1, and a fall into tier −2 ends an
  intimate event in progress.

Everything at tier 1 and above with no axis at `0` behaves as before.

## 9. What the rollout must be able to read

Already recorded, nothing to add: each event row's `state_before` /
`state_after` (signed tiers and scores), `label_changes`, `context.tier_drop`,
and the prompt log. After release, read from them:

- the share of sessions in each negative tier, and how they got there
  (grades or refusals);
- how many turns a line takes to climb back above zero;
- replies at tiers −2 and −3, against the composed name they were given.

## 10. Approaches

- **Chosen: extend the four axes below zero.** The tier stays a pure function
  of the score; grades, refusal drops and the climb back all run through the
  existing pipeline with no new state. Cost: one migration and signed tiers on
  the wire.
- **Rejected: a separate debt counter per line.** Axes stay at `0` and what
  falls below is kept in new columns. One fact (where the line stands) would
  live in two places and the tier could no longer be computed from the score,
  the same reason tier hysteresis was turned down.
- **Rejected: re-map the whole scale.** Moves every cut of tiers 1–5 and
  needs a backfill, against the first non-goal.

## 11. Order of work

1. **Naming round.** Seventeen names, the negative-cell wording, three voice
   sentences. Candidates side by side for the owner to pick.
2. **Code PR** into `dev`: core, store, server, migration, OpenAPI.
3. **Web issue** for the client: signed tiers, three label keys, seventeen
   composed keys.
4. **Docs PR** after the code PR merges: `docs/affinity-model*.md`,
   `docs/api-reference*.md`, `docs/life-events-needs*.md`, and a migrating
   guide.

## 12. Left to the builder

- How `drop_line_tier` and `cap_line_shift` move the two axes when the target
  is below zero. Ratio scaling cannot cross zero. Required: the line lands on
  its target, no axis leaves its range, and a drop that stays above zero
  keeps today's result.
- The type that carries a signed tier, and how `rank()` orders the new labels.
- The migration number and the mechanics of dropping and re-adding the
  generated columns.
- Which existing tests change under §8 and which stay as regression locks.
