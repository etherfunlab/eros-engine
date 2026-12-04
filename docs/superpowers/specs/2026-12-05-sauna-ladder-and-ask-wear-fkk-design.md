# The sauna's ladder, a yukata, and `fkk` on `ask_wear`

- **Builds on:** `2026-12-05-fkk-and-thrill-moves-design.md` (the `fkk` key,
  the half-undressed line, how it travels and is stored),
  `2026-12-01-ask-wear-design.md` (§8 the picture of an accepted ask, §10 into
  the water), `2026-12-04-ask-wear-more-styles-design.md` (a new style is one
  more row), `2026-12-04-turn-facts-and-scene-state-design.md` (§4.5 the
  clothing resolver, §6 the scene state),
  `2026-11-27-together-action-groups-design.md` §5 (the sauna's towel).
- **Type:** Engine change. No migration, no route, no config key, no card key.
  Wire change, additive: one more value of `ask_wear`'s `style`, and `fkk`
  accepted on one more action.

## 1. Intent

Three changes to what she wears.

1. A sauna with the user is dressed by a ladder over the pair's chemistry:
   a bathrobe, a towel, a loose towel, and at the top, for a
   romance-compatible pair, nothing. A pair that is not compatible climbs the
   same rungs later and stops at the loose towel. Today it is a towel, loose
   for a romance-compatible pair, whatever the chemistry.
2. `ask_wear` gains a style: `yukata`, 日式浴衣.
3. `ask_wear` takes the `fkk` key. `ask_wear` with `fkk: true` asks her to put
   the outfit on half undressed: the half-undressed state the fkk design adds
   for together actions, over the outfit the ask names.

## 2. Goals, non-goals, anti-goals

Goals
- The sauna's picture follows the pair's closeness, as a swim's does.
- A yukata can be asked for by name, without typing a `custom` one.
- Any outfit can be asked for half undressed without a style per state.

Non-goals
- No change to an existing `ask_wear` style. `bathrobe` is already one of
  them and stays as it is.
- No change to the hot spring's own clothing, to a towel asked for with
  `ask_wear`, or to which existing style is kept into the water.
- No new gate, roll or affinity cost for `fkk` on `ask_wear`.
- No new storage.
- `fkk` on `ask_strip`, `strip`, or any action that is neither a together
  action nor `ask_wear`: still `422`.

Anti-goals
- A half-undressed outfit that outlives its turn: the next picture, the
  carried outfit and an outfit kept into the water are the whole garment.
- A second half-undressed line or a second copy of the rule that says who gets
  it. One line, one function, shared with the fkk events.

## 3. Owner's rulings

- The sauna's ladder, by chemistry tier (§4). Romance-compatible: tier 1 a
  bathrobe, tier 2 a towel, tiers 3 and 4 a loose towel, tier 5 nothing on.
  Not compatible: tiers 1 and 2 a bathrobe, tiers 3 and 4 a towel, tier 5 a
  loose towel.
- Why the top rungs: a compatible pair at chemistry tier 5 can be naked with
  each other. A pair that is not compatible and still reached tier 5 has
  chemistry at work, so the line drawn for incompatible pairs gives a little
  there: the loose towel.
- `ask_wear` gains 日式浴衣. It is kept into the hot spring and the sauna,
  as the bathrobe is.
- `ask_wear` accepts `fkk`. With `fkk: true` her outfit is in the
  half-undressed state of the fkk design.
- The half-undressed state holds for **that turn only**: her reply and the
  turn's picture. What is stored is the outfit itself, so the next picture
  shows it whole, and it is kept into the water whole.
- From a pair that is not romance-compatible, `fkk` on `ask_wear` is
  **ignored**: the turn is a plain `ask_wear`. This is the fkk design's rule
  for half undressed (it rests on the pair's closeness), not a new one.

## 4. The sauna's ladder

`[此刻穿着]` for a picture whose foreground is `sauna_together`, and the outfit
line of a reply during it:

| chemistry tier | romance-compatible | not romance-compatible |
|---|---|---|
| 1 | 身上只穿着一件浴袍 | 身上只穿着一件浴袍 |
| 2 | 身上只裹着一条浴巾 | 身上只穿着一件浴袍 |
| 3 | 身上只松松地裹着一条浴巾 | 身上只裹着一条浴巾 |
| 4 | 身上只松松地裹着一条浴巾 | 身上只裹着一条浴巾 |
| 5 | 什么都没穿 | 身上只松松地裹着一条浴巾 |

**The naked rung** is the whole of tier 5, not the swim ladder's line inside
it (`SWIM_NAKED_CHEMISTRY`). It changes the line and nothing else, as the
swim's naked top does: `sauna_together` stays a general kind, so no rule that
reads a kind's group (the `naturism` taste roll, the tones, the held asks)
sees a naked sauna differently.

**The loose towel for a pair that is not compatible** replaces one sentence
of the fkk design (§3 there: "the sauna's towel is loose only for a
compatible pair"). The relaxation is the sauna's alone: half undressed under
`fkk`, on a together action or on `ask_wear` (§6.2), still takes a
romance-compatible pair at every tier.

The tier is `affinity::tier_index` of the chemistry `WaterWear` already
carries, so every path that dresses a sauna today (the 1:1 picture and reply,
the group picture, the scene state's engine-dressed outfit) follows with no
new input. The line is worked out on each turn, as the swim ladder's is: a
tier crossed during the sauna changes it.

Not changed:

- **The hot spring's fallback.** A hot spring for a gender the swim ladder
  does not dress keeps the two towel lines, by compatibility alone. No
  bathrobe in the water.
- **A towel she was asked into** (`ask_wear` `towel`): the same two towel
  lines, by compatibility alone. An ask for a towel never answers a bathrobe
  or nothing.
- **What she changed into first** (`kept_in`): a swimsuit, towel or bathrobe
  from an accepted `ask_wear` is still kept into the sauna, over the ladder,
  its naked rung included; so is the yukata (§5).
- **`fkk` on `sauna_together`:** the sauna has no naturism counterpart, so it
  is 什么都没穿 for any pair, over the ladder.
- No virginity rule, no gender rule.

So the two towel lines stay a function of compatibility (`towel_line`), and
the sauna gets its own function over `WaterWear`.

**For a live user,** the sauna's picture changes at every tier but 3 and 4:

| chemistry tier | romance-compatible | not romance-compatible |
|---|---|---|
| 1 | loose towel → bathrobe | towel → bathrobe |
| 2 | loose towel → towel | towel → bathrobe |
| 5 | loose towel → nothing on | towel → loose towel |

## 5. The yukata

| `style` | Words | Group |
|---|---|---|
| `yukata` | 日式浴衣 | general |

One more row of the `ask_wear` table, after `jersey`, `custom` last:
`WearStyle` goes from 29 styles and `custom` to 30 and `custom`. It follows
the rules of every general style that has no words of the engine's own: the
judge decides, the wardrobe steward dresses her from the words, without a
steward the words stand, a refusal lowers chemistry.

**Into the water** (`WearStyle::kept_in`, `2026-12-01-ask-wear-design.md`
§10): kept where the bathrobe is.

| what she changed into (`wear`) | `swimming_together`, `scuba_diving_together`, `surfing_together` | `hot_spring_together`, `sauna_together` |
|---|---|---|
| `bathrobe`, `yukata` | the ladder, as today | kept |

So a hot spring or a sauna the user starts within the window after an
accepted `yukata` is pictured in that yukata for the whole event, over the
swim ladder and the sauna's ladder; a swim, a scuba dive or a surf is dressed
by the swim ladder. Everything else about the read (the message that placed
the event, the same row for every picture, chaining to a following wet
event) is the ask-wear design's.

## 6. `fkk` on `ask_wear`

### 6.1 Wire and storage

`fkk` is accepted on every together action and on `ask_wear`; on any other
action it is `422` whatever its value.

```json
{ "type": "ask_wear", "style": "maid", "fkk": true }
{ "type": "ask_wear", "fkk": true }
```

It is stored as the fkk design stores it: at the action's own level in the
user row's `metadata.action`, only when true. The queue carries the DTO, the
history routes return the stored JSON, and an older image reads the row as a
plain `ask_wear`.

### 6.2 Who gets it

`fkk: true` on `ask_wear` gives the half-undressed state when the pair is
romance-compatible and the style is not `topless`. Never the naked state:
taking it all off is `strip` and `ask_strip`.

- **Not romance-compatible:** ignored. The judge's line, her reply and the
  picture are those of the ask without `fkk`.
- **`topless`:** accepted and ignored, as a naturism-group together action
  ignores `fkk`. `topless` is already a way of wearing what she has on, not an
  outfit to loosen.
- Every other style, `custom` and an ask without a style included: half
  undressed.

The rule sits beside the together actions' in `eros-engine-core`
(`UserAction::fkk_undress`), so the readers of that answer serve both.

### 6.3 What it changes

- **The judge and the reply.** The action phrase (the judge's `[用户动作]`,
  her reply's action context, the composer's user line, the history marker)
  takes the half-undressed suffix of the fkk design:
  「想让你换上女仆装（天体，衣服还穿着，只是松开、半挂在身上）」. The judge decides
  on what is actually asked. Its `（accept：换上；refuse：不换）` does not
  change.
- **The picture.** On an accepted ask, `[此刻穿着]` is the half-undressed line
  of the fkk design, applied last, over whatever the ask's own chain picked
  (`2026-12-01-ask-wear-design.md` §8): the swim ladder's suit, the towel
  line, the steward's answer, the style's words, the judge's clothing. With
  no base at all it goes over 「衣服」. The steward is asked exactly as for the
  ask without `fkk`: it picks the outfit, the engine loosens it.
- **The reply's outfit line.** Where the turn's reply names an outfit, the
  same modifier goes over it. Where it names none (`favorite`, no style), it
  still names none; the action phrase carries the state.

Nothing else: the style's group, the gates and rolls that read it, the
refusal's affinity drop, the `emotional` tone, `inputs.wear`, the 422 rules of
`style` and `name`. An accepted `ask_wear` with `fkk` is not a fixed moment of
the `erotic` tone, as one without is not. The dreaming scan renders the plain
action.

### 6.4 That turn only

The turn's reply and its picture are the whole of it. Everything that reads
her outfit afterwards reads the base:

- the scene state stores the outfit alone, under its own source;
- the steward's `[上次穿着]` and the reply prompts' carried outfit are the
  outfit alone;
- the lower half a later `topless` keeps is the outfit alone;
- an outfit kept into the water (`swimsuit`, `towel`, `bathrobe`, `yukata`)
  is kept whole. A following `swim_together` with its own `fkk` loosens it again by
  the event's rule.

Nothing is added on later turns: unlike an fkk event there is no event under
way to carry the state.

During a together event, an accepted `ask_wear` dresses its own turn as
today. The event's `fkk` does not reach that turn (fkk design §6); the ask's
own `fkk` does.

On a turn without an image executor the ask is a text reply: the phrase
carries the state and nothing follows from it.

## 7. Approaches

**`fkk` on `ask_wear`**

- **A. The fkk design's carrier, widened (chosen).** The key travels beside
  the action as it does for a together action; one validation line admits
  `ask_wear`, one arm of `fkk_undress` answers for it, and the picture's
  resolver applies the same modifier to the ask's winner.
- **B. A field on `UserAction::AskWear`.** The same key would have two
  carriers and two parse paths for one stored shape. Rejected.
- **C. A style or a modifier key of its own** (`half: true`, a `loose`
  style). A second name for the state `fkk` already names on the hot spring
  and the swim. Rejected; the owner named the key.

**The yukata**

- **A. A row in the existing table (chosen).** The rules already read the
  group.
- **B. Leave it to `custom`.** It works today; the owner wants it by name.

**The sauna**

- **A. A sauna function over `WaterWear`, the towel lines untouched
  (chosen).** Only the sauna event changes.
- **B. Put the ladder inside `towel_line`.** Its other two callers would
  follow: a towel asked for could answer a bathrobe, and a hot spring could
  be pictured in one. Rejected.

## 8. Calls made by the builder of this design

Open to reversal.

- The bathrobe line: 身上只穿着一件浴袍.
- The hot spring's fallback and an asked-for towel stay on the two towel
  lines.
- The naked rung is all of tier 5, and the relaxation for a pair that is not
  compatible stops at the sauna's towel.
- The wire name `yukata`; general group.
- `topless` ignores `fkk`.
- `fkk` does not move an `ask_wear` to another group and is not an `erotic`
  moment.
- With no base outfit the picture's line goes over 「衣服」; the reply's
  outfit line is not invented where the turn has none.

## 9. Left to the builder

- How the picture rows keep the base readable for `topless` and the
  into-the-water read while `inputs.clothing` stays the slot as sent: the
  same answer the fkk build gives for a half-undressed event's pictures.
- How the half-undressed modifier treats a base that is a sentence (the towel
  lines) and not a garment name: as the fkk build treats the hot spring's
  towel.
- Tests: `yukata`'s wire name, words and group in the pinned style table;
  `yukata` kept into the hot spring and the sauna and not into the other
  three wet kinds;
  the ladder's table for both pairs and all five tiers; the hot
  spring's fallback and an asked-for towel unchanged at tier 1; `fkk` on
  `ask_wear` parses, stores and reads back; 422 on a non-together,
  non-`ask_wear` action; half undressed over each source of §6.3; ignored for
  an incompatible pair and for `topless`; the scene state, the next picture
  and an outfit kept into the water hold the base. Existing sauna tests keep
  their expectation by seeding chemistry at tier 3 or 4, where the ladder
  gives both pairs what they wear today.
- Docs, in a PR of their own: `docs/api-reference.md` / `.zh.md` (the key on
  `ask_wear`, the new style), `docs/life-events-needs.md` / `.zh.md` (the sauna's ladder),
  regenerated `openapi.json`, and a line in the release's migrating guide
  (the sauna picture at tiers 1, 2 and 5; the key; the style).
- A web-side issue (Chinese): the `yukata` style; the fkk toggle on
  `ask_wear`, off for `topless`; a sauna picture can now be naked (a
  compatible pair at chemistry tier 5), for a client that labels such
  pictures by the action.

## 10. Sequencing

This follows the fkk build (`feat/fkk-together-actions`) and branches from
`dev` once that has merged. Before any code, this design is read again
against what that build shipped, in particular:

- the name and signature of the half-undressed modifier and where the
  resolver applies it (`TurnFacts`), so §6.3 names the real seam;
- how a half-undressed picture's row and the scene state hold the base, so
  §6.4 and the first two items of §9 point at an existing mechanism;
- the final wording of the suffix and of the line, quoted here from the fkk
  design;
- whether the fkk build already touched the sauna's line or `towel_line`.

## 11. Open

Nothing.
