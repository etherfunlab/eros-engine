# `ask_wear_accessory`, four worlds removed, and character card 1.7.1 — design

Release: v3.0.1.

## 1. Intent

- **An accessory is not an outfit.** `ask_wear` changes what she has on. The user also wants to
  ask her to put one thing on over it: a mask, a necklace, earrings, lipstick. Her clothes stay.
- **Four worlds say nothing the list cannot already say.** `edo` and `late_qing` can be written
  with another world and the card's text; `great_leap` repeats `communist_utopia` or `upheaval`;
  `war_torn` repeats `wartime_spy`. The principle is the one of v3.0: a world that the others and
  the card's text can say is not a key.
- **The card's version follows its world list.** A list of eighty-five worlds is card 1.7.1.

## 2. Goals, non-goals, anti-goals

Goals:

- a new action, `ask_wear_accessory`, with four accessories;
- an accepted accessory is in the turn's picture and its reply, over what she already wears, and
  stays with that outfit for as long as the outfit itself is carried;
- `edo`, `great_leap`, `late_qing` and `war_torn` are gone from the world list;
- `spec_version` `"1.7.1"` is accepted, and the card's document is `eros-character-v1.7.1.md`.

Non-goals:

- taking an accessory off, a custom accessory, more than these four;
- a card key, a taste key, a threshold or a world rule for accessories;
- an alias for a removed world;
- any storage of accessories apart from her clothing line.

Anti-goals:

- an accessory turn that changes her clothes;
- a second record of what she wears beside the picture's audit row and the scene state.

## 3. Approaches

**The request.** Two shapes were considered.

| | Shape | Trade-off |
|---|---|---|
| A | a new action, `ask_wear_accessory` | one more action for a client to know; `ask_wear`'s `style` keeps one meaning, "change into" |
| B | four more `style` values of `ask_wear` | nothing new for a client; `style` would mean "change into" for some values and "add" for others, `inputs.wear` would be overwritten by an accessory, and every rule that reads `wear` (the outfit kept into the water, the `topless` line) would need an exception |

Chosen: **A**.

**How long an accessory lasts.** Three were considered.

| | Behaviour | Trade-off |
|---|---|---|
| A | it is written into her clothing line and goes wherever that line goes | no new storage; lasts exactly as long as the outfit; a change of outfit does not promise to keep it |
| B | it is in the one picture and forgotten | simplest; the next picture has lost it |
| C | accessories are stored apart from the outfit and survive a change of clothes | needs a table or a column and a way to take one off; a second record of what she wears |

Chosen: **A**, as `topless` already layers over her last outfit.

## 4. `ask_wear_accessory`

### 4.1 The request

```json
{ "type": "ask_wear_accessory", "accessory": "necklace" }
```

| `accessory` | What it is | Worn phrase | Verb |
|---|---|---|---|
| `mask` | 口罩 | 戴着口罩 | 戴上 |
| `necklace` | 项链 | 戴着项链 | 戴上 |
| `earrings` | 耳环 | 戴着耳环 | 戴上 |
| `lipstick` | 口红 | 涂着口红 | 涂上 |

- `accessory` is required for this action and refused (422) on any other. An unknown value is
  422. The field is new: `action.item` is the item of a `give` and has its own values.
- `style`, `name` and `fkk` are refused with it, by the rules that already refuse them on an
  action they do not belong to.
- An `outfit` on the same request is 422, as with `ask_wear`.
- Core: `UserAction::AskWearAccessory { accessory: Accessory }`, and an `Accessory` enum with
  `ALL`, `as_str`, `parse` and the three words above.
- It is accepted wherever `ask_wear` is, a group chat included, and history returns it as it
  returns any action.

### 4.2 The judge

- Group: general. No threshold, no taste key, no reading of the pair's compatibility, no world
  rule. A world that rules out kinds of clothes does not refuse an accessory.
- It places no event and is not a give: she needs to own nothing, and no item row is written.
- The action's line: 想让你戴上口罩 / 想让你戴上项链 / 想让你戴上耳环 / 想让你涂上口红.
- Its outcomes: （accept：戴上；refuse：不戴）, for `lipstick` （accept：涂上；refuse：不涂）. A
  refusal the engine has decided reads ，这次你不会答应.
- Refused, it costs what a general-group `ask_wear` costs.
- Accepted with an image executor, the turn shows her picture, as an accepted `ask_wear` does.

### 4.3 How the turn is dressed

On an accepted `ask_wear_accessory`, with or without a picture, her clothing is a **base** and the
accessory's worn phrase after it.

The base is the first of these that has a value:

1. the engine's clothing for the turn, as any turn computes it: a world without clothes, a
   passion act, the water or a naked event, with its coat;
2. her stored outfit inside the 45-minute window, when it is not blank, whoever dressed her;
3. the plan's clothing;
4. the steward's answer, on a turn that reaches the steward as any picture turn does.

The line is `{base}，{phrase}`: 女仆装，戴着项链. A base that already has the phrase is left as it
is. Without a base no clothing line is written for the accessory, and the slot is whatever it
would be on any turn.

- The stored outfit comes before the plan and the steward so that her clothes do not change on
  this turn.
- A half undress and a torn line apply over the whole line, as on any turn.
- The turn is not the `ask_wear` branch: the foreground keeps its `fkk` note, and `[最近场景]` is
  sent as on any turn.
- `[此刻状态]`, for the composer and the steward, gains 刚戴上对方想看的项链，正在给对方看 after
  what she is doing (刚涂上对方想看的口红 for `lipstick`); alone when she is doing nothing.
- The steward's payload has no `[对方想让她换上]` on this turn.

### 4.4 What is recorded, and what later turns read

The picture's audit row:

- `inputs.clothing`: the line with the phrase;
- `inputs.clothing_source`: who dressed the base; the stored outfit's own source when the base is
  the stored outfit;
- `inputs.wear`: the stored outfit's `wear` when the base is the stored outfit, absent otherwise;
- `inputs.accessory`: the accessory's wire name. New key.

The scene state's outfit is written with the same three values whenever the base is the stored
outfit, and otherwise by the rule that already decides it (a slot the plan or the steward
filled). The engine's clothing for an event is never stored, so an accessory put on in the water,
in a naked event, during a passion act or in a world without clothes is in that turn's picture
and reply and no later one. A turn without a picture stores nothing, as with `ask_wear`.

Later turns read nothing new:

- the steward's `[上次穿着]`, the outfit a reply carries, and the outfit kept into the water read
  the stored line, which now ends with the phrase;
- `wear` is unchanged by an accessory, so a swimsuit with a necklace is still a swimsuit;
- a second accessory is appended: 女仆装，戴着项链，戴着耳环;
- an `ask_wear` replaces the outfit, and the phrase goes with the line it replaced unless the
  steward writes it again.

## 5. Four worlds removed

`edo`, `great_leap`, `late_qing` and `war_torn` leave `Setting`: its list, its class, the kinds
it adds and removes, its parse and its scene line. Eighty-five worlds remain: sixty-six places and
nineteen premises.

A key that went is an unknown key, as in v3.0: alone it reads as `modern`, in an array it is
dropped and the others stand. No alias.

What a card writes instead:

| Key | Write instead |
|---|---|
| `edo` | `ancient`, and the shogunate in the card's text; `renaissance` has the list `edo` had |
| `late_qing` | `upheaval`, and the dynasty's last years in the card's text; `industrial_revolution` has the list `late_qing` had |
| `great_leap` | `communist_utopia` or `upheaval`, and the years in the card's text |
| `war_torn` | `wartime_spy`, and the war in the card's text; it has `war_torn`'s list without `on_a_carriage` |

Tests that use one of the four as an example take a remaining world that keeps what the test
shows; no assertion is weakened.

## 6. Character card 1.7.1

- `spec_version` `"1.7.1"` is accepted beside every earlier value, and every earlier card is read
  the same way.
- No field is added or changed. The card differs from 1.7 by its world list alone.
- `docs/eros-character/eros-character-v1.7.1.md` is the card's document; the documents that link
  to the card link to it, and the earlier card documents point at it as they pointed at 1.7.

## 7. Documents

In a pull request of their own, after the code:

- the card document (§6);
- `api-reference` (the action, the `accessory` field, the 422s; the number of worlds);
- `life-events-needs` (the action among the asks; the worlds' tables and lists; the examples that
  use a removed key);
- `llm-audit` (`inputs.accessory`);
- `byoc`, `group-chat` and `affinity-model` where they list actions or what a picture row holds;
- `docs/migrating/v3-0-1-…md`, English only: the new action, the four keys with the table of §5,
  card 1.7.1, and for crate users `UserAction::AskWearAccessory`, `Accessory` and the four
  `Setting` variants that went;
- `docs/migrating/v3-0-0-the-world-list.md`: the rows and examples that name a removed key are
  re-pointed (`late_qing` for Victorian Hong Kong to `industrial_revolution`, `war_torn` for the
  Balkan powder keg to `upheaval`, `edo` among the examples of an era), and the v3.0.1 note says so.

`openapi.json` is regenerated with the code.

## 8. Left to the builder

- where the base of §4.3 is computed and how the stored outfit's source and `wear` reach the
  audit row and the scene state;
- the exact test for "the base already has the phrase";
- which remaining world replaces a removed one in each test and each documented example;
- the 422 messages.

## 9. Decided by the user, and calls made in this design

Decided by the user: a new action rather than `ask_wear` styles; the accessory is layered on her
current clothing and goes with that outfit; the four accessories; the four worlds and why each
goes; card 1.7.1.

Calls made here, open to change: the field name `accessory` and the four wire names; every
Chinese word and phrase of §4; the general group, no threshold, and the refusal's cost; 422 with
`outfit`; the order of the base's four sources; that `[最近场景]` and the `fkk` note are left as
on any turn; `inputs.accessory`; no alias for a removed world; the "write instead" column of §5
beyond what the user named, and the two re-pointed rows of the v3.0.0 note.

Known and accepted: an accessory put on while the engine dresses her for an event lasts one
turn; a turn without a picture stores nothing; `topless` over a line with an accessory reads
下半身还是原来的：女仆装，戴着项链; a mask and lipstick can both be in one line.
