# `ask_wear`: asking her to change clothes — Design

- **Date:** 2026-12-01
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change, additive: one action
  type (`ask_wear`) with an optional `style` and, for `custom`, a `name`.
  The event rows of five together kinds now point at the user's message
  that placed them, so the event routes return a `message_id` where they
  returned none (§10).
  Audit, additive: one key in `chat_images_events.inputs` (`wear`). Crate
  API: `TogetherGroup` is renamed and shared (§5). Behaviour change for a
  deployment that never sends the action: §11. No new route, frame,
  event kind, config key or card key.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-11-28-wardrobe-steward-design.md` (who dresses her
  in a picture, the picture's audit row read back, the 45-minute window),
  `2026-11-28-dance-styles-design.md` (a `style` enum plus `custom` and
  `name` on an action; the taste keys),
  `2026-11-27-together-action-groups-design.md` (the groups, water),
  `2026-11-27-passion-group-design.md` (the passion group's gate),
  `2026-11-27-swim-outfit-ladder-and-fish-together-design.md` §4 (the swim
  ladder), `2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-custom-together-design.md`
  §5 (the towel), `2026-11-28-ask-strip-design.md` (an ask that changes
  what she wears in the turn's picture),
  `2026-10-12-persona-items-and-gift-design.md` §5–§6 (the named `outfit`).

## 1. Intent

The user can ask her to change into something: loungewear, a maid outfit,
a swimsuit, a towel, or clothes in the user's own words. She decides, as
with any ask. When she agrees, the turn shows her picture in it, and the
wardrobe steward is the one who writes what exactly she has on.

This is not the request's `outfit`. `outfit` is the caller saying what she
wears, without asking her; `ask_wear` is the user asking, and the judge
answering.

And what she changed into carries into the water: in a swimsuit or a
towel she asked for, a swim or a hot spring the user starts next is
pictured in that same swimsuit or towel, for as long as it lasts.

## 2. Goals, non-goals, anti-goals

**Goals.**

- An action `ask_wear` with an optional `style`: one of the 21 of §4, or
  `custom` with a `name`. *(Owner's rulings: the action, the list, the
  request shaped as a dance style's.)*
- Each style belongs to one of the groups the together actions have, and
  what the engine does with the ask follows from the group (§5).
  *(Owner's ruling.)*
- Accepted, the turn shows her picture, dressed for the ask: by the swim
  ladder for `swimsuit`, by the engine's towel line for `towel`, by the
  wardrobe steward for every other style, and by the style's own words
  where there is no steward (§8). *(Owner's rulings.)*
- `topless` is worn over what she already has on: asked after another
  `ask_wear`, she is bare above the waist and keeps the lower half of what
  she changed into. Any gender. *(Owner's ruling.)*
- What an accepted `ask_wear` dressed her in is what she is wearing for the
  45 minutes after that picture: later reply prompts carry it (§9).
- A general wet together event started inside those 45 minutes is pictured
  in what she changed into, for the whole event, for the pairs of §10.
  *(Owner's ruling.)*

**Non-goals.**

- A rule on a style beyond its group: no style is gated on the persona's
  world, species or gender.
- An event. `ask_wear` places none, as `ask_dancing` and `ask_strip` place
  none.
- A stored "what she is wearing now". The picture's audit row carries it,
  as it carries the steward's answer.
- Wearing without a picture. An accepted `ask_wear` on a turn that draws
  nothing changes her reply and nothing after it.
- A change to the named `outfit`, to `strip` or `ask_strip`, to the swim
  ladder's rows, to what any together event wears when she did not change
  first.
- Her own asks to change, a style on a group turn, or `ask_wear` on the
  image-edit route: user actions are a 1:1 turn's.
- A bypass of the passion gate (`ignore_orientation`) on `ask_wear`.

**Anti-goals.**

- A second list of the styles, of their words, or of their groups: one
  enum in `eros-engine-core`, beside the dance styles.
- A second group type for outfits, or a hand-kept list of "the ask_wear
  styles that behave like a naturism action": the group is the one type
  the together actions use, and the rules that read an action's group read
  it for both.
- A user-written name reaching a prompt unquoted.
- An inherited outfit that differs from the picture she changed in: the
  line is read back, not written again.

## 3. Approaches

**Where "what she changed into" lives.**

1. **The picture's audit row** *(taken; owner's pick)*. The row of the
   picture she changed in already holds the clothing slot as sent and who
   wrote it; it gains the style (`inputs.wear`). The inheritance reads the
   newest picture in the 45 minutes before the user message that started
   the together event, and uses that row's clothing for every picture of
   the event. No table, no column, the wardrobe steward's own carrier, and
   one row answers for the whole event however long it lasts. Cost: a
   change on a turn that drew no picture is not worn.
2. An event row (`wearing`). Holds without a picture and shows in the
   event routes. Rejected: the steward's design rules out a stored current
   outfit, an event has a foreground and would end the incident under way,
   and the exact clothing line would still need a home.
3. The action on the user's message only. Nothing new is recorded.
   Rejected: it knows the style but not the line, so the inherited picture
   would be dressed again and could differ (the ladder's first rung is a
   coin; the steward answers afresh).

**Who dresses her.** The steward is the owner's ruling. Writing the
style's words into the plan's clothing on every accept, as a named
`outfit` does, was the smaller build and is what happens where the steward
is off; with the steward on it would skip the task whose job this is.

## 4. The styles

| `style` | words | group |
|---|---|---|
| `home` | 家居服 | general |
| `casual` | 休闲服 | general |
| `sportswear` | 运动服 | general |
| `work_uniform` | 工作制服 | general |
| `underwear` | 内衣 | naturism |
| `lingerie` | 性感内衣 | passion |
| `swimsuit` | 泳衣 | general |
| `formal` | 正装 | general |
| `gown` | 礼服 | general |
| `military` | 军服 | general |
| `favorite` | 你最喜欢的那身衣服 | general |
| `folk` | 民族服装 | general |
| `summer` | 夏装（热裤、短裤这类） | general |
| `winter` | 冬装 | general |
| `maid` | 女仆装 | general |
| `kimono` | 和服 | general |
| `qipao` | 旗袍 | general |
| `hawaiian` | 夏威夷衫 | general |
| `towel` | 浴巾 | naturism |
| `bathrobe` | 浴袍 | general |
| `topless` | 上空 | thrill |
| `custom` | 「{name}」 | general |

*(Owner's rulings: the list; `underwear` and `towel` naturism, `lingerie`
passion, `topless` thrill, the rest general. Engine's calls: the keys and
the words.)*

`topless` is not an outfit of its own but a way of wearing the one she has
on (§8): it is meant to follow another `ask_wear`.

## 5. The groups

`TogetherGroup` becomes the group of an action, not only of a together
action: one type in `eros-engine-core` (`ActionGroup`; the variants keep
their names), read from a together action's kind and from an `ask_wear`'s
style. An `ask_wear` without a style is general. *(Owner's ruling: copy
the together groups and extract a shared type.)*

The rules that read **an action's** group read it for `ask_wear` as for a
together action:

| group | on `ask_wear` |
|---|---|
| general | the judge decides |
| naturism | no romance gate; the `naturism` taste key rolls before the judge (love: 2 in 3 accept; dislike: 2 in 3 refuse); her reply is in the `emotional` tone, accepted or refused |
| thrill | the `risky` taste key rolls before the judge, the same way; a refusal drops bond |
| passion | refused before the judge for a pair that is not romance-compatible, always; her reply is in the `emotional` tone |

A refused `ask_wear` drops one tier of one line, whichever rule refused
it: bond in the thrill group, as a refused thrill together action does;
chemistry in every other, as a refused `ask_dancing` does.

The rules that read **an event kind's** group (the chemistry-drop end, the
held asks, the story director's kept-out list, nothing on in the picture)
do not concern `ask_wear`: it places no kind. The `dance` key reads no
`ask_wear`. `topless` has no romance gate, no gender rule and no
`emotional` tone: it is a thrill action and nothing more. `ask_wear` is not a passion-attribute gesture: an
accepted one is not an `erotic` moment.

*(Engine's calls: chemistry as the refusal line outside the thrill group;
no bypass of the passion gate; no `erotic` moment.)*

## 6. The request

```json
{ "type": "ask_wear", "style": "maid" }
{ "type": "ask_wear", "style": "custom", "name": "白衬衫配百褶裙" }
{ "type": "ask_wear" }
```

- `style` is optional. Without one she is asked to change, into whatever
  she likes.
- `style: "custom"` requires `name`: 1 to 32 characters after trimming, no
  control characters, as a dance's custom name is checked.
- `name` with any other style, or without a style, is refused (422). An
  unknown `style` is refused (422).
- `ask_wear` with the request's `outfit` is refused (422): one of them
  dresses her.
- `style` stays refused on every action but `ask_wear` and the three dance
  actions; a style is checked against the action's own list, so a style
  name that is only a dance style is an unknown style on `ask_wear`, and
  one that is only a wear style is an unknown style on a dance; `folk` and
  `custom` are on both lists.

The action is stored on the user row as it was sent, so the history routes
return `style` and `name` with it. The name is plain text in and out.

## 7. The words

| | no style | a style | `favorite` | `topless` | `custom` |
|---|---|---|---|---|---|
| the action | 想让你换身衣服 | 想让你换上女仆装 | 想让你换上你最喜欢的那身衣服 | 想让你把上身的衣服脱了 | 想让你换上「白衬衫配百褶裙」 |

That phrase is what the judge's `[用户动作]` line, her reply's action
context and the composer's user line use. The judge's line reads
`（accept：换上；refuse：不换）`, for `topless`
`（accept：上身脱光，下身不动；refuse：不脱）`, and a refusal decided before the judge
ends it 「，这次你不会答应」, an accept 「，这次你会答应」.

## 8. Accepted: the turn's picture

An accepted `ask_wear` shows her picture when the turn has an image
executor, as an accepted `ask_dancing` does; without one it is a text
reply and §8–§10 do not apply.

Her `[此刻穿着]` on that picture, by style:

| style | steward on | steward off |
|---|---|---|
| `swimsuit` | the swim ladder's line for her gender, the pair's compatibility, her virginity and the chemistry tier, **without the ladder's naked top**: at and above the chemistry where a swim wears nothing, tier 5's swimsuit | the same |
| `swimsuit`, a gender the ladder does not dress | the steward, as the styles below | 泳衣 |
| `towel` | 身上只裹着一条浴巾, or 身上只松松地裹着一条浴巾 for a romance-compatible pair: the sauna's two lines | the same |
| `topless` | the steward, which reads what she has on in `[上次穿着]` | 上身什么都没穿，下半身还是原来的：{the last picture's clothing}; without a last picture in the window, 上身什么都没穿 |
| `favorite` | the steward | the judge's `clothing` when it wrote one, else `（无）`: the composer reads the ask in the user's line |
| no style | the steward | the same |
| any other | the steward | the style's words (§4); a custom name quoted, 「{name}」 |

For `topless`, "the last picture" is the row the steward's `[上次穿着]`
reads: the newest picture in the 45 minutes before this turn, whatever
dressed it. So after an accepted `ask_wear` of a maid outfit, `topless`
is the maid outfit's lower half and nothing above it. When that last
picture was itself a `topless` one, its line is used as it is, not
wrapped again. Without a last picture she is bare above the waist and the
composer dresses the rest.

*(Owner's rulings: the swimsuit by the ladder; the steward for the rest;
the style's words without a steward; `topless` keeps the lower half of
what she changed into, for any gender. Engine's calls: the towel by the
sauna's lines; no naked rung for an ask to put a swimsuit on; `topless`
over any last picture, not only an `ask_wear`'s, and on its own when
there is none.)*

**It wins the turn's picture.** On this turn the ask dresses her over
everything else that would: the clothing of an event under way (naked in a
bath, the ladder in a swim), and the judge's `clothing`, except where the
table above names it (with the steward off the judge is the one who
dresses her, and an ask that names no garment leaves the choice to it). It holds for that one
picture; the next picture of an event under way is dressed by the event
again, unless §10 applies. *(Engine's call.)*

**The steward's call.** The steward is asked as for any picture, with one
more section in its payload, after `[上次穿着]`:

| Section | Body |
|---|---|
| `[对方想让她换上]` | The style's words (§4), a custom name quoted; `她自己挑的一身` without a style; for `favorite`, `她最喜欢的那身衣服` (the §4 words address her, and the steward is the one reading this section); for `topless`, `上空：上身什么都不穿，下半身保持 [上次穿着] 的样子`. Absent on any picture that is not an accepted `ask_wear`'s. |

A steward chain that ends without an answer falls back to the steward-off
column, where `favorite` and no style are `（无）`: with the steward on
the judge's `clothing` is not carried. The example steward prompt gains a line: when the
section is present, dress her in it, in her own way.

**The audit row.** `inputs.clothing` is the slot as sent, as always.
`inputs.clothing_source` is `engine` for the ladder, the towel, the
style's words and the `topless` line, `steward` for the steward's answer,
`plan` for the judge's `clothing`. The row gains
`inputs.wear`: the style's wire name, `none` for an ask without a style;
present on the picture of an accepted `ask_wear`, and on an inherited
picture (§10), and on no other. The steward's audit object records the new
section as `asked`.

## 9. What she is wearing afterwards

For the 45 minutes after that picture (the steward's window, the same
constant), she is wearing what the row says:

- **The reply prompts carry it.** The outfit line of §6 of the steward's
  design is filled, after this turn's plan clothing, by the clothing of
  the last picture in the window when that row has `wear`, with the
  steward on or off, whoever wrote the line. A row without `wear` is
  carried as today: only the steward's own, only with the steward on.
- **The steward sees it**, as it sees any last picture, in `[上次穿着]`.
  Whether she is still in it at the next picture is the steward's
  judgment, as today.
- A newer picture in the window replaces it, whatever dressed that one.
  Nothing else renews it.
- **A `wear` row with an empty slot counts.** The last-picture read skips
  a picture whose clothing slot is empty; it no longer skips one that has
  `wear`. Such a row (an accepted ask that left the choice to the
  composer) is the last picture: nothing is carried from it, nothing is
  inherited from it, and the outfit before it is over. The steward's
  `[上次穿着]` reads it as `（无）`.

*(Engine's call: the carry with the steward off.)*

## 10. Into the water

A picture whose foreground is one of the five general wet together kinds
is dressed today by the engine: the swim ladder, or the sauna's towel.
When she changed first, she keeps what she changed into:

| what she changed into (`wear`) | `swimming_together`, `scuba_diving_together`, `surfing_together` | `hot_spring_together`, `sauna_together` |
|---|---|---|
| `swimsuit` | kept | kept |
| `towel` | kept | kept |
| `bathrobe` | the ladder, as today | kept |
| any other, `topless` included | as today | as today |

*(Owner's rulings: the three garments; swimsuit and towel into all five,
the bathrobe into the hot spring and the sauna only; the naturism
versions are not concerned.)*

- **The read.** For a picture in such an event, the last-picture read of
  the steward's design §5.3 is made at the moment of **the user message
  that placed the event** (the turn's own message on the turn that places
  it; the event row's `message_id` afterwards): the newest picture of this
  persona instance in the 45 minutes before that message, as §9 reads
  it. If that row has a `wear` the table keeps for this kind, the
  picture's `[此刻穿着]` is that row's clothing, verbatim, over the ladder
  and the towel. Otherwise the event is dressed as today.
- **For the whole event.** Every picture of the event makes the same read
  from the same moment and gets the same row: the outfit does not depend
  on how long the event lasts or on how far apart its pictures are.
- **The row points at the message.** A row of one of the five kinds that
  a user's action places points at the user's message that asked, as a
  dance's row does. The event routes return that `message_id` for it.
  *(Engine's call.)*
- **Every picture path.** It applies wherever the engine writes the water
  clothing for such an event: a 1:1 turn's picture and a group turn's. An
  event message's picture is never in one: the two event messages that
  carry a picture are foreground kinds of their own.
- **The row of an inherited picture** records the clothing as sent,
  `clothing_source: engine`, and the same `wear`. So the reply prompts
  carry it through the event (§9), and a second wet event started within
  45 minutes of an inherited picture inherits in turn.
- **Only what came before.** An `ask_wear` accepted during the event
  dresses its own picture (§8) and not the event's later ones.
- **`topless` is not kept.** A swimsuit, then `topless`, then a swim: the
  newest row's `wear` is `topless`, and the swim is dressed by the ladder
  as today.
- An event row that points at no message (one under way when this
  ships), or whose message is gone, is dressed as today: this read has no
  fallback to the present. A failed read is warned and reads as no row.

## 11. What changes for a live user

Until a client sends `ask_wear`, three things change:

- The event routes return a `message_id` (the user's message that asked) for `swimming_together`, `scuba_diving_together`, `surfing_together`, `hot_spring_together` and `sauna_together` rows placed from this release on.
- The story director no longer reads the message a user-pointing event row points at as her telling: the five kinds above, and `dancing_together`, whose rows already pointed at the user.
- With the wardrobe steward off, each reply prompt reads the last picture once, where it read nothing; a failed read is warned and carries nothing.

A deployment with the steward on should add the `[对方想让她换上]` line
to its steward prompt; without it the steward still receives the section.

## 12. Tests

- `eros-engine-core`: each style's wire name, words and group, pinned as a
  table; an `ask_wear` with and without a style serialises and reads back;
  the group of an action is its together kind's or its wear style's;
  `speaks_emotionally` and the taste roll follow the group for `ask_wear`
  (`underwear` and `towel` read `naturism`, `topless` reads `risky`, no
  other style reads a key); `lingerie` from an incompatible pair is ruled
  out before the judge and no other style is; a refused `topless` drops
  bond and any other chemistry; every existing together action's group is
  what it was.
- `eros-engine-server`, request: the 422 cases of §6; a custom name is
  trimmed and bounded; a dance style on `ask_wear` is refused.
- `eros-engine-server`, prompt: the phrases of §7 for every style; the
  clothing table of §8 for every row and wearer, the top of the ladder
  included; the steward payload carries `[对方想让她换上]` on an accepted
  `ask_wear` and is byte-identical to today on any other picture.
- `eros-engine-server`, turn: an accepted `ask_wear` draws; with the
  steward on, a general style sends a steward request carrying the section
  and its answer is the composer's slot; `swimsuit` and `towel` send none;
  with the steward off the slot is the style's words; a failed steward
  chain falls back to the words; a refused one draws nothing and drops
  chemistry; during a bath, the accepted ask's picture wears the ask.
  The row carries `wear` and the right `clothing_source`.
- `eros-engine-server`, `topless`: with the steward off, after a maid
  picture the slot is the lower-half line over that picture's clothing;
  after a `topless` picture it is that picture's line unchanged; without a
  last picture it is the bare line; with the steward on the request
  carries the `topless` section and `[上次穿着]`; the wearer's gender
  changes nothing.
- `eros-engine-server`, the carry: a `wear` row 10 minutes back fills the
  reply prompt's outfit line with the steward on and off; at 46 minutes it
  does not; a newer picture without `wear` ends it.
- `eros-engine-server`, the water: each cell of §10's table; the second
  picture of the event, more than 45 minutes after the change, still wears
  it; a picture between the change and the together action ends the
  inheritance; an `ask_wear` during the event does not dress the next
  picture; a group picture inherits; a second wet event after an
  inherited picture inherits; a row without a `message_id`, or whose
  message is gone, is dressed as today.
- `eros-engine-store`: the last-picture read returns `wear`; it returns
  a `wear` row whose slot is empty and still skips an empty row without
  `wear`; a placed row of each of the five kinds points at the user's
  message, and the other together kinds point where they did.
- `eros-engine-server`, the empty slot: with the steward off, a maid
  picture and then an accepted `favorite` whose slot is `（无）`: the reply
  prompt carries no outfit; with the judge having written a `clothing` on
  that turn, the slot and the carry are the judge's line.

Timestamps are fixed and aligned to the microsecond. No test asserts on
what a model answers or on the wording of the example prompt.

## 13. Order of work

1. Code, one PR into `dev`: the style enum and the shared group type, the
   request, the words, the gates, the turn's picture and the steward's
   section, the audit key and the carry, the inheritance, the example
   config's steward prompt line.
2. Docs, a PR of their own after it: `api-reference`, `life-events-needs`,
   `model-config`, `llm-audit` (and their `.zh` twins), and a migrating
   guide (clients: the action, and `message_id` on the five wet together
   events; deployments: the steward prompt line; crate users:
   `TogetherGroup` renamed, the new variant).
3. An issue for the web client: the action, the styles and their groups.

## 14. Decisions

Owner's rulings:

- The action, handed to the wardrobe steward.
- The 21 styles and `custom`; the swimsuit by the ladder.
- The groups of the together actions, extracted into a shared type;
  `underwear` and `towel` naturism, `lingerie` passion, `topless` thrill,
  the rest general.
- `topless` goes with the other styles: asked after another `ask_wear`,
  she is bare above the waist and keeps the lower half; any gender.
- The request shaped as a dance style's.
- Without the steward, the engine writes the style's words.
- A swimsuit or a towel she changed into is kept through a swim, a scuba
  dive, a surf, a hot spring and a sauna; a bathrobe through a hot spring
  and a sauna.
- The picture's audit row is where what she changed into is read from.
- In the steward's section, `favorite` reads `她最喜欢的那身衣服`.

Engine's calls, open to reversal:

- The name `ask_wear`; the keys and the words of §4; the phrases of §7.
- `style` optional, as a dance's is; an ask without one is general.
- 422 for `ask_wear` with `outfit`.
- A refusal drops chemistry outside the thrill group and bond in it; the
  passion gate has no bypass; an accepted `lingerie` is not an `erotic`
  moment.
- `topless` works over any last picture in the window and on its own
  without one; it is not kept into the water.
- The towel by the sauna's two lines; the swimsuit without the ladder's
  naked top; `swimsuit` for a gender the ladder skips goes to the steward.
- The accepted ask dresses its turn's picture over an event under way,
  for that picture only.
- A failed steward chain falls back to the style's words.
- "Wearing" is the steward's 45 minutes; the reply prompts carry a `wear`
  row with the steward on or off.
- The inheritance reads from the message that placed the event, holds for
  the whole event, chains to a following wet event, and ignores an
  `ask_wear` made during the event.
- The five wet kinds' rows point at the user's message, which the event
  routes then return.
- With the steward off, an ask without a style and `favorite` keep the
  judge's `clothing`.
- A `wear` row with an empty slot is the last picture and ends what came
  before it.
- A custom name is quoted in the clothing slot as in every prompt.
- The audit key is `inputs.wear`, with `none` for an ask without a style;
  the steward's new section is `[对方想让她换上]`, audited as `asked`.
- No world, species or gender rule on any style.

## 15. Left to the builder

- The Rust shape of the style enum and of `UserAction::AskWear`, as long
  as the stored and wire JSON is that of §6.
- Whether `together_group` stays as a name beside the shared group
  accessor, and how the rules that read an action's group are rewired.
- How the turn hands the ask to the picture entrance (a field on the
  picture turn, a parameter), and how the entrance records `wear`.
- Where the inheritance read sits so that both picture paths share it.
- How the swim ladder is asked for its line without the naked top.
