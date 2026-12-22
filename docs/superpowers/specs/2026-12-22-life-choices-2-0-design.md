# Life Choices 2.0 — Design

- **Date:** 2026-12-22
- **Status:** Approved
- **Type:** Engine change, for the release after v3.2.0. No migration, no
  new life-choice kind, no new table. Behaviour changes: when she raises six
  of her asks (§5 to §9), and what bathing together costs and what ends it
  (§8.6). Two rows of the needs tables change (§8.3, §8.4). Wire
  changes, additive: the life-choice answer route takes `image` on the
  request and carries a picture request on an accepted `bathe_together`
  (§10).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-12-20-need-system-2-0-design.md` (her state, how it is
  stored and folded, her sleep), `2026-10-30-give-needs-romantic-choices-and-answer-receipts-design.md`
  §4 and `2026-11-23-affinity-50-design.md` §7 (the asks and their triggers),
  `2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-design.md` §4
  (her meal invitations), `2026-10-26-event-message-image-design.md` (a
  proactive message that carries her picture).

## 1. Intent

Her asks are decided by affinity alone *(owner's statement)*: once the tiers
and the recent turns qualify, the ask appears on the next judged turn,
whatever she is doing and however she feels. To the user it reads as random.
The bath shows it worst *(owner's statement)*:

- she asks for a bath right after she has washed, or at any point of an
  unrelated conversation;
- the user's yes changes the foreground event in the middle of that
  conversation, so the two are suddenly in the bathroom;
- and after the yes she sends no picture: only the event changes.

Need system 2.0 gave her a state of her own: four needs and six feelings
that move with what the user says, what happens to her and the clock. Life
choices 2.0 ties her asks to that state: **she asks when she wants the
thing** *(owner's ruling)*. Where the wanted thing lowers a need (a meal, a
trip), the user's yes already relieves it through the event the answer
places, so her ask becomes a need said out loud with an answer attached.

## 2. What the owner decided

- The asks that change the relationship are left as they are; such a moment
  can come at any time.
- A need condition is a **want**: the ask waits until the dimension it hangs
  on reads `high`. It is added on top of the ask's affinity conditions,
  which stay. Asks become fewer and follow what happened.
- While any negative feeling reads `high`, she raises none of these asks.
- `bathe_together` is asked only after sex together: from 20 minutes after
  the `having_sex_together` event started until 2 hours after it ended, and
  only when sex left her in good spirits. Sex together raises `elation`;
  the ask reads `elation`.
- An accepted `sex_together` without protection also raises `play`: with no
  fertile window modelled, her worry shows only as a refusal, and an accept
  means she wants it.
- She still asks to sleep with the user on her own, and the user can still
  ask her for a bath with the `bathe_together` action. Only her own bath
  ask loses its any-time trigger.
- An accepted `bathe_together` ask has her send a picture with her reply.
  The other asks keep sending none.
- `eat_together` gains a want and reads her card's clock only: a persona
  whose card has no `timezone` does not ask, as she does not sleep. Nor does
  she ask when the two have started a meal together in the last 4 hours.
- Bathing together is an everyday activity with no sexual meaning. Her bath
  ask follows sex and is not a new intimate request, so declining it costs
  nothing. Her refusal of the user's shower, bath, hot spring or sauna drops
  bond, and a fall in chemistry does not end a shower or a bath (§8.6).
- `sleep_together` and `fall_asleep_together` gain the want "`play` or
  `elation` at `high`".
- `fall_asleep_together` is asked only within one hour of her bedtime,
  before or after, on her card's clock, with its existing conditions and
  the want. A persona whose card has no `timezone` does not ask it.

## 3. Constraints

- Two different judges are in play. Her state exists only where the PDE
  judge (`pde_decision`) is configured, and only after a 1:1 text turn has
  written a snapshot (need 2.0 §8.2). Asks are raised after a turn the
  affinity evaluator (`affinity_evaluation`) scored, whether or not the
  deployment runs the PDE judge. A deployment can have the second without
  the first (§6.2).
- Nothing new is stored. Each condition is derived from the snapshot, the
  events table, the card and the clock.
- A fact has one home: the want is not written anywhere, and the bath's
  trigger is read from the `having_sex_together` row, not from a marker.
- The judge is not asked whether she should raise an ask. It emits discrete
  levels; when she speaks up is the engine's arithmetic.
- Numbers here are initial values, as in need 2.0.

## 4. Approaches

How the asks come to depend on her state.

- **A. Engine rules over the state already stored (picked).** One pure
  function says whether she wants a kind, given her state; each trigger
  calls it after its existing conditions. The bath's trigger reads the
  events table. No new call, no new storage, and a re-driven turn decides
  the same.
- **B. The judge decides.** One more field on the verdict ("she would ask
  for X now"). It reads the conversation, which rules cannot. It also has
  an LLM set the rhythm of her asks, makes every judged turn's prompt
  longer for an event that happens a few times a week, and cannot be
  replayed.
- **C. A need at `high` raises the ask by itself, without a user turn.**
  Closest to "she wants it, she asks". Her asks would then arrive while the
  user is away, through a path that needs a caller to poll for them, and
  the affinity conditions (which read judged turns) would have nothing
  recent to read.

Within A, three readings of "need condition" were put to the owner: a want
added to the affinity conditions; only a block on a bad mood; a want that
replaces the recent-turn conditions. The owner picked the first.

## 5. The asks, and which change

| Kind | Change |
|---|---|
| `confess`, `partner_up`, `propose`, `break_up` | None *(owner's ruling)* |
| The cold war (no ask, a flag and a message) | None |
| `bail_out` | None: it already follows an event *(author's call)* |
| `ask_for_space` | Retired; none |
| `eat_together` | A want, the card's clock, no meal together just before (§7.1) |
| `formal_dinner` | A want, the card's clock (§7.2) |
| `travel_together` | A want (§7.3) |
| `sleep_together` | A want (§7.4) |
| `fall_asleep_together` | A want, her bedtime (§7.5) |
| `bathe_together` | A new trigger, after sex together (§8); a decline that costs nothing (§8.6); a picture on the yes (§10) |

Everything not named in §6 to §10 stays: the order of the checks in
`maybe_ask`, one pending ask per persona, no ask while apart or on a date
or on a turn that woke her, the cold war holding the warm asks back, every
cooldown and its length, the costs of a decline but the bath's, the events
an accept places, the ask's own words.

## 6. Reading her state for an ask

### 6.1 Which state

A judged turn has two states: the one the message found (the fold to the
user row's `sent_at`, which the judge's `[需求]` line showed) and the one
the turn left (the snapshot it wrote, need 2.0 §8.3).

An ask reads **the state the turn left**, with one exception: **`social` is
read as the user's return found it.** A message is itself the company that
brings `social` down (contact, a warm label, a hot conversation), so by the
end of the turn the want it answered is no longer visible. Every other
dimension is read after the turn, so that what the turn did counts: a give
of food accepted on this turn has already lowered `indulgence`, a harsh
message has already raised a negative feeling.

"The user's return" is the first message of the run the turn's message
belongs to, a run being need 2.0 §11.3's: each message within 30 minutes of
the one before (`sleep::run_start`). `social` is read from the newest
snapshot strictly before that first user row, folded to its `sent_at`. The
turn's own row is not enough: a return often opens with a message of under
four characters, which the affinity evaluator skips, so no ask is
considered on it, while its contact has already been taken off `social` by
the time the next message is read.

Both states are read back in `maybe_ask`, lazily: on the first want a
trigger asks for, once that trigger's other conditions have passed, and
reused for the rest of the pass; a pass in which no trigger gets that far
reads nothing. `left` is the newest snapshot at or before the turn's own user
row, folded to the moment of the check, so a later turn's snapshot is not
read. *(Author's call: read back, not passed down from the turn; the ask runs
after the reply and off its path.)*

### 6.2 With no state

**A deployment with no PDE judge** has no state at all *(owner's ruling)*:
there, every condition that reads her state counts as met. That is the
wants of §7, the block of §6.3 and the bath's §8.2. The conditions that do
not read her state apply as everywhere: the card's clock for the two meals,
the meal together just before for `eat_together`, her bedtime for
`fall_asleep_together`, and the bath's trigger of §8.1. Such a deployment
keeps all six asks, each under the new rules less the state.

**A deployment with the PDE judge** where a read finds no snapshot, or
fails: no condition that reads her state is met, and none of the six kinds
is asked on that turn. The kinds §5 leaves alone are considered as today.

### 6.3 The block

While `anxiety`, `dejection`, `irritability` or `fear` reads `high` in the
state the turn left, she asks none of `eat_together`, `formal_dinner`,
`travel_together`, `sleep_together`, `fall_asleep_together`. The bath has
its own, stricter condition (§8.2).

## 7. The wants

Each is added after the kind's existing conditions and before the runway
check. Levels are need 2.0 §5.3's.

### 7.1 `eat_together`

Existing: bond tier 2 or more; three of the newest seven judged turns with
warmth at 0.45 or more; 11:00 to 14:00 or 17:00 to 21:00 on her clock; three
days after any answer; no cold war; nothing under way that holds a meal
back.

Added:

- **The want.** `social` reads `high` (she has been without company), or
  she has a food habit and `indulgence` reads `high`. A food habit is the
  card's `gluttony` or `cooking` set to `true` *(owner's ruling: these two
  only; a taste for sweet, salty or spicy food, hotpot, ice or milk tea
  does not make her ask the user to a meal)*.
- **The clock is her card's.** Her hour is read from the card's `timezone`
  alone. With no valid zone on the card she does not ask *(owner's
  ruling)*; the fallback to the user's zone and then to SGT is removed for
  this kind and for `formal_dinner`. The hours themselves do not change,
  and do not follow `chronotype`.
- **No meal together just before** *(owner's ruling; 4 hours is an initial
  value)*. She does not ask when an event that is a meal together started in
  the last 4 hours: `eating_together`, `formal_dinner_together`,
  `eating_hotpot_together`, `barbecuing_together`, `eating_seafood_together`
  or `cooking_together` (the together kinds need 2.0 treats as a shared
  dish, `needs::is_shared_meal`). The instance's events are read, so any
  session counts and so does either side's ask. The three days after an
  answer are per session and do not see a meal the user asked for. The rule
  reads no state, so it holds with no PDE judge too (§6.2). `formal_dinner`
  is not held back by it.

What this gives: a persona with a food habit rests with `indulgence` at
`high`, so her meal ask is held by the hours and the three-day wait. After
she has eaten with the user or accepted a give that eases a craving, that
half of the want is off until the craving is back: about a day for a persona
whose only habit is `gluttony` or `cooking`, about 17 and 8.5 hours with two,
and three or more, habit keys set. A persona with none asks when the user comes back after about
half a day, on a turn that falls in her meal hours.

### 7.2 `formal_dinner`

Existing: a romance-compatible pair; chemistry tier 3 or more; the newest
three judged turns warm; 17:00 to 21:00 on her clock; 14 days after any
answer; no cold war; nothing that holds a meal back.

Added: `elation` reads `high` (she is in high spirits and wants an
occasion made of it), and the card's clock as in §7.1 *(author's call on
both: the owner named only the everyday meal)*.

### 7.3 `travel_together`

Existing: bond tier 3 or more; the newest three judged turns warm; 14 days
after an accept or an ignore; no background under way; no cold war.

Added: `outing` reads `high`. Today that follows a `want_to_go_out` event
for about four hours, and nothing else raises `outing` that far: her trip
ask now comes when she already wants out. The trip the yes places lowers
`outing` (need 2.0 §7.4).

### 7.4 `sleep_together`

Existing: a romance-compatible pair; a status whose sleep ask means sex;
chemistry tier 3 or more; the newest three judged turns warm; not settled
before in the session; not on her period; not while the pair is in the
water or in bed; no cold war.

Added: `play` or `elation` reads `high` *(owner's ruling)*: she is being
teased and played with, or the talk is quick and glad. `emotional` was
considered and cannot serve: what raises it (a cold or hostile message) is
what the three warm turns rule out.

`propose`, chosen in the same function, takes no want.

### 7.5 `fall_asleep_together`

Existing: as `sleep_together`, for the statuses whose sleep ask does not
mean sex; her period and the water do not hold it back.

Added:

- **The want** of §7.4.
- **Her bedtime** *(owner's ruling)*. With `B` the start of her sleep
  window on her card's clock (01:00, or 04:00 for a `nightowl`; need 2.0
  §11.1), she asks only at a moment from `B` − 1 h to `B` + 1 h. A persona
  whose card has no valid `timezone` does not ask this kind.

The hour after `B` meets an existing rule, which stays: a turn that woke
her raises no ask (need 2.0 §11.4). So after `B` she asks only in a chat
that has kept her up.

Which of the two sleep asks a pair gets is still decided by the status
alone. A pair whose status gives `fall_asleep_together` and whose card has
no `timezone` gets neither.

## 8. The bath

`bathe_together` keeps its name, its answer and the event an accept places
(a shower or a bath at even odds). Its trigger is sex together (§8.1), and declining it
costs nothing (§8.6).

### 8.1 After sex together

She can ask when the instance's newest `having_sex_together` event:

- was placed in this session,
- started 20 minutes ago or more, and
- has not been over for more than 2 hours (its `ends_at` as stored, so one
  that a chemistry drop ended early counts from that moment).

Both the user's accepted `sex_together` action and the user's yes to her
`sleep_together` ask place that event, so either leads here. `having_sex`
and `just_have_sex`, which are hers alone, do not.

**On a vehicle.** While she rides one, an accepted `sex_together` writes a
`having_sex_together` row that lasts one second and leaves the ride in the
foreground (`2026-12-21-together-actions-on-a-vehicle-design.md`). That row
counts as sex together here, with the same window read from its own
`ends_at`. The conditions below keep her from asking for a bath on the
ride: her foreground is then the vehicle. Once the ride is over and the
window still holds, she can ask.

And all of these hold:

- **She has not washed since.** No event of the instance that started at or
  after the sex event's start is `showering`, `bathing` or a wet together
  kind (`EventKind::is_wet`) *(author's call on the list: the wet kinds are
  an existing list; a swim after sex also drops the ask)*.
- **Nothing else has begun.** Her foreground is that sex event or nothing.
- **Once per time.** No `bathe_together` ask was raised on the instance
  since the sex event started, whatever its answer.

### 8.2 In good spirits

In the state the turn left: `elation` reads `mid` or `high`, and none of
`anxiety`, `dejection`, `irritability`, `fear` reads `mid` or `high`. This
is the condition under which her `[mood]` shows a positive line (need 2.0
§9.3).

**The window of §8.1 is an outer bound** *(owner's ruling)*. `elation`
returns to rest with a `tau` of three hours, so on the +0.20 of §8.3 alone
it reads `mid` until about 49 minutes after the event started. Past that,
the ask is raised only where the chat itself has kept her glad. When the
mood has gone, she does not bring it up.

### 8.3 Sex together raises `elation`

Need 2.0 §7.4's row for `having_sex_together` and `asleep_together` is
split:

| Kind | Deltas |
|---|---|
| `having_sex_together` | `emotional` −0.15, `anxiety` −0.10, `elation` +0.20 |
| `asleep_together` | `emotional` −0.15, `anxiety` −0.10 (unchanged) |

+0.20 is what a date gives. From rest it takes `elation` to about 0.52,
`mid`. This row is read by every fold, so it changes her `[mood]` after sex
together for every deployment with a judge, not only her bath ask.

### 8.4 Sex without protection, accepted, raises `play`

*(Owner's ruling.)* There is no fertile window in the engine. Her worry
about sex without protection shows in one place only: she refuses it (the
taste roll of `2026-12-07-sex-together-protection-design.md` §6, the
judge). When she accepts, she is taken to want it.

So an accepted `sex_together` with `protection: false` adds `play` +0.20 on
its own turn, beside what the event row does (§8.3). It is a new row of
need 2.0 §7.3's table (`needs::accepted_deltas`), the one together action
that has a row there: the event row cannot carry it, since `protection` is
on the action and not on the event. +0.20 is what a `playful` label gives
`play` *(author's reading of the amount)*; from rest it takes `play` to
about 0.55, `mid`.

With protection, and on a refusal, nothing is added. Her own
`sleep_together` ask has no such choice and adds nothing. The bath does not
read `play`.

### 8.5 What stays and what goes

Stays: a romance-compatible pair; never for a card with `hygienic` set to
`false`; not on her period; no cold war; seven days after an accept or an
ignore; the runway.

Goes: the chemistry tier floor (2 for a `hygienic` card, 3 for an unset
one), and the three-of-seven warm turns. Sex together has its own gate and
has already happened. With the floor gone, `hygienic` set to `true` and
unset read the same here.

Changes: `having_sex_together` in the foreground no longer holds this ask
back; it is what raises it. It still holds `sleep_together` back.
`EventKind::HOLDS_BACK_INTIMATE_ASKS` is unchanged and is no longer read
for the bath: §8.1's two conditions cover the water.

An accept ends the sex event if it is still under way, as an accept ends
any incident today. A decline ends nothing (§8.6).

### 8.6 Bathing together has no sexual meaning

*(Owner's ruling.)* Bathing together is an everyday activity. Three rules
follow from it:

- **Declining her bath ask costs nothing.** The ask follows sex and is not a
  new intimate request: declining it declines a bath. With no tier drop, no
  event ends, the `having_sex_together` it follows included. Declining
  `sleep_together`, `fall_asleep_together` or `confess` drops chemistry one
  tier, and `propose` both lines.
- **Refusing the user's bathing request drops bond.** A refused `shower_together`,
  `bath_together`, `hot_spring_together` or `sauna_together` drops bond by up to one
  tier (`UserAction::refusal_lines`), by the drop of any refused action, but
  not one her period or the vehicle she is on refuses, which drops no line.
  `hot_spring_naked_together` drops chemistry.
- **A fall in chemistry does not end a shower or a bath.**
  `EventKind::ENDS_ON_CHEMISTRY_DROP` is the passion kind and the naturism
  kinds other than `showering_together` and `bathing_together`. A hot spring
  and a sauna are general kinds and are not in it either.

Both kinds stay in the naturism group: the `naturism` roll before the judge,
her `emotional` reply, nothing worn in a picture, and out of the story
director's events. They stay kinds in water: a wash (§8.1), rolled during
her period, holding `sleep_together` back.

Her own ask keeps its romance-compatible condition (§8.5) and stays an
`erotic` moment when accepted: it comes after sex.

## 9. What a deployment will see

- Cards with no `timezone`: no `eat_together`, no `formal_dinner`, no
  `fall_asleep_together`.
- Every pair: fewer asks of the six kinds, each after something that
  explains it.
- A deployment with no PDE judge: the six asks under the new clocks and the
  new bath trigger, with no condition on her state (§6.2).
- `bathe_together` only after sex together, at most once per time and once
  in seven days after a yes or an ignore. A no costs nothing and ends
  nothing.
- No `eat_together` within 4 hours of the start of a meal together.
- Her refusal of a shower, a bath, a hot spring or a sauna together lowers
  bond, and a shower or a bath runs on when chemistry falls (§8.6).
- After sex together her `[mood]` can carry the line for `elation` at `mid`,
  and after accepted sex without protection the line for `play`.

## 10. The picture on an accepted bath

When the user accepts her `bathe_together` ask, her reply carries her
picture *(owner's ruling)*, the way an event message does
(`2026-10-26-event-message-image-design.md`): composed from what she just
said and the event the answer placed, text first.

- **The caller opts in**, as on the events route and on a chat turn: the
  answer route's request gains an optional `image` object, the events
  route's `EventImageParams`. A picture is composed only when the request
  carries it and the deployment configures the composer task. A caller
  that sends none sees no change, and no composer call is made for it.
- **Stream:** an `image_request` frame after `done` and before `final`.
- **JSON:** an `image_request` object on the response, the shape the events
  route's response carries; absent when there is no picture.
- When the composition fails, her reply goes without a picture and the
  answer stands.
- `image` is validated as on the events route before the answer is
  committed, for every kind and answer: an unsupported `aspect_ratio` is a
  `422`, and nothing is written. On a decline, or on any other kind's answer,
  a valid `image` is unused.
- The picture's audit row in `chat_images_events` has `source = 'event'`, as
  an event message's does.

The cue her reply is generated from is unchanged; no new copy.

## 11. Wire and compatibility

- The answer route's request gains `image` and its response gains
  `image_request`; both are additive. A caller that does not send `image`
  gets her words alone, as today.
- No kind is added or renamed; stored `life_choices` rows are untouched.
- No migration.
- A rollback to the previous image restores the old triggers; nothing
  stored needs undoing.

## 12. Delivery

One pull request at a time into `dev`:

1. **The wants.** The pure function (in `eros-engine-core`), the two state
   reads in `maybe_ask`, §6 and §7.
2. **The bath.** §8 (with the two needs rows) and §10.
3. **Docs.** `docs/life-events-needs.md` (her asks; the two needs rows),
   `docs/api-reference.md` (the route's `image` and `image_request`), their `zh`
   versions, and the migration guide
   `docs/migrating/v3-2-1-life-choices-2-0.md`.
4. **Bathing and meals.** §8.6 and the meal together of §7.1.
5. **Docs** for 4, in the same files.

The downstream client's side (sending `image` on the answer route and
reading `image_request`; cards that should keep meal asks need a
`timezone`) is an issue on that repository, not part of this plan.

## 13. Testing

Left to the builder, with these the design depends on:

- The pure function, level by level, including `social` read from the
  earlier state and the others from the later.
- A return that opens with a message too short to be evaluated: the meal
  ask is raised on the next evaluated turn of the run.
- Each of the six kinds: qualifies on affinity but not on the want, no ask;
  both, an ask.
- With the PDE judge and no snapshot: none of the six, and `confess` still
  asked. With no PDE judge: each of the six is asked on its affinity,
  clock and event conditions alone.
- `eat_together` and `fall_asleep_together` with no `timezone` on the card;
  `fall_asleep_together` at `B` − 61 min, `B` − 59 min, `B` + 59 min,
  `B` + 61 min for both chronotypes.
- The bath at 19 and 21 minutes after the start, at 2 h after the end and
  past it (on a state seeded with `elation` raised: the sex row alone does
  not hold `mid` that long), after an early end, after a wash, in another
  session, asked twice for one event; with `elation` back at `low` inside
  the window, no ask.
- The accepted bath's `image_request` on both response forms; none without
  `image` on the request; none on a decline.
- `eat_together`: no ask 2 hours after the start of a meal together, in this
  session or another; an ask at 5 hours, and 2 hours after a shared drink.
  `formal_dinner`: an ask 2 hours after a meal together.
- A declined bath: no line moves and the sex event keeps its end.
- The four bathing actions refused: bond; `hot_spring_naked_together`:
  chemistry. A chemistry drop with a shower and a skinny dip under way: the
  dip ends, the shower does not.
- `sex_together` accepted with and without protection, and refused: `play`
  moves only on the accept without.

Tests that make a meal ask qualify pin her clock, as the existing ones do.

## 14. Left open

- Whether `propose` and the status asks should one day read her state. The
  owner left them out.
- The story director does not read the asks; unchanged.

## 15. The author's calls

Each can be overturned without touching the rest.

- `bail_out` is left alone with the relationship asks.
- `formal_dinner` wants `elation` at `high`, and reads the card's clock
  only, as the everyday meal does.
- `social` is read as the first message of the run found it; every other
  dimension as the turn left it (§6.1).
- With the PDE judge configured and no snapshot, no ask of the six kinds
  (§6.2).
- The bath: the sex event must be this session's; the list of what counts
  as having washed; her foreground must be that event or nothing; once per
  sex event; the chemistry floor and the warm-turn count are dropped.
- Accepted sex without protection gives `play` +0.20, a `playful` label's
  amount, on the action's own turn (§8.4).
- The meal hours do not follow `chronotype`.
- What counts as a meal together (§7.1): the kinds that stand for a shared
  dish, cooking together among them and a shared drink not; counted from the
  event's start; across the persona's sessions, whoever asked.
  `formal_dinner` is left out: the owner named only the everyday meal.
- The states are read back in `maybe_ask`, not passed down from the turn:
  lazily, on the first want a trigger asks for, and once per pass.
