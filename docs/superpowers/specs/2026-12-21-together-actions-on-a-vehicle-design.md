# Together actions while she is on a vehicle — Design

- **Date:** 2026-12-21
- **Status:** Approved
- **Type:** Small behaviour fix for v3.2.0. No table, no migration, no HTTP
  surface change, no new prompt text.
- **Owner:** enriquephl (sole dev)
- **Target:** `eros-engine` — `crates/eros-engine-core/src/events.rs`,
  `crates/eros-engine-core/src/pde.rs`,
  `crates/eros-engine-store/src/events.rs`,
  `crates/eros-engine-server/src/pipeline/stream.rs`, `docs/life-events-needs*.md`.
- **Builds on:** `2026-11-19-vehicles-actions-species-design.md` (the vehicle
  kinds), `2026-11-20-together-actions-state-in-picture-and-genome-routes-design.md`
  §5 (an accepted together action places its event).

## 1. What happens today

An accepted together action places its event and, in the same write, ends
whatever foreground event she is in. Nothing asks what that foreground is.
On a production deployment a persona on a short trip drew `on_a_plane`; 27
seconds later a `view_house_together` was accepted, `on_a_plane` was cut
off at that moment and she was viewing a house.

## 2. Decisions

Owner's rulings (2026-12-21):

1. While her foreground event is a vehicle, a together action is not
   accepted and never replaces that event.
2. `sex_together` is the exception: it goes to its usual gates and the
   judge. Accepted, it does not change the foreground: she is on the
   vehicle, having sex. The act is still recorded: a `having_sex_together`
   row is written, pointing at the user's message as always, that does not
   end the vehicle event and lasts an instant, so what she is doing now
   stays the vehicle while her history has the act (first time, the
   pregnancy-scare weighting, what it does to her needs).
3. `custom_together` is treated as `sex_together` is: the judge decides,
   knowing where she is, and an accepted one is recorded the same way
   without replacing the vehicle.
4. A vehicle is one of the eight kinds: `on_a_plane`, `on_a_train`,
   `on_a_bus`, `on_a_boat`, `on_a_cruise`, `driving`, `on_a_taxi`,
   `on_a_carriage`. `on_the_way` and `on_the_road` are not.

Author's calls, open to being overturned:

5. The refusal is decided before the judge, beside the world and period
   rules, and is free: it drops no tier, as a refusal her period rules does.
6. No sentence is added to any prompt. The reply already reads that she is
   on the vehicle and that she does not agree this time.
7. "An instant" is one second: the table does not take a row that ends
   when it starts.
8. A `date` invitation and her own invitations are not touched.

## 3. Approaches

- **A rule before the judge only.** Refuse there and leave the write
  alone. Not enough: a vehicle event can begin between the turn's read of
  her state and the write of her answer, and an accepted `sex_together`
  would still end the vehicle.
- **A rule at the write only.** The write would keep the vehicle, but the
  judge would accept and the reply would say yes to something that then
  does not happen.
- **Both (chosen).** The rule before the judge makes the answer right; the
  write keeps the vehicle whatever the answer was.

## 4. Design

**Core.** `EventKind::is_vehicle()` names the eight kinds; one list backs
it and the store's query.

**Before the judge** (`stream.rs`, with the other rule-outs).
`pde::vehicle_ruled_out(event, foreground)` is true when the turn's action
has a together kind, is neither `sex_together` nor `custom_together`, and
the foreground read for this turn is a vehicle. It joins
`refused_by_rule`, after the rules that already refuse (their outcomes
stand), and sets `plan.refusal_free` as the period rule does. A turn on a
date is unaffected: a date places no together event.

**At the write** (`EventRepo::place_together_in_tx`, under the instance
lock it already takes). When a vehicle of the instance is under way at the
row's start:

- a `having_sex_together` or `custom_together` row is inserted without
  ending any foreground, with `ends_at` one second after `started_at`;
- a row of any other kind is not written.

Otherwise nothing changes.

**The turn's own state.** The turn that places the row treats the placed
kind as live for the reply's and the picture's state line. On a vehicle it
does not: the state line stays the vehicle.

## 5. Tests

- `is_vehicle` over every kind: exactly the eight.
- `vehicle_ruled_out`: every together action but the two is refused on
  each vehicle; none on `on_the_way`, `on_the_road`, a non-vehicle
  foreground or no foreground; an action without a together kind never.
- Store: on a vehicle, `having_sex_together` and `custom_together` are
  written for one second and the vehicle's `ends_at` is unchanged; another
  kind writes nothing and the vehicle is unchanged; off a vehicle the
  foreground is ended as today.
- Turn level: the refusal is forced over a judge that accepts, and is free.

## 6. Left to the builder

- Checking that nothing a `having_sex_together` row feeds depends on how
  long the row lasts; if something does, it is reported, not worked around.
- Where the turn reads "is the foreground a vehicle" for the state line.
- The documentation line in `docs/life-events-needs*.md`.
