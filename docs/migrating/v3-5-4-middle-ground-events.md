# Migrating to v3.5.4: middle-ground events, and four changes to the draw

**Applies to:**
- callers of the [events route](../api-reference.md#post-v2compsessionsession_idevents) that name kinds in `kinds`: `irritable` is gone;
- clients that read `background_event` on [`GET …/effects`](../api-reference.md#get-v2compsessionsession_ideffects): it can hold five kinds it never held;
- clients that send together actions or date invitations: one more case is refused at no cost;
- clients that write character cards: three keys are read in one more place;
- code that embeds the crates: one kind, one function and one constant changed.

**Before the engine is upgraded, a caller must stop naming `irritable` in `kinds`.** The new version answers it with `422`.

There is no migration to run, no configuration key and no new field. `spec_version` stays `"2.0"`.

**Design:** [`2027-01-02-middle-ground-events-and-four-draw-changes-design.md`](../superpowers/specs/2027-01-02-middle-ground-events-and-four-draw-changes-design.md)

## 1. Stop naming `irritable`

The kind is deleted: her needs carry her temper. It is in no enum, and nothing is put in its place.

| Where | Before | Now |
|---|---|---|
| `kinds`, as an array or in `allow` or `disallow` | accepted | `422`, as any unknown kind |
| a card's `prefer_events` | weighed it 3 times | the entry is dropped, the rest are kept |
| a stored `irritable` row | an event | reads as no event: one under way at the upgrade drops out of `…/effects` and of the draw; the message it sent stays in the chat |
| your own catalog (labels, icons) | one entry | drop it, before or after the upgrade |

The draw has 91 kinds. Its share goes to the rest of `mid`.

## 2. `background_event` can be a middle-ground event

Thirteen incident kinds are [middle ground](../life-events-needs.md#the-middle-ground): `temp_work`, the eight vehicles, `watching_show`, `want_to_go_out`, `want_to_go_home` and `breakup`. With no background under way, one that is not a vehicle no longer stops everything else: what comes after it takes the front, and it goes on behind until its own `ends_at`.

| On `GET …/effects` | Before | Now |
|---|---|---|
| `background_event` | a `trip` or `body` kind | also a `temp_work`, `watching_show`, `want_to_go_out`, `want_to_go_home` or `breakup` that has stepped back; its `category` is `mid` |
| `event` while one of those five is under way with no background | that event | that event, until something comes after it; then the newcomer, or `null` while the newcomer is a together action's cooldown |
| `changes_at` | counts the ends of `event` and `background_event` | the same, so it counts the end of the event that stepped back |

No field is added or removed. A client that shows `background_event` needs a label for the five kinds there, and should not assume a background lasts days: a `want_to_go_out` behind a walk ends within three hours.

What else follows, with nothing to change:

- **Events are drawn over it.** While one of the five is under way with no background, the events route can return an incident or a background, where it returned `{"event": null, "message": null}` until the event ended. A drawn incident's message is told from inside it, as from inside a trip.
- **A together action, a date or an accepted ask of hers no longer cuts it off** while there is no background: the row keeps its `ends_at`. A client that ordered anything by the `ends_at` of an event should read `…/effects` again after each turn, as it already does for an intimate event.
- **With a background under way** the four kinds other than `temp_work` are as they were: a plain incident, ended by what the pair starts. Vehicles do not change at all.

## 3. One more refusal at no cost

While a background is under way and a `temp_work` is her foreground, her work is guarded as a ride on a vehicle is:

| The user sends | She answers |
|---|---|
| a together action other than `sex_together` and `custom_together` | `refuse`, before the judge; no line drops a tier |
| `sex_together` or `custom_together` | the judge decides; an accepted one is recorded for one second beside her work and ends nothing |
| a `date` | `refuse`, before the judge; a refused date never drops a tier |

The responses have the shape they have on a vehicle. She also holds back her own asks that would place an event with the user (`sleep_together`, `fall_asleep_together`, `bathe_together`, `body_wash_together`, `hot_tub_together`, `eat_together`, `formal_dinner`) until her work has room behind it; nothing reaches a client for an ask she does not make.

## 4. What a card's keys do

No key is added and none changes its values. Three are read in one more place by the draw:

| Key | Now also |
|---|---|
| `avoidant: true` | `bros_gathering` and `sis_gathering` each weigh 3 times. `false` and absent change nothing |
| `is_virgin: true` | she never draws `ex_message`, `breakup` or `ex_wants_back`: the key also means she has never been in a relationship. It reads the card alone, so her first time with the user does not lift it. A card that wants an ex in her days leaves the key off |
| `health` | `unwell` follows it: `weak` as before; `normal` only while her period, a blow (`got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`) or a `got_bumped` is under way or ended within 48 hours; `strong` never |

A deployment whose personas are mostly of `normal` health sees `unwell` far less often.

## 5. Crate API

`eros-engine-core`:

- `EventKind::Irritable` is gone. `EventKind::ALL` has 91 entries and `EventKind::BAD_EVENTS` 17.
- `pde::vehicle_ruled_out(event, foreground)` is `pde::guard_ruled_out(event, foreground, background)`, where `background` says whether a background is under way.
- `events::PersonaTraits` has a new field, `avoidant`.
- New: `EventKind::MIDDLE`, `is_middle`, `has_room_behind` and `guards_front`; `events::arrange` and `Grounds`; `events::background_fits_over`.

`eros-engine-store`:

- `BESIDE_A_VEHICLE` is `BESIDE_A_GUARDED_EVENT`.
- `CurrentEvents::background` can hold a row of a middle-ground kind; `CurrentEvents::lasting_background` returns it only when it is a background kind. New: `CurrentEvents::gives_way_to` and `under`.

## Rollback

Start the earlier image; there is nothing to undo in the database. It accepts `irritable` in `kinds` again and draws it; rows it writes of that kind read as no event once you roll forward. Where the new image left a middle-ground event running behind a later incident, the earlier image reads the later one as her foreground and does not show the other.
