# Affinity 5.2: the lines are judged over several turns — Design

- **Date:** 2026-12-24
- **Status:** Approved
- **Type:** Engine change: the affinity judge's prompt and reply, when a
  verdict commits, four tuning knobs. No migration. Wire shape unchanged;
  most turns report no line movement.
- **Owner:** enriquephl (sole dev)
- **When:** ships in v3.3: built on `dev` after the release train's last pull
  request and before the release.
- **Builds on:** `2026-08-16-affinity-40-design.md` (the grade pipeline, the
  endpoint levels), `2026-10-05-chat-user-actions-design.md` (a refused action
  drops a line), `2026-11-12-activity-sub-session-design.md` (one verdict for a
  whole date, `grade_weighted`), `2026-12-08-affinity-51-design.md`,
  `2026-12-21-rebuild-selection-two-calls-and-button-only-turns-design.md`
  (what a button-only turn is).

*(owner)* marks a decision of the owner's. Everything else is the author's
call and open to correction.

## 1. Why

*(owner)* Three reasons:

1. **Asking every turn makes the judge invent.** The Insight and Memory 3.0
   work found that a model forced to extract from every turn makes something
   up. The affinity judge has the same fault: it is generous because it is
   asked to report a change where there is none.
2. **The lines should move as people do.** Chemistry rises and falls easily;
   bond does not.
3. **Rebalancing.** Climbing gets slower while a refused action's drop stays
   as it is, so the mechanism itself rewards writing to her over pressing
   action buttons.

Readings from a production deployment, 30 days, demo sessions left out unless
said (69 sessions, 5,250 judged turns):

- The prompt says most turns are grade `0`. Over all judged turns, only 7%
  left both bond axes at `0`, and 8% both chemistry axes.
- A turn that is only a button press, accepted, averages the same grades as a
  typed turn: bond 0.92 against 0.94, chemistry 1.40 against 1.52.
- Bond climbs faster than chemistry. Median judged turn at which a session of
  the last 60 days first reached a tier, among those that did:

  | Tier | 2 | 3 | 4 | 5 |
  |---|---|---|---|---|
  | bond | 4 | 10 | 21 | 69 |
  | chemistry | 8 | 17 | 32 | 92 |

## 2. Goals, non-goals, anti-goals

Goals:

- A line's verdict reads a stretch of conversation, and "nothing changed" is
  an ordinary answer.
- Chemistry climbs faster than bond at every tier; both climb slower than now.
- Pressing buttons without writing never raises a line.

Non-goals: the tier table, labels, units, tier decay, cross-line penalty, time
decay, goodwill, fame, the date's settlement, the cold war's rules; groups and
voice, which write no affinity; relations between personas; showing the user
how many turns are left.

It has failed if a refused action costs less or lands later than now; if her
mood stops answering to the message just sent; or if a deployment cannot
return to judging every turn by configuration.

## 3. Approaches considered

1. **Derive the window from the event log; ask in the turn's one judge call.**
   *(owner's pick)* No column, no extra call, one event row and one generation
   per turn as now. Cost: a longer prompt on the turn that closes a window,
   which must keep "this turn" and "these turns" apart.
2. **A counter on the affinity row, same call.** Saves one read, stores a fact
   the event log already holds, and must be kept right through retries,
   failures and overlapping turns.
3. **A second call when a window closes.** The two questions cannot disturb
   each other and the second could use a stronger model. An extra call on
   about half of all turns, and one event row pointing at two generations.

Asking per turn and averaging the grades in the engine was dropped: it keeps
the per-turn question that causes the invention.

## 4. What is judged when

| Turn | `warmth`, `patience`, `reason` | chemistry | bond |
|---|---|---|---|
| ordinary judged turn | yes | no | no |
| the turn that closes chemistry's window (3) | yes | over its window | no |
| the turn that closes bond's window (5) | yes | no | over its window |
| both close | yes | over its window | over its window |
| an action she refused | yes | this turn alone | this turn alone |
| a turn on a date, or the invitation that opened it | no | no | no |
| skipped (short message, no reply text, proactive) | no | no | no |

The windows are 3 and 5 turns *(owner)*. `warmth` and `patience` are judged
every turn *(owner)*, so her mood, the cold war, her asks and goodwill read
what they read today.

### 4.1 The turns that count

A window's length counts turns, since the line's last close, that:

- were judged: the evaluation ran and its generation came back;
- are not a refused action;
- are not a button press alone *(owner)*. `button_only` decides: an action, no
  text, and no words of the user's in the action itself. A custom action the
  user worded, and an action sent with text, count.

The current turn counts when it meets the last two, on the assumption that its
call will succeed. So a button-only turn never closes a window.

A line is **due** when the count, this turn included, reaches its length. It
stays due until it closes: when the call that should have closed a window
fails, times out or returns a malformed verdict, the next counting turn asks
again over the longer stretch. The verdict's worth (§5) does not grow with it.

Windows do not expire. A user who leaves after two turns closes chemistry's
window with the first counting turn of the next visit.

### 4.2 Where a window starts

A line's last close is its session's newest `message` event that carries
grades for that line and is not marked `graded_alone` (§6). Nothing else is
stored: the count and the stretch are both read from the event log and
`chat_messages`.

Events written before 5.2 carry grades for all four axes, so each reads as a
close. Existing sessions start their first window at the first turn after the
upgrade, with every score as it stands. A session whose newest `message` event
is older than the `grades` key itself has no close to read: its first counting
turn closes both lines over the newest rows of its old history, once.

A refused action's drop, a declined life choice, a break-up and a date's
settlement leave the count and the stretch alone.

### 4.3 A refused action

Judged at once *(owner)*, as today: all four axes and both levels are judged on this
turn alone, at one turn's worth, and commit at once; the lines the refusal
drops land one tier down in place of their grades; the lines it does not touch
keep theirs. This holds for refusals that drop no line (a tip, `propose`, the
social actions).

One rule is new *(owner)*: when the refused turn is a button press alone
(§4.1), its verdict can lower a line but not raise it. A positive grade on it
commits nothing; it stays in `grades` as the judge gave it. Otherwise a
refused press, worth a full turn at once, would raise bond as much as five
typed turns, and pressing for refusals would be the fastest way up. A refused
action sent with text keeps its gains: 215 of the 235 refused turns in §1's
sample were button presses alone.

The turn is outside both windows: not counted, not a close,
and not shown when they close, since it has already been settled.

### 4.4 Turns with no stored user message

The image edit's opt-in evaluation can run with no stored instruction row. It
is judged for `warmth`, `patience` and `reason` only and does not count, since
a later close could not read it back.

### 4.5 Demo sessions

*(owner)* A session marked `is_demo` keeps 5.1's behaviour whole: all four axes
every turn, one turn's worth, button presses included, a refused press's gains
and the engine's nudges as they were. A demo is there to show the effect, and
the per-turn path is the one already built. Half of the demo sessions with a
judged turn on that deployment have one or two, nine in ten have six or fewer;
with windows their bond would never move, which is what `AFFINITY_DEMO_BOOST`
exists to prevent.

## 5. What a verdict is worth

*(owner)* A chemistry close is worth **2** turns, a bond close **1**. The
judge's part of the raw score, the real score and the assessed cross-line
penalty scale by that weight before the threshold gate, as a date's verdict
does, up and down alike. Tier decay, `AFFINITY_NEG_FACTOR`, the clamp and the
cold war's halving apply as on any turn, read at the close.

With the judge's present grades, the medians of §1 become about:

| Tier | 2 | 3 | 4 | 5 |
|---|---|---|---|---|
| bond | 20 | 50 | 105 | 345 |
| chemistry | 12 | 26 | 48 | 138 |

in counting turns. If the judge stops inventing, grades fall and these grow;
the knobs are there to correct it.

Four knobs, read with the other `AFFINITY_*` ones:

| Variable | Default | Accepts |
|---|---|---|
| `AFFINITY_CHEM_WINDOW_TURNS` | `3` | integer ≥ 1 |
| `AFFINITY_BOND_WINDOW_TURNS` | `5` | integer ≥ 1 |
| `AFFINITY_CHEM_WINDOW_WEIGHT` | `2` | ≥ 0 |
| `AFFINITY_BOND_WINDOW_WEIGHT` | `1` | ≥ 0 |

All four at `1` is a verdict on every counting turn, with `grade_turn`'s
arithmetic. That is today's pace for typed turns. It does not bring back a
verdict on a button press, the gain of a refused button press, a line verdict
on a turn with no stored user message, the nudge committed on a turn that is
not counted (it is held until the next counting turn), or the per-turn wording
of the judge's prompt.

### 5.1 The engine's own nudges

A message of 30 characters or more adds `0.02` to `intrigue`, and one after a
day's silence `0.03` to `tension`, on every turn that earns them. Left alone
they would move the lines between closes. So on a turn that does not close the
nudged line, the nudge is held in `pending_deltas` and lands with the close;
the threshold gate does not fire for a line outside a close, a refusal or a
date's settlement. A refused turn commits its own verdict only: nudges already
held stay held, and its own joins them. Each nudge is taken at most once per window (an earlier
event of the window that names the axis in `nudged` has taken it, §6), so that it
keeps its present size beside a verdict, and the weight does not scale it: on
a close, the turn's own nudge joins the weighted raw score before decay, as it
joins the raw score today.
This applies to skipped and failed evaluations too. A drop clears its line's
held balance, as now.

"Once per window" is read from the event log when the turn is planned, not
under the row lock. Two turns of one session processed at the same moment, or
out of order across a close, can each take the same nudge; the excess is one
`0.02` or `0.03`.

## 6. The event row

One `message` event per turn, as now, with these differences in `context`:

- `grades` holds only the axes that were asked and answered. A turn that asked for neither
  line has no `grades` key. "Not asked" and "asked, answered 0" are different
  readings, and §4.2 depends on it.
- `window`, on a close: per closed line, `{"turns": n, "weight": w}`, where
  `n` is the turns counted.
- `graded_alone: true` on a refused action's row.
- `nudged`: the axes the engine's nudge was taken on, `["intrigue"]` or
  `["tension"]` or both; absent when none.
- `deltas`, `effective_deltas`, `effective_line_deltas` and `label_changes`
  keep their meaning; on a turn that commits no line, `effective_deltas` and
  `effective_line_deltas` are `0` for the lines and `label_changes` is absent,
  while `deltas` still shows a nudge that was held.

An asked axis the judge left out or gave as `null` reads as `0`, as now, and
the window closes. A verdict that fails to parse is rejected whole, as now.

`grades` is also absent on every row with no verdict: a malformed reply, a
failed call, a skipped evaluation. Today the write puts four zeros there
whatever happened; left so, any short message or timeout would read as a close
of both windows.

**Overlapping turns.** The window is read before the call and the verdict
commits after it. Under the row lock, the write checks that each line's last
close is still the one it read; if another turn closed it meanwhile, that
line's grades are discarded and left out of `grades`, and the levels are kept.

## 7. The judge's call

Same task (`affinity_evaluation`), same model settings, deadline and audit.
The prompt stays engine-owned. The system prompt and the reply schema carry
only what is asked: the levels and `reason` always, `intimacy` / `tension` and
`trust` / `intrigue` when their line is due. On a turn with neither, the line
axes, their bands and the grade scale are absent. A refused action and a demo
turn get today's prompt unchanged.

### 7.1 The stretch

Rows of the relationship's session, oldest first: every user message after the
one that made the last close, up to and including this turn's, with her
replies to them and any message she sent on her own between them. User lines
carry their action marker, as the date's transcript renders them. Left out:
refused actions with her answer to them, an accepted date invitation with her
answer (the date's settlement has graded both), `product_qa` rows. Accepted button
presses, short messages and turns whose evaluation failed are shown though
they do not count. The newest 40 rows are kept, with a line saying how many
were left out.

When both lines are due the stretch is given once, from the earlier start,
with a divider where each line's own window begins. This turn is always set
apart at the end. The shape, not the final wording:

```
角色名：…
当前档位：trust=中 intrigue=低 intimacy=中 tension=高

【从这里到最后：看 trust、intrigue】
对方：…
角色：…
【从这里到最后：看 intimacy、tension】
对方：…
角色：…
【这一轮：warmth、patience、reason 只看这里】
对方：…
角色：…
```

### 7.2 What the wording must say

- A line is judged on the stretch as a whole: where it stands at the end
  against its beginning, not a sum over its turns.
- Nothing changed is an ordinary answer. Report `0`; there is no need to look
  for a reason to give a grade.
- The scale keeps its five steps, worded for a stretch, as the date judge's
  is worded for a date.
- Negative moments are still graded without softening.
- `warmth`, `patience` and `reason` describe this turn only.
- The lines saying that a turn with any emotion in it must move a grade are
  dropped from the windowed form: they ask for the invention §1 describes.

## 8. What follows from it

- A hurtful message shows in `warmth` and `patience` on the same turn; the
  lines answer at the close, up to two counting turns later for chemistry and
  four for bond.
- A close that lowers the chemistry tier ends an intimate event under way, as
  now, when the event began before the closing turn's message.
- The feeling clause is rewritten on a close with a non-zero grade, on a level
  other than 2 and on a refusal's drop: its present rule, met less often.
- `[emotional_context]` reads `reason`, which is still written every judged
  turn.
- What opens at a tier opens later: her asks, the journal's tier moments, the
  recall gates, the picture rungs, the tones' tier lines.
- `GET /bff/v1/comp/affinity/{session_id}/event` keeps its shape and still
  returns every turn. A web client that shows a per-turn change on the lines
  will show none on most turns; the migrating guide says so.
- Of the sessions that are not demos, 16% had fewer than 3 judged turns in 30
  days and 39% fewer than 5 counting ones. Their chemistry or bond does not
  move, except by a refusal.

## 9. Tests

- The table of §4, one case per row, with the axes asked and the lines
  committed.
- Counting: button-only, action with text, worded custom action, refused,
  skipped, failed, date turns, no stored message; a window across a long gap.
- A close retried after a failed call and after a malformed verdict, at the
  same weight.
- A session whose events all predate 5.2 starts at zero.
- Two overlapping turns that both read a due window close it once.
- A refused action writes the row it wrote before 5.2 but for `graded_alone`,
  `nudged` and its own nudge, which is held (§5.1), and leaves both counts as
  they were; one that is a
  button press alone commits its negative grades and none of its positive ones.
- Nudges: held, taken once per window, landed unscaled, cleared by a drop.
- Weights scale gains and losses; the four knobs at `1` match `grade_turn`.
- A demo session's turn matches today's.
- The stretch: order, dividers, exclusions, the 40-row cut.

The wording of §7 is not asserted beyond which axes it asks for.

## 10. Rollout

- Code in one pull request, documentation in a second: `affinity-model`
  (three languages), `api-reference`, `life-events-needs` where it describes a
  chemistry fall ending an event, `.env.example`, and a migrating guide.
- No migration and no backfill. An older engine reads the new rows; the
  exception is a rollback, after which every turn is judged again.
- Two weeks after a deployment, read by line: the share of closes graded `0`,
  the mean grade, the median counting turn per tier, and the share of accepted
  turns that are button presses. The first should be well above the 7–8% of
  §1. If it is not, the wording is the thing to change, not the weights.

## 11. Left to the builder

Types and signatures (how "not asked" is carried through `AxisGrades` and
`persist_with_event`), the queries behind §4.1 and §7.1, the final Chinese
wording within §7.2, and where the window logic lives, with the counting rule
in core as a pure function.
