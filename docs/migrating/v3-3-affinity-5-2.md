# Migrating to v3.3: affinity, judged over several turns

**Applies to:**
- every deployment, for what its users will notice: the two lines move on some turns only, climb more slowly, and no longer rise from button presses alone;
- clients that show the change of each turn from `GET /bff/v1/comp/affinity/{session_id}/event`;
- anyone who queries `engine.companion_affinity_events`, above all `context.grades`;
- deployments that set `AFFINITY_DELTA_THRESHOLD` or measured the pace of their tiers;
- crate users of `eros-engine-core`'s `AffinityTuning`.

No migration belongs to this change, and it adds no step to [the upgrade, in order](v3-3-insight-3-0.md#the-upgrade-in-order). Stored scores, tiers and statuses stay as they are.

The other notes for this release: [views, and the end of the fact ledger and the profiles](v3-3-insight-3-0.md), [shared and private memory](v3-3-memory-3-0.md), [the judge, the reply's history, chat styles, and running with reasoning on](v3-3-pde-2-0.md), [the migration baseline](v3-3-migration-baseline.md).

**Design:** [`2026-12-24-affinity-52-design.md`](../superpowers/specs/2026-12-24-affinity-52-design.md)

The rules are in:
- [the affinity model](../affinity-model.md#windows) (the windows, what counts, what a verdict is worth), its [refused actions](../affinity-model.md#refused-actions), its [event rows](../affinity-model.md#event-rows) and its [knobs](../affinity-model.md#tuning-knobs);
- [the API reference](../api-reference.md#get-bffv1compaffinitysession_idevent) (the delta route).

## What to do

1. If a client shows the change of each turn, read [what the delta route returns](#what-the-delta-route-returns).
2. If a query or a service reads `context.grades`, make it accept a partial object and a missing key ([the event rows](#the-event-rows)).
3. If you want the old pace, or your own, set [the four knobs](#the-four-knobs). With none set, the defaults apply from the first turn on v3.3.
4. If you build an `AffinityTuning` field by field, add the four new fields: `chem_window_turns`, `bond_window_turns`, `chem_window_weight`, `bond_window_weight`. `AffinityTuning::default()` has them.
5. Two weeks after the upgrade, take [the readings](#what-to-read-after-two-weeks).

## What users notice

In v3.2 the judge graded all four line axes on every judged turn. Now one verdict covers a stretch of conversation: chemistry (`intimacy`, `tension`) every third counting turn, bond (`trust`, `intrigue`) every fifth. A chemistry verdict is worth two turns and a bond verdict one. `warmth` and `patience` are still read on every judged turn.

- **The lines move in steps.** A hurtful message shows in her `warmth` and `patience` at once. The lines answer when their window closes, up to two counting turns later for chemistry and four for bond.
- **They climb more slowly.** The table gives the median turn at which a session first reached a tier. The v3.2 figures were measured on a production deployment, in judged turns; the v3.3 figures are estimates from the same grades, in counting turns. The judge now also has "nothing changed" as an ordinary answer, which can make them longer.

  | Tier | 2 | 3 | 4 | 5 |
  |---|---|---|---|---|
  | bond, v3.2 | 4 | 10 | 21 | 69 |
  | bond, v3.3 | 20 | 50 | 105 | 345 |
  | chemistry, v3.2 | 8 | 17 | 32 | 92 |
  | chemistry, v3.3 | 12 | 26 | 48 | 138 |

  What opens at a tier opens later with it: her asks, the tier moments of the journal, the recall gates, the picture rungs.
- **Pressing buttons does not raise a line.** An accepted action with no words of the user's is judged for `warmth` and `patience` only and counts toward no window. The press still shows in the stretch that later turns are judged on. What counts is a judged turn with words of the user's that is not a refused action: a message of 4 characters or more, or an accepted action sent with any text or holding a text of its own. A message under 4 characters with no action is not judged at all, as in v3.2.
- **A refused action costs what it did, and at once.** The tier drop is the same. The turn is judged by itself, as in v3.2, except that a refused press can no longer raise a line.
- **A short relationship stays where it is.** With fewer than three counting turns chemistry does not move, and with fewer than five bond does not, except by a refusal, a date, a life choice or an accepted break-up of the user's own. Windows do not expire: the count goes on at the next visit.
- **An intimate event ends later on the judge's grades.** A fall of the chemistry tier ends it, and the grades of ordinary turns arrive when the chemistry window closes. A refused action still acts on its own turn, by its tier drop or by its own verdict alone: a refused `tip` drops no tier, but its grades can lower the line across a tier edge.

A demo session (`metadata.is_demo`) is judged as in v3.2: all four axes on every judged turn.

## What the delta route returns

`GET /bff/v1/comp/affinity/{session_id}/event` keeps its shape and still returns every turn. On most turns the four line axes in `effective_deltas` and both figures of `effective_deltas_computed` are `0`, and `label_changes` is left out. They arrive on the turn that closes a window, and on a refused action. `warmth` and `patience` move as before.

A web client that shows the line movement of each turn, such as "+X bond / +Y chemistry", will usually have nothing to show. Show it only when a figure is not `0`, or show the absolute state in `state_after`. An empty strip is not an error, and polling longer brings nothing more for that turn.

## The event rows

`engine.companion_affinity_events` still gets one `message` row per turn. What is different is in `context`:

- `grades` holds only the axes of the lines the turn judged. It is absent when there were none: a turn between closes, and an evaluation that was skipped, failed or came back malformed. v3.2 wrote four zeros on those.
- `window`, on a close: for each line that closed, how many turns were counted and the weight.
- `graded_alone`, `true` on a refused action that was judged.
- `nudged`: the axes on which the engine's own nudge was taken, `intrigue` for a long message and `tension` for a message after more than a day. Absent when there was none.

A missing axis means it was not asked; `0` means it was asked and nothing changed. Do not read the one as the other in an average. The rows of a demo session hold all four axes and none of the new keys.

An ordinary turn, with a long message (the keys that are as in v3.2 are cut from all three):

```json
{"affinity_reason": "…", "warmth_grade": 2, "patience_grade": 2, "nudged": ["intrigue"]}
```

A turn that closes chemistry:

```json
{
  "affinity_reason": "…", "warmth_grade": 3, "patience_grade": 2,
  "grades": {"intimacy": 1, "tension": 0},
  "window": {"chemistry": {"turns": 3, "weight": 2.0}}
}
```

A refused button press that drops chemistry a tier:

```json
{
  "affinity_reason": "…", "warmth_grade": 2, "patience_grade": 1,
  "grades": {"trust": 0, "intrigue": 0, "intimacy": -1, "tension": 1},
  "graded_alone": true, "tier_drop": "chemistry"
}
```

`grades` keeps what the judge gave, also where a refused press commits none of it. In `deltas`, a close's raw score is multiplied by the weight, and a nudge shows on the turn that earned it although it lands with the next close; until then it is in `pending_after`.

Old rows are not rewritten. A row with four grades reads as a close of both lines, so an existing session starts its first windows on its first turn after the upgrade. This change adds nothing to a rollback of the release: an older engine reads the new rows and judges every turn again.

## The four knobs

| Variable | Default | Accepts |
|---|---|---|
| `AFFINITY_CHEM_WINDOW_TURNS` | `3` | an integer, `1` or more |
| `AFFINITY_BOND_WINDOW_TURNS` | `5` | an integer, `1` or more |
| `AFFINITY_CHEM_WINDOW_WEIGHT` | `2` | a number, `0` or more |
| `AFFINITY_BOND_WINDOW_WEIGHT` | `1` | a number, `0` or more |

A value that is not accepted keeps the default and logs a warning at boot.

**All four at `1` is the way back.** Every counting turn then gets a verdict on both lines, with the arithmetic of v3.2, so typed turns move at the pace of v3.2. It does not restore:
- a verdict on an accepted button press;
- a verdict on a turn with no stored user message (an image edit judged without `persist_instruction`);
- the gain of a refused button press;
- the nudge that lands on a turn that does not count: it is held until the next counting turn;
- the wording of the judge's prompt, which asks about a stretch, here of one turn.

`AFFINITY_DELTA_THRESHOLD` is now tried when a line is graded, not on every turn. A threshold above `0` therefore delays a line more than it did: the balance waits for the next close.

## Known edges

- **A long-idle session.** A session whose newest judged turn is older than the `grades` key has no close to read. Its first counting turn closes both lines, once, over the newest rows of its old history (at most 40).
- **Overlapping turns.** When two turns of one session are processed at the same moment, only one of them can close a line; the other's grades for it are dropped. Both can take the same nudge, though. The excess is one `0.02` or `0.03`.
- **A line that never closes.** The engine reads the session's events since the line's last close on every turn. A line does not close while the user only presses buttons or sends messages under 4 characters, nor while its judge call keeps failing, and that read then grows with the session. A very large window costs the same.

## What to read after two weeks

Leave demo sessions out of all four. From the `message` rows whose `window` names the line:

- the share of closes graded `0` on both axes. In v3.2 it was 7% of judged turns for bond and 8% for chemistry on the deployment measured, and it should now be well above that. If it is not, the judge is still finding changes where there are none: the wording of its prompt is what to change, not the weights;
- the mean grade.

The other two need every judged turn, not only the closes: the `message` rows with a `generation_id` and no `context.eval_skip_reason`, joined to the user's message through `user_message_id`. Leave out those whose message carries a refused action (`metadata.action.response` is `refuse`). A button press alone is a message with an action, blank `content` and no words of the user's in the action.

- The share of these turns that are button presses alone.
- The median turn at which a session first reaches each tier, against the table above: in the sessions opened since the upgrade, number the turns that are not button presses, and take the tiers from `state_after.bond_tier` and `state_after.chem_tier`.
