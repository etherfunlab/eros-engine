# Affinity model

[English](affinity-model.md) · [中文](affinity-model.zh.md) · [日本語](affinity-model.ja.md)

## Overview

Affinity is a six-axis vector, one per relationship (one per session). Every
axis is bounded and clamped on every update: `warmth` and `patience` to
`[0, 1]`, each line axis to `[floor, 1]`, where the floor is its line's
(`−0.62` for bond, `−0.35` for chemistry). It moves only on
text-channel chat turns; voice turns
never write an affinity event, and neither do group turns (a group
reads each member's affinity and writes none). The base pair is read on every
judged turn; the four line axes are judged over several turns at once
([Windows](#windows)). Three moves are not turns: the
tier drop of an answered life choice ([below](#life-choice-drops-and-the-cold-war-halving)),
the one verdict on a settled date ([below](#dates)), and what an accepted
break-up costs the chemistry line ([below](#what-a-break-up-costs)).

On top of the six axes each session stores a [relationship status](#relationship-status):
what the pair has agreed to be, moved only by life choices and two user actions,
with a cold-war flag over it. It also stores [goodwill](#goodwill): what she makes
of the user as a person, which moves on judged turns and changes only the odds of
a few outcomes. Beside it, one per user rather than per relationship, the engine
keeps the user's [fame](#fame): how their actions are received, which moves with
the answers they get and changes only the odds of the roll before the judge on an
action and, where a deployment sets it, of a [shared memory being shown](memory-layers.md#recall).

The judge (the LLM evaluator) only ever outputs ordinal buckets: a grade
or a level, never a continuous number. The engine owns every score, every
label, and every tier transition it derives from those buckets; it is the
single source of truth.

The six axes fall into three groups, and this doc is organized around them:
the base pair (`warmth`, `patience`), the Bond line (`trust`, `intrigue`),
and the Chemistry line (`intimacy`, `tension`).

## The three groups

### The base pair — warmth & patience

`warmth` and `patience` are not accumulated state. Each judged turn the
evaluator reports one absolute **level** per endpoint — `1` cold/impatient,
`2` baseline (the overwhelmingly common verdict), `3` clearly warm/invested
— and the engine derives the continuous value from it:

```
base(level)  = (level − 1) / 3                          ∈ {0, 1/3, 2/3}
B(x)         = 1 + λ·(x − 0.35)                         λ = (1.5−1)/(1−0.35) = 10/13
decay(Δt)    = max(FLOOR, 1 − RATE·days)                Δt since updated_at

warmth   = clamp01( max(base(w_level)·B(chemistry), φ·chemistry) × decay )
patience = clamp01( max(base(p_level)·B(bond),      φ·bond)      × decay )
```

The coupling direction is **amplification, not correlation**: deeper
Chemistry warms expression, and deeper Bond funds patience.

Low bond × high chemistry natively produces the tsundere register
(impatient but warm). High bond × low chemistry produces the old-friend
register (patient but cool). Neither needs prompt special-casing; both fall
out of the formula.

A fresh session defaults both endpoints to ≈ `0.244`, the level-2 damped
base. A stranger starts with limited patience; that is deliberate.

The base pair is what the user *feels* turn to turn. It feeds directly
into:

- the `[relationship]` prompt section, when the pair has no status, no
  composed relation and no cold war ([`[relationship]`](#relationship)): a
  warmth × patience quadrant, each axis split at `0.5`. The four cells are
  the actual prompt strings, never translated:

  | | patience ≥ 0.5 | patience < 0.5 |
  |---|---|---|
  | **warmth ≥ 0.5** | 好朋友 | 快被磨光耐心的朋友 |
  | **warmth < 0.5** | 没什么交情的人 | 死对头 |

  Independent of the Bond/Chemistry tiers; omitted when either axis is
  outside the request's scope, or no affinity row exists yet.
- `[mood]` cold gates (`warmth ≤ 0.2` fires a cold-tone directive,
  `patience < 0.35` an impatient one), plus the per-turn dice vetoes behind
  the same floors.
- the patience band shown to the PDE judge: low `[0, 0.35)`, mid
  `[0.35, 0.65)`, high `[0.65, 1]`.

In code these two are the **derived endpoints**. The stored
`warmth`/`patience` columns are a materialized cache of the derivation,
refreshed wherever time decay runs. The authoritative facts on the row are
the four line axes, the two judge levels (`warmth_grade` / `patience_grade`,
`1..=3`), and `updated_at`.

### The Bond line — trust & intrigue

`trust` tracks topic depth and willingness to disclose self. `intrigue`
tracks curiosity and follow-up questions; it is the anti-ghost driver.

```
bond = (trust + intrigue) / 2   ∈ [−0.62, 1]
```

Bond is friendship: trust plus continued interest.

Bond has five tiers from `0` up, serialized snake_case: `acquaintance`, `friend`,
`close_friend`, `confidant`, `soulmate`; below `0` it has three more, two of
them named `dislike` and `hatred` ([Tiers and labels](#tiers-and-labels)).

### The Chemistry line — intimacy & tension

`intimacy` tracks inside jokes, nicknames, callbacks to earlier details.
`tension` tracks push-pull and playful friction, the tsundere affordance.

```
chemistry = (intimacy + tension) / 2   ∈ [−0.35, 1]
```

Chemistry is romance: closeness plus charge.

Chemistry has five tiers from `0` up: `spark`, `flirtation`, `crush`, `lover`,
`beloved`; below `0` it has two more, one of them named `resentment`.

Both lines exclude the base pair by construction: the lines are the base
pair's *inputs*, never the other way around. As of 4.0 the two lines share
nothing.

A fresh session seeds all four line axes at `0`, so bond = chemistry = 0 and
both lines start at tier 1. There is no separate "stranger" state: tier 1
reads `acquaintance` + `spark`.

## How values move

### Windows

A judged turn makes one judge call. Every call reads the levels of `warmth`
and `patience` and a `reason`, on this turn alone. A line is graded only on the
turn its window **closes**:

| Line | Axes asked at its close | Window | A verdict is worth |
|------|-------------------------|--------|--------------------|
| Chemistry | `intimacy`, `tension` | 3 counting turns | 2 turns' worth |
| Bond | `trust`, `intrigue` | 5 counting turns | 1 turn's worth |

The four numbers are [knobs](#tuning-knobs). The two windows run apart: a turn
can close one, both or neither. On every other turn the lines are not asked
about and do not move.

**What counts toward a window.** An earlier turn counts when its judge call
came back and its user message is still stored; this turn counts when it is to
be judged.

| Turn | Judged | Counts |
|------|--------|--------|
| A message of 4 characters or more, or one of any length sent with an action she accepted | levels, and each line that is due | yes |
| An action that holds words of the user's (a `custom`, a `name` on a `give`, a `gift`, …) | the same | yes |
| A message under 4 characters with no action | no: the eval is skipped (`short_user_msg`) | no |
| An action with no words of the user's and no message (a button press) | levels only | no |
| An action she refused, with or without a message or words | [alone, at once](#refused-actions) | no |
| Any other turn whose eval is skipped or fails | no | no |
| A turn with no stored user message (an image edit whose instruction is not persisted) | levels only | no |

A line closes when this turn and the counted turns since the line's last close
reach the window's length. A window does not expire. A line whose close failed
stays due: the next counting turn asks again, over the longer stretch and at the
same weight.

The last close is read from the event rows, not stored: the newest `message` row
whose `context.grades` holds the line's axes without `graded_alone`. A row with
all four grades and no `graded_alone` is a close of both lines. A session
with no such row counts from its start.

**The stretch.** A close reads the conversation after the line's last close, up
to this turn: the user's messages, her answers to them, and what she said on her
own in between. Button presses she accepted, short messages, and turns that
failed or that she ghosted are in it. Refused actions and accepted `date`
invitations are left out with their answers, and so are voice rows and the
`product_qa` rows of versions before v3.4. The newest 40 rows are read, with a line saying how many older ones are
missing. When both lines close, the judge gets the stretch once, from the
earlier of the two starts, with a divider where each line's part begins. This
turn stands apart at the end, as the only part `warmth`, `patience` and `reason`
are read from.

**Demo sessions** (`metadata.is_demo`) are the one exception to everything on this
page about windows. Every judged turn grades all four axes on that turn alone,
button presses included, and commits at once at the demo boost; so does a rule
nudge, on a skipped eval too. A refused action is graded the same way: a refused
press can raise a line, and its row carries no `graded_alone`. Its tier drop is
that of any session.

If the window cannot be read, both lines hold and the turn still writes its
levels and its event.

### Judge protocol (fully ordinal)

For each line axis it is asked about, the judge reports an integer **grade**
`0`–`4` plus a **direction** (`"up"`/`"down"`). For each base-pair endpoint
it reports an absolute **level** `1`–`3`, a state read for this turn, not a
delta. The prompt, the reply's schema and the line bands carry only what the
turn asks for.

Grade rubric, on the stretch as a whole: has she changed toward him between its
start and its end? The grade is not a sum over the turns. `0` = nothing much
changed, which the prompt calls an ordinary answer; `1` = small but real; `2` = a
clear push or a clear hurt; `3` = a rare significant change; `4` = a milestone
(extremely rare). Negative changes are prompted to fire readily. A refused action
and a demo session's turn are graded on what this turn did, on the same five
steps.

Verdict of a turn that closes no line:

```json
{ "warmth": 2, "patience": 2, "reason": "…" }
```

Verdict of a turn that closes both:

```json
{
  "warmth":   2,
  "trust":    {"grade": 1, "direction": "up"},
  "intrigue": {"grade": 0, "direction": "up"},
  "intimacy": {"grade": 0, "direction": "up"},
  "tension":  {"grade": 2, "direction": "down"},
  "patience": 2,
  "reason": "…"
}
```

Why ordinal: models are reliable ordinal raters and unreliable calibrated
arithmetic. The continuous distribution users see is folded out of these
discrete buckets by engine math. 4.0 removed the last continuous judge
output, a 0.1-step patience read that ceiling-packed in production.

Malformed verdicts reject wholesale, in `parse_affinity_verdict`: unparseable
JSON, an out-of-range grade, an unknown direction, or a malformed level all
reject the whole verdict: no grades, no level reads, an empty reason. Both lines
hold, and a line that was due stays due; the turn itself still counts, since its
judge call came back. Its rule nudges are held as on any turn between closes. Salvage rules: an omitted or `null` axis reads as grade
0 when its line was asked about; an omitted or `null` level holds the stored
level; quoted integers (`"2"`) are salvaged.

Banded input: the judge sees the axes of a line it is asked about as coarse
bands (低/中/高, cut at `0.35`/`0.65`), never floats; a turn that asks about no
line shows none. Current `warmth`/`patience` are deliberately not injected: a
stateless absolute read avoids anchoring inflation.

Register hygiene: the evaluator prompt is first-person, in-character,
engine-owned, and not configurable. `reason` forbids system vocabulary,
because it is persisted and re-injected later as `[emotional_context]`.

### Write pipeline

Line axes only; the base pair never enters this pipeline:

```
grade → raw score → tier decay → cross-line penalty → threshold gate → clamp
                                                    → endpoint derivation
```

A line runs through it on its close, at its window's weight, and on a refused
action, at weight `1`. All four stages run inside `grade_windowed` (`grade_turn`
in a demo session), computed against the pre-turn snapshot and applied under the
row lock. A close is checked again under that lock: when another turn of the
session closed the line in the meantime, this turn's grades for it are dropped,
and its levels are kept.

**1. Conversion.** Signed grade × line unit: `AFFINITY_GRADE_UNIT_BOND`
`0.0786` (trust/intrigue), `AFFINITY_GRADE_UNIT_CHEM` `0.0266`
(intimacy/tension). Negative raw is further multiplied by
`AFFINITY_NEG_FACTOR` `1.5` (slow up, fast down). A close multiplies the
judge's raw by its window's weight, `AFFINITY_CHEM_WINDOW_WEIGHT` `2` or
`AFFINITY_BOND_WINDOW_WEIGHT` `1`, whatever number of turns it was judged
over. Demo sessions
(`metadata.is_demo`) multiply positive judge raw by `AFFINITY_DEMO_BOOST`
`1.4`. The ~3× spread between the two units is the judge's grading asymmetry
as measured on single turns (tension reached grade ≥2 on roughly half of them;
trust was graded 0 on ~80%), written down where it can be argued with.

Two rule nudges come from the engine: `intrigue` `+0.02` on a user message of
30 characters or more, and `tension` `+0.03` when more than 24 hours have passed
since the last message. Each is taken at most once per window of its line, and
the weight does not touch it. On a close it joins the raw score pre-decay. On any
other turn it is held: it goes to `pending_deltas` under the line's tier decay
of that turn, and lands with the line's next close. A demo session's nudges join
the raw score on their own turn.

**2. Tier decay, positive only.** Positive raw is multiplied by the axis's
own line's tier factor, `AFFINITY_TIER_DECAY` = `1.0, 0.70, 0.45, 0.25,
0.10` for tiers 1–5; a line below zero takes tier 1's. Negative raw never
decays: losses stay full price at any tier.

**3. Cross-line penalty.** The other line's height taxes the move, in
proportion to the grade actually applied and to the close's weight:

```
penalty = weight × κ_line × ((y − y₀)⁺ / (1 − y₀))² × (|g| / 4)
  y      = the OTHER line's score
  κ_line = AFFINITY_CROSS_PENALTY_RATIO × u_line   (ratio default 5/6)
  y₀     = AFFINITY_CROSS_PENALTY_START            (default 0.35)
```

Grade `0` charges nothing: the pipeline charges events, not rent. Ignoring
rule nudges, the term factorises so that neither bracket carries `g` or `u`:
the outcome cannot change sign between grades at a fixed position, and the
break-even position is unit-invariant. At defaults only own tier 5 has a
real break-even (counterpart ≈ `0.800`); past it every grade nets negative,
uniformly.

**4. Threshold gate.** Each axis keeps a signed accumulator, which the held
nudges join. The gate is tried only when the line is graded: on a close it
commits the whole balance once `|accumulated| ≥ AFFINITY_DELTA_THRESHOLD`
(default `0`, so every close commits), otherwise the balance stays in
`pending_deltas`. A refused action's grades go through the gate by themselves;
the balance held before them stays held.
Committed deltas apply 1:1 and clamp to the axis's range, so a negative grade
can take an axis below `0`, down to its line's floor, and lower the line even
while the other axis keeps it above zero. While a cold war is on, the
positive ones are first halved
([below](#life-choice-drops-and-the-cold-war-halving)). The judge's levels, when
read this turn, then overwrite the stored levels, and both endpoints
re-derive from the post-turn lines.

### Time

Line-axis drift is lazy, computed on load from `updated_at`: `intrigue`
drifts `−0.01`/day, `tension` `−0.005`/day, each stopping at `0`; an axis
below zero does not move with time, so absence neither deepens nor heals it.
`trust` and `intimacy` never decay; they are the deep dimensions.

Base-pair absence decay is multiplicative, inside the derivation itself:
`AFFINITY_TIME_DECAY_RATE` `0.02`/day, floored at `AFFINITY_TIME_DECAY_FLOOR`
`0.5` (7 days → ×0.86; 25+ days → ×0.5). Absence cools but never zeroes:
an old relationship keeps a floor through the boost (bond `0.9` at full
decay still yields patience ≈ `0.47`). The pre-4.0 patience up-drift is
retired.

### Turns that do not move

A judged turn that closes no line moves the levels and leaves both lines where
they were ([Windows](#windows)).

A skipped eval (`eval_skip_reason`) or a failed one (non-empty
`llm_attempts` / `gateway_errors`) holds the stored levels and both lines; the
endpoints simply re-derive with the current lines and decay. A rule nudge the
turn earned is held as on any turn between closes. The turns of a [date](#dates), and the turn whose
invitation opened it, are skipped evals with `eval_skip_reason = "activity"`,
and their rule nudges are zeroed as well.

A ghost the PDE decides never reaches the write pipeline: only
`ghost_streak` / `total_ghosts` / `last_ghost_at` and `updated_at` move.
`record_ghost` writes an all-zero `effective_deltas`; no axis moves at all, but
the reset `updated_at` restarts the decay clock of [Time](#time). The ghost the engine imposes
during an offline stretch moves none of them (see
[ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes)). A
[goodwill](#goodwill) ghost is her choice and goes through `record_ghost` like the
PDE's.

### Refused actions

A chat turn can carry a user action (see the `action` field in
[api-reference.md](api-reference.md)). The PDE judge decides before the reply
whether the persona accepts it; without a definite refusal the engine accepts,
except for a give of tobacco, alcohol, weed, coffee, a dish, a dessert, an ice treat or a milk tea her persona does not take, or the
user's ask to smoke, smoke weed, drink, eat hot pot or cook with her, or to treat her to a meal
or a milk tea or have her treat, when she does not (or, for her treat, when she loves money), which a
roll can refuse whatever the judge says
([persona settings](life-events-needs.md#persona-settings)). The taste keys, and
[goodwill](#goodwill) with [fame](#fame), can decide an action before the judge too.

- **Accepted:** the affinity judge sees the action in the user text and reads
  the levels as on any turn. The action stays in the stretch the next closes are
  judged over. With words of the user's it counts toward the windows; a button
  press alone does not, and so closes none ([Windows](#windows)).
- **Judged alone:** outside a [demo session](#windows), a refused action of any kind is judged at once, on this turn
  only, on all four axes and both levels, at weight `1`. The turn does not count,
  closes no window and is left out of every stretch. A refused button press can
  only lower a line this way: its positive grades commit nothing. When the eval
  is skipped or fails, no verdict is taken and both lines hold.
- **Refused:** on top of that, each line the action touches drops one tier, landing at the same relative
  position inside the lower tier: a tier-1 line lands in tier −1 (`0.10` goes to `−0.05`), and a
  line in its bottom tier (bond −3, chemistry −2) goes to its floor. `give`, `gift`, a thrill together
  action (`adventure_together`, `commit_crime_together`, `play_with_fire_together`,
  `fight_together`, `toilet_together`, `smoke_weed_together`, `ski_together`, `disco_together`,
  `rock_climb_together`, `mushroom_together`, `spar_together`, `hunt_together`, `streak_together`), the outdoor group's
  `scuba_dive_together`, `surf_together` and `windsurf_together`, the bathing actions `shower_together`, `bath_together`,
  `hot_spring_together` and `sauna_together`, an `ask_wear` of `topless` and the outdoor `jog_together`, `hike_together`, `fish_together`,
  `cycle_together`, `ride_horse_together`, `camp_together`, `farm_together` and `catch_fish_together` touch Bond; the naturism counterparts
  `hike_naked_together`, `ride_horse_naked_together` and `catch_fish_naked_together`, and a
  `sex_together` that names its act, touch both lines; every
  other physical action touches Chemistry ([what a refusal costs](life-events-needs.md#what-a-refusal-costs)). A drop that
  ends at or above `0` scales both axes of the line by the same factor, so their ratio is kept;
  one that ends below `0` moves both by the same amount, and an axis that would pass the line's
  floor stops there, the rest taken off the other. The drop is computed from
  the pre-turn snapshot inside the row lock and replaces whatever the judge's
  grades did to that line; a line the action does not touch and the base-pair levels follow
  that verdict. Each dropped line's `pending_deltas` are cleared, and the event row's
  `context.tier_drop` names the line, or reads `both` for a two-line drop. The drop applies
  even when the affinity eval is skipped or fails.

  [Goodwill](#goodwill) and the bond take a share of that drop off. The line lands at
  `full + relief × (score − full)`, where `full` is the one-tier landing above and `relief` is
  `0.5 × max(goodwill, 0)` plus, on the chemistry line alone, `0.1`, `0.2` or `0.3` at bond
  tier 3, 4 or 5. Both are read from the same pre-turn snapshot, so a refusal that drops bond
  and chemistry reads the bond tier from before the drop. With goodwill at `0` or below and
  bond at tier 2 or lower the line drops the full tier. At most `0.8` comes off, so the relief
  never cancels a drop. A softened drop may stay inside its tier: the label does not change
  then, and an intimate event that a chemistry fall would end goes on
  ([life-events-needs.md](life-events-needs.md#when-chemistry-falls-the-intimate-event-ends)).
  `context.tier_drop` names the line either way.
- **Refused tip:** a `tip` drops no line. The persona's reply follows the
  answer; the turn is judged alone, as above.
- **Social actions:** a refused `bluff`, `threaten` or `trick` means she saw
  through it, and a refused `challenge`, `bet`, `play_mahjong`, `play_poker` or
  `challenge_cooking` that she turned it down. Neither
  drops a line; the turn is judged alone, as above.
- **Strip:** a `strip` from a pair whose `affinity_scope` is not romance-compatible is
  refused whatever the judge says, and drops Chemistry like any refused
  physical action. So is a `sex_together` from such a pair, unless it says
  `ignore_orientation`, and it drops the lines a refused `sex_together` drops; so is a
  `body_wash_together` or a `hot_tub_together` from such a pair, a
  `french_kiss`, `tease`, `lick`, `touch` or `ask_massage` from such a pair
  ([the passion attribute](life-events-needs.md#the-passion-attribute)), an `ask_strip` from such a
  pair, and an `ask_wear` of `lingerie` or `sexy_pajamas` from such a pair
  ([asking her to change](life-events-needs.md#asking-her-to-change)), each dropping Chemistry; so is a
  `toilet_together` to a machine persona. None of the refusals for the pair's scope is made when
  its Chemistry is at tier 5
  ([a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5)). A
  `fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`,
  `high_speed_rail_together`, `internet_cafe_together` or `buy_car_together` to a persona whose world (`setting`) lacks its event
  ([her world](life-events-needs.md#her-world)) is refused the same way and drops no line, and so,
  in `unclothed`, is an `ask_wear`, a `strip`, an `ask_strip` or a `gift` of clothing
  ([a world without clothes](life-events-needs.md#a-world-without-clothes)), and, in `no_toilets`, a
  `toilet_together`, in `no_firearms` a `give` of `gun`, in `atlantis` a `give` of `knife` or `gun`,
  and in `no_underwear`, `no_outerwear` or `leaf_clothes` an `ask_wear` of a style the world rules
  out ([world rules](life-events-needs.md#world-rules)). The other together actions,
  the other naturism ones included, have no such rule. A `smoke_together`,
  `drink_together`, `hotpot_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`,
  `cook_together`, `bbq_together` or `seafood_together` the roll refuses drops Chemistry too, not Bond; a `smoke_weed_together` is a
  thrill action and drops Bond.
- **Her period:** during her period a `sex_together` with protection, or a together action that happens in water
  (`swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `hot_spring_together`, `shower_together`,
  `bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`, `hot_spring_naked_together`), that the rules above did
  not refuse is refused before the judge two times in three by a roll
  ([her cycle](life-events-needs.md#her-cycle)), and drops no line; the other third is judged as
  usual. A `sex_together` without protection is not refused this way
  ([what goodwill changes](#what-goodwill-changes)).
- **An intimate event under way:** a fall of the Chemistry tier from something the user did after
  it started ends a naturism event other than
  a shower or a bath, or a passion event, at once
  (`free_diving_together`,
  `naked_horse_riding_together`, `naked_yoga_together`, `naked_hiking_together`,
  `naked_hot_spring_together`, `naked_dancing_together`, `naked_massaging_together`, `naked_catching_fish_together`,
  `body_washing_together`, `hot_tub_together`, `having_sex_together`;
  [life-events-needs.md](life-events-needs.md#when-chemistry-falls-the-intimate-event-ends)).
  A close of the chemistry window counts, and so do a refused action's drop, a refused action's
  own verdict where it drops no tier (a refused `tip`), and an accepted break-up's cost. A move
  between tier 1 and tier −1 is no fall; a fall into tier −2 is.
- **Proposal and break-up:** a refused `propose` or `break_up` drops no line; the turn is
  judged alone, as above. Before the judge, a `propose` from a status other than `dating`,
  `fwb` or `situationship`, and a `break_up` from a status that is not breakable, are refused
  the same way; an answered one moves the [relationship status](#relationship-status), and an
  accepted `break_up` lands Chemistry in tier −1 ([what a break-up costs](#what-a-break-up-costs)).
- **Gift:** accepted, the gift also joins the persona's items or wardrobe;
  refused, it joins nothing and drops Bond like a refused `give`.
- **Date:** a refused `date` invitation drops no line; the turn is judged
  alone, as above. An accepted one is not graded at all: it opens the date, which is
  judged once when it is settled ([below](#dates)).

Example: chemistry `0.80` (64% of tier 4) lands at 64% of tier 3, `≈ 0.524`.

### Life-choice drops and the cold-war halving

A life choice she puts to the user costs the relationship on some answers
([life choices](life-events-needs.md#life-choices)). Nothing here is
a chat turn: no judge runs.

- **The drop.** Only a decline drops a line this way, and which line depends on the kind:

  | kind | accept | decline |
  |---|---|---|
  | `confess` | no drop | chemistry |
  | `partner_up` | no drop | no drop |
  | `propose` | no drop | bond and chemistry |
  | `break_up` | no drop of this kind: chemistry lands in tier −1 on the status write ([what a break-up costs](#what-a-break-up-costs)) | no drop |
  | `sleep_together` | no drop | chemistry; no drop when it was asked [out of temper](life-events-needs.md#out-of-temper) |
  | `fall_asleep_together` | no drop | chemistry |
  | `bathe_together` | no drop | no drop |
  | `body_wash_together`, `hot_tub_together` | no drop | no drop |
  | `travel_together` | no drop | no drop |
  | `formal_dinner` | no drop | no drop |
  | `eat_together` | no drop | no drop |
  | `bail_out` | no drop | no drop |

  Each line named falls one tier by the landing rule of a refused action: the
  same relative position one tier down, a tier-1 line into tier −1 and a line
  in its bottom tier to its floor, the two axes moved as for a refused action.
  Goodwill and the bond take nothing off this drop.
  Its `pending_deltas` are cleared; a line
  not named keeps its axes and its balance. It is computed from the snapshot
  after time decay and the endpoint refresh (with the deployment's affinity
  tuning), inside the row lock and in the transaction that resolves the
  choice, so a rolled-back resolution leaves no drop. An answer typed in words
  (`ignored`) and an expiry drop no line, for any kind.
- **Its event row.** One row of its own non-turn `event_type`, `life_choice`,
  for every drop. `deltas` and
  `effective_deltas` carry the same figures, because the drop is the whole raw
  change; `label_changes`, `effective_line_deltas` and the two state snapshots
  record the tier move. `context` holds `life_choice` (`accept` | `decline`)
  and `choice_id`. No accept drops a line, so a row carries `decline`; `accept`
  appears only on stored rows of the retired `ask_for_space`. The row has no
  `user_message_id`. The delta route
  `GET /bff/v1/comp/affinity/{session_id}/event` never returns it, like
  `time_decay`, and it is not a judged turn either. A status the answer moves
  writes a `relationship` row of its own ([Event rows](#event-rows)).
- **The cold-war halving.** While the session's [cold war](#the-cold-war) is
  on, every positive committed delta on the four line axes is halved before it
  is applied: on a close, a refused action's verdict, a judged turn of a demo
  session and a date's settlement. Negative deltas
  apply in full, and `warmth` and `patience` re-derive from the post-turn lines
  as always. The cut part is gone: it is not parked in the gate's balance.
  Nothing drops when a cold war starts. The flag is read as stored on the
  session's affinity row; a read that fails commits at full speed. A halved
  turn's event row carries `context.growth_scale` (`0.5`), absent at full
  speed, and its `effective_deltas` show the halved values.

### Dates

A [date](activities.md) is judged once, when it is settled, and its verdict
reaches affinity as one write on the session the invitation was sent in. A date
turn is written on that session's row too, as a skipped eval
([above](#turns-that-do-not-move)); a refused action inside the date still drops
its line.

- **The weighted verdict.** The activity judge returns one verdict in the
  shape of a turn that closes both lines: a grade per line axis and a level per endpoint. It goes
  through the write pipeline once (`grade_weighted`), from the stored state
  after time decay and with no rule nudges, worth `weight` turns:

  ```
  weight = min(turns, cap) × AFFINITY_ACTIVITY_TURN_SHARE
  ```

  `turns` counts the date's substantive turns, and `cap` is
  `AFFINITY_ACTIVITY_TURN_CAP_SHORT` or `AFFINITY_ACTIVITY_TURN_CAP_MID` by the
  date's length ([Tuning knobs](#tuning-knobs)). Each axis's raw score, its
  real score and the assessed cross-line penalty scale by `weight` ahead of the
  threshold gate, where the nudges held since the last closes land with it; tier
  decay, `AFFINITY_NEG_FACTOR`, the demo boost, the clamp
  and the cold-war halving apply as on a turn. The levels, when the
  verdict parsed, overwrite the stored ones, and both endpoints re-derive.
- **The one-tier cap.** Each line then lands no further than one tier from
  where it stood before the write: up to the same relative position in the
  tier above, the mirror of the refused-action landing rule, and down to the
  same relative position in the tier below. A line past the cap has its two
  axes pulled back along their own deltas by one ratio, so it lands on the
  cap. The step across zero is between tier 1 and tier −1; a line in its
  bottom tier can fall to its floor, and a tier-5 line is bounded by the
  clamp. What the cap cuts off is gone: the capped line's `pending_deltas` are
  cleared.
- **The windows.** A settlement closes no window and counts toward none: the
  turns before and after the date share one.
- **Its event row.** One row of the non-turn `event_type` `activity`, with no
  `user_message_id`. `context` carries `activity_id`, `turns`, `weight`, the
  judge's `reason` and `capped` (the lines the cap held, absent when none)
  beside the usual audit keys. The delta route never returns it, it is not a
  judged turn for the life-choice triggers, and its `reason` does not feed
  `[emotional_context]`.

## Base-pair derivation details

Every constant in the endpoint derivation is anchored, not invented:

- **Pivot `0.35`** is the tier-2 upper bound, the same constant: the boost
  turns positive the moment the counterpart line enters tier 3. `0.35`/`0.65`
  are also the judge-input band cuts and the patience bands.
- **`B(1) = 1.5`** makes `⅔ × 1.5 = 1.0`: a full level times a full
  counterpart lands exactly at the ceiling. A structural commitment, so a
  code constant rather than a knob.
- **Floor `φ = 0.2`** (`AFFINITY_FLOOR_RATIO`): a level-1 verdict reads
  `φ·counterpart`, not `0`. A deep relationship going cold one turn keeps
  an ember (`0.18` at counterpart `0.9`); a stranger reads ~0. Since
  `φ·x ≤ 0.2 < 0.244 = ⅓·B(0)`, the floor only ever acts on level 1.

Reachable values at `decay = 1` over a counterpart at or above `0`: level 1 →
`[0.0, 0.2]` (continuous in the counterpart), level 2 → `[0.244, 0.5]`, level
3 → `[0.487, 1.0]`. The level picks the band; the counterpart picks the
position inside it. A counterpart below zero damps further through the same
boost: level 1 reads `0` (`φ·counterpart` is negative and never wins), and
levels 2 and 3 read `0.154` / `0.308` at chemistry's floor (`warmth`) and
`0.085` / `0.169` at bond's (`patience`).

Per-turn deltas still exist: `effective_deltas.warmth` / `.patience` are
the derivation's `after − before` across the turn, measured against the
post-decay snapshot, so the absence gap is never attributed to the turn.

## Tiers and labels

Tiers are numbered without a zero: a line at `0` is in tier 1. From `0` up
each line has five tiers, with widening gaps then a narrow apex; below `0`
the cuts mirror them, three tiers for bond and two for chemistry:

| Tier | Score range | Gap |
|------|-----------|-----|
| −3 | [−0.62, −0.35) | 0.27 |
| −2 | [−0.35, −0.15) | 0.20 |
| −1 | [−0.15, 0.00) | 0.15 |
| 1 | [0.00, 0.15) | 0.15 |
| 2 | [0.15, 0.35) | 0.20 |
| 3 | [0.35, 0.62) | 0.27 |
| 4 | [0.62, 0.90) | 0.28 |
| 5 | [0.90, 1.00] | 0.10 |

The line floors close the bottom tiers: bond's `−0.62` is in tier −3, and
chemistry's `−0.35` in tier −2, so chemistry never reads tier −3.

Scores are served as-is, with no display curve. The easy-early / grind-at-the-top
pacing is real, because write-side tier decay damps positive gains by the
line's own tier.

Two independent sets of labels, serialized snake_case:

| Line | Tier −3 | Tier −2 | Tier −1 | Tier 1 | Tier 2 | Tier 3 | Tier 4 | Tier 5 |
|------|--------|--------|--------|--------|--------|--------|--------|--------|
| Bond | `hatred` | `dislike` | `acquaintance` | `acquaintance` | `friend` | `close_friend` | `confidant` | `soulmate` |
| Chemistry | none | `resentment` | `spark` | `spark` | `flirtation` | `crush` | `lover` | `beloved` |

The three labels below zero read 恨 (`hatred`), 讨厌 (`dislike`) and 怨
(`resentment`). Tier −1 has no name of its own: it is a buffer, and
everything that speaks about the pair reads it as tier 1.

Tier numbers are persisted signed (`bond_tier` / `chem_tier` columns), so a SQL
consumer gets the authoritative tier without re-deriving it. The cuts are
defined once, in `signed_tier` and the from-zero helper it shares with
`tier_index`; adding a tier means changing them plus a backfill.

**Signed and felt tiers.** What is stored and served is the signed tier. A
reader that branches on a tier number reads every tier below 1 as tier 1
(`tier_index`): the gates of the form *tier N or more* (her asks, the tones,
dates, the wear ladders), the write pipeline's tier decay, the intimacy rung,
the recall gate and the tone lines. The labels, the
[composed relation](#the-composed-relation), the voice line
([`[relationship]`](#relationship)) and the relationship journal tell the
tiers below zero apart.

**The relationship journal.** The first time a line reaches a label above
`acquaintance` or `spark`, it writes a `tier_reached` row
([memory-layers.md](memory-layers.md#the-journal)). `dislike`, `hatred` and
`resentment` write none, and neither does a line climbing back to
`acquaintance` or `spark`; a falling line still takes back the fresh rows of
the labels it fell below.

Per-turn transitions are recorded in `label_changes` JSONB on the event
row: `{bond: {from, to}, chemistry: {from, to}}`, `NULL` when neither line's
label moved. A move between tier 1 and tier −1 keeps the label and writes
nothing there; the signed tiers in `state_after` show it (format in
[Event rows](#event-rows)).

## Relationship status

The two lines say how close a pair is, not what they are to each other. Two
things sit on top of them, and neither feeds back into the axes, the tiers or
the write pipeline but for one move, an accepted break-up's
([what a break-up costs](#what-a-break-up-costs)):

- the **relationship status**: what the pair has agreed to be, stored per
  session and moved only by an answered ask, with a **cold war** that can sit
  on top of any status;
- the **composed relation**: a name for the pair's bond tier × chemistry tier,
  derived, never stored, and read by her prompt only. While the status is `ex`
  the name comes from [the ex relations](#the-ex-relations) instead.

Two of a user's personas can have both between themselves too, on the same
tiers and transitions: see [Relations between
personas](world-system.md#relations-between-personas).

### The statuses

Eight statuses, one per session. The Chinese wording is what the judge's
`[关系]` line reads for every status but `none`, which it never states; the
prompt's status line uses it too, except for the two gendered nouns
([`[relationship]`](#relationship)).

| Status | Wording | Breakable |
|---|---|---|
| `none` | 未确定 | no |
| `dating` | 伴侣 | yes |
| `partner` | 伙伴 | yes |
| `peer` | 同事 | no |
| `fwb` | 床伴 | yes |
| `situationship` | 同事，私下在交往 | yes |
| `engaged` | 已订婚 | yes |
| `ex` | 前任 | no |

Every session starts at `none` and never returns to it. `engaged` is the top
status. A *breakable* status is one a break-up can end.

### Transitions

Four asks move the status, and nothing else does: her `confess` and
`partner_up`, and `propose` and `break_up`, which she can ask and the user can
too ([life choices](life-events-needs.md#the-romantic-choices),
[the user's actions](api-reference.md#post-compchatsession_idmessagestream)).

| From | What happens | To |
|---|---|---|
| `none`, `ex` | `confess` accepted | `dating` |
| `partner` | `confess` accepted | `fwb` |
| `peer` | `confess` accepted | `situationship` |
| `none`, `ex`, `peer` | `partner_up` accepted | `partner` |
| `none`, `ex`, `peer` | `partner_up` declined | `peer` |
| `dating`, `fwb`, `situationship` | `propose` accepted | `engaged` |
| any breakable status | `break_up` accepted | `ex`, the cold war ends, and chemistry lands in tier −1 |
| any breakable status | `break_up` refused | unchanged, and a cold war starts unless one is on |

A declined `confess` or `propose` keeps the status. Each ask is made only from
the statuses in its rows: she does not ask it from any other, and the user's
`propose` or `break_up` from any other is refused before the judge, with no
effect. A status already reached stays when the caller's scopes change.

The move is written in the transaction that settles the ask, under the affinity
row's lock: her ask's answer at the life-choice route, which `409`s and writes
nothing when the status has moved to one the kind is no longer asked from; the
user's action when its answer is stored, on the turn's session (on a date, the
session the invitation was sent in). Every change of status or cold war writes
one `relationship` event row ([Event rows](#event-rows)).

### What a break-up costs

An accepted break-up moves the status from a breakable one to `ex`, and the
same write lands the chemistry line in tier −1. It is the one status change
that moves a line, and both paths go through it: her `break_up` accepted by the
user, and the user's `break_up` accepted by the judge, a turn whose judge
failed included.

- **Chemistry.** With a chemistry score at `0` or above, `intimacy` and
  `tension` are both set to `−0.075`, the middle of tier −1. A score already
  below `0` stays where it is: a break-up never raises it.
- **What stays.** Bond, and the judge's two base-pair levels (`warmth_grade`,
  `patience_grade`). `warmth` and `patience` re-derive from the lines as after
  any write, so `warmth` follows chemistry down.
- **The gate's balance.** Chemistry's `pending_deltas` are cleared, as a tier
  drop clears them; bond's stay.
- **Decay first.** Time decay and the endpoint refresh run before the
  `state_before` snapshot, as for a life-choice drop, so the figures are the
  break-up alone.
- **Its event row.** The `relationship` row that records the move to `ex`
  carries the cost: `deltas` and `effective_deltas` with the same figures (no
  judge ran), `effective_line_deltas`, `label_changes` and the two state
  snapshots ([Event rows](#event-rows)). No second row is written. A break-up
  that finds chemistry below `0` writes the same row with no chemistry delta.
- **The journal.** `tier_reached` rows under 24 hours old of the labels the
  fall went below are taken back, as on any fall.
- **An intimate event under way** ends when the felt chemistry tier fell
  ([refused actions](#refused-actions)); a line that was in tier 1 or below
  `0` has not fallen.
- **BYOC.** No status moves there, so nothing drops.

Tier −1 reads as tier 1 wherever a tier is felt, so after a break-up every
chemistry gate, ladder and label reads the bottom rung. From `ex` her `confess`
still needs chemistry leading at tier 3 or more
([the romantic choices](life-events-needs.md#the-romantic-choices)), so the way
back to `dating` is the whole climb. A `partner` who breaks up pays the same,
and so does a pair whose chemistry was already in tier 1. A refused break-up
moves no line.

### The cold war

A cold war is a flag over the status (`cold_war_since`); ending it uncovers the
status underneath unchanged.

- **It starts** after a judged 1:1 text turn when, among the session's judged
  turns since the streak anchor, the newest three all carry the judge's lowest
  patience level, or at least five of the newest seven do; and when a break-up
  is refused. No tier gap, compatibility or status is read.
- **It ends** when the newest three judged turns since the anchor all carry a
  patience level above the lowest (four for a persona whose card's `avoidant` is
  `true`, two for one whose `avoidant` is `false`;
  [her attachment](life-events-needs.md#her-attachment)), and when a break-up is
  accepted.
- **The levels** are the judge's own (`patience_grade`, `1..=3`, from each
  judged turn's `state_after`; a turn whose snapshot lacks it reads as `2`),
  not the derived `patience`: that is the level times the bond line's boost, so
  with a low bond even the top level stays under `0.5`, and a threshold on it
  could hold a new relationship in a cold war for good.
- **The anchor** is the later of the session's newest life choice (its ask, its
  answer) and its newest `relationship` event, so every start and end of a cold
  war, and every status change, begins a fresh streak.
- **While it lasts** she keeps replying, coldly: `[relationship]` says so, and
  with [`tones.mean`](model-config.md#tones--chat-tones-chat-task-only) above 0
  a text turn without a user action is written in the `mean` tone. Every
  positive committed delta on the four line axes is halved
  ([above](#life-choice-drops-and-the-cold-war-halving)). She asks nothing warm
  (`confess`, `partner_up`, `propose`, her sleep ask, `bathe_together`,
  `body_wash_together`, `hot_tub_together`, `travel_together`, `formal_dinner`, `eat_together`), and from a breakable status she can ask to break up.
- **She says so** when a streak starts it, in one proactive message generated
  under the engine's default scopes, with no choice row,
  `metadata.proactive = 'cold_war'`. The flag is committed first: a
  failed or blank message leaves it on, and she says nothing. A cold war started
  by a refused break-up has no message of its own, and ending one writes none.

Only a 1:1 text session of a genome persona has one; a pending ask or a date
under way does not hold it back. The rules and the cue are in
[life-events-needs.md](life-events-needs.md#the-cold-war).

### BYOC sessions

A [BYOC](byoc.md) session stays outside the status: it is always `none`, with no
cold war. Her asks never fire there, the user's `propose` goes to the judge as
any action does and moves nothing, and the user's `break_up` is refused before
the judge with no effect.

### The composed relation

A name for the pair's two tiers, one per cell. Tier −1 reads as tier 1 on
both lines, and the cell at `(1, 1)` is `null`. The names are the actual
prompt strings, never translated; the keys are what the API serves:

| bond \ chemistry | −2 | 1 (and −1) | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|---|
| **−3** | 怨偶 `estranged_couple` | 宿敌 `arch_enemies` | 危情宿敌 `dangerous_rivals` | 情蛊宿敌 `love_hexed_enemies` | 孽侣 `tormented_lovers` | 生死冤家 `life_and_death_foes` |
| **−2** | 嫌怨之交 `rift_marred_pair` | 话不投机之人 `incompatible_company` | 打情骂俏之人 `bantering_mock_foes` | 天生克星 `fated_nemeses` | 欢喜冤家 `bickering_sweethearts` | 老冤家 `lifelong_exasperating_loves` |
| **1** (and −1) | 一面之怨 `one_meeting_grudge` | none | 眉来眼去的人 `flirtatious_stranger` | 让你上头的陌生人 `heady_stranger` | 露水情人 `fling` | 一见倾心的人 `love_at_first_sight` |
| **2** | 薄怨之友 `piqued_friends` | 普通朋友 `casual_friend` | 暧昧搭子 `flirtatious_buddy` | 心头好 `cherished_crush` | 干柴烈火之人 `fast_burning_lover` | 神魂颠倒之人 `dizzying_blind_love` |
| **3** | 怀怨故交 `resentful_close_friends` | 死党 `best_buddy` | 友达以上 `more_than_friends` | 恋人未满 `almost_lovers` | 两情相悦的人 `fond_close_sweetheart` | 难分难舍的人 `inseparable` |
| **4** | 耿耿于怀的知己 `brooding_confidants` | 知音 `kindred_spirit` | 心照不宣的知己 `knowing_confidant` | 暗生情愫的知己 `smitten_confidant` | 知心爱人 `heart_lover` | 挚爱 `beloved` |
| **5** | 意难平的灵魂至交 `aching_kindred_souls` | 莫逆之交 `lifelong_kindred_spirit` | 动了心的灵魂之交 `stirred_kindred` | 柏拉图式的爱人 `platonic_love` | 灵犀恋人 `destined_lover` | 命中注定的人 `destined` |

No name uses a status word (伴侣, 伙伴, 同事, 前任, 未婚, 床伴). A composed relation
gates nothing: no event, life choice or action reads it.

- **In the prompt**, a pair whose turn `affinity_scope` is not
  romance-compatible takes its name from the chemistry-1 column (宿敌,
  话不投机之人, 普通朋友, 死党, 知音, 莫逆之交; none at bond tier 1), whatever its
  chemistry: its chemistry below zero is never named there, its bond below
  zero is.
- **In the API**, `composed_relation` is the key of the real tiers' cell; no
  compatibility is applied. A snapshot carries no scope, and the caller knows
  whether it marked the pair compatible.

### The ex relations

While the status is `ex` the pair's name comes from a table of its own, in
place of the composed relation. Rows are the bond tier in three bands, columns
the chemistry tier in four; tier −1 reads as tier 1 on both lines, and every
cell has a name. The names are the actual prompt strings, never translated;
the keys are what the API serves:

| bond \ chemistry | −2 | 1 (and −1) | 2–3 | 4–5 |
|---|---|---|---|---|
| **−3, −2** | 恩断义绝之人 `severed_ex` | 形同陌路之人 `estranged_ex` | 孽缘未了之人 `ill_fated_ex` | 相爱相杀的旧人 `love_hate_ex` |
| **1, 2** (and −1) | 不欢而散的旧人 `bitter_ex` | 一别两宽的故人 `parted_ex` | 藕断丝连的旧人 `lingering_ex` | 旧情复燃的人 `rekindled_ex` |
| **3, 4, 5** | 剪不断理还乱的故人 `entangled_ex` | 好聚好散的老友 `amicable_ex` | 余情未了的故人 `tender_ex` | 只差破镜重圆的人 `mending_ex` |

No name uses a status word, and an ex relation gates nothing, as a composed
relation gates nothing. Every other status reads the composed relation.

- **In the prompt**, the `[relationship]` block's composed line carries the ex
  name, after the status line `你是用户的前任`. A pair whose turn
  `affinity_scope` is not romance-compatible takes its name from the
  chemistry-1 column (形同陌路之人, 一别两宽的故人, 好聚好散的老友), whatever its
  chemistry. The judge's `[关系]` line keeps 前任 and reads no name.
- **In the API**, `composed_relation` is the ex key while
  `relationship_status` is `ex`, from the two signed tiers as stored, and is
  never `null` there; no compatibility is applied.

### `[relationship]`

The text-chat prompt's `[relationship]` block says who the user is to her, in up
to four lines, each present only when it has something to say:

```
[relationship]
你是用户的未婚妻
论感情，你们现在是知心爱人
你们正在冷战
```

An ex, right after a break-up:

```
[relationship]
你是用户的前任
论感情，你们现在是一别两宽的故人
你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定
```

- **The status line**, when the status is not `none`: `你是用户的{noun}`.
  `dating` reads 女朋友 or 男朋友 and `engaged` 未婚妻 or 未婚夫, by the persona's
  `art_metadata.gender` (`female` / `male`; 伴侣 and 订婚对象 for any other
  value or none); every other status reads its wording above.
- **The composed line**, when there is a composed relation (for an incompatible
  pair, the chemistry-1 name): `论感情，你们现在是{name}` after a status line;
  without one, `你是用户的{name}`, or `你和用户目前的关系是{name}` for a cell with
  a line at tier −2 or below. While the status is `ex` the name is the
  [ex relation](#the-ex-relations), which every cell has, so an ex always has
  this line.
- **The manner line**, while the status is `ex` and for no other status: how
  she is with an ex,
  `你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定`.
- **The cold-war line**, `你们正在冷战`, while it lasts.

With none of them the block is the base pair's quadrant noun
([above](#the-base-pair--warmth--patience)), under the quadrant's scope gate.
The lines are settled conclusions about the pair, not an axis steering
the reply, so no single axis of `affinity_scope` gates them; the block is
omitted only with no affinity row or an empty scope. A group speaker's prompt
carries the same block, read from that member's 1:1 session. Every prompt that
carries the block carries an ex's lines with it: a 1:1 reply, a group
speaker's turn, a message she sends on her own and the tone prompts that
render the block. The voice prompt
and the group director read no status: they keep their tier-label lines.

The voice prompt's relationship line has one English sentence per label,
tier −1 speaking as tier 1. The three labels below zero read:

| Label | Sentence |
|---|---|
| `dislike` | You two do not get along; keep your tone cool, curt, and noticeably short on patience. |
| `hatred` | You two harbor deep hostility toward each other; speak with cold contempt, a cutting edge, and no patience for niceties. |
| `resentment` | Whatever romantic feeling once existed between you has turned sour, leaving an unsettled knot. Speak with a cool, faintly bitter undertone — prickly around tenderness, yet restrained rather than explosive. |

## Goodwill

Goodwill is what she makes of the user as a person: their character, read from
how they treat her. The two lines say where the pair stands; goodwill stands
apart from them, and from the status. It is one value per relationship (per
session, as the axes are), so each persona has her own view of a user, in
`−1..=1`, starting at `0`. It has no judge of its own: the affinity judge's
endpoint levels move it. It changes probabilities, and its value is written
into no prompt, no composer input and no reply text; a card's
[phase](eros-character/eros-character-v2.0.md#phases) can place its author's
text in her reply prompt because of it.

### How goodwill moves

Each committed affinity evaluation moves it by the endpoint levels the judge
read that turn:

```
step = 0
if warmth level == 3:   step += 0.01      (STEP_UP)
if patience level == 1: step -= 0.05      (STEP_DOWN)
goodwill = clamp(goodwill + step, −1, 1)
```

- One cold or offended turn weighs five warm ones. Level 2, the common verdict,
  moves nothing, and neither does warmth 1 or patience 3.
- It reads the judge's levels, not the derived `warmth` and `patience`: those
  fold in the two lines it stands apart from, and derived patience at level 2,
  the verdict of most turns, is at most `0.5`, so a cut on it would fall
  through ordinary conversation.
- A level the judge omitted moves nothing; a skipped or failed evaluation, the
  turns inside a date among them, moves nothing.
- A [date's settlement](#dates) is one step, from the activity judge's levels.
- Nothing else moves it: no time decay, no reset on a status change, and no
  move on a refused action's tier drop, a life-choice drop, a break-up's cost or
  a ghost. A turn with a refused action still steps by its judged levels.

The step runs in the same row-locked write as the turn's axes
(`write_graded`, shared by `persist_windowed_turn`, `persist_with_event` and
the date's settlement).

### What goodwill changes

Four rolls, and what the list below adds to them. Each of the four is a uniform
draw in `[0, 1)` made by the engine before the judge,
independent of every other roll, on the goodwill read at the start of the turn
(`g`). At `g = 0` none of them acts, unless the user's [fame](#fame) or the bond
moves the action roll. They run on 1:1 chat turns only: not in a
group, not on voice, not on a message she sends on her own, and not on her life
choices, two of which read goodwill in draws of their own: her offer to step a
bath up and her ask out of temper (below).

| | when | chance | then |
|---|---|---|---|
| accept an action | `g > 0`, on an action no rule refused and the [taste roll](life-events-needs.md#what-she-loves-and-dislikes) left to the judge | `0.3 × g` (`ACCEPT_SCALE`) | accepted before the judge |
| refuse an action | `g < 0`, the same actions | `0.3 × (−g)` (`REFUSE_SCALE`) | refused before the judge |
| answer while offline | `g > 0`, a text turn (no action, no forced image) while her foreground event is offline and ghosting is on | `0.5 × g` (`OFFLINE_REPLY_SCALE`) | the turn skips the offline ghost and runs as a normal turn |
| ghost | `g < 0`, a text turn with ghosting on, outside a date, that she owes no reply and that the hard-safety protections allow | `0.3 × (−g)` (`GHOST_SCALE`) | the turn ghosts without the judge |

- **Actions.** Every action that reaches the judge takes the roll, together
  actions and gestures alike, `bluff`, `threaten` and `trick` (accepted, she
  falls for it), the passion actions behind their compatibility gates, and a
  `date` invitation. `break_up` and `propose` never do: the judge alone
  decides them. On an action that is neither lifted (below) nor a
  `sex_together`, the two action rows are one roll on goodwill and the user's
  fame together, `0.3 × g + 0.3 × fame`; the table gives it at fame `0`
  ([fame](#fame)). The judge is not asked about a decided
  outcome, and a refusal costs what a refusal of that action costs ([refused actions](#refused-actions)). The affinity judge
  still grades the turn, so its levels move goodwill as on any turn.
- **Lifted turns.** On two kinds of action turn positive goodwill counts double
  in the accept, `0.6 × g` (`LIFTED_ACCEPT_SCALE`): one whose `fkk` undresses
  this pair ([what the groups decide](life-events-needs.md#together-action-groups)),
  and a `sex_together` asked without protection by a pair that reads as
  compatible ([the passion group](life-events-needs.md#the-passion-group)). On
  the second the bond adds to the accept whatever the goodwill: `0.1`, `0.2` or
  `0.3` at bond tier 3, 4 or 5, so at goodwill `1` and bond tier 5 the roll
  accepts nine in ten of the asks that reach it. When goodwill is below `0` and the
  bond adds its part, one draw settles both: accepted below the bond's part,
  refused in the `0.3 × (−g)` above it. An `fkk` that changes nothing for the
  pair lifts nothing (a naturism action, a streak, a half-undress kind asked by an
  incompatible pair, any `sex_together`), and an incompatible pair's
  `sex_together` sent with `ignore_orientation` is not lifted either. A turn is
  lifted once. A lifted turn's roll reads goodwill alone, never fame, and so
  does that of every other `sex_together`, with one exception (next).
- **Her cycle and a `sex_together`.** On two kinds of turn her
  [cycle](life-events-needs.md#her-cycle) changes this roll, lifted or not. Asked
  without protection on her period, it only accepts, with the accept chance above
  plus `0.3 × max(fame, 0)`; `g` or fame below `0` refuses nothing, and the rest
  goes to the judge. On [her ovulation
  day](life-events-needs.md#her-ovulation-day), with protection or without, the
  accept chance is three times what it is above, at most `1`; the refusal below
  `g = 0` keeps its share above it, as far as there is room under `1`, and fame is
  not read.
- **Her card's refusal of unprotected sex.** On that same ask, positive
  goodwill and a bond at tier 4 or 5 lower the chance that the taste roll
  refuses for a virgin or a persona who dislikes risk
  ([the passion group](life-events-needs.md#the-passion-group)).
- **What a refusal costs.** Positive goodwill takes up to half off the drop a
  refused action makes ([refused actions](#refused-actions)).
- **Offline.** The turn that skips the offline ghost takes the normal path to the
  reply and is not rolled for silence on the score
  ([ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes)). Her offline event
  stays in her context, so she answers as someone who is busy
  ([offline kinds](life-events-needs.md#offline-kinds)).
- **Ghosting.** A turn she owes a reply is never rolled: one that answers her
  pending ask, one meant to speak of an offline stretch, a separation's end, a
  false alarm, or a date that just ended, and a turn goodwill just carried past
  the offline ghost. The ghost is her choice, so it reads as a PDE ghost does:
  the user's row is marked ghosted and read, and `record_ghost` counts it
  (`ghost_streak`, `total_ghosts`, `last_ghost_at`), so the hard-safety
  protections bind it and the PDE's later ghosts alike
  ([ghost-mechanics.md](ghost-mechanics.md#ghosting-on-goodwill)).
- **Her offer to step a bath up.** During a shower or a bath the user's yes to her
  `bathe_together` placed, she may offer a `body_wash_together` or a
  `hot_tub_together`. `g`, where it is above `0`, is the chance that the bath's
  draw allows it; at `0` or below it never does. This is not one of the four
  rolls: it is one draw per bath, fixed by the bath event's id and checked after
  each judged turn while the bath is under way, on the goodwill that turn left ([her offer to step the bath up](life-events-needs.md#her-offer-to-step-the-bath-up)).
- **Her ask out of temper.** When something has upset her she may ask for sex. Its
  chance is a quarter plus the share that `g`, where it is above `0`, and the
  bond take off a refusal's drop ([refused actions](#refused-actions)). This is
  one draw per cause, not one of the four rolls
  ([out of temper](life-events-needs.md#out-of-temper)).
- **Views by chance.** Where a deployment sets [`[tasks.view_extraction.injection]`](insights.md#chat-prompt),
  `g` above `0` adds to the probability that a view line is shown. This is not one of
  the four rolls either: each line has its own, for every text reply, in a group too, and
  every message she sends on her own, and once for a whole voice call.

The judge never sees goodwill: it learns only an outcome a roll decided. The
decision audit records it (`companion_decision_events.inputs.goodwill`, and
`goodwill_roll` when a roll acted on the turn: `accept`, `refuse` or
`offline_reply`; `accept_chance` on a turn the action roll ran lifted or her
cycle changed it, the chance it accepted with, and `refuse_chance` on a turn the taste roll ran
softened, the chance it refused with). The eight constants live in
`eros-engine-core/src/goodwill.rs` and are not knobs.

## Fame

Fame is how the user's actions are received: whether what they ask of a persona
is taken or turned down. It is one value per user, shared by every persona they
talk to, in `−1..=1`, starting at `0`. Goodwill is one per relationship and moved
by the affinity judge's levels; fame belongs to the user and is moved by the
answers their actions get. It has no judge of its own and no decay, and deleting
a session or a persona leaves it where it is. It changes the odds of one roll
and, where a deployment sets it, of a [shared memory being shown](memory-layers.md#recall),
and its value is written into no prompt, no composer input and no reply text; a
card's [phase](eros-character/eros-character-v2.0.md#phases) can place its
author's text in her reply prompt because of it.

### How fame moves

Fame moves when the answer to a user's action is stored on their message row
(`metadata.action.response`), and only then, by the value of that answer:

| answer | value |
|---|---|
| `refuse` | `−0.01` (`REFUSE_VALUE`) |
| `accept`, tier 1 | `+0.01` (`ACCEPT_TIER_1`) |
| `accept`, tier 2 | `+0.02` (`ACCEPT_TIER_2`) |
| `accept`, tier 3 | `+0.03` (`ACCEPT_TIER_3`) |

```
fame = clamp(fame + value, −1, 1)
```

The tier of an accept is the action's:

- **Tier 3:** the gestures with the
  [passion attribute](life-events-needs.md#the-passion-attribute) (`french_kiss`,
  `tease`, `lick`, `touch`, `ask_massage`), and the passion group: a
  `body_wash_together`, a `hot_tub_together` and an `ask_wear` of a passion
  style (`lingerie`, `sexy_pajamas`). A `sex_together` is not among them (below).
- **Tier 2:** `kiss`, `hug`, `hug_from_behind`, `strip`, `ask_strip`,
  `fall_asleep_together`, and every action of the naturism group: its together
  actions, `shower_together` and `bath_together` among them, and an `ask_wear`
  of a naturism style (`underwear`, `towel`, `leaves`, `leaf`, `foam`, `naked_apron`).
- **Tier 1:** everything else: `give`, `gift`, `date`, `custom`, `photo`, `pat`,
  `wink`, `blink`, `ask_dancing`, `ask_wear_accessory`, `propose`, `bluff`,
  `threaten`, `trick`, `challenge`, `bet`, `play_mahjong`, `play_poker`,
  `challenge_cooking`, every together action of the general, thrill and outdoor
  groups but `fall_asleep_together`, and an `ask_wear` of any other style, or of
  none.
- **Whatever the action:** an accepted `sex_together`, with protection or
  without, and an accepted [lifted turn](#what-goodwill-changes) add the tier-1
  value.

`tip` and `break_up` move nothing, accepted or refused. For every other action:

- **Every stored refusal counts**, whoever refused: a rule before the judge (her
  world, her period, her status, a pair's compatibility gate, the habit roll of a
  give), the [taste roll](life-events-needs.md#what-she-loves-and-dislikes), the
  roll below, or the judge. A refusal that drops no line (a refused `propose` or
  `bluff`, one her world ruled) still costs `0.01`, and nothing softens it: what
  goodwill and the bond take off a refusal is off its line drop only.
- **The stored answer is what counts.** An action nobody refused is stored as
  accepted, and adds as an accept: one the judge gave no answer to, one whose
  judge call failed, one on a deployment that runs no judge. An accepted `date`
  is stored as accepted, and moves fame, whether or not the date opens.
- **Stored once.** The move is the value of the answer now stored less the value
  of the answer the row held before (`0` when it held none). A re-driven turn
  that stores the same answer moves nothing; one that flips it moves fame by the
  difference. A turn that stores no answer, one that ends in an error for
  instance, moves nothing.

The move is written in the transaction that stores the answer, and creates the
user's row on the first move ([the `user_metadata` table](#the-user_metadata-table)).
An erased user gets no row and no move.

### What fame changes

One roll, and, where a deployment sets [`recall_chance`](memory-layers.md#recall), the
chance that a recalled shared memory is shown. The roll is the one goodwill's action rows describe
([what goodwill changes](#what-goodwill-changes)), made by the engine before
the judge on an action no rule refused and the taste roll left to the judge. On
an action that is neither lifted nor a `sex_together`, it reads goodwill and
fame together, so that one can cancel the other:

```
net = 0.3 × g + 0.3 × f     (ACCEPT_SCALE or REFUSE_SCALE, fame::SCALE)
net > 0:  accepted before the judge with a chance of net
net < 0:  refused before the judge with a chance of |net|
net = 0:  the judge decides
```

`g` is the session's goodwill and `f` the user's fame, both as read at the
start of the turn; one uniform draw in `[0, 1)` settles it. At `f = 0` it is
goodwill's roll exactly.

| goodwill | fame | before the judge |
|---|---|---|
| `0.5` | `0` | accepted 15 % |
| `0` | `0.5` | accepted 15 % |
| `0.5` | `0.5` | accepted 30 % |
| `1` | `1` | accepted 60 % |
| `1` | `−1` | none: the judge decides |
| `−0.5` | `0.2` | refused 9 % |
| `−1` | `−1` | refused 60 % |

- **Lifted turns and `sex_together`.** A lifted turn and any `sex_together`
  do not read fame: their roll is goodwill's alone, as
  [what goodwill changes](#what-goodwill-changes) gives it, the lifted accept
  included. The one exception is a `sex_together` asked without protection on her
  period: `0.3 × max(f, 0)` is added to its accept chance, and an `f` below `0`
  does nothing. They all move fame by their answer.
- **`break_up` and `propose`** are never rolled: the judge alone decides them.
  A `propose` still moves fame by its answer.
- **The outcome.** The judge is not asked about a decided outcome, and
  a refusal costs what a refusal of that action costs
  ([refused actions](#refused-actions)).

For that roll fame is read once, on a 1:1 turn that carries an action, before it; a
turn without an action does not read it for the roll, and a failed read counts as `0`. It
changes nothing else: not the offline reply, not the ghost roll, not the taste
roll, not what a refusal costs on the bond and chemistry lines. The exception is
[`[tasks.embedding.recall_chance]`](memory-layers.md#recall): with that table, a
turn that recalls shared memories reads fame for that as well, with or without an
action, in a group, on voice and for a message she sends on her own too, and fame above `0` adds to the probability that
each is shown.

The judge never sees fame: it learns only an outcome the roll decided. The
decision audit records it (`companion_decision_events.inputs.fame`, on a turn
that carries an action, the value read at the start of the turn;
`goodwill_roll` reports the roll goodwill and fame share). The five constants
live in `eros-engine-core/src/fame.rs` and are not knobs.

## What reads affinity

- `[relationship]` — the status line, the composed relation of the two tiers
  (the ex relation while the status is `ex`), the manner line of an ex
  and the cold-war line, and the base-pair quadrant when none of them has
  anything to say (see [`[relationship]`](#relationship)).
- `[mood]` — per-axis threshold gates: cold bans and warm unlocks.
- `[feelings]` — the LLM-written feeling clause stored on the affinity row
  (`feeling_clause`), rewritten on movement turns and on a refused action's tier drop.
- `[reply_length]` — three fixed ceilings selected by the scope composite
  `length_score`, thresholds `0.25` / `0.55`.
- Per-turn dice (`TurnNudges`) vetoes — the same cold floors as `[mood]`:
  `warmth ≤ 0.2` / `trust < 0.3` / `intrigue < 0.3`.
- PDE judge context — the intimacy rung (`1..=3`, an image gate over
  `max(bond, chemistry)`; rung 3 opens at `0.76`, inside tier 4 by design),
  the patience band, and a `[关系]` line, so its accept and refuse decisions
  agree with the relationship: `[关系] 状态={wording}；冷战中={是|否}`
  (`engaged` reads 已订婚). At `none` the line is `[关系] 冷战中=是` during a
  cold war and absent otherwise. It carries no composed relation. The judge's
  audit `inputs` record `relationship_status` and `cold_war`.
- The group director — the Bond and Chemistry labels and the intimacy rung of
  each member, read from the member's 1:1 session and never written.
- The life-event draw — the intimacy rung gates `ex_message`, `breakup` and
  `period_scare` (not drawn on rung 1), `sudden_desire` and `pregnancy_scare`
  (rung 3 only), and whether `busy`, `in_battle` and a female persona's
  `out_shopping` are announced (from rung 2); from rung 2 she also says she wants
  what the shopping finds (`saw_bag`, `saw_clothes`) put in front of her
  (see [the events route](api-reference.md#post-v2compsessionsession_idevents)).
- The cold war — the judge's patience levels of the newest judged turns start
  and end it, and ground her ask to break up
  ([the cold war](life-events-needs.md#the-cold-war)).
- The relationship and romantic choices — the status, the leading line and its
  tier, and the derived `warmth` and `patience` of the newest judged turns
  decide whether she confesses, offers a partnership, proposes, or asks to
  sleep together or fall asleep together; all but the partnership only for a
  pair the caller's scopes mark as romantic
  ([the choices](life-events-needs.md#the-romantic-choices)). The chemistry and
  bond tiers also decide whether that ask for sex is
  [without protection](life-events-needs.md#her-ask-without-protection), and
  the bond tier and a chemistry below zero count in her ask
  [out of temper](life-events-needs.md#out-of-temper).
- The trip — the bond tier and the derived `warmth` and `patience` of the
  newest judged turns decide whether she suggests going away together
  ([going away together](life-events-needs.md#going-away-together)).
- The recall gate — the Bond and Chemistry tiers of the time-decayed row
  decide how many memories each layer recalls, and the Chemistry tier alone
  withholds two kinds: `love` views and the shared memories labelled `romance`
  below tier 2, `kink` views and the memories labelled `kink` or `sexuality`
  below tier 4. The two kinds of view also need the `full` or `insights_only`
  scope. No row is tier 1 on both lines. Text, group, voice and the image-edit text half all read it
  decayed ([memory-layers.md](memory-layers.md#affinity-gate)).
- Ghost scoring —
  `score = (1−intrigue)·0.4 + (1−patience)·0.4 + tension·0.2`, reading
  `intrigue` and `tension` no lower than `0`, with hard
  vetoes (first 10 messages, streak ≥ 2, 1 h cooldown) and threshold `0.65`
  (`0.85` once the session has ghosted).
- The story director — the relationship status and the cold-war flag, beside
  the six axes and the two labels, as an engine-recorded fact that its
  `user_relationship` must not contradict
  ([world-system.md](world-system.md#the-story-round)).
- The goodwill rolls — goodwill as read at the start of a 1:1 turn decides
  some actions before the judge, lets some offline text turns through and
  ghosts some text turns, and takes part of a refused action's drop off. It is also
  the chance that a bath's draw allows her offer to step it up
  ([goodwill](#goodwill)). No prompt reads it.
- The fame roll — the user's fame, read at the start of a 1:1 turn that carries
  an action, joins goodwill in the roll before the judge on an action that is
  neither lifted nor a `sex_together` ([fame](#fame)). No prompt reads it.
- Injection by chance, where a deployment sets it — the Bond tier, with fame, sets
  the probability that a recalled shared memory is shown
  ([memory-layers.md](memory-layers.md#recall)); the Chemistry tier, with goodwill,
  that of a view line ([insights.md](insights.md#chat-prompt)). Both read the
  signed tier.

## `affinity.rs` vs `scope.rs`

**What each is.** `crates/eros-engine-core/src/affinity.rs` is the model
itself: the state struct, the stages of the write pipeline with the per-turn
form of it that a demo session runs (`grade_turn`), the base-pair
derivation, time decay, the Bond/Chemistry scores, tiers, labels. Every other
session's turns run `grade_windowed`, in `affinity_window.rs` beside it.
`crates/eros-engine-core/src/scope.rs` is the per-request injection gate:
`AffinityScope` — six booleans, which axes may influence *this* request's
prompt — plus `MemoryScope`. It gates prompt injection and `length_score`,
and the `affinity_scope` a request records is what `romance_compatible` reads to decide
whether a pair is eligible for the romantic life choices (and, per turn, which
column of the [composed relation](#the-composed-relation) the prompt reads).

After the reply, the memory write, the affinity eval and the views reader do not read the scope.
Her reaction, the label call and the scene secretary run under any scope, but the pair's
compatibility, read from it, decides how some actions and events are worded in what they are given.
The feeling clause is the one write the scope can switch off: it is rewritten from the axes the
request asked for, and not at all when the scope has none.

**What they share.** Both live in core. Both group the six axes into two
named halves. The scope's veto/gating decisions and the model's cold
directives read the same floors, so a vetoed axis and a cold axis tell one
story.

**Where they differ, deliberately:**

1. **Write vs read.** `affinity.rs` owns state and how it moves; `scope.rs`
   never writes anything. 3.1's write-side scope steering is retired in
   4.0: `affinity_scope` is read-side only. The endpoint derivation must
   never read the scope either: `B(x)` already transmits every line
   change to the endpoints, so a derivation that also read the scope would
   land the same request twice. (The crossed names below are the second
   reason.)
2. **The groupings differ.** `affinity.rs` (2.0+ lines): `bond =
   trust+intrigue`, `chemistry = intimacy+tension`, base pair outside both.
   `scope.rs` (1.0-era split): `AffinityScope::bond()` =
   `warmth+intimacy+tension` (朋友感), `AffinityScope::chemistry()` =
   `trust+intrigue+patience` (暧昧感). `length_score` averages each active
   triad by 3, and both halves when both are active.
3. **The scope's two names are crossed** relative to the 2.0+ lines: the
   triad *called* bond contains the Chemistry line's axes, and vice versa.
   Structurally the 1.0 split grouped each endpoint with the line that
   today amplifies it (warmth with intimacy/tension, patience with
   trust/intrigue: the same families 4.0's coupling makes explicit), but
   the names landed crosswise.
4. **This is a known, deliberately kept wart.** Renaming or regrouping the
   scope would change `length_score` inputs and regress reply lengths for
   existing callers. Default scope is `bond()`, the warmth/intimacy/tension
   triad. Do not "fix" it; do not let the scope steer the derivation or the
   write path.

## Persistence and API

### Generated columns

`bond` and `chemistry` are Postgres `GENERATED ALWAYS … STORED` columns over
the line axes (as of migration `0097`):

```sql
bond      GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.62, (trust    + intrigue) / 2))) STORED
chemistry GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.35, (intimacy + tension)  / 2))) STORED
```

The DB recomputes on every row insert or update, so they cannot drift. The
formula is mirrored in code (`bond_score`/`chemistry_score`); keep the two
in sync.

### Endpoint levels

`warmth_grade`/`patience_grade` are `SMALLINT NOT NULL DEFAULT 2`, checked
`1..=3`: these are the authoritative judge levels. The
`warmth`/`patience` cache columns are backfilled with the level-2
derivation over each row's lines.

### Pending deltas

`pending_deltas` JSONB on `engine.companion_affinity` holds the line axes
only, as of 4.0; a stale `warmth` key from an older row is ignored and
drains naturally. `NULL` reads as all-zero. It keeps the rule nudges held
between closes, and what a close or a refused action's verdict left under
`AFFINITY_DELTA_THRESHOLD`. A line's
balance lands with its next close or a date's settlement; a tier drop clears it.

### Relationship columns

Two columns on `engine.companion_affinity` (migration `0088`) carry the
[relationship status](#relationship-status):

- `relationship_status text NOT NULL DEFAULT 'none'`, checked against the eight
  keys;
- `cold_war_since timestamptz`, when the cold war began; `NULL` means none is
  on, and is the one carrier of the flag.

They are the authority: the status is never re-derived from life choices or
chat messages. Writing them leaves the row's `updated_at` alone, since that is
the time-decay clock; an accepted break-up's write applies the decay and moves
it ([what a break-up costs](#what-a-break-up-costs)).

### Goodwill column

`goodwill double precision NOT NULL DEFAULT 0` on `engine.companion_affinity`
(migration `0099`), checked to `[-1, 1]`: the one carrier of
[goodwill](#goodwill). A row written before the column reads `0`.

### The user_metadata table

`engine.user_metadata` (migration `0100`) holds what the engine keeps per user,
one row per user and one column per fact:

- `user_id uuid PRIMARY KEY`, with no foreign key, as no `engine.*` column that
  references a user has one;
- `fame double precision NOT NULL DEFAULT 0`, checked to `[-1, 1]`: the one
  carrier of [fame](#fame);
- `updated_at timestamptz NOT NULL DEFAULT now()`, moved with each move of fame.

A user with no row reads fame `0`; the first answer that moves fame creates the
row. [Erasing the user](insights.md#erasure) deletes it.

### Event rows

Each delta turn appends one row to `engine.companion_affinity_events`:

- `deltas` — raw scores: grade conversion times the weight (a close's, or an
  `activity` row's), plus the turn's rule nudges, pre-decay. A held nudge shows
  here on the turn that earned it.
  `warmth`/`patience` are always `0.0` here, except on a `life_choice` row,
  whose `deltas` equal its `effective_deltas` ([above](#life-choice-drops-and-the-cold-war-halving)).
- `effective_deltas` — the applied change, `after − before`; for the base
  pair, the per-turn derivation delta. Outside a demo session the line
  axes are `0` on a turn that neither closed a line nor carried a refused action.
- `context` — `affinity_reason`, `eval_skip_reason`, the verbatim signed
  `grades`, the window keys (below), `pending_after`, and the endpoint audit: `warmth_grade`/
  `patience_grade` when read, `boost_warmth`/`boost_patience`,
  `decay_factor`, `units`. `cross_penalty_assessed` joins them whenever a
  turn was taxed; `tier_drop` (`bond` | `chemistry` | `both`) joins them on a turn
  whose refused action dropped that line, or both lines; `growth_scale` (`0.5`) joins them
  on a turn whose positive growth was halved by the cold war. A `ghost` row's
  `context` is empty, but for `cause` (`goodwill`) on a [goodwill](#goodwill)
  ghost. A life choice's
  own `life_choice` row has a `context` of `life_choice` and `choice_id`
  instead (see [above](#life-choice-drops-and-the-cold-war-halving)). A date's
  `activity` row adds `activity_id`, `turns`, `weight`, the judge's `reason`
  and, when the cap held a line, `capped` ([above](#dates)). A `relationship`
  row's `context` is `from` and `to` (status keys), `cold_war` (`entered` |
  `ended`) when the flag switched, and `choice_id` when her answered ask moved
  it (below).

  `grades` holds only the axes of the lines the turn judged, and is absent when
  it judged none: a turn between closes, a skipped, failed or malformed eval. A demo
  session's rows always hold all four, zeros when nothing was judged, and none
  of the three keys below; so does an `activity` row, whose verdict grades all four.

  | Key | Present when | Value |
  |-----|--------------|-------|
  | `window` | the turn closed a line | per closed line, the counted turns and the weight: `{"chemistry": {"turns": 3, "weight": 2.0}}` |
  | `graded_alone` | a refused action was judged | `true`; `grades` then holds four axes, positive ones included even where a button press commits none |
  | `nudged` | the turn took a rule nudge | the axes: `["intrigue"]`, `["tension"]` or both |
- `user_message_id` — a real FK to `chat_messages`,
  `ON DELETE SET NULL`. `NULL` on `proactive`/`time_decay`/`life_choice`/`activity`
  rows and on pre-migration rows; never backfilled. A `relationship` row carries
  it when the user's own `propose` or `break_up` moved the status, and is `NULL`
  when her ask or a patience streak did. Assistant rows point at the same
  message through `chat_messages.user_message_id`, so the replies for an
  event are a join.
- `label_changes` — the engine-authoritative tier transition for the turn:

  ```
  label_changes = {
    bond:      { from: "<tier_key>", to: "<tier_key>" }  // if bond label changed
    chemistry: { from: "<tier_key>", to: "<tier_key>" }  // if chemistry label changed
  }
  // NULL when neither label moved this turn
  ```

  A move between tier 1 and tier −1 keeps the label and writes nothing here.
- `effective_line_deltas` — the exact per-turn bond/chemistry delta, served
  as `effective_deltas_computed`; `0` on a line the turn did not move.
- `state_after` — the whole post-turn vector, its `bond_tier` / `chem_tier`
  signed, with `warmth_grade`, `patience_grade`, `goodwill`, `ghost_streak`,
  `total_ghosts` and `updated_at`.
  `state_before` exists but is not served; replay is a direct query
  against `engine.companion_affinity_events`.

`event_type` is `message`, `ghost`, `gift`, `proactive`, `time_decay`,
`life_choice`, `activity` or `relationship`. The last four are not turns: the
per-turn delta route reads `message`, `gift`, `proactive` and `ghost` only.

A `relationship` row is written for every change of the status or the cold-war
flag, in the transaction that makes it, and only then: an answer that leaves
both as they were (a declined `partner_up` from `peer`) writes none. Its
`deltas` keep their default and it takes no state snapshot, except for the row
of an accepted break-up, the move from a breakable status to `ex`: that one
carries `deltas` and `effective_deltas` (the same figures), `label_changes`,
`effective_line_deltas`, `state_before` and `state_after`
([what a break-up costs](#what-a-break-up-costs)). It is not a judged
turn, but it moves the life choices' streak anchor.

### API surfaces

`GET /bff/v1/comp/affinity/{session_id}` and, per item,
`GET /bff/v1/comp/affinities/{user_id}` return an `AffinitySnapshot`,
refreshed at read time (`apply_time_decay` + `refresh_endpoints`):

```json
{
  "warmth": 0.52,
  "trust": 0.08,
  "intrigue": 0.12,
  "intimacy": 0.05,
  "patience": 0.27,
  "tension": 0.04,
  "bond": 0.10,
  "chemistry": 0.045,
  "bond_tier": 1,
  "chem_tier": 1,
  "bond_label": "acquaintance",
  "chemistry_label": "spark",
  "relationship_status": "none",
  "cold_war": false,
  "composed_relation": null,
  "goodwill": 0.0,
  "ghost_streak": 0,
  "total_ghosts": 0,
  "updated_at": "2026-08-16T12:00:00.000000Z"
}
```

`bond`/`chemistry` are the real stored composites, `bond` `−0.62..=1` and
`chemistry` `−0.35..=1`, no display curve; the four line axes go as low as
their line's floor, and `warmth`/`patience` stay `0..=1`.
`bond_tier`/`chem_tier` are `signed_tier`'s own result: `bond_tier` one of
`−3, −2, −1, 1..=5` and `chem_tier` one of `−2, −1, 1..=5`, never `0`; clients
read one of the two rather than re-deriving it from the score. `bond_label`/
`chemistry_label` are always one of the tier keys for that line (tier −1
reports `acquaintance` / `spark`).
`relationship_status` is one of the eight status keys and `cold_war` whether a
cold war is on. `composed_relation` is the key of the real tiers' cell, or
`null` when both tiers are `1` or `−1`; while `relationship_status` is `ex` it
is one of the twelve [ex relations](#the-ex-relations) instead and never
`null`. The pair's compatibility is not applied
([the composed relation](#the-composed-relation)). `goodwill` is the stored
[goodwill](#goodwill), `−1..=1`, read-only. The life-choice answer (its JSON
response and its stream's `resolved` frame) and the date's end route return the
same shape.

The two reads carry the snapshot inside a body that also returns the user's
fame, at the top level beside `session_id` (or, on the list, `user_id`):

```json
{
  "session_id": "…",
  "affinity": { "…": "the snapshot above" },
  "fame": 0.04
}
```

`fame` is the stored [fame](#fame), `−1..=1`, `0` for a user with no row,
read-only; it is present when `affinity` is `null`, and the list carries the
same value on every page. It is not a field of the snapshot, which is the
relationship's, and no other response carries it.

`GET /bff/v1/comp/affinity/{session_id}/event` returns the per-turn delta. The
line figures are `0` on most turns and arrive on closes; this turn closed both:

```json
{
  "session_id": "…",
  "event": {
    "event_id": "…",
    "event_type": "message",
    "effective_deltas": {
      "warmth": -0.010, "trust": 0.079, "intrigue": 0.0,
      "intimacy": 0.0, "patience": 0.010, "tension": -0.080
    },
    "effective_deltas_computed": {
      "bond": 0.039,
      "chemistry": -0.040
    },
    "label_changes": {
      "bond": { "from": "acquaintance", "to": "friend" }
    },
    "state_after": {
      "warmth": 0.25, "trust": 0.21, "intrigue": 0.09,
      "intimacy": 0.04, "patience": 0.28, "tension": 0.02,
      "bond": 0.15, "chemistry": 0.03,
      "bond_tier": 2, "chem_tier": 1,
      "warmth_grade": 2, "patience_grade": 2, "goodwill": 0.0,
      "ghost_streak": 0, "total_ghosts": 0,
      "updated_at": "…"
    },
    "created_at": "…"
  }
}
```

`effective_deltas_computed`, `label_changes`, and `state_after` are all
stored directly on the event row; each is left out on rows written before its
migration, and `label_changes` also when no label moved.

## Tuning knobs

Server-side env vars, each falling back per-knob to a default:

| Env var | Default | Meaning |
|---------|---------|---------|
| `AFFINITY_GRADE_UNIT_BOND` | `0.0786` | Raw score per grade step, trust/intrigue |
| `AFFINITY_GRADE_UNIT_CHEM` | `0.0266` | Raw score per grade step, intimacy/tension |
| `AFFINITY_NEG_FACTOR` | `1.5` | Extra multiplier on negative raw, keeping "slow up, fast down" |
| `AFFINITY_TIER_DECAY` | `1.0,0.70,0.45,0.25,0.10` | Positive-delta damping per tier 1–5, a line below zero taking tier 1's (comma-separated; anything but exactly 5 finite non-negative values keeps the whole default table) |
| `AFFINITY_CROSS_PENALTY_RATIO` | `0.8333` | κ_line = ratio × u_line, keeping the break-even unit-invariant |
| `AFFINITY_CROSS_PENALTY_START` | `0.35` | Counterpart score where the penalty ramp starts (y₀) |
| `AFFINITY_DELTA_THRESHOLD` | `0.0` | Commit threshold θ; `0` commits at every close |
| `AFFINITY_DEMO_BOOST` | `1.4` | Multiplier on the judge's positive raw for `metadata.is_demo` sessions |
| `AFFINITY_CHEM_WINDOW_TURNS` | `3` | Counting turns per chemistry window ([Windows](#windows)); an integer, `1` or more |
| `AFFINITY_BOND_WINDOW_TURNS` | `5` | Counting turns per bond window; same domain |
| `AFFINITY_CHEM_WINDOW_WEIGHT` | `2` | What a chemistry close's verdict is worth, in turns; `0` or more |
| `AFFINITY_BOND_WINDOW_WEIGHT` | `1` | What a bond close's verdict is worth, in turns; same domain |
| `AFFINITY_FLOOR_RATIO` | `0.2` | Endpoint floor φ; domain-capped at `0.24` so it can never override a non-cold verdict |
| `AFFINITY_TIME_DECAY_RATE` | `0.02` | Endpoint absence decay per day |
| `AFFINITY_TIME_DECAY_FLOOR` | `0.5` | Endpoint absence decay floor |
| `AFFINITY_ACTIVITY_TURN_SHARE` | `0.25` | A date's weight per substantive turn ([Dates](#dates)); `0` or more |
| `AFFINITY_ACTIVITY_TURN_CAP_SHORT` | `12` | Most turns that count on a `short` date; a non-negative integer, `0` = the date moves nothing |
| `AFFINITY_ACTIVITY_TURN_CAP_MID` | `32` | Most turns that count on a `mid` date; same domain |

Every scalar is domain-checked at boot: a non-finite or out-of-domain value
keeps its default and logs a warning, so an env typo degrades to defaults
instead of reaching the pipeline. The `0.35` pivot (= tier-2 upper bound)
and `B_MAX = 1.5` are code constants, not knobs, structural commitments an
env override could break. So are goodwill's eight constants
([goodwill](#goodwill)) and fame's five ([fame](#fame)).

## Source map

- `crates/eros-engine-core/src/affinity.rs` — types, the write
  pipeline's stages and its per-turn form `grade_turn` (demo sessions, relations
  between personas), endpoint derivation, time decay, bond/chemistry scores, tiers,
  labels; a date's `grade_weighted`, `cap_line_shift` and
  `AffinityTuning::activity_weight`; `break_up_chemistry`
- `crates/eros-engine-core/src/affinity_window.rs` — which turns count
  (`turn_kind`), what a turn does to a line (`LineTurn`), and the windowed line
  math (`grade_windowed`)
- `crates/eros-engine-core/src/pde.rs` — the two rule nudges
- `crates/eros-engine-core/src/goodwill.rs` — goodwill's step (`stepped`) and
  its rolls (`action_roll`, `replies_offline`, `ghosts`) with their constants;
  what lifts a turn (`Lift`, `lift_of`, `accept_chance`, `refusal_relief`), the
  accept chance once her cycle is read (`chance_to_accept`) and
  what comes off a refusal's drop (`drop_relief`)
- `crates/eros-engine-core/src/fame.rs` — fame's constants, what an accept of
  an action adds (`accept_value`), the move from one stored answer to another
  (`moved`), and the turns whose roll reads fame (`in_roll`); the roll itself
  is `goodwill::action_roll`
- `crates/eros-engine-core/src/relationship.rs` — the statuses and their
  wording, `settle` (the transition table), `composed_relation`,
  `ex_relation`, `relation_name`,
  `leading_line`, the cold-war streak rules, `sleep_ask_is_sex`
- `crates/eros-engine-core/src/scope.rs` — `AffinityScope` / `MemoryScope`,
  `length_score`, `romance_compatible` (see
  [`affinity.rs` vs `scope.rs`](#affinityrs-vs-scopers))
- `crates/eros-engine-store/src/affinity.rs` — `AffinityRepo`
  (persist_windowed_turn, last_closes, window_events, persist_with_event,
  record_ghost, persist_life_choice_drop_in_tx, persist_activity_in_tx, last_judged_endpoints, write_relationship_in_tx
  and the break-up write behind it, set_cold_war); `write_graded` steps
  goodwill; its tables, the event types, the relationship columns, the
  generated line columns' floors and goodwill's column are in
  `migrations/0000_baseline.sql`
- `crates/eros-engine-store/src/chat.rs` — `window_rows`, the rows of a stretch
- `crates/eros-engine-store/src/user_metadata.rs` — `UserMetadataRepo::fame`
  (the read) and `move_fame_in_tx`, the move in the transaction that stores an
  action's answer (`ChatRepo::set_action_response`, and `ActivityRepo::accept`
  for an accepted `date`); the table in `migrations/0000_baseline.sql`
- `crates/eros-engine-server/src/pipeline/activity.rs` — a date's settlement
  and the activity judge call
- `crates/eros-engine-store/src/life_choices.rs` — `LifeChoiceRepo`
  (the choice rows, the streak anchor)
- `crates/eros-engine-server/src/pipeline/life_choice.rs` — the cold war's
  start and end, her asks, `growth_scale_for` (the halving)
- `crates/eros-engine-server/src/pipeline/affinity_window.rs` — `plan_turn`:
  which lines a turn closes, the nudges it takes, the stretch
- `crates/eros-engine-server/src/pipeline/post_process.rs` — LLM
  evaluation, grade/level parsing
- `crates/eros-engine-server/src/prompt.rs` — affinity → attitude directive
  + eval prompts (`affinity_window_system_prompt` and its payload); `relationship_ground` (the `[relationship]` block)
- `crates/eros-engine-server/src/pipeline/stream.rs` — `build_pde_ctx` (the
  judge's `[关系]` line); the status gate on the user's `propose` and `break_up`;
  the goodwill rolls and `record_goodwill_ghost`; the fame read on an action
  turn (`fame_or_zero`, failing open to `0`), the accept value handed to the
  answer's write, and `fame` in the audit's `inputs` (`pde_inputs_snapshot`)
- `crates/eros-engine-server/src/routes/dto.rs` — `AffinitySnapshot`
  (composite scores, labels, status, cold war, composed relation, goodwill)
- `crates/eros-engine-server/src/routes/bff/affinity.rs` — BFF affinity
  surface (value + event); the top-level `fame` of the two reads
- Design spec: `docs/superpowers/specs/2026-08-16-affinity-40-design.md` —
  the line math, endpoint derivation, tiers
- Design spec: `docs/superpowers/specs/2026-08-17-affinity-41-design.md` —
  stored tier columns, event state snapshots, the value endpoint
- Design spec: `docs/superpowers/specs/2026-10-05-chat-user-actions-design.md` —
  user actions, the judge's response, the tier drop
- Design spec: `docs/superpowers/specs/2026-10-19-life-events-shopping-gatherings-and-ask-for-space-design.md` —
  the life-choice mechanism and the tier drop of an answer (its ask for space
  is retired)
- Design spec: `docs/superpowers/specs/2026-11-12-activity-sub-session-design.md` —
  a date as a sub-session, its weighted verdict and the one-tier cap
- Design spec: `docs/superpowers/specs/2026-11-23-affinity-50-design.md` —
  the relationship status, the cold war and its halving, the composed relation
- Design spec: `docs/superpowers/specs/2026-12-08-affinity-51-design.md` —
  the tiers below zero, their names and composed relations
- Design spec: `docs/superpowers/specs/2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md` —
  what a break-up costs, the ex relations
- Design spec: `docs/superpowers/specs/2026-12-13-water-group-and-goodwill-design.md` —
  goodwill, its step and its rolls
- Design spec: `docs/superpowers/specs/2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md` —
  the lifted turns and the softened refusal of unprotected sex
- Design spec: `docs/superpowers/specs/2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md` —
  what goodwill and the bond take off a refusal's drop
- Design spec: `docs/superpowers/specs/2026-12-19-fame-design.md` —
  fame, how it moves and the roll it joins
- Design spec: `docs/superpowers/specs/2026-12-24-affinity-52-design.md` —
  the windows, the stretch and what a close is worth
