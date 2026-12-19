# Goodwill and bond soften a refusal's drop — Design

- **Date:** 2026-12-19
- **Status:** Approved
- **Type:** Engine change. No migration, no wire change, no card version, no
  prompt change. Behaviour change: a refused action's line may drop less than
  one tier (§3).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-10-05-chat-user-actions-design.md` §6 (the tier drop),
  `2026-12-08-affinity-51-design.md` §5.2 (the drop below zero),
  `2026-12-13-water-group-and-goodwill-design.md` (goodwill),
  `2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md`
  (the same two readings, on the rolls).

## 1. Intent

A refused action costs the line it touches one full tier, whoever asks. This
change lets how she sees the user, and how close the two are, take some of
that off: a user she thinks well of loses less of either line, and a close
pair loses less chemistry. *(Owner's rulings: both reductions, goodwill on the
positive side only, bond from tier 3 and on the chemistry line only, the two
adding up.)*

**Goals.** The same refusal costs less at high goodwill, and less chemistry at
bond tier 3 and up.

**Non-goals.** No change to which lines an action touches, to what refuses an
action, to the drop a declined life choice of hers makes, to a break-up's
chemistry, to a date's cap, or to what any prompt reads.

**Anti-goal.** A refusal that costs nothing: the reductions never reach the
whole drop (§3).

## 2. Today

`Affinity::drop_line_tier(before, line)` (`eros-engine-core/src/affinity.rs`)
sets the line to `tier_drop_target(line, score)`: one signed tier down at the
same relative position, the bottom tier going to the line's floor. The store
calls it inside the row lock for each line of `Grading::Turn { tier_drop }`
(`write_graded`, `eros-engine-store/src/affinity.rs`), reading the pre-turn
snapshot, and once more for a declined life choice
(`persist_life_choice_drop_in_tx`).

## 3. The change

A refused action's line drops a share of the full drop:

```
relief = 0.5 · max(g, 0) + bond_part        (bond_part on the chemistry line only)
target = score − (1 − relief) · (score − tier_drop_target(line, score))
```

- `g` is the goodwill of the pre-turn snapshot, the one the drop already
  reads *(engine's call: the row-locked value, not the stream's earlier
  read)*.
- `REFUSAL_DROP_RELIEF = 0.5` *(owner's choice)*: at goodwill 1 half the drop
  is off, on both lines.
- `bond_part` by the pre-turn bond tier (1..=5): tier 3 → **0.1**, tier 4 →
  **0.2**, tier 5 → **0.3**, else 0 *(owner's choice)*. It comes off the
  chemistry line's drop alone; the bond line's own drop takes the goodwill
  part only *(owner's ruling)*.
- The two add up, to at most 0.8: a refusal always costs at least a fifth of
  the full drop.
- At `g ≤ 0` and bond tier 2 or lower the drop is today's, to the digit.

The axes move as today for the softened target: scaled by one factor when the
target is at or above zero, shifted by one amount below it, an axis stopping
at the line's floor.

### 3.1 Which drops

Every refused user action that drops a line, whatever refused it: the judge,
a taste or goodwill roll, a habit roll, a compatibility rule *(engine's
call)*. Refusals that are free today stay free.

Not the drop a declined life choice makes (the user turning her down is not
her refusing), not a break-up, not a date's settlement *(engine's calls)*.

### 3.2 What follows from a smaller drop

A softened drop often stays inside its tier: chemistry 0.80 (tier 4) drops to
0.52 in full and to 0.66 at relief 0.5, still tier 4. Readers of the tier
follow the real tier, as they already do:

- the label and `label_changes` change only when the tier does;
- an intimate event ends on a chemistry drop only when the chemistry label
  fell (`chem_fell`, read off the labels inside the write);
- `context.tier_drop` on the event row still names the lines the refusal
  touched, softened or not.

### 3.3 Examples

Chemistry 0.80, tier 4; the full drop lands at 0.524 (−0.276).

| goodwill | bond tier | relief | lands at |
|---|---|---|---|
| ≤ 0 | ≤ 2 | 0 | 0.524 (tier 3) |
| 0.5 | ≤ 2 | 0.25 | 0.593 (tier 3) |
| 1 | ≤ 2 | 0.5 | 0.662 (tier 4) |
| 0 | 5 | 0.3 | 0.607 (tier 3) |
| 1 | 5 | 0.8 | 0.745 (tier 4) |

The bond line under the same refusal reads the first three rows whatever the
bond tier.

## 4. Readout

None added. The event row's `state_before` and `state_after` carry both lines
and goodwill, and `effective_line_deltas` the drop made, so the relief is
derivable.

## 5. Approaches

1. **Scale the drop inside `drop_line_tier`'s caller, from the pre-turn
   snapshot** (chosen). A pure function in core gives the relief from
   `before`; the turn's write passes it; the life-choice write passes none.
   Nothing is threaded from the stream.
2. Thread the stream's start-of-turn goodwill and bond tier through
   post-process to the write. Two readings of the same row a few hundred
   milliseconds apart, and five more parameters.
3. Roll for "no drop at all" with the relief as the chance. Swingy: the same
   refusal costs a tier or nothing.

## 6. Left to the builder

Where the relief function lives and its name; whether `drop_line_tier` takes
the relief or a sibling does; the tests (the table of §3.3, the bond line
ignoring the bond part, a two-line drop, the bottom tier and a drop across
zero softened, the life-choice drop unsoftened, `chem_fell` false on a drop
that stays in its tier); existing tests whose setup sits at bond tier 3 or
above with a chemistry drop. Docs (`affinity-model.md`,
`life-events-needs.md` and their translations) go in the docs PR.
