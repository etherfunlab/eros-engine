# Middle-ground events, and four changes to the draw — Design

- **Date:** 2027-01-02
- **Status:** Approved
- **Type:** Behaviour change to life events. No table, no column, no
  migration, no new HTTP field, no new task. Breaking for a caller that
  names `irritable` in `kinds`: the draw answers `422`.
- **Owner:** enriquephl (sole dev)
- **Target:** `eros-engine` — `crates/eros-engine-core/src/events.rs`,
  `crates/eros-engine-core/src/pde.rs`,
  `crates/eros-engine-core/src/needs.rs`,
  `crates/eros-engine-store/src/events.rs`,
  `crates/eros-engine-server/src/pipeline/stream.rs`,
  `crates/eros-engine-server/src/pipeline/proactive.rs`,
  `crates/eros-engine-server/src/pipeline/life_choice.rs`,
  `crates/eros-engine-server/src/prompt.rs`,
  `crates/eros-engine-server/src/routes/session_events.rs`,
  `docs/life-events-needs*.md`, `docs/api-reference*.md`.
- **Builds on:** `2026-10-15-life-events-v2-design.md` §3 (one incident and
  one background at a time), `2026-12-21-together-actions-on-a-vehicle-design.md`
  (the vehicle exception), `2026-12-28-together-events-as-a-cooldown-design.md`
  §5 (the together slot), `2026-11-16-prune-life-events-design.md` (how a
  kind is deleted).

## 1. Intent

**Part A.** Some things she is in the middle of are not the whole of her
attention. She has been called in to work for four hours; she is at a show;
she wants to go out. Today each is a plain foreground incident: nothing
else is drawn while it runs, and the next thing that takes the front cuts
it off. Hours pass in which she can chat and nothing else can happen to
her.

A **middle-ground** event gives way instead. When there is room behind it,
what comes after takes the front and it goes on behind. The mechanism is
made for `temp_work`, which is also guarded when there is no room: a
together event that could cut it off would take away what the kind is for.
The vehicles join the list so the existing vehicle exception runs on the
same rule; what happens on a vehicle does not change.

**Part B.** Four changes to what the draw can pick: an avoidant persona
goes to gatherings more; a virgin has no ex; `irritable` is deleted, since
her needs now carry her temper; `unwell` follows her health.

## 2. Decisions

Owner's rulings (2027-01-02):

1. There are three grounds: the foreground and the background, as today, and
   the middle ground between them.
2. A middle-ground event that is under way with no background: when an
   incident comes after it, the new incident is the foreground and the
   middle-ground event is the background.
3. A middle-ground event drawn while a background is under way is handled as
   a foreground, as today.
4. In short: a middle-ground event is pushed to the background by a
   foreground that comes after it, and pushed to the foreground by a
   background that comes after it.
5. The middle-ground kinds are `temp_work`, the vehicles, `watching_show`,
   `want_to_go_out`, `want_to_go_home` and `breakup`. The last four are
   kinds she stays online through and that are dull as a lone foreground:
   she can chat during them, so incidents can be laid over them; what
   happens to her during a `breakup` then carries what she feels. They
   take the
   first half of the mechanism only: with no background they give way;
   with one they are a plain foreground as today, which a together action,
   a date or an accepted ask of hers ends and over which nothing is drawn.
   Refusing a walk because she wants to go out would turn the kind against
   itself. `admiring_art` is not in the list and stays as it is.
6. With a background under way, a `temp_work` in front follows the vehicle
   rule as it stands: `sex_together` and `custom_together` go to the judge
   and an accepted one is recorded for an instant beside it; every other
   together action is refused before the judge, free; no incident is
   drawn. No slot is added and the HTTP surface does not change.
7. The mechanism is made for `temp_work`: a together event that could cut
   a `temp_work` off would take away what the kind is for.
8. A persona with `avoidant: true` draws `bros_gathering` and
   `sis_gathering` more often.
9. A persona with `is_virgin: true` never draws `ex_message` or `breakup`:
   the key now also means she has never been in a relationship, so she has
   no ex.
10. `irritable` is deleted: her needs carry her temper, and the event is
    no longer wanted as a source of randomness.
11. `unwell` follows `health`: a weak persona draws it day to day, a normal
    one only when something is weighing it up, a strong one never.

Author's calls, open to being overturned:

12. A vehicle never steps back. It is only drawn during a trip, and in the
    trip's last hours, when the trip ends before the ride does, it keeps the
    front and the vehicle rule. Every behaviour on a vehicle is the one
    today (the 2026-12-21 rulings stand, and the tests that pin them are not
    changed).
13. No middle-ground kind is drawn while a middle-ground event is under
    way: a `watching_show` is not drawn over a `temp_work`, nor the other
    way round.
14. The position is derived when events are read. Nothing is stored: no row
    is rewritten when an event steps back or comes forward.
15. "An incident that comes after it" is anything that takes the front: a
    drawn incident, a together event an accepted action places (in the
    foreground or in its cooldown), and every event an accepted ask of hers
    or a date writes over what she is doing. A walk accepted while she
    wants to go out leaves `want_to_go_out` running behind it.
16. No incident kind is ruled out over a middle-ground event that has
    stepped back. A list can be added to `rules_out` once production shows
    a pairing that reads badly.
17. While a middle-ground event is under way no background is drawn that
    would have ruled it out: `hospitalized` and `post_surgery` over a
    `temp_work` or a `watching_show`.
18. Ruling 7 reaches past the user's together actions. While a `temp_work`
    is in front with a background under way: a date invitation is refused
    before the judge, free, as the together actions are; and she does not
    raise an ask whose acceptance places an event with the user
    (`sleep_together`, `fall_asleep_together`, `bathe_together`,
    `body_wash_together`, `hot_tub_together`, `eat_together`,
    `formal_dinner`) until there is room. On a vehicle both stay as today.
19. `taken_away` is the one event that ends a `temp_work` early, and only
    when a background is under way: she is taken from what she was doing
    and there is no room for it behind. With no background the `temp_work`
    steps back behind it like behind any incident.
20. An accept that places nothing (`confess`, `partner_up`, `propose`,
    `bail_out`) ends what she was doing, as today, but never a `temp_work`,
    and not one of the four kinds while it has room behind it.
21. Every reader, the picture side included, reads a stepped-back
    middle-ground event as it reads a background today. After the start
    turn of a together action's cooldown the state line is `临时接到工作`
    or `在看表演` alone, as it is `出差` alone on a business trip. Whether
    those pictures read as her at work or at the show is for the owner to
    judge from production pictures; no exception is built ahead of that.
22. The story director and the world director do not read a stepped-back
    middle-ground event as her `current_background`: that field is for the
    states that last days.
23. The cue openings of §5.6.
24. `avoidant` weighs the two gatherings three times when `true` and
    leaves them alone when `false` or unset.
25. Ruling 9 covers `ex_wants_back` as well: it needs the same ex. The
    gate reads the card's `is_virgin` only, as the `erotic` tone does: her
    first time with the user gives her no ex.
26. "Something is weighing it up", for a persona of normal health, is a
    follow-on that is live for `unwell`: her period, a blow
    (`got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`) or
    `got_bumped`. What weighs it up for a weak persona alone (a smoke, a
    drink, weed, something undressed with the user) stays hers alone.
27. Deleting `irritable` takes it out of the kinds that may lead her to
    ask for sex out of temper. Nothing is put in its place.

## 3. Goals, non-goals, anti-goals

**Goals.**

- One rule that says where a middle-ground event sits, used by every reader
  and every writer.
- The vehicle exception expressed through that rule.
- `temp_work` keeps running behind whatever comes after it when there is
  no background, and is not cut off by anything the pair starts together
  when there is one.
- The four changes of Part B.

**Non-goals.**

- A third slot that is live together with a background and a foreground.
  On a vehicle, and over a `temp_work` during a background, an accepted
  `sex_together` is the one-second row.
- Any change to what happens on a vehicle.
- Any change to the weight, cooldown, length, category, gate or world
  binding of a middle-ground kind.
- A new HTTP field, a new prompt section, or a new sentence in a reply
  prompt other than the cue openings of §5.6.
- Compensation for the share `irritable` held: it goes to the rest of
  `mid`, as with every deleted kind.
- A rewrite of stored rows.

**Anti-goals.**

- A stored position. A column or a rewritten `kind` that says "this row is
  now the background" is a second copy of a fact the rows already hold.
- A `temp_work` that ends early because the pair started doing something
  together, whether or not a background is under way.
- `irritable` kept as a name that is never drawn.

## 4. Approaches

For the middle ground:

- **A. Two slots, the middle gives way into the free one (chosen).** The
  middle-ground event is read as the background when something later is in
  front and no background is under way; with a background under way it is
  the foreground. No slot, no field. A `sex_together` on a vehicle stays
  the one-second row.
- **B. Three live layers.** A middle slot between the two, so a trip, a
  train and an accepted `sex_together` are all under way at once and the
  one-second row retires. Every reader that lists "background; cycle;
  incident" and `GET …/effects` gains a layer, and the web client changes.
- **C. The middle is covered.** No new slot: with a background under way
  the newcomer takes the front for its full length and the middle-ground
  event is hidden until the newcomer ends. For that time no reader knows
  she is on the train.

The owner chose A: it is the two rules as stated, and the vehicle exception
carries over unchanged as what happens when there is no room behind.

Part B has one way each; `irritable` is deleted end to end as the seven
kinds of `2026-11-16-prune-life-events-design.md` were.

## 5. Part A — the middle ground

### 5.1 The kinds, room behind, and the guard

`EventKind::is_middle()` names thirteen kinds: `temp_work`, the eight of
`EventKind::VEHICLES`, `watching_show`, `want_to_go_out`,
`want_to_go_home` and `breakup`. `EventKind::slot()` is unchanged: each is an incident
in the foreground slot, drawn, gated, cooled and timed as today.

| | Has room behind it | Guarded when it has none |
|---|---|---|
| `temp_work` | no background under way | yes |
| a vehicle | never | yes |
| the other four | no background under way | no |

With room behind, a middle-ground event **gives way**. Without, it **holds
the front**: a guarded one under the vehicle rule, the others as a plain
foreground. Two predicates in `eros-engine-core` say which, and every rule
below reads them.

### 5.2 Where it sits

At a moment, among the rows of one instance that are under way:

- **B**: a row of a background kind (`Slot::Background`);
- **M**: a row of a middle-ground kind other than a vehicle; **V**: a
  vehicle row;
- **X**: any other incident row, in the foreground slot or the together
  slot. It started after M or V, since a middle-ground kind is only drawn
  when nothing is in front.

| Under way | Foreground | Background |
|---|---|---|
| M | M | none |
| M, B | M | B |
| M, X | X (or none, when X is a together row in its cooldown) | M |
| M, X, B | M | B |
| V, with or without X or B | V | B, if any |

The fourth row is reached only with M a `temp_work` and X the instant row
written beside it (ruling 6); the last row is today's. The cycle slot is
outside this table and unchanged.

One function in `eros-engine-core` holds the table. `EventRepo::current`
uses it, and so does every place that lays an event that is starting this
turn over the current ones (`picture_kinds` in `stream.rs` and its
siblings): an accepted together action over a `temp_work` with no
background reads, in that turn's reply and picture, as the together kind
in front and `临时接到工作` as the background.

Everything that reads `CurrentEvents` gets the position from there:
the judge's `[近期事件]`, the reply's `正在经历`, the composer's and the
steward's `[此刻状态]`, the scene tasks, `GET …/effects` (`event` and
`background_event`), the scriptwriter's beat order, the tones, her asks.
Readers that select rows by `Slot::Background` themselves
(`EventRepo::backgrounds_at`, `story::background_of`) are unchanged
(call 22).

### 5.3 The draw

`events::draw` returns nothing while an incident is under way. That becomes:

- a non-middle incident under way: nothing is drawn, as today;
- a middle-ground event that holds the front: nothing is drawn, as today;
- a middle-ground event `m` with room behind it: the draw goes on.
  Middle-ground kinds are not eligible (call 13), nor a background `b`
  with `rules_out(b, m)` (call 17). Every other background kind is eligible as
  it is when nothing is under way. `rules_out` and `needs_background` read
  the real background only, which is none, so nothing is ruled out by `m`
  (call 16).

Cooldowns, category cooldowns, the shared offline cooldown, gates and
every weight factor read the history as today. `follows(TempWork,
WantToQuitJob)` holds while the `temp_work` is live in either position.

### 5.4 The writes

**`EventRepo::insert`** (a drawn event). Its guard becomes:

| Writing | Not written while this is under way |
|---|---|
| a non-middle incident | a non-middle incident; a middle-ground event that holds the front |
| a middle-ground kind | any incident, a middle-ground one included (as today) |
| a background | a background; a non-middle incident; a vehicle. A middle-ground event with room behind it does not block it |

A `period_scare` under way still blocks nothing.

**`EventRepo::end_foreground_in_tx`**, called on its own by an accept
that places nothing: it ends every incident under way at the moment except
a `temp_work` row, and except a row of the four kinds that has room
behind it (call 20).

**`EventRepo::insert_preempting*`**: it ends every incident under way at
the moment except a middle-ground row that has room behind it, then writes
the event. One that holds the front is ended, as today. For a `temp_work`
that is what `taken_away` does (call 19); the rules below and in §5.5 keep
every event the pair starts together from reaching this write while a
`temp_work` holds the front.

**`EventRepo::place_together_in_tx`.** The test "a vehicle is under way"
becomes "a guarded middle-ground event that holds the front is under way".
When it holds, `having_sex_together` and `custom_together` are written
beside it for one second, ending nothing, and any other kind is not
written. Otherwise the row is written through `insert_preempting`.
`BESIDE_A_VEHICLE` is renamed for what it now means.

**Before the judge.** `pde::vehicle_ruled_out` becomes the guard and takes
the background read for this turn: the turn's action places a together
kind, is neither `sex_together` nor `custom_together`, and the foreground
read for this turn is a guarded middle-ground event that holds the front.
It keeps its place after the other rule-outs and stays free.

**The turn's own state.** A turn that places a together row beside a
guarded event that holds the front keeps that event as its state line, as
on a vehicle today. A turn that places one over a middle-ground event with
room behind it reads the placed kind in front and the middle-ground event
behind (§5.2).

### 5.5 Her asks and a date, while a `temp_work` holds the front

Nothing the pair starts together may end it (ruling 7).

- **A date.** The invitation is refused before the judge, in
  `pde::date_ruled_out` beside the refusal of an offline persona's, and
  is free.
- **Her asks.** The trigger of each ask whose acceptance places an event
  with the user (call 18) gains one condition: not while a `temp_work`
  holds the front. The ask is not dropped: it is raised on a later judged
  turn, once its other conditions still hold. An ask cannot be left
  waiting across the change, since nothing is drawn while one waits.
- **Asks that place nothing.** `confess`, `partner_up`, `propose`,
  `break_up` and `bail_out` are raised as today.
- **`travel_together`.** Its acceptance places a background, not an
  incident: over a middle-ground event with room behind it, it brings
  that event to the front (ruling 4). Its trigger is unchanged.

With room behind the `temp_work` none of this applies: the date or the
accepted ask's event takes the front and the `temp_work` goes on behind.
On a vehicle, and for the four unguarded kinds, a date and her asks are as
today.

### 5.6 Cue openings

`proactive::background_state` gives the opening of an incident's cue
during a background. A middle-ground event that has stepped back opens it
the same way:

| Kind | Opening |
|---|---|
| `temp_work` | 你临时接到一份工作，正在处理 |
| `watching_show` | 你正在看一场演出 |
| `want_to_go_out` | 你正想出门走走 |
| `want_to_go_home` | 你正想回家 |
| `breakup` | 你刚和交往的人分手了 |

### 5.7 What follows without more code

- **Tones.** "She is at work" is a `temp_work` in front, or a
  `business_trip` with no incident. A `temp_work` that has stepped back
  has an incident in front of it by definition, so she is not at work
  then, as on a business trip with an incident.
- **Scripts.** A middle-ground event keeps its script in either position;
  an incident's beats come before the background's, so the beats of
  whatever is in front come first.
- **`GET …/effects`.** `event` is what is in front and `background_event`
  what is behind. One of the five kinds with room behind can now be the
  `background_event`; its `category` is unchanged.
- **Virginity, the pregnancy-scare weighting, her needs.** They read rows
  by kind and are unchanged.

## 6. Part B — the draw

### 6.1 `avoidant` and the gatherings

`PersonaTraits` gains `avoidant`, read from `art_metadata.avoidant` as the
other readers of the key read it. In the second stage `bros_gathering` and
`sis_gathering` weigh `PREFERENCE_FACTOR` times as much when it is `true`;
`false` and unset leave them at 1 (call 24). Their gates, their cooldowns
and the shared offline cooldown hold as today.

### 6.2 A virgin has no ex

The gate of `ex_message`, `breakup` and `ex_wants_back` (tier 2 and up)
gains a condition: the card's `is_virgin` is not `true` (ruling 9, call
25). It reads the card only; `DrawInput::ever_had_sex` does not lift it.
`kinds` still accepts the three.

### 6.3 `irritable` is deleted

It leaves `EventKind`, `EventKind::ALL` (92 → 91 drawable kinds), every
rule that names it (category, weight, the `emotional` and `indulgence`
need factors, `speaks_emotionally`, `BAD_EVENTS` (18 → 17), its follow-ons
from `period`, `breakup`, the four quarrels, the three scoldings and
`in_battle`), what it does to her needs (`needs::event_deltas`), the reply
prompt's label, the event message's cue, and `EventKindDto`;
`openapi.json` is regenerated.

As with every kind this build does not know: a stored row reads as no
event, so one under way at the upgrade drops out of `…/effects` and the
draw while the message it sent stays in the chat; `prefer_events` naming
it ignores it; `kinds` naming it answers `422`.

### 6.4 `unwell` follows her health

| `health` | `unwell` is eligible |
|---|---|
| `weak` | as today |
| `normal` | only while a follow-on for `unwell` is live (call 26): `follow_factor` for it is above 1 |
| `strong` | never |

Its weight, when eligible, is computed as today. `kinds` still accepts it;
a draw limited to `unwell` for a persona who cannot have it returns no
event.

## 7. Downstream

- A client that reads `background_event` will see `temp_work`,
  `watching_show`, `want_to_go_out`, `want_to_go_home` or `breakup`
  there. No field is added or removed.
- A caller that names `irritable` in `kinds` must stop before it upgrades.

The web client is told of both by an issue in its own repo; a
`docs/migrating` note says the same for any other caller.

## 8. Tests

Part A:

- Core: `is_middle` over every kind, exactly the thirteen, `admiring_art`
  not among them. The two
  predicates of §5.1 over each kind with and without a background. The
  arrangement function over each row of the §5.2 table, with X in the
  foreground slot and in the together slot.
- Core, draw: over a lone `temp_work`, incidents and backgrounds are drawn,
  and no middle-ground kind (`watching_show` among them), `hospitalized`
  or `post_surgery` is; over a lone `want_to_go_out`, `hospitalized` can
  be; over a middle-ground event
  with a background nothing is; over a vehicle nothing is, with its trip
  or without.
- Store, `insert`: each row of the §5.4 guard table.
- Store, the writers: over a lone `temp_work` and a lone `watching_show` a
  together row has its full length and the middle-ground row's `ends_at`
  is unchanged; over a `temp_work` during a business trip the two
  exceptions last one second and any other kind writes nothing; over a
  `watching_show` during a trip the together row ends it, as today;
  `end_foreground_in_tx` on its own leaves a `temp_work` with or without a
  background, and a `watching_show` only without; `taken_away` ends a
  `temp_work` during a business trip and not a lone one.
- Store, `current`: `temp_work` then an incident reads incident in front,
  `temp_work` behind; `temp_work` then a background reads `temp_work` in
  front; the incident over, `temp_work` is in front again.
- Turn level: a together action over a lone `temp_work` is accepted by a
  judge that accepts, and the reply's `正在经历` lists `临时接到工作`
  first and the placed kind as `（刚开始）`; over a `temp_work` during a
  business trip it is refused over a judge that accepts, free, and so is a
  date invitation; over a `watching_show` during a trip it is accepted.
- Her asks: with a `temp_work` in front during a business trip, a turn that
  meets every other condition of `sleep_together` or `eat_together` raises
  nothing; with the `temp_work` alone it raises the ask, and the accepted
  ask's event leaves the `temp_work` row's `ends_at` unchanged. `confess`
  is raised in both.
- The existing vehicle tests pass with their fixtures and assertions
  untouched; `vehicle_ruled_out`'s new argument changes only how its test
  calls it.

Part B:

- `avoidant: true` triples each gathering's weight; `false` and unset do
  not move it; no other kind moves.
- A virgin at tier 3 never draws `ex_message`, `breakup` or
  `ex_wants_back`, with `ever_had_sex` true or false; the same persona
  without the key does.
- `irritable` parses as no kind; a stored row of it reads as no event;
  `kinds: ["irritable"]` answers `422`; `BAD_EVENTS` holds seventeen.
- `unwell`: drawn for a weak persona with an empty history; for a normal
  one only after a blow, a bump or during her period, and not after a
  drink; never for a strong one, her period included.
- Existing tests that draw `irritable` or a bare `unwell` are rewritten to
  the new rules; no other assertion changes.

## 9. Left to the builder

- The shape of the arrangement function and whether `CurrentEvents` is
  built through it or patched after.
- The SQL of the guards.
- Finding every place that lays a starting event over `CurrentEvents`, and
  every place that names `irritable`.
- The new name of `BESIDE_A_VEHICLE` and of `vehicle_ruled_out`.
- The documentation lines in `docs/life-events-needs*.md`,
  `docs/api-reference*.md` and the card documents that describe
  `avoidant`, `is_virgin` and `health`, and the `docs/migrating` note, in
  a documents pull request of their own after the code one.
