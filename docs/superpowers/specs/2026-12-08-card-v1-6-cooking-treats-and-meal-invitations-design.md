# Card v1.6: a cooking habit, four treats, cooking together and two meal invitations — Design

- **Date:** 2026-12-08
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive (five
  action types, four event kinds, two life-choice kinds, card
  `spec_version` `"1.6"` with one key). No new route, frame or config key.
  No prompt in the example configs changes.
- **Owner:** enriquephl (sole dev)
- **Release:** the one after v2.11.0. Work starts once v2.11.0 is out.
- **Builds on:** `2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md`
  (card 1.5, `milk_tea`, `loves_money`, the single-roll rule),
  `2026-12-06-together-actions-dances-items-habits-and-lucky-color-design.md`
  (`hotpot` and `hotpot_together`, the mirror method),
  `2026-11-23-twelve-together-actions-and-propose-design.md` §5 (habit
  actions), `2026-10-30-give-needs-romantic-choices-and-answer-receipts-design.md`
  (her choices), `2026-11-11-eight-short-events-and-hygienic-design.md`
  (the bath invitation and its window),
  `2026-11-23-sleep-together-accept-places-event-design.md` (an accept
  that places an event). The travel invitation (`try_travel`) is the
  other trigger these mirror.

## 1. Intent

Eating together, from both sides. The user can take her out for a meal or
a milk tea, or ask her to pay for one; the two can cook together; and she
can invite the user to a meal herself, an everyday one or a formal dinner.
A card can say she cooks.

Every piece extends an existing table: a habit key, a habit action, a
together action, a life choice with its own trigger.

**Goals.** One card key and card v1.6 (§2); five actions and three event
kinds (§3); two life-choice kinds and a fourth event kind (§4).

**Non-goals.**

- No user action for a formal dinner. The `date` action is the user's way
  to set one up; `formal_dinner_together` is placed by her invitation
  alone.
- No engine-authored clothing for the formal dinner, and no change to any
  steward or composer prompt. The steward reads the event as it reads
  every event.
- No price, bill or amount on a treat. Who pays is words.
- No sentence in the reply prompt for `cooking`, as for no habit.
- No naturism twin for any of the five actions.

**Anti-goal.** A card without `cooking` must get byte-for-byte the
prompts and draws it gets today.

## 2. The `cooking` key and card v1.6

`art_metadata.cooking`, a boolean, a habit in full, as `hotpot` is:

- it counts toward how fast her craving builds (twelve habits now);
- with craving high, a `true` key may be the one thing named:
  很想下厨做顿饭;
- explicit `false` makes the habit roll on a `cook_together` (§3.3);
- it lets life events draw nothing.

It is the key of no item.

`spec_version` `"1.6"` is accepted beside the earlier ones; every version
reads every key, as before. v1.6 adds `cooking`. `"1.7"` is rejected.
`docs/eros-character/eros-character-v1.6.md` is the new card page; the
v1.5 page stays as the record of v1.5.

## 3. Five actions

Each is an existing action under another name: it has every rule of the
action it mirrors, except what the last column says. None carries a
payload.

| action | event | words (action / event) | mirrors | except |
|---|---|---|---|---|
| `treat_meal` | `eating_together` | 想请你吃饭 / 和对方一起吃饭 | `drink_together` | she takes one `cuisine` |
| `treat_milk_tea` | `drinking_milk_tea_together` | 想请你喝奶茶 / 和对方一起喝奶茶 | `drink_together` | she takes one `milk_tea` |
| `ask_treat_meal` | `eating_together` | 想让你请客吃饭 / 和对方一起吃饭 | `treat_meal` | she pays (§3.2) |
| `ask_treat_milk_tea` | `drinking_milk_tea_together` | 想让你请客喝奶茶 / 和对方一起喝奶茶 | `treat_milk_tea` | she pays (§3.2) |
| `cook_together` | `cooking_together` | 想和你一起下厨 / 和对方一起下厨 | `hotpot_together` | its habit key is `cooking` (§3.3) |

### 3.1 What mirroring gives all five

The general group; one hour; a refusal drops chemistry; on accept the
event is placed and her picture is shown, as for every together action;
both worlds; the existing `fkk` rule unchanged (with `fkk` both are bare,
whatever the pair); not wet, so her period does not roll and she holds
back no ask.

Each is a habit action:

- **The habit roll** is made where a give of what she takes would make
  it. A meal rolls when `gluttony` is explicitly `false` or `diet` is
  `true`; a milk tea rolls when `milk_tea` is explicitly `false`, and
  `diet` lets it pass, as every drink.
- **Accepted,** it counts as a give of one of what she takes, exactly as a
  `drink_together` counts as one `alcohol`: her needs move as that give
  moves them, and it lingers as one unnamed dish or one milk tea, in the
  prompt and on the wire (`{"item":"cuisine","quantity":1}`,
  `{"item":"milk_tea","quantity":1}`). Nothing marks the effect as a
  treat.

`fear_heat` reads none of the five.

### 3.2 She pays: `ask_treat_meal` and `ask_treat_milk_tea`

The user asks her to pay. The event, what she takes, the habit roll, the
group and the cost of a refusal are those of the user's own treat; the
two differ in three places.

- **The words** of the action, above.
- **`loves_money: true`** makes her tend to refuse: two times in three
  before the judge, as a `dislike` taste refuses. One roll, never two:
  where the habit roll already reads the action (`gluttony: false`,
  `diet: true`, `milk_tea: false`), the love of money is one more reason
  for that same roll, as `fear_heat` is for a `hotpot_together`. A refusal
  costs what a refusal by that roll costs on the action today.
- **`loves_money` does not read the user's own treat.** A treat is a
  consumable, and the key reads a `tip` and a valuable only.

The event's label is the same whoever pays. Who paid is in the action
row and in the words that row renders.

### 3.3 `cook_together`

To the `cooking` key what `hotpot_together` is to `hotpot`:

- **The habit roll** is made on it when `cooking` is explicitly `false`
  or `diet` is `true`. `gluttony` does not read it.
- **Accepted,** it counts as a give of one `cuisine`: they eat what they
  cooked.

## 4. Two invitations of hers

Two life-choice kinds. Each has its own trigger. The formal dinner's runs
just before the travel trigger: every pair that meets its bar meets the
trip's, so after the trip it would never be asked. It asks only in the
evening and waits 14 days after any answer; when it gets in first, the
trip waits while the dinner ask is pending (up to 24 hours) and then for a
new warm streak. The everyday meal's runs after the travel trigger, so it
starves neither. An ask written by an earlier
trigger is pending and closes the runway for the next, as today.

| kind | she asks for | who | bar | cooldown | her clock | accept places |
|---|---|---|---|---|---|---|
| `formal_dinner` | a formal dinner | a romance-compatible pair | chemistry tier 3 or more, and the newest three judged turns all warm | 14 days | 17:00–21:00 | `formal_dinner_together`, 2–3 h |
| `eat_together` | a meal | any pair | bond tier 2 or more, and three of the newest seven judged turns at warmth 0.45 or more | 3 days | 11:00–14:00, 17:00–21:00 | `eating_together`, 1 h |

**The bars.** "Warm" and "the newest three" are the travel and sleep
asks' (`WARM`, `WARM_STREAK`: warmth and patience both above 0.7). "Three
of the newest seven" is the bath ask's window (`BATHE_WINDOW`,
`BATHE_HITS`). Both count judged turns after the session's streak anchor.

`eat_together` has a warmth threshold of its own, 0.45, not the bath's
0.5. Stored warmth is the judge's level scaled by the pair's chemistry,
and at chemistry 0 the judge's top level reads 0.487: the bath ask never
meets such a pair, since it sits behind a chemistry tier, but "any pair"
includes one whose chemistry never moved. At 0.45 a turn counts when the
judge read the top warmth level, whatever the chemistry.

**The cooldown** runs from the last answer of that kind, whichever it
was: an accept, a decline or an ignore (`answered_since`). The travel and
bath asks let a decline pass; these two do not, because a decline here
costs nothing and would otherwise be followed by the same ask a few warm
turns later.

**Her clock** is the one the engine already gives her
(`art_metadata.timezone` and its fallbacks), read when the trigger runs.
Outside the hours the trigger does nothing; the ask waits for a
qualifying turn inside them. The hours gate the ask, not the answer: an
invitation made at 20:30 and accepted at 02:00 places the event at 02:00.

**Neither is asked:**

- in a cold war;
- while a together event is in the foreground (the pair is already doing
  something);
- while a background other than `traveling_together` is under way (she is
  away, ill or apart);
- when the runway is not clear (a pending choice on the instance, a
  separation, a date, a session that takes no choices).

Her period holds back neither.

**The answer.**

- **Accept** places the event, ending a running incident and leaving a
  background, and records it on the choice (`event_id`), as an accepted
  bath invitation does. Nothing is taken: no need moves and nothing
  lingers. The accept is the invitation's, not a give.
- **Decline** costs nothing, as a declined trip costs nothing. This holds
  for `formal_dinner` too, although the other romantic kinds cost
  chemistry.
- **Ignored** (the user sends a plain message while the ask is pending)
  places nothing and starts the cooldown, as an ignore does for every
  kind.
- **Lapsed** (no word for 24 hours) reads `expired` and starts no
  cooldown, as for every kind today: she may ask again on the next
  qualifying turn.

`formal_dinner` joins `is_romantic`. Neither kind has a `user_ask`,
moves the status, or is one of the `erotic` tone's fixed moments. Neither
is settled by an action of the user's: a `treat_meal` accepted yesterday
does not hold back her `eat_together` today.

### 4.1 `formal_dinner_together`

A together event kind: 和对方一起吃正式大餐. Two to three hours, in the
category every two-to-three-hour together kind has. The general group,
both worlds, not wet. Her invitation alone places it: no action does, and
like every together kind it is engine-placed, so the draw route refuses
it in `kinds` and the scheduler never draws it. It appears wherever a
kind is returned. Everything else as `eating_together`.

The engine writes no clothing line for it. With the wardrobe steward on,
the steward sees the event as it sees any event and dresses her for it;
without the steward she wears what she wore.

### 4.2 The cues

| kind | cue |
|---|---|
| `eat_together` asked | （你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。） |
| `eat_together` accepted | （对方答应了和你一起吃饭，你们现在坐下来一起吃。） |
| `eat_together` declined | （对方没有答应和你一起吃饭，你有点失落。） |
| `formal_dinner` asked | （你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。） |
| `formal_dinner` accepted | （对方答应了和你一起吃正式大餐，你们现在已经入座。） |
| `formal_dinner` declined | （对方没有答应和你一起吃正式大餐，你有点失落。） |

## 5. Approaches

1. **Extend the tables, each new piece mirroring an existing one**
   (chosen). The habit key has `hotpot`, the treats have
   `drink_together`, cooking has `hotpot_together`, the invitations have
   the bath and travel triggers. The tests pin each to its mirror.
2. **A treat as a `give` with a flag** (`{"type":"give","item":"cuisine",
   "treat":true}`): rejected. A give places no event and shows no
   picture; the owner wants going out to eat, which is a together event.
3. **One `treat` action with an `item` and a `payer` payload** in place
   of four types: rejected. Every together action is its own wire type
   with no payload; a client's menu, the mirror tests and the refusal
   table all key on the type. Four names cost four match arms.
4. **Her meal invitation as a life event** (`want_to_eat_out`, as
   `want_hot_spring`): rejected. A life event states a wish and waits for
   the user to act; the owner asked for a choice the user answers.

## 6. Rulings

**Owner's:** the `cooking` habit key and card 1.6; the user's two treats
as together events that place an hour's event with a picture; the two
actions that have her pay; cooking together; her two invitations;
`eat_together` at bond tier 2 with a three-day cooldown; `formal_dinner`
for a romance-compatible pair only, at chemistry tier 3 with three warm
turns and a fourteen-day cooldown.

**Engine's calls** (open to overturn): every name and wording above; the
craving words; `cooking` adding no sentence; the mirrors of §3;
`cook_together` eaten as one dish and rolled by `diet`; the treats read
by `gluttony`, `diet` and `milk_tea` as gives are; `loves_money` refusing
to pay, at the taste roll's odds and folded into the habit roll;
`fear_heat` reading none; the event label blind to who pays; no naturism
twin; all four kinds in both worlds; `eat_together`'s window being the
bath ask's, with its threshold lowered to 0.45 so a pair without
chemistry can reach it; the hours on her clock, and their gating the ask
alone; the hold-backs of §4; the order of the two triggers; a decline of
either costing nothing and starting the cooldown; a lapse starting none;
an accept taking nothing; no `user_ask`; the formal
dinner's length; no clothing rule and no prompt change for it; no user
action for it; a short migrating guide although the change is additive
(a client must render two new choice kinds).

## 7. Left to the builder

- How the habit roll reads `cooking` and `diet`, not `gluttony`, for a
  `cook_together` while everything else reads it as one `cuisine`
  (`hotpot_together` is the precedent).
- How `loves_money` reaches the two `ask_treat` actions as a reason for
  the single roll (`fear_heat` on `hotpot_together` is the precedent).
- How the two triggers read her clock, and the test for "a together event
  in the foreground".
- Every exhaustive match, list and DTO a new kind, action or choice kind
  must join; the compiler and the mirror tests find them.

## 8. Known and accepted

- Each ask of hers moves the session's streak anchor, so an
  `eat_together` every few days makes the asks that count a streak
  (sleep, travel, the formal dinner, a proposal) wait a few turns longer.
- A pending `eat_together` holds the one runway for up to 24 hours.
- An invitation left unanswered for 24 hours starts no cooldown and may
  be made again on the next qualifying turn.
- An invitation accepted hours later starts the meal at whatever time it
  then is.
- An accepted invitation feeds her nothing, while the user's own treat
  does.
- A persona on a diet still invites the user to eat.
- `loves_money` makes her take a gift readily and pay reluctantly; a
  card that wants a generous money-lover has no key for it.

## 9. Tests

- `cooking`: habit count and craving words with the key; the key of no
  item; the prompt byte-identical with and without it.
- Each of the five actions against its mirror, property by property,
  with the stated exceptions asserted the other way; wire names round
  trip; action and event words.
- The treats: the roll under `gluttony: false`, `diet: true` and
  `milk_tea: false`; no roll on a milk tea under `diet`; needs and the
  lingering effect as one `cuisine` or one `milk_tea`.
- `ask_treat_*`: refused at the roll's odds under `loves_money`; rolled
  once whatever the reasons; the user's own treats not read by
  `loves_money`.
- `cook_together`: the roll on `cooking: false` and on `diet: true`, not
  on `gluttony: false`; one `cuisine` taken.
- Each invitation: asked at its bar and not below it; not for an
  incompatible pair (`formal_dinner`), for any pair (`eat_together`);
  inside the hours and not outside, by her clock and not by UTC; held
  back by a cold war, a foreground together event, a background other
  than `traveling_together`, a pending choice; the cooldown after an
  accept, a decline and an ignore, none after a lapse; `eat_together`
  asked of a pair at chemistry 0 whose turns the judge read at the top
  warmth level; the order of the two triggers on a turn that qualifies
  for both.
- Each answer: an accept places its event with the right length and
  records `event_id`; a decline moves no line; nothing taken on an
  accept; the six cues.
- `formal_dinner_together` against `eating_together`, property by
  property, with length asserted the other way; refused by the draw
  route in `kinds`.
- Card `"1.6"` accepted, `"1.7"` rejected.

## 10. Delivery

One code PR into `dev`. Then a docs PR: the `docs/` reference pages in
every language they exist in, `docs/eros-character/eros-character-v1.6.md`,
a short `docs/migrating/` guide, the example configs' card snippets. A
web-side issue covers the client: the card editor's key, the five
actions, the four kinds, and rendering and answering the two new choice
kinds.
