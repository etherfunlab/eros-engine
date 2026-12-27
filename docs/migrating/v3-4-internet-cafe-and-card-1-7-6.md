# Migrating to v3.4: an internet café together, and card 1.7.6

**Applies to:**
- clients that list the user actions or the life-event kinds: one more of each;
- downstreams that write character cards: two more keys, and `spec_version` `"1.7.6"`;
- anything that calls the draw or the tone functions of `eros-engine-core` directly.

A caller that does none of these has nothing to change.

The other notes for this release: [several messages answered by one reply](v3-4-async-burst-merge.md), [groups of 64](v3-4-groups-of-64.md), [the time of day in pictures](v3-4-picture-time-of-day.md), [the withheld picture](v3-4-withheld-picture.md), [the old judge contract removed](v3-4-legacy-judge-removed.md), [the migration baseline](v3-4-migration-baseline.md).

**Design:** [`2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-design.md`](../superpowers/specs/2026-12-27-internet-cafe-weak-health-two-keys-avoidant-focus-design.md)

## What changes without touching anything

There is no migration, no configuration key and no switch. Two things change for cards you already have:

- **A persona of `weak` `health`** draws `unwell` 3 times as easily within its category for 48 hours after smoking, drinking or weed, alone or with the user, or after something done together with `fkk` ([follow-on factors](../life-events-needs.md#follow-on-factors)).
- **A persona with `avoidant: true`**, while `tones.focused` is above 0, is `focused` more often off work with no incident under way: 1 time in 4 when `employed` is `full_time` (before, 1 in 8), 1 time in 8 otherwise (before, never) ([at work](../life-events-needs.md#at-work)).

Every other card behaves as before.

## What is new

| Where | Value | What to do |
|---|---|---|
| user action, on the streamed and the async route | `{"type": "internet_cafe_together"}` | Offer it if you like. It takes `fkk` and no other field. She refuses it in a world without `gaming`, at no cost. |
| event kind, as the `event` of `GET …/effects` | `at_internet_cafe_together`, 2–3 h | Give it a label. It is never drawn, and `kinds` rejects it. |
| `art_metadata.children` | `"love"`, `"neutral"`, `"dislike"` | Adds a sentence to her reply prompt, nothing else. |
| `art_metadata.sentimental` | `true` | Adds a sentence, makes the `emotional` tone 3 times as likely and weighs `pondering_life` 3 times. |
| `spec_version` | `"1.7.6"` | Accepted beside `"1"` through `"1.7.5"`; all are read the same way, the two new keys included. |

The card's `gaming` key now also decides how she takes the new action: one of the five platforms as a `love`, `"none"` as a `dislike` ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)).

## The crates

- `tone::focused_probability` takes the persona's `avoidant` as one more argument, and `tone::temperament` folds `moody` and `sentimental` into the `moody` argument of `tone::emotional_probability`.
- `events::DrawInput` has a new field `fkk_lately`: whether something was done together with `fkk` within the window. `EventRepo::undressed_since` answers it; only a `weak` persona's draw reads it.
- `events::PersonaTraits` has a new field `sentimental`.
- `UserAction` and `EventKind` have one more variant each.

## Rollback

Run the previous image; no data has to be restored. It refuses the new action and `spec_version` `"1.7.6"`, ignores the two keys, and skips an `at_internet_cafe_together` row it reads.
