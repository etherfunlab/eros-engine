# A `sex_together` that keeps clothes on reads what she had on

## 1. Intent

A `sex_together` sent with `remain_clothing: true` shows both sides in a fixed
line: 穿着衣服, or 衣服，解开了一半 when it also carries `fkk: true`. Neither
reads what she had on before the act. A pair that is already naked (a naturism
event under way, an earlier act with the defaults) is dressed again, in the
picture and in her reply's outfit line. Every other together kind that `fkk`
half undresses reads what she wears (`TurnFacts::shown_clothing`). This is
#656.

A web client sends preset acts as a `sex_together` with a name, meant as
foreplay and afterplay: they continue from the state the pair is in. Its
default for them is `fkk: true` with `remain_clothing: true`.

## 2. Goals, non-goals, anti-goals

Goals
- `remain_clothing: true` means she stays as she was when the user asked, and
  `fkk: true` half undoes that.
- A pair that was naked stays naked, whether or not a picture was drawn
  before the act.
- With nothing known of what she had on, both lines are today's.

Non-goals
- No change to the wire, no migration, no new storage.
- `remain_clothing: false` and the `{active, passive}` form read as today.
- Group and event pictures of the act read 什么都没穿 and the plain label, as
  today.
- The composer prompt is unchanged.

Anti-goals
- The wardrobe steward or the judge's `clothing` dressing her in a passion
  act. The engine's line stays her only source there: a steward that answers
  什么都没穿 for the scene would undo `remain_clothing`.

## 3. Owner's rulings

- What she had on is read from the events under way at the user's message
  that asked for the act, and read again on every turn of the act's event.
  Nothing is stored when she accepts.
- `remain_clothing: true` without `fkk` reads it the same way.

## 4. Design

### 4.1 Her line

| `remain_clothing` | `fkk` | what she had on | her `[此刻穿着]` and outfit line |
|---|---|---|---|
| `true` | absent or `false` | 什么都没穿 | 什么都没穿 |
| | | a line | that line |
| | | nothing known | 穿着衣服 |
| `true` | `true` | 什么都没穿 | 什么都没穿 |
| | | a line already half undone | that line |
| | | 半裸 | 半裸 |
| | | any other line | `{line}，解开了一半` |
| | | nothing known | 衣服，解开了一半 |

`remain_clothing: false`, absent, and the sides form are not in the table: they
do not read what she had on.

One helper writes the half-undone line for every kind, so the two rows that
leave a line as it is (already half undone, 半裸) hold for
`TurnFacts::shown_clothing` too.

### 4.2 The user's side

`[亲密]`'s 对方穿着 is 什么都没穿 when her line is 什么都没穿. Otherwise it is
today's line for the row: 穿着衣服, or 衣服，解开了一半 with `fkk`. The user has
no stored clothing to read.

### 4.3 What she had on

What she was shown wearing in the state before the act: the foreground under
way at the user's message that asked for it.

| that foreground | she had on |
|---|---|
| a naturism kind, or any kind the user's `fkk` leaves both naked in | 什么都没穿 |
| a kind the engine dresses (swim, sunbathing, scuba dive, surf, hot spring, sauna) | the line `water_clothing_for` gives for that event, an outfit she kept into it included, by her sex history as it stood at that message |
| `having_sex_together` whose act has `remain_clothing` `false` or absent, or that has no act to read (her own ask's row, a message that is gone) | 什么都没穿 |
| `having_sex_together` whose act gives sides | her side as given: 什么都没穿, 半裸 or the custom text |
| `having_sex_together` whose act has `remain_clothing: true` | what that act showed her in: this section again at that act's message, then §4.1 with that act's `fkk`. Nothing known there is nothing known here: the fixed line of §4.1 is not carried on as hers |
| any other foreground, or none | her stored outfit when it is not empty and was inside the 45-minute window at that message; otherwise nothing known |

Where that foreground is an event the user's `fkk` half undresses, the line is
half undone as it was shown, 衣服，解开了一半 when there is no line.

The walk back through acts with `remain_clothing: true` stops after three
acts. Past that, nothing is known.

The pair's compatibility, wherever an `fkk` is worded by it, is the turn's own.

Her sex history is read as it stood at the message: a first act asked during
a swim does not change the swimsuit on its own later turns.

### 4.4 Where it is read

Only an act with `remain_clothing: true` reads anything. Every other act reads
what it reads today.

- **The accepting turn.** The events under way at the user's message are the
  turn's own (`current`), already read.
- **A later turn of the event.** The foreground is the act's event and its
  `message_id` is the message that asked. One read gives the events under way
  at that message; her cycle is not needed.
- **A `having_sex_together` found there** takes one read of its act.
- **A kind the engine dresses** takes the reads `water_clothing_for` makes.
- **Her stored outfit** is the one the turn read at its start, so an outfit
  she changes into during the event shows on the turns after it. Its age is
  counted at the message the state is read at, not at the turn: an outfit
  inside the window when the user asked stays her line for the whole event,
  which outlasts the window.

A failed read of the events is warned and reads as nothing known. A failed
read of an act reads as no act, as it does today.

### 4.5 What is recorded

As for the act today: the picture's `inputs.clothing` holds her line as shown,
with `clothing_source` `engine`; her stored outfit is not written; the steward
is not asked.

## 5. Approaches

- **A. Read the events at the asking message on every turn (chosen).** No
  storage. A naked pair is recognised without a picture. One or two reads on
  each later turn of such an act, more when acts with `remain_clothing: true`
  follow one another.
- **B. Resolve once when she accepts and store the line.** No read on later
  turns, and a chain of acts is stable for free. It needs a place to store it
  and a write path, and the history routes would have to leave it out.
- **C. Read her newest picture in the 45 minutes before the asking message.**
  The read the water kinds already make for an outfit kept into the water. A
  pair that drew no picture in that time is not recognised as naked.

## 6. Left to the builder

- The shape: `prompt::intimacy` taking what she had on, and one pure helper
  for the half-undone line shared with `TurnFacts::shown_clothing`.
- Whether the act of a `having_sex_together` foreground is read with the
  events or after them.
- Tests: each row of §4.1 and §4.3; the user's side; a later turn of the
  event reads the same line as the accepting turn; an act that follows a
  naturism event, one that follows an act with the defaults, and two acts with
  `remain_clothing: true` in a row; the lines with nothing known are today's.
- Docs, in their own PR: `docs/api-reference.md` and `.zh.md` (the `fkk` table
  for `sex_together`, the passion group), `docs/life-events-needs.md` and
  `.zh.md` (the passion group). No migrating guide: nothing downstream has to
  change.

## 7. Calls made here

Not rulings; each can be overturned.

- Her line in the act stays the engine's, over the judge's `clothing` and
  without the steward.
- With no line from the events, her stored outfit is the base, whoever dressed
  her.
- The user's side follows hers only when she is naked.
- 半裸 from an act before is not half undone: it names no garment.
- The walk stops after three acts.
- Her stored outfit's age is counted at the asking message.
- Nothing known stays nothing known through an act that kept clothes on.

## 8. Sequencing

The code PR into `dev`, its squash commit carrying `Fixes #656`. The docs PR
after it merges.
