# Her cycle: the period's asks, and an ovulation day

Three changes for v3.5.2 to her cycle. Part A is in the rolls that run before
the judge, Part B in the events route, and Part C adds an ovulation day that
reaches into both.

# Part A: the user's ask without protection

## Intent

While a character is on her period, a `sex_together` is refused two times in
three by the period roll, whether or not the user asked for it without
protection. The user's ask without protection should no longer be refused by
her period. Goodwill and fame make her more likely to take it outright, and
what is not taken outright goes to the judge.

## What changes

Only for a turn whose action is `sex_together` with `protection: false` while
she is on her period:

1. **The period roll does not run.** Her period refuses nothing on this turn.
2. **The taste roll runs as today** (`risky` and `is_virgin` folded into one
   taste; the softening of its refusal unchanged).
3. **The roll on goodwill only accepts.** Its chance is what the turn's
   chance is today plus fame's part:
   `accept_chance(lift, goodwill) + fame::SCALE × max(fame, 0)`.
   For a compatible pair that is
   `0.6 × max(goodwill, 0) + bond lift (0.1 / 0.2 / 0.3 from tier 3) + 0.3 × max(fame, 0)`;
   for a pair here only by `ignore_orientation`,
   `0.3 × max(goodwill, 0) + 0.3 × max(fame, 0)`.
   Negative goodwill or fame adds nothing and refuses nothing here.
4. Whatever the roll leaves goes to the judge.

## What does not change

- A `sex_together` with protection, and every wet together action, on her
  period: still refused two times in three by the period roll.
- An ask without protection when she is not on her period: fame stays out of
  its roll, and negative goodwill can still refuse it.
- What an accepted or refused answer moves on fame, and every drop a refusal
  makes.
- Her own invitations, pictures, and the events the action writes.

## Goals, non-goals

Goal: the four steps above. Non-goals: changing what her period does to
anything else; reading fame on any other `sex_together`; a new kind of roll or
a new `decided_by` value.

## Approaches

(a) Exempt the action in `period_refuses` and let the existing roll on
goodwill take one more input for this case. (b) A roll of its own with its own
`decided_by`. Chosen: (a). The case is the existing roll reading one more
number and losing its refusal zone; the audit row already says which roll
decided and records the chance it was held to.

## Audit

The answer is recorded as decided by the goodwill roll, as today.
`inputs.accept_chance` records the chance actually used, fame's part
included. `inputs.fame` is already recorded on every action turn.

## Left to the builder

How the case reaches `goodwill::action_roll` (a parameter or a `Lift`
field), as long as one predicate decides it for both the period roll and the
roll on goodwill.

## Docs

`life-events-needs`, `affinity-model`, `api-reference` (English and Chinese),
in the docs PR. Not in the GitHub release notes, as with the passion group.

# Part B: her sudden desire becomes an angry ask

## Intent

`sudden_desire` is an event she draws on her period as at any other time, and
she tells it in an ordinary event message. Her `angry` ask (the
`sleep_together` ask with `variant = angry`: out of temper, always without
protection, in the `emotional` tone) is held back on her period. On her
period, a drawn `sudden_desire` should become that ask, with no cause and no
draw of its own.

## What changes

In the events route, when the draw gives `sudden_desire` while her period is
under way, and all four hold:

1. the pair is romance-compatible, as the draw itself reads it for `strip` and
   `streaking`: by the scopes the pair's replies last recorded, which is also
   what the ordinary `angry` ask reads;
2. the two have exchanged more than `ANGRY_AFTER_MESSAGES` (50) messages;
3. no ask of hers awaits an answer (`runway_clear`);
4. she is not in the water or the bed (`intimate_now`);

then:

- the `sudden_desire` event row is written as always (its duration, its
  cooldown), with no message of its own;
- the one message she sends is the `angry` ask: the cue, the tone, the scopes
  it is written under (the recorded ones, not the request's), the choice row
  and everything that follows an answer are the ordinary `angry` ask's.

When any of the four does not hold, she tells `sudden_desire` as today.

Not read on this path: a cause, the 1-in-4 draw and what goodwill and the bond
add to it, the rule that holds the ask back on her period, and the three days
since her last `angry` ask.

## What does not change

- The ordinary `angry` ask after a turn: its causes, its draw, its three days,
  and her period still holding it back. An ask written on this path is an
  `angry` ask like any other, so it starts those three days for the ordinary
  path.
- `sudden_desire` off her period; every other event on her period.
- The response of the events route: the event is `sudden_desire`; the message
  is an ask, which history shows with its `life_choice` receipt and
  `occasion: life_choice`, the variant unlabelled as for every `angry` ask.
- Both the JSON and the streamed response.

## Calls made

- An ask that is not written (a blank reply, a failed call, another ask of
  hers that got there first) leaves the event row and sends nothing: she says
  nothing this time, and no ordinary event message takes its place. A call
  with the same `event_key` then returns the event without a message.
- The path follows `try_angry` on which instances can be asked at all (an
  instance the ordinary ask never reaches is told `sudden_desire` as today).

## Approaches

(a) Branch in the events route after the draw. (b) A new cause in the
after-turn check (`maybe_ask`). Chosen: (a). `maybe_ask` runs only after a
user turn, and `sudden_desire` is drawn by the events route; (b) would send
the ask on some later turn, or never.

## Left to the builder

Where the four checks live, as long as they reuse `try_angry`'s own
(`ANGRY_AFTER_MESSAGES`, `runway_clear`, `intimate_now`) and not copies.

# Part C: her ovulation day

## Intent

Her cycle today has one thing in it, her period. It gains a second: one day
per cycle on which she wants sex more, takes it more readily, has it rough,
and after which a late period or a pregnancy scare is likelier. Nothing is
stored for it; like her period it is read off the 28-day grid.

## The day

`ovulation(n)` is the 24 hours from `due(n) + 14 days`, where `due(n)` is the
anchor (the start of her first `period` row) plus `n × 28 days`, `n ≥ 0`. She
is **ovulating** at a moment inside one of those spans.

- Only an instance with an anchor has the day: a character with no period, or
  one who has not had her first, has none.
- A `period_scare` that delays a period does not move the day: it follows the
  grid, as the due moments do.
- No prompt names the day, no route returns it, and the world system does not
  read it.

## What the day changes

1. **`sudden_desire` is three times as likely** in the draw (`PREFERENCE_FACTOR`),
   multiplied with what `sex_addict` already does to it.
2. **A drawn `sudden_desire` becomes her `angry` ask**, by Part B's branch:
   the trigger is "her period is under way, or she is ovulating"; the four
   checks and everything after them are Part B's.
3. **The roll on goodwill accepts a `sex_together` three times as often.** On
   a turn whose action is `sex_together`, with or without protection, while
   she is ovulating, the accept chance is
   `min(1, 3 × accept_chance(lift, goodwill))`. The refusal zone under
   negative goodwill, the taste roll, the rules and the judge are unchanged,
   and fame stays out of this roll.
4. **Accepted sex is rough.** Read at the moment of the answer:
   - The user's `sex_together`, accepted by anyone (a roll or the judge): the
     outcome sentence her reply reads gains
     `你们这次想来得粗暴、激烈一点。` after it.
   - Her `sleep_together` ask accepted, by variant:

     | Ask | Her worlds | Cue |
     |---|---|---|
     | ordinary | any | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |
     | `unprotected` | without `no_contraception` | `（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）` |
     | `unprotected` | with `no_contraception` | unchanged (already the rough sentence) |
     | `angry` | without `no_contraception` | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）` |
     | `angry` | with `no_contraception` | `（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）` |

   Pictures, the events an acceptance writes, and a refusal's words are
   unchanged.
5. **Sex on the day makes both scares likelier.** When any event of
   `EventKind::SEX` (`having_sex`, `just_have_sex`, `having_sex_together`)
   started inside the ovulation day of the cycle the draw's moment is in,
   `period_scare` and `pregnancy_scare` are each three times as likely
   (`PREFERENCE_FACTOR`) in draws from then until that cycle ends, multiplied
   with the factors each already has. Protection is not read.

## What does not change

- Every `sex_together` outside the day, and every other action on it.
- When each scare can be drawn at all (its window, its gates, its cooldown).
- Her period: its days, what it refuses, Part A and Part B.

## Calls made

- The day is day 14 of the grid and lasts 24 hours from the grid's own
  moment, not a calendar day on anybody's clock.
- The ×3 in the goodwill roll applies to whatever the turn's chance is, lifted
  or not, and is capped at 1.
- The scare factor reads the current cycle only: once a due moment passes,
  the next cycle's ovulation day has not come and the factor is gone.
- `inputs.accept_chance` is recorded on every `sex_together` turn of the day
  that reaches the roll on goodwill, lifted or not, and carries the tripled
  chance. A turn a rule or the taste roll settled records none, on any day.

## Approaches

For "three times the chance of accepting": (a) triple the chance of the roll
on goodwill; (b) a roll of its own that accepts two times in three; (c) both.
Chosen by the user: (a).

## Left to the builder

- How the cycle's reading reaches the goodwill roll together with Part A's
  case: one value that says which of "her period and the ask is without
  protection", "she is ovulating", or neither holds for a `sex_together`.
- How the draw learns that sex started on the ovulation day: the history it
  already reads when that reaches back far enough, else one query over the
  day's span.
