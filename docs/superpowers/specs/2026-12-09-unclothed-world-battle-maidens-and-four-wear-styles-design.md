# A world without clothes, the battle maidens' world and four outfits to ask for — Design

- **Date:** 2026-12-09
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive (two
  `setting` values, four `ask_wear` styles). No new route, frame, action,
  event kind or config key. No prompt in the example configs changes.
- **Owner:** enriquephl (sole dev)
- **Release:** the one after v2.11.2.
- **Builds on:** `2026-12-09-card-v1-6-1-design.md` (the worlds and their
  lists), `2026-12-01-ask-wear-design.md` and
  `2026-12-04-ask-wear-more-styles-design.md` (styles and groups),
  `2026-11-28-wardrobe-steward-design.md`,
  `2026-12-05-fkk-and-thrill-moves-design.md` (the engine's naked line),
  `2026-12-05-fkk-half-undress-wording-design.md` (a line written over the
  outfit), `2026-11-28-dance-styles-design.md` (the taste roll),
  `2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md` §8
  (the coat).

## 1. Intent

Two worlds whose people relate to clothes differently from ours, and four
more outfits the user can ask her to put on.

- In `unclothed` no one has ever worn anything: she is naked in every
  picture and every reply, and nothing about clothes can be asked of her.
- In `battle_maidens` the fighters do not mind being seen: she takes to the
  naturism group readily, and a fight tears her clothes.

**Goals.** The two worlds (§2, §3); four `ask_wear` styles (§4).

**Non-goals.**

- No change to any world of card 1.6.1, nor to `modern` and `fantasy`.
- No new sentence in the reply prompt for either world; the scene line
  names the world, as for every world.
- No reading of either world by the judge, beyond the lines it already
  receives.
- No migration of stored outfits.

**Anti-goal.** A persona in any other world gets byte-for-byte the
prompts, pictures, rolls and refusals she gets today.

## 2. `unclothed`

### 2.1 The value

`setting: "unclothed"`. Scene line: 世界：没有衣服存在的纪元.

Its list of the world-bound kinds is the modern one without
`saw_clothes`. Two more kinds become world-bound: `strip` and `streaking`
fit every world but `unclothed`. So in `unclothed` the three life events
about clothes (`strip`, `streaking`, `saw_clothes`) are never drawn.

### 2.2 What she wears

Nothing, everywhere:

- **Every picture** — a 1:1 turn, a group turn, an event message — reads
  `什么都没穿` as the engine's line. The engine's line wins, as it does
  today, over the caller's `outfit`, the judge's `clothing`, an accepted
  `ask_wear` and the steward.
- **The wardrobe steward** is never asked: the engine's line is set on
  every turn.
- **Every reply** that carries `此刻的穿着` says `什么都没穿`, the
  proactive and group replies included.
- **No engine-dressed line applies:** no swimsuit ladder, towel, sauna
  ladder, coat, half undress, or kept outfit. A passion act's
  `remain_clothing` has nothing to keep.
- **Scene state** stores no outfit, as for every engine line today.

### 2.3 What the user cannot ask

Refused before the judge, at no cost, as a together action her world
lacks is refused (`world_ruled_out`):

- `ask_wear`, any style;
- `strip` and `ask_strip`;
- a `gift` of `kind: clothing`.

The judge's `[用户动作]` line ends with the outcome, as for every rule
that refuses before the judge.

### 2.4 The naturism group

The `naturism` key does not read a naturism-group action in this world:
the taste roll makes none for it, and the judge decides. A together action
and its naked twin both show her naked. The user's `fkk` changes nothing.

### 2.5 What stays

Her trait sentences (`decorum`, `underwear`, `fear_cold`, …), the card's
`wardrobe` and `[你的衣柜]` are the card's to state; the engine leaves
them as written.

## 3. `battle_maidens`

### 3.1 The value

`setting: "battle_maidens"`. Scene line: 世界：美斗士的大陆，斗士们不怕裸体.
No world takes the name of a franchise. Its list of the world-bound kinds
is `fantasy`'s: `on_the_road`, `on_a_carriage`, `fighting_together`.

### 3.2 She takes to the naturism group

Where the taste roll reads `naturism` (every naturism-group together
action, an `ask_wear` of a Nude-group style), a card whose `naturism` is
`neutral` or absent reads as `love` in this world: she accepts two times in
three before the judge. `love` stays `love`; `dislike` stays `dislike`.
Every rule that refuses before the judge still comes first, and her fears
lower the taste as they do today.

### 3.3 A fight tears her clothes

While `fighting_together` is under way, and on the turn that starts it,
her clothing line in the picture and in the reply is the line she would
otherwise wear, with `，在战斗中被撕破了大半` after it. With no line at all
it reads `衣服在战斗中被撕破了大半`. The line is written over the outfit as
the half undress is: the stored outfit is the untorn one.

## 4. Four `ask_wear` styles

| style | words | group |
|---|---|---|
| `nurse` | 护士服 | general |
| `nun` | 修女服 | general |
| `monk` | 和尚服 | general |
| `naked_apron` | 裸体围裙 | naturism (`Nude`) |

Each has every rule of its group: the general ones are the judge's, the
naked apron is read by the `naturism` taste. None is kept into the water,
and none has an engine line: with the steward on, the steward dresses her
from the ask; without it she wears the style's words. The `underwear` key
reads none of them.

## 5. Approaches

1. **Read the world where each line is decided** (chosen). The engine's
   line already wins over every other source, so setting it on every turn
   covers pictures, replies and the steward at once; the refusals join
   `world_ruled_out`, which already refuses at no cost.
2. **A card key `unclothed: true` instead of a world**: rejected. The owner
   asked for an era; a key would also need a world beside it.
3. **Dress the `unclothed` persona through the composer prompt alone**:
   rejected. The composer reads `[此刻穿着]`; a dressed line would win.

## 6. Rulings

**Owner's:** both worlds and their names; `unclothed` naked in every
picture and reply, no steward, no coat, the clothing actions refused at no
cost, the naturism group not rolled, `strip` / `streaking` / `saw_clothes`
never drawn, its list the modern one without `saw_clothes`;
`battle_maidens` on `fantasy`'s list, an unset or neutral `naturism` read
as `love`, a fight tearing her clothes; the four styles, the naked apron in
the naturism group and dressed by the steward.

**Engine's calls** (open to overturn): the key names `unclothed`,
`battle_maidens`, `nurse`, `nun`, `monk`, `naked_apron`; both scene lines;
the torn-clothes words and their reaching the reply as well as the
picture; `fkk` doing nothing in `unclothed`; the card's clothing keys left
as written; `gift` of clothing refused and `give` untouched (no give item
is clothing).

## 7. Left to the builder

- Where "her world has no clothes" is read once per turn so that every
  entrance (1:1, group, event, proactive) sets the engine's line.
- How `strip` and `streaking` become world-bound without a second list
  beside `WORLD_BOUND`.
- How the torn line is applied over the line `worn` and `reply_outfit`
  choose, beside `shown_clothing`'s half undress.

## 8. Known and accepted

- A `fkk` half undress on a naked apron writes 裸体围裙，解开了一半.
- In `unclothed` her sentences may say she minds decorum or underwear; the
  card states what it states.
- In `battle_maidens` a picture of a fight shows torn clothes even when the
  steward dressed her for something else that day.

## 9. Tests

- `unclothed`: its list; `strip`, `streaking`, `saw_clothes` never drawn;
  every other world still draws `strip` and `streaking` as today; the
  engine line `什么都没穿` on a 1:1, a group and an event picture, with the
  caller's `outfit`, the judge's `clothing`, an accepted water event and
  `fear_cold` all present; the steward never called; the reply's
  `此刻的穿着`; the four refusals free; no naturism roll.
- `battle_maidens`: its list; the naturism roll for neutral, absent, love
  and dislike; the torn line in the picture and the reply, with and
  without a base line; the stored outfit untorn; no tear in another world.
- The four styles: wire names, words, groups; the naked apron's naturism
  roll; no engine line.
- Every other world byte-identical.

## 10. Delivery

One code PR into `dev`, then a docs PR (the card page's `setting` and
`ask_wear` lists, life-events-needs, api-reference, model-config where
the steward is described). A web-side issue covers the two worlds and the
four styles.
