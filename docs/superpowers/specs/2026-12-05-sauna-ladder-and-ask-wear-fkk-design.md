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
  accepted on one more action. Crate API: `WearStyle::Yukata`,
  `scope::pair_read` and `scope::PairRead`, `affinity::tier_floor`, and a
  `chemistry` argument on `pde::romance_ruled_out` and
  `pde::together_ruled_out`.

## 1. Intent

Four changes to what she wears.

1. A sauna with the user is dressed by a ladder over the pair's chemistry:
   a bathrobe, a towel, a loose towel, and at the top, for a
   romance-compatible pair, nothing. A pair that is not compatible climbs the
   same rungs later and stops at the loose towel. Today it is a towel, loose
   for a romance-compatible pair, whatever the chemistry.
2. `ask_wear` gains a style: `yukata`, 日式浴衣.
3. `ask_wear` takes the `fkk` key. `ask_wear` with `fkk: true` asks her to put
   the outfit on half undressed: the half-undressed state the fkk design adds
   for together actions, over the outfit the ask names.

4. A pair that is not romance-compatible and has reached chemistry tier 5 is
   read as a compatible pair at tier 3 wherever the user starts something:
   what she wears (the three changes above, the swim ladder, the fkk
   design's half-undressed events) and the passion gate. What she starts on
   her own does not change.

## 2. Goals, non-goals, anti-goals

Goals
- The sauna's picture follows the pair's closeness, as a swim's does.
- A yukata can be asked for by name, without typing a `custom` one.
- Any outfit can be asked for half undressed without a style per state.

Non-goals
- No change to an existing `ask_wear` style. `bathrobe` is already one of
  them and stays as it is.
- No new row in the swim ladder or the towel lines, and no change to which
  existing style is kept into the water. They change only in which pair
  they read (§5).
- The tier-5 relaxation does not reach what she does on her own initiative:
  her strip and streaking events, her romantic choices and invitations, the
  `erotic` tone. Those read compatibility as today.
- No new gate, roll or affinity cost for `fkk` on `ask_wear`.
- No new storage.
- `fkk` on `ask_strip`, `strip`, or any action that is neither a together
  action nor `ask_wear`: still `422`.

Anti-goals
- A half-undressed outfit that outlives its turn: the next picture, the
  carried outfit and an outfit kept into the water are the whole garment.
- A second half-undressed line or a second copy of the rule that says who gets
  it. One line, one function, shared with the fkk events.
- The tier-5 relaxation written out site by site. One function answers it.

## 3. Owner's rulings

- The sauna's ladder, by chemistry tier (§4). Romance-compatible: tier 1 a
  bathrobe, tier 2 a towel, tiers 3 and 4 a loose towel, tier 5 nothing on.
  Not compatible: tiers 1 and 2 a bathrobe, tiers 3 and 4 a towel, tier 5 a
  loose towel.
- Why the top rungs: a compatible pair at chemistry tier 5 can be naked with
  each other. A pair that is not compatible and still reached tier 5 has
  chemistry at work, so the line drawn for incompatible pairs gives a little
  there.
- **The rule for that:** a pair that is not romance-compatible, at chemistry
  tier 5, takes what a compatible pair at tier 3 takes (§5). It applies to
  the sauna's ladder, the towel lines, the half-undressed state of `fkk`,
  **the swim ladder** (the compatible tier-3 row, its virginity rule
  included) and **the passion gate** (all five of its actions reach the
  judge).
- It does not apply to what she starts herself.
- `ask_wear` gains 日式浴衣. It is kept into the hot spring and the sauna,
  as the bathrobe is.
- `ask_wear` accepts `fkk`. With `fkk: true` her outfit is in the
  half-undressed state of the fkk design.
- The half-undressed state holds for **that turn only**: her reply and the
  turn's picture. What is stored is the outfit itself, so the next picture
  shows it whole, and it is kept into the water whole.
- From a pair that is not romance-compatible, `fkk` on `ask_wear` is
  **ignored**: the turn is a plain `ask_wear`. This is the fkk design's rule
  for half undressed (it rests on the pair's closeness), not a new one. At
  chemistry tier 5 the rule above makes it a compatible pair's ask.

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

**The last row of the right column is not a row of its own:** it is the
compatible pair's tier 3, by the rule of §5.

The tier is `affinity::tier_index` of the chemistry `WaterWear` already
carries, so every path that dresses a sauna today (the 1:1 picture and reply,
the group picture, the scene state's engine-dressed outfit) follows with no
new input. The line is worked out on each turn, as the swim ladder's is: a
tier crossed during the sauna changes it.

Not changed:

- **The hot spring's fallback.** A hot spring for a gender the swim ladder
  does not dress keeps the two towel lines, loose for a compatible pair at
  any tier. No bathrobe in the water.
- **A towel she was asked into** (`ask_wear` `towel`): the same two towel
  lines. An ask for a towel never answers a bathrobe or nothing.

  Both read the pair through §5, so for a pair that is not compatible the
  towel is loose at tier 5.
- **What she changed into first** (`kept_in`): a swimsuit, towel or bathrobe
  from an accepted `ask_wear` is still kept into the sauna, over the ladder,
  its naked rung included; so is the yukata (§6).
- **`fkk` on `sauna_together`:** the sauna has no naturism counterpart, so it
  is 什么都没穿 for any pair, over the ladder.
- No virginity rule, no gender rule.

So the two towel lines stay a function of compatibility (`towel_line`), and
the sauna gets its own function over the pair and the tier.

**For a live user,** the sauna's picture changes at every tier but 3 and 4:

| chemistry tier | romance-compatible | not romance-compatible |
|---|---|---|
| 1 | loose towel → bathrobe | towel → bathrobe |
| 2 | loose towel → towel | towel → bathrobe |
| 5 | loose towel → nothing on | towel → loose towel |

Outside the sauna, for a pair that is not compatible at tier 5 (§5): a towel
she is asked into, and the hot spring's towel for a gender the swim ladder
does not dress, are loose where they were not; a swim, a scuba dive, a surf
and a hot spring are pictured in the compatible tier-3 swimsuit; and
`sex_together`, `strip`, `ask_strip` and the passion gestures reach the judge
where they were always refused.

## 5. A pair that is not compatible, at chemistry tier 5

One rule: **a pair that is not romance-compatible, whose chemistry is in
tier 5, is read as a romance-compatible pair at chemistry tier 3.** Below
tier 5 it is read as it is.

One function in `eros-engine-core`, `scope::pair_read`, takes the pair's
affinity scope and chemistry score and answers the pair to read: compatible
or not, and the chemistry (the floor of tier 3 for the lifted pair, so every
rule that reads a tier or a score downstream needs no case of its own). Its
callers, and what they get for such a pair:

| reader | at tier 5, not compatible |
|---|---|
| the sauna's ladder (§4) | the loose towel |
| the towel lines: an asked-for towel, the hot spring's fallback | the loose towel |
| the swim ladder: a swim, a scuba dive, a surf, a hot spring, an asked-for `swimsuit` | the compatible tier-3 row |
| `fkk` on a together kind with a naturism counterpart (fkk design §6) | half undressed, where `fkk` was ignored |
| `fkk` on `ask_wear` (§7.2) | half undressed, where `fkk` was ignored |
| the passion gate (`pde::romance_ruled_out`, `pde::together_ruled_out`) | the action reaches the judge |
| how far an accepted `ask_strip` goes, and what the judge is told a yes means | the tier-3 rung |

**The swim ladder.** The compatible tier-3 row as it stands: Bandeau bikini
for a female persona, swim trunks for a male one, where the pair wore a plain
one-piece or board shorts. The row's virginity rule comes with it: a female
persona whose card says virgin, with no sex in her history, wears the navy
one-piece with the name patch. The naked top is never reached, since the
tier read is 3. A half-undressed swim (`fkk`) goes over that suit.

**The passion gate.** Five things are refused before the judge for a pair
that is not romance-compatible: `sex_together` without
`ignore_orientation`, `strip`, `ask_strip`, a gesture with the passion
attribute, and an `ask_wear` of the passion group (`lingerie`,
`sexy_pajamas`). At chemistry tier 5 none of them is: the judge decides, on
the pair's real state, as it does for a compatible pair (its affinity lines
are the engine's buckets and never read the scope). Below tier 5 they
are refused as today, and `ignore_orientation` stays the only way past for
`sex_together`. Both rule-outs therefore read the turn's chemistry beside
its scope.

`ask_strip` is the one of the five with a ladder of its own: how far she
undresses follows the chemistry tier. For the lifted pair that tier is 3,
in the judge's `（accept：…）` and in her clothing once she accepts.

Only the gate opens. What an accepted action does afterwards reads the pair
as its own rule says: the `erotic` tone stays off for a pair that is not
compatible, at any tier.

For the fkk design this amends one ruling: half undressed takes a
romance-compatible pair, **or a pair at chemistry tier 5**. Its sentence that
the sauna's towel is loose only for a compatible pair is replaced by §4.
A history row is worded by the current turn's answer from the same function.

Every entrance that words or dresses an event under way reads the pair the
same way: the 1:1 turn, a group turn (the speaker's scope and chemistry), a
message of her own (the picture and the event line of an event the user
started), the scene director and the secretary.

Readers that do **not** call it, and read compatibility as today, are what
she starts herself: her strip and streaking events, her romantic choices,
her invitations to bed and to bathe, and the `erotic` tone.

## 6. The yukata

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

## 7. `fkk` on `ask_wear`

### 7.1 Wire and storage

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

### 7.2 Who gets it

`fkk: true` on `ask_wear` gives the half-undressed state when the pair is
romance-compatible, or at chemistry tier 5 (§5), and the style is not
`topless`. Never the naked state:
taking it all off is `strip` and `ask_strip`.

- **Not romance-compatible, below tier 5:** ignored. The judge's line, her reply and the
  picture are those of the ask without `fkk`.
- **`topless`:** accepted and ignored, as a naturism-group together action
  ignores `fkk`. `topless` is already a way of wearing what she has on, not an
  outfit to loosen.
- Every other style, `custom` and an ask without a style included: half
  undressed.

The rule sits beside the together actions' in `eros-engine-core`
(`UserAction::fkk_undress`), so the readers of that answer serve both.

### 7.3 What it changes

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
- **The reply's outfit line.** The same modifier over what the reply names;
  over 「衣服」 where it names none (`favorite`, no style).

The seam is the one the fkk events use: the turn's `TurnFacts::undress` is
the ask's own half undress, and `TurnFacts::shown_clothing` applies it to the
picture's slot and the reply's line.

Nothing else: the style's group, the gates and rolls that read it, the
refusal's affinity drop, the `emotional` tone, `inputs.wear`, the 422 rules of
`style` and `name`. An accepted `ask_wear` with `fkk` is not a fixed moment of
the `erotic` tone, as one without is not. The dreaming scan renders the plain
action.

### 7.4 That turn only

The turn's reply and its picture are the whole of it. Everything that reads
her outfit afterwards reads the base, by the fkk build's own rule: the
picture row's `inputs.clothing` and the scene state keep the clothing
itself, and the modifier is added only where it is shown.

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

## 8. Approaches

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

**The tier-5 relaxation**

- **A. One mapping: tier 5, not compatible, reads as tier 3, compatible
  (chosen; the owner's).** One function, no table of exceptions; each reader
  either calls it or does not.
- **B. A row per reader** (the sauna's own tier-5 row, a tier check beside
  each `fkk` read, a third towel case). The same answers written six times,
  free to drift apart. Rejected.

## 9. Calls made by the builder of this design

Open to reversal.

- The bathrobe line: 身上只穿着一件浴袍.
- The hot spring's fallback and an asked-for towel stay on the two towel
  lines, and read the pair through the tier-5 rule.
- The naked rung is all of tier 5.
- After the passion gate opens at tier 5, the judge reads the pair's real
  chemistry, not tier 3; the `erotic` tone on an accepted action stays with
  what she starts herself, so it is not relaxed.
- The wire name `yukata`; general group.
- `topless` ignores `fkk`.
- `fkk` does not move an `ask_wear` to another group and is not an `erotic`
  moment.
- With no base outfit the picture's line and the reply's go over 「衣服」, as
  an fkk event's do.
- An accepted `ask_strip` from the lifted pair goes as far as tier 3.
- Her own message during an event the user started words and dresses that
  event through the same read; its `erotic` gate still reads the scope.

## 10. Left to the builder

- A base that is a sentence and not a garment name (the towel lines, the
  `topless` line) reads awkwardly under the half-undressed line. An asked-for
  towel with `fkk` is one more such case. The wording is an open question of
  the fkk build, settled there for every case at once.
- Tests: `yukata`'s wire name, words and group in the pinned style table;
  `yukata` kept into the hot spring and the sauna and not into the other
  three wet kinds;
  the ladder's table for both pairs and all five tiers; the hot
  spring's fallback and an asked-for towel unchanged at tier 1; the tier-5
  function's table, and each of its six readers for a pair that is not
  compatible at tiers 4 and 5 (the swim ladder with and without a virgin
  card; each of the passion gate's five actions); her own strip event, her
  romantic choices and the `erotic` gate unchanged for that pair at tier 5; `fkk` on
  `ask_wear` parses, stores and reads back; 422 on a non-together,
  non-`ask_wear` action; half undressed over each source of §7.3; ignored for
  an incompatible pair below tier 5 and for `topless`; the scene state, the next picture
  and an outfit kept into the water hold the base. Existing sauna tests keep
  their expectation by seeding chemistry at tier 3 or 4, where the ladder
  gives both pairs what they wear today.
- Docs, in a PR of their own: `docs/api-reference.md` / `.zh.md` (the key on
  `ask_wear`, the new style), `docs/life-events-needs.md` / `.zh.md` (the sauna's ladder),
  regenerated `openapi.json`, and a line in the release's migrating guide
  (the sauna picture at tiers 1, 2 and 5; what opens for a pair that is not
  compatible at chemistry tier 5; the key; the style). The passion gate's
  part stays out of the GitHub release notes, as the passion group does.
- A web-side issue (Chinese): the `yukata` style; the fkk toggle on
  `ask_wear`, off for `topless`; a sauna picture can now be naked (a
  compatible pair at chemistry tier 5), for a client that labels such
  pictures by the action; a client that hides the passion actions from a
  pair that is not compatible can show them at chemistry tier 5.

## 11. Sequencing

Built on `dev` after the fkk build (#631, #632). This design was read again
against that build before any code: the half-undressed seam, the stored base
and the suffix are the ones it shipped; it left the sauna's line and
`towel_line` as they were.

## 12. Open

Nothing.
