# Goodwill and bond lifts on fkk and unprotected sex — Design

- **Date:** 2026-12-19
- **Status:** Draft
- **Type:** Engine change. No migration, no wire change, no card version, no
  prompt change. Behaviour change: the goodwill roll before the judge accepts
  more often on two kinds of action turn (§3).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-12-13-water-group-and-goodwill-design.md` §5.1 (the
  goodwill roll on an action), `2026-12-05-fkk-and-thrill-moves-design.md`
  (`fkk`), `2026-12-07-sex-together-protection-design.md` (`protection`).

## 1. Intent

Two asks lean on how she sees the user more than an ordinary together action
does: doing something with `fkk`, and sex without protection. Today the
goodwill roll treats every action alike (`0.3 · g` accepted before the
judge). This change makes positive goodwill count for more on those two, and
lets the friendship line count on the second. *(Owner's rulings: both lifts,
positive side only, bond from tier 3, the incompatible pair left out.)*

**Goals.** A user she thinks well of gets a yes to `fkk` and to unprotected
sex more readily; a close pair (bond tier 3 and up) gets a yes to unprotected
sex more readily, whatever the goodwill.

**Non-goals.** No new roll, no new penalty at zero or negative goodwill, no
change to the taste roll, to any rule-out, to what a refusal costs, or to
what the judge is told. Goodwill and bond stay out of every prompt.

**Anti-goal.** A lift that overrides the card: `is_virgin` and
`risky: dislike` keep their say first (§3.1).

## 2. Today

On an action turn (`stream.rs`, the `taste_roll` site): rule-outs, then the
taste roll, then the goodwill roll (`goodwill::action_roll`), then the judge.
The goodwill roll runs only when no rule refused and the taste roll left the
turn to the judge; it accepts when `g > 0` and `r < 0.3 · g`, refuses when
`g < 0` and `r < 0.3 · |g|`. It reads neither `fkk` nor `protection`.

On a production deployment since `fkk` shipped: together actions other than
sex were accepted 74 % of the time without `fkk` (n = 145) and 70 % with it
(n = 84); `sex_together` 75 % with protection (n = 89) and 55 % without
(n = 29).

## 3. The change

One roll, as today. Only its accept threshold changes.

```
accept_chance = scale · max(g, 0) + bond_lift
```

- `scale` is `ACCEPT_SCALE` (0.3), or `LIFTED_ACCEPT_SCALE` = **0.6** on a
  lifted turn *(owner's choice of 0.6)*.
- `bond_lift` is 0, or by bond tier on an unprotected-sex turn of a
  compatible pair: tier 3 → **0.1**, tier 4 → **0.2**, tier 5 → **0.3**
  *(owner's choice)*. Tiers 1 and 2 add nothing.

A turn is **lifted** when either holds:

- **fkk in effect.** The turn's action carries `fkk` and it undresses this
  pair: `action.fkk_undress(fkk, pair.compatible)` is `Some`. So not a
  naturism-group action, not a half-undress kind asked by an incompatible
  pair, not `topless` / `leaf`, and never `sex_together`, whose `fkk` only
  words the clothing *(engine's call)*.
- **Unprotected sex, compatible pair.** `sex_together` with
  `protection: false`, from a pair `scope::pair_read` reads as compatible.

Both lifts read the pair through `scope::pair_read` with the turn's chemistry,
as the rule-outs do: an incompatible pair at chemistry tier 5 reads as
compatible and is lifted *(engine's call)*. An incompatible pair below that,
which reaches the roll only by `ignore_orientation`, gets neither the
unprotected scale nor the bond lift: its turn rolls at `0.3 · g`, as today
*(owner's ruling for bond; engine's call that goodwill follows, from "of a
compatible pair" in the request)*. A compatible pair that sends
`ignore_orientation: true` is still a compatible pair.

A turn cannot be lifted twice: the scale is 0.6 once.

Bond tier is `Affinity::bond_tier()` (1..=5, the read gates act on), on the
affinity the turn reads.

### 3.1 Where it sits

Unchanged: after the rule-outs and the taste roll. So for unprotected sex
`is_virgin` / `risky: dislike` still refuse two times in three before any
lift, `risky: love` still accepts two in three, and the lift works on what is
left for the judge *(engine's call)*.

### 3.2 Zero and negative goodwill

`max(g, 0)`: at `g ≤ 0` the goodwill part is 0, so an fkk turn is exactly
today's. The refusal side is today's for every turn: refused with probability
`0.3 · |g|` at `g < 0`.

The bond lift does not read goodwill, so an unprotected-sex turn can hold an
accept zone and a refuse zone at once. One draw `r` settles both: accepted
when `r < accept_chance`, else refused when `g < 0` and
`r ≥ 1 − REFUSE_SCALE · |g|`. The zones cannot meet (at most 0.3 + 0.3), and
each keeps its stated probability.

### 3.3 Resulting chances, before the judge

| turn | g = 0 | g = 0.5 | g = 1 |
|---|---|---|---|
| any other action (today) | 0 | 15 % | 30 % |
| fkk in effect | 0 | 30 % | 60 % |
| unprotected sex, compatible, bond ≤ 2 | 0 | 30 % | 60 % |
| …bond 3 | 10 % | 40 % | 70 % |
| …bond 4 | 20 % | 50 % | 80 % |
| …bond 5 | 30 % | 60 % | 90 % |
| unprotected sex, incompatible (`ignore_orientation`) | 0 | 15 % | 30 % |

The rest of each row goes to the judge.

## 4. Readout

`companion_decision_events.inputs` keeps `goodwill_roll` (`accept` /
`refuse`). It gains `accept_chance`, the threshold the roll was held to, on
every turn the goodwill roll ran with a lift, so a replay can tell a lifted
accept from an ordinary one. The bond that produced it is already in the
snapshot (`bond`).

## 5. Approaches

1. **Widen the existing roll's accept threshold** (chosen). One pure function
   in `eros-engine-core`, one draw, the outcome joins `decided_before_judge`
   as today.
2. A second independent roll after the goodwill roll. Same effect with one
   more draw and one more outcome path to audit; the combined chance is no
   longer a number one can read off.
3. Tell the judge. Ruled out: goodwill appears in no prompt
   (`2026-12-13-water-group-and-goodwill-design.md` §7), and a judge asked to
   weigh a number returns noise.

## 6. Left to the builder

The shape of `action_roll`'s inputs (the flags it needs are the action, the
turn's `fkk`, the pair read and the bond tier); the constant names; the
tests (the table of §3.3 at its boundaries, the incompatible pair, a lifted
turn the taste roll already decided, the two zones of §3.2). Docs
(`affinity-model.md`, `life-events-needs.md` and their translations) go in a
separate docs PR; nothing downstream has to change, so no migration guide.
The unprotected-sex half stays out of the GitHub release notes, as the
passion group does.
