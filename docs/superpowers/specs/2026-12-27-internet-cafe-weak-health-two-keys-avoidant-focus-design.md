# An internet café together, a weak persona's bad days, two card keys, and a more focused avoidant

Four small additions. No migration, no configuration key, no switch.

## 1. `internet_cafe_together`

A new user action on the streamed and the async route: she and the user go online
together at an internet café.

- It places the event `at_internet_cafe_together`: general group, 2 to 3 hours,
  mid, neither indoor nor outdoor, not offline. She keeps answering.
- A refusal, the affinity it moves and `fkk` follow the rules of any general
  together action.
- The kind is world-bound: it exists in the worlds that have `gaming`, and a card
  whose worlds have none refuses before the judge.
- The taste roll before the judge reads the card's `gaming`: one of the five
  platforms is a `love`, `none` a `dislike`, an absent key no roll.

## 2. `unwell` after a night out

For a persona whose `health` is `weak`, `unwell` weighs 3 times within its
category when a trigger is under way or ended within the last 48 hours, the
window of every follow-on:

- `smoking`, `drinking`, `smoking_weed`, `smoking_together`,
  `drinking_together`, `smoking_weed_together`;
- a together event the user asked for with `fkk`.

Several triggers count once. The factor multiplies with the existing follow-ons
(a period, a hit).

`sex_together` never counts, and a naturism-group event does not either: it takes
no `fkk`.

`fkk` is not stored on the event. The draw reads it from the message the event
points at, as the prompts do.

## 3. Two card keys (card 1.7.6)

| Key | Values | Effect |
|---|---|---|
| `children` | `love`, `neutral`, `dislike` | The sentence 你喜欢小孩。 or 你不喜欢小孩。, nothing else |
| `sentimental` | boolean, `true` alone counts | The sentence 你多愁善感，容易被触动。; the `emotional` tone 3 times as likely; `pondering_life` weighs 3 times |

`moody: true` and `sentimental: true` together make the `emotional` tone 3 times
as likely, not 9. With `moody: false` and `sentimental: true` the two cancel.
`sentimental` leaves the conflict events and the `mean` tone alone.

The two sentences come after `jewelry`'s, before the nature class's.

The engine accepts `spec_version` `"1.7.6"` wherever it takes a card.

## 4. `focused` off work

The chance of a `focused` turn off work with no incident under way:

| `employed` | `avoidant: true` | Otherwise |
|---|---|---|
| `full_time` | 1/4 | 1/8 |
| `part_time`, `free` | 1/8 | no roll |

At work the chance is `tones.focused`, and at `0` the tone is off, both as before.

## 5. Tests

- The action parses, places its event, refuses in a world without `gaming`, and
  rolls on the card's platform.
- `unwell` for a weak persona: each trigger, two triggers at once, a trigger past
  the window, an accepted `sex_together`, a normal persona.
- The draw route reads `fkk` back from the message.
- Each sentence for each value; the tone chance for the four `moody` and
  `sentimental` pairs; the weight of `pondering_life`.
- The `focused` chance for each cell above.
