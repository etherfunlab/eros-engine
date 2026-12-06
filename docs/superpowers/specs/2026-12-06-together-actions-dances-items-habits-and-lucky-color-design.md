# Seven together actions, thirteen dances, give items, two habit keys and a lucky colour — Design

- **Date:** 2026-12-06
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive (seven
  together action types and the seven event kinds they place, thirteen
  dance styles, eight give items, three `ask_wear` styles, card
  `spec_version` `"1.4"` with three keys) and one removal (`give` no longer takes `cash`). No new route,
  frame or config key.
- **Owner:** enriquephl (sole dev)
- **Release:** v2.10.2
- **Builds on:** `2026-11-27-together-action-groups-design.md` (groups),
  `2026-12-05-fkk-and-thrill-moves-design.md` (the thrill group, `fkk`),
  `2026-11-27-swim-outfit-ladder-and-fish-together-design.md` (the swim
  ladder), `2026-11-23-twelve-together-actions-and-propose-design.md` §5
  (habit actions), `2026-11-28-dance-styles-design.md` (dance styles, the
  taste keys), `2026-11-28-dessert-soup-taste-habits-mean-and-drowsy-tones-
  design.md` (habit keys, `diet`), `2026-11-28-wardrobe-steward-design.md`.

## 1. Intent

More of what the product already has: more things to do together, more
dances to name, more things to hand over, two more cravings, and one new
fact about her, her lucky colour, which she knows and dresses by. Every
piece extends an existing table; nothing here is a new mechanism.

**Non-goals.** No new rule on dance styles (they stay wording). No
`soda` item: `soft_drink` is it. No habit key for dancing: the `dance`
taste key is it. No naturism twin for any of the seven actions.

**Anti-goal.** A stored `give` of `cash` must keep reading as what it was:
history, memory and audits may not lose or misread old rows.

## 2. Seven together actions

Each is an existing action under another name: it has every rule of the
action it mirrors, except what the last column says.

| action | event | words (action / event) | group | mirrors | except |
|---|---|---|---|---|---|
| `disco_together` | `disco_together` | 想和你一起去蹦迪 / 和对方一起蹦迪 | thrill | `adventure_together` | fits only `modern` |
| `rock_climb_together` | `rock_climbing_together` | 想和你一起攀岩 / 和对方一起攀岩 | thrill | `ski_together` | no naturism twin |
| `mushroom_together` | `eating_mushrooms_together` | 想和你一起吃迷幻蘑菇 / 和对方一起吃迷幻蘑菇 | thrill | `adventure_together` | — |
| `sunbathe_together` | `sunbathing_together` | 想和你一起晒日光浴 / 和对方一起晒日光浴 | general | `swim_together` | not a water kind; no naturism twin |
| `view_house_together` | `house_viewing_together` | 想和你一起去看房 / 和对方一起看房 | general | `walk_together` | fits only `modern` |
| `hotpot_together` | `eating_hotpot_together` | 想和你一起吃火锅 / 和对方一起吃火锅 | general | `drink_together` | its habit key is `hotpot`, what she takes is a dish (§2.2) |
| `high_speed_rail_together` | `on_high_speed_rail_together` | 想和你一起坐高铁 / 和对方一起坐高铁 | general | `walk_together` | two to three hours; fits only `modern` |

No payload on any of them. Each places its event on accept and shows her
picture, as every together action does.

### 2.1 What mirroring gives each

- **Disco, mushrooms** (as an adventure): the thrill group, so read by the
  `risky` taste key and a refusal drops bond; two to three hours.
  `mushroom_together` is not a habit action: it hands her nothing, reads
  no habit key, moves no need and leaves no lingering effect.
- **Rock climbing** (as a ski): the thrill group; two to three hours. It
  has no naked version, so it is the clothed counterpart of nothing.
- **Sunbathing** (as a swim): one hour; she wears the swimsuit of the swim
  ladder wherever a swim does (picture, clothing line, the virginity
  rung), and a swimsuit or a towel she was asked into (`ask_wear`) is kept
  into it; a refusal drops chemistry. It is **not** wet: her period does
  not roll on it and she does not hold back her bath and sleep asks.
- **House viewing, high-speed rail** (as a walk): general group, no
  clothing rule, a refusal drops chemistry. The walk lasts an hour; the
  train ride lasts two to three, in the category every two-to-three-hour
  together kind has.
- **Hot pot** (as a drink together): one hour, general group, a refusal
  drops chemistry, and a habit action (§2.2).

**World.** `disco_together`, `house_viewing_together` and
`on_high_speed_rail_together` fit only `modern`: a `fantasy` persona
refuses the action before the judge and nothing drops, as she does a
`cycle_together`. The other four fit both worlds.

**`fkk`.** None of the seven has a naturism counterpart, so the existing
rule applies unchanged: with `fkk` both are bare, whatever the pair.

### 2.2 Hot pot as a habit action

`hotpot_together` is to the `hotpot` key what `drink_together` is to
`alcoholic`:

- **The habit roll** is made on it when `hotpot` is explicitly `false` or
  `diet` is `true`, with the same odds and at the same point as the give
  roll. `gluttony` does not read it.
- **Accepted,** it counts as a give of one `cuisine`, exactly as a
  `smoke_together` counts as one `cigarette`: her needs move as an
  accepted dish moves them, and it lingers as one unnamed dish, in the
  prompt (「1 道菜」) and on the wire (`body_state` and the effects route
  show `{"item":"cuisine","quantity":1}`). Nothing marks the effect as
  hot pot.

## 3. Thirteen dance styles

Added to the styles an `ask_dancing`, a `dance_together` and a
`dance_naked_together` may name. Wording only, as every style.

| style | words |
|---|---|
| `disco` | 迪斯科 |
| `street` | 街舞 |
| `breaking` | 霹雳舞 |
| `popping` | 机械舞 |
| `locking` | 锁舞 |
| `waacking` | 甩手舞 |
| `voguing` | Voguing |
| `krump` | 狂派舞 |
| `shuffle` | 曳步舞 |
| `hula` | 夏威夷草裙舞 |
| `turkish` | 土耳其舞 |
| `taike` | 台客舞 |
| `belly` | 埃及肚皮舞 |

`pole`, `arabic`, `hiphop` and `flamenco` (弗拉明戈, which is also
弗拉明格) exist and stay as they are. `custom` stays last. Thirty-six named
styles and `custom`.

## 4. Give items and outfits

### 4.1 Seven valuables

| item | unit, word |
|---|---|
| `bicycle` | 辆, 单车 |
| `sports_car` | 辆, 跑车 |
| `off_road_vehicle` | 辆, 越野车 |
| `truck` | 辆, 货车 |
| `necklace` | 条, 项链 |
| `handbag` | 个, 皮包 |
| `book` | 本, 书 |

Valuables as the existing ones: no curve, no need move, no habit key.
`car`, `motorcycle` and `jewelry` stay.

### 4.2 One consumable: `ice_treat`

Anything frozen and sweet: a cone, shaved ice, a tub, an ice pop. The
client says which in `name`.

- Unit and word: 份, 冰品.
- Curve: `dessert`'s. Need move: `dessert`'s.
- Effect words, levels 1 to 4: 嘴里还凉丝丝的 / 吃得挺凉快 / 凉得正舒服 /
  冰得头疼.
- Habit key: `ice` (§5). `diet: true` rolls on it, as on a dessert.

### 4.3 `cash` is removed

Handing over cash and a `tip` were the same act; `tip` stays.

- A `give` of `cash` is rejected before the stream opens: a 422 with the
  `unprocessable` JSON body, as any invalid action is.
- A stored `give` of `cash` still reads as before, everywhere a stored
  action is read: prompts, dreaming, audits, and the history routes, which
  keep returning `{"type":"give","item":"cash",…}`.
- The history routes parse a stored action through the request type, so
  the core item and the shared `item` enum both keep `cash`; the rejection
  is made where the request action is converted, not by the enum. The
  published schema therefore still lists `cash`; its description says it
  is returned for old rows and refused on a request. The request and
  response enums are not split.

### 4.4 Three `ask_wear` styles

| style | words | group |
|---|---|---|
| `leaves` | 树叶做的衣服 | naturism |
| `ninja` | 忍者服 | general |
| `samurai` | 日本武士服 | general |

`leaves` covers about as much as `towel`, so it has the naturism group's
rules: read by the `naturism` key, an `emotional` reply, a refusal drops
chemistry. None is kept into the water. `custom` stays last.

## 5. Two habit keys: `hotpot` and `ice`

Booleans in `art_metadata`, habits in full, as `sugar` is:

- Each counts toward how fast her craving builds (ten habits now).
- With craving high, a `true` key may be the one thing named:
  很想吃顿火锅 / 很想吃点冰的.
- Explicit `false` makes the habit roll on its thing: `hotpot` on a
  `hotpot_together`, `ice` on a give of `ice_treat`.
- Neither lets life events draw anything.

## 6. Card v1.4 and `lucky_color`

`spec_version` `"1.4"` is accepted beside the earlier ones; every version
reads every key, as before. v1.4 adds `hotpot`, `ice` and `lucky_color`.

`lucky_color`: a string, free text (红色, 薄荷绿). Trimmed; empty or of
the wrong shape reads as absent. The engine does not parse it. It is read
in two places:

- **The reply prompt.** One sentence beside her identity sentence, in the
  per-genome stable prefix: 「你的幸运色是{lucky_color}。」 Absent, no
  sentence, and the prompt is byte for byte what it was. Every reply
  prompt that has the identity sentence carries it: 1:1, group, proactive
  and BYOC. The voice prompt has no identity sentence and reads no card
  key but `system_prompt`; it stays as it is.
- **The wardrobe steward.** A `[幸运色]` section right after `[穿搭设定]`,
  present only when the key is; absent, the payload is byte for byte what
  it was. The picture's audit (`inputs.wardrobe`) records `lucky_color`
  when the section was sent. The example config's steward prompt gains
  one sentence: she favours this colour, so pick it for a garment or an
  accessory when it suits the moment, not every time.

Not read by the judge, the picture composer, the scene tasks or life
events.

## 7. Approaches

1. **Extend the tables, each new action mirroring an existing one**
   (chosen). The model already carries every rule these need; the tests
   pin each new kind to its mirror, property by property.
2. **A data-driven action table** (kinds and their properties in config):
   rejected. It replaces forty working match arms to save seven, and moves
   compile-checked exhaustiveness to runtime.
3. **Hot pot and the ice treat as `name`d gives of existing items**
   (`cuisine`, `dessert`) with no new key: rejected. The owner asked for
   the two cravings as habits of their own, and a key needs a thing to
   roll on.

For `cash`: dropping the core item too would make stored rows unreadable
(the anti-goal); mapping stored cash to a `tip` would invent an amount.

## 8. Rulings

**Owner's:** the seven actions and their groups; mushrooms in the thrill
group; the dance list, with eight street styles beside `hiphop`;
`soft_drink` unchanged; no dance habit; the six valuables, `cash` out;
the ice treat; the book; the `leaves`, `ninja` and `samurai` outfits; the
`hotpot` and `ice` keys; card 1.4; the lucky colour read by both the reply
prompt and the steward.

**Engine's calls** (open to overturn): every name and wording above; the
mirrors and durations of §2; the three `modern`-only actions; mushrooms
reading `risky` alone; sunbathing dressed as a swim but dry, and a
swimsuit or towel she changed into kept into it; the book a valuable;
`leaves` in the naturism group, `ninja` and `samurai` general, and their
words; no second flamenco; hot pot
taken and lingering as one unnamed dish; `diet` rolling on hot pot and on
an ice treat; the ice treat's unit, curve and effect words; stored `cash`
kept readable, the one shared `item` enum still listing it, the rejection
as a 422 JSON body; the lucky-colour sentence, the `[幸运色]` section,
both absent when the key is, the audit field, and the voice prompt left
without it.

## 9. Left to the builder

- How the habit roll reads `hotpot` rather than `gluttony` for a
  `hotpot_together` while everything else reads it as one `cuisine`.
- Where in the persona section the lucky-colour sentence sits, within the
  stable prefix.
- Every exhaustive match, list and DTO a new kind, action, style or item
  must join; the compiler and the mirror tests find them.

## 10. Tests

- Each new kind and action against its mirror, property by property, with
  the stated exceptions asserted the other way.
- The three `modern`-only actions refused for `fantasy` at no cost.
- `hotpot_together`: the roll on `hotpot: false` and on `diet: true`, not
  on `gluttony: false`; needs and lingering effect as one `cuisine`.
- Every new style and item round-trips its wire name; phrases for the new
  items; `ice_treat` rolls under `ice: false` and under `diet`.
- A `give` of `cash` is rejected at the request with the 422 JSON body; a
  stored one still renders in the prompts and still comes back from the
  history routes.
- Habit count and craving words with the two new keys.
- Card `"1.4"` accepted, `"1.5"` rejected.
- `lucky_color`: present, absent, wrong shape, in the reply prompt and in
  the steward payload and audit; both byte-identical without the key; the
  voice prompt unchanged with it.

## 11. Delivery

One code PR into `dev`, then a docs PR (`docs/` reference pages in every
language they exist in, `docs/eros-character/eros-character-v1.4.md`, a migrating guide
`docs/migrating/v2-10-2-*.md` that leads with the `cash` removal, the
example config). A web-side issue covers the client: stop sending `cash`
before the image goes up, the new actions, styles, items and card keys,
and the steward prompt sentence.
