# Card v1.7: composite worlds, a World system that follows the card, and four keys — Design

- **Date:** 2026-12-10
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive
  (`art_metadata.setting` also takes an array, four `art_metadata` keys,
  `spec_version` `"1.7"`, a `world` field in the World system's payloads).
  One behaviour change: an enrolled owner without a worldview row now runs
  the World system (§3.3).
- **Owner:** enriquephl (sole dev)
- **Release:** v2.12.0
- **Builds on:** `2026-12-09-world-classes-six-together-actions-leaf-makeup-thunder-design.md`
  (classes, base lists, a world's difference),
  `2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md`
  (the sixty-five worlds, the four world rules),
  `2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-design.md`
  (`unclothed`, `battle_maidens`), the World system's specs (worldview, the
  directors' payloads).

## 1. Intent

Three pieces.

1. **Composite worlds.** A card may name two to five worlds instead of one.
   She then lives in all of them at once: a place and its era, with rules
   laid over it. The worlds to come are of two sorts, places (an era, a
   country, a genre) and rules (no cameras, always raining), and a rule is
   of little use alone; the composite is what lets a card say "this place,
   under these rules".
2. **The World system follows the card.** Today its world is a free text the
   caller writes per owner, and an owner without one gets no World system at
   all. Each character now brings the world her card names into the
   directors' payloads; the custom text stays, as the frame over them.
3. **Four card keys:** `lucky`, `cute`, `loves_stealing`, `funny`.

**Goals.** The above. **Non-goals.**

- No new world: the sixty-five stay as they are, each with the list it has.
- No named, stored composite: a composite is whatever a card lists.
- No second key beside `setting`, and no weight or order among the members
  beyond the order of the scene line.
- No grouping of an owner's characters by world, and no second world per
  owner: one roster, one director round, as today.
- The chat prompt gains nothing from the World system beyond what it carries
  today (the digest and the recalled fragments).
- No config key to keep worldview-less owners idle: enrolment is the switch.

**Anti-goal.** A card whose `setting` is absent or one string gets
byte-for-byte the prompts, draws, refusals and thresholds it gets today. An
owner with a custom worldview whose characters name no world gets
byte-for-byte the payloads it gets today.

## 2. Composite worlds

### 2.1 The key

`art_metadata.setting` is a string, as today, or an array of world keys.

- An array's unknown keys, non-strings and repeats are dropped; the first
  five that remain are her worlds, in the card's order.
- One left: that world, exactly as if the card had written the string.
  None left: `modern`, as an absent or unknown string reads today.
- The card document asks for two to five; the engine does not reject a card
  for an array of another length.

`spec_version` `"1.7"` is accepted and read as every earlier version is.

### 2.2 How the worlds combine

The owner's rule: **the union, and a prohibition wins.**

- **Places and premises.** A world is a place (an era, a land, a genre) or
  a premise: a statement about how things are, with no era or land of its
  own. Ten of the sixty-five are premises: `unclothed`, `technocracy`,
  `artists`, `philosophers`, `scientists`, `economists`, `eternal_night`,
  `eternal_day`, `card_duelists`, `survival_crisis`. A premise brings a
  composite its line and its rules, and no list: laid over `shang`,
  `unclothed` brings no plane and no selfie. Alone, each of the ten reads
  exactly as today, with `modern`'s list.
- **Bound kinds.** A world-bound kind fits when any place among her worlds
  has it. (`dream` has every bound kind, so a composite with `dream` has
  them all.) A composite with no place among its members has `modern`'s
  list. A kind bound to no world fits as today.
- **Prohibitions.** A prohibition is a world rule that says something does
  not exist. Any member's prohibition holds for the composite, whatever the
  other members have. Today there are two:
  - *No clothes* (`unclothed`): everything that follows from
    `Setting::has_clothes` being false holds: she wears nothing on every
    path; `strip`, `streaking`, `changing_clothes` and `saw_clothes` do not
    fit; `ask_wear`, `strip`, `ask_strip` and a clothing `gift` are refused
    before the judge at no cost; the `naturism` key rolls nothing.
  - *No toilets* (`savanna`): `using_toilet` is never drawn and
    `toilet_together` is refused before the judge at no cost.
- **What a world merely lacks is no prohibition.** `fantasy` has no plane
  and `communist_utopia` no shopping, but a composite with `modern` has
  both: the lists a world removes from its class's base only write that
  world's own list.
- **What a world gives a card key.** Any member's reading holds: an absent
  `hygienic` reads `true` with `outbreak` among them; `loves_money` reads
  `true` unless the card writes `false` with `boom_years`; a `neutral` or
  absent `naturism` reads `love` in the taste roll with `battle_maidens` or
  `body_cult`; a fight or a spar tears her clothes with `battle_maidens`. A
  prohibition still comes first: with `unclothed` among them no naturism
  roll is made and nothing is torn.
- **Order** matters to the scene line only.

A composite has no class: the class only writes a single world's list.

### 2.3 The scene line

The scene director's line names every member, in the card's order, joined by
` + ` after one `世界：`:

`世界：酒池肉林的商朝 + 没有衣服存在的纪元`

A single world's line is unchanged.

### 2.4 Every reader

Everything that reads her world reads the composite: the draw (`fits`), the
refusal before the judge and its zero cost (`world_ruled_out`), the
clothing paths, the toilet gate, the two key readings, the naturism taste,
the torn line, the scene line, on a 1:1 turn, a group speaker's turn and a
message of her own.

## 3. The World system follows the card

### 3.1 Each character brings her world

A character whose card names a known world carries one more field in the
World system's payloads: her scene line without the `世界：` prefix (a
composite's is the joined line of §2.3).

| payload | where the field goes |
|---|---|
| World Memories director | `personas[].world` |
| story director | `persona.world` |
| town comment round | `personas[].world` |
| town reply | `post.world`, the post's author; the thread's other authors carry none |

A card with no `setting`, or one that names no known world, carries no
`world` field. A card that writes `"setting": "modern"` names a world and
carries `现代`, as it has a scene line today.

### 3.2 The custom worldview stays, as the frame

The per-owner worldview text (`engine.world_worldviews`) is kept and read as
today. Each of the four payloads has one fixed sentence that ties it to the
worldview; each sentence now has three wordings, chosen per payload:

- **A custom worldview, and no character of the payload carries a `world`:**
  today's sentence and today's payload, to the byte.
- **A custom worldview, and a `world` in the payload:** today's sentence
  with one clause appended.
- **No custom worldview** (§3.3): the payload has no `worldview` key and the
  sentence reads the characters' own worlds.

| payload | with a worldview and a `world`: today's sentence, then | without a worldview |
|---|---|---|
| World Memories director, rule 5 | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` | `5) 每个角色的设定（时代、科技、地点、职业、事件）必须符合她自己的 world，没有 world 的角色生活在现代；world 不同的角色如何相遇由你安排，但不得改写任何角色的 world。` |
| story director, rule 7 | `；persona 的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` | `7) 一切生活设定（职业、居所、日常事件）必须发生在 persona 的 world 里，没有 world 就发生在现代，不得引入与其冲突的元素。` |
| town comment round, rule 4 | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` | `4) 每个角色评论的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。` |
| town reply, the header's last clause | `；post.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。` | `语气与内容须符合 post.world 描述的世界，没有 post.world 就按现代。` |

The appended clause replaces the sentence's closing `。`.

### 3.3 An owner without a custom worldview runs

An enrolled owner with no worldview row, or a blank one, is no longer left
out: the World Memories director, the story rounds and the town's comment
and reply scans run for it, under the third wording of §3.2.

- The aggregated "enrolled owner has no worldview" warning goes.
- **Reset.** The stored hash is that of the custom text, and of the empty
  string when there is none. Writing, changing, blanking or deleting the
  custom text is a change: the owner comes due within one tick and its next
  round resets, as a change does today. (A deleted row leaves no timestamp
  to compare, so an owner with no row and an active character is also due
  when its stored hash is not the empty string's.) A card's `setting` changing resets nothing, and
  neither does a character joining or leaving the roster.
- **The first round** of an owner that has never run is a reset, as today,
  and stamps the epoch (`worldview_set_at`); the town's scans wait for it,
  as they do today.
- The round's freshness guard, which today locks the worldview row it read,
  holds for an owner without one as "still no row"; a text written between
  the read and the commit is caught by the next tick as any change is.

Enrolment stays the caller's switch, and is now the only one: an owner the
caller enrols costs a director round whether or not it has written a
worldview.

## 4. Four card keys

| key | values | sentence | what else reads it |
|---|---|---|---|
| `lucky` | `true`, `false` | `true`: 你运气一向很好。 `false`: 你运气一向很差。 | the three mishap kinds `got_bumped`, `got_lost`, `missed_ride`: `true` weighs each a third, `false` three times, as `hygienic` scales the bathing kinds |
| `cute` | `true` | 你很可爱。 | nothing |
| `loves_stealing` | `true` | 你爱偷东西。 | `commit_crime_together`: reads as `love` in the taste roll, in place of `risky` |
| `funny` | `true` | 你爱搞笑。 | nothing |

Absent or any other value adds no sentence and reads nothing. The sentences
come after `camping`'s, in the order of the table, in every reply prompt
that carries the trait sentences. No life event is added for any of the
four, and no world reads them.

## 5. Approaches

**The key.**

1. **`setting` takes a string or an array** (chosen). One key holds the fact;
   an old card is untouched; an old engine reads an array as absent.
2. **A second key `settings` beside `setting`**: rejected. Two sources for
   one fact, and a rule needed for cards that write both.
3. **Named composites the engine defines** (`shang_unclothed`): rejected. The
   point is that a card composes freely.

**The combination.** The owner chose the union with prohibitions winning
over "the first world decides" (order would carry meaning the card author
has to know) and over the intersection (more worlds, less to do).

**The World system.** The owner chose each character bringing her own world
over deriving one text from the roster's commonest world (a roster change
could reset the world) and over one world per `setting` (a director round
per world, and new tables).

**Inside the engine.** The persona's world becomes a small ordered set of
`Setting` in place of one `Setting`, and each rule is asked of the set. The
alternative, expanding a composite into a synthetic single world at parse
time, was rejected: sixty-five worlds give too many combinations to name,
and the rules are per member anyway.

## 6. Known and accepted

- `communist_utopia` with `modern` has shopping and police: a lack is not a
  prohibition (§2.2).
- A composite of worlds far apart (`paleolithic` + `cyberpunk`) is whatever
  the card's author makes of it; the engine joins the lines and unites the
  lists.
- Enrolled owners without a worldview start costing director rounds on the
  day the engine is upgraded, and their first round is a reset: whatever
  World-system rows such an owner still holds from an earlier worldview are
  cleared as a reset clears them. The migrating guide says both.
- Between a change of the custom text and the round that resets, story and
  town rounds may still run on the old era, as they may today.
- The directors already receive the whole `art_metadata` as `profile`, so
  they also see `setting` as keys and the four new keys; `world` adds the
  readable line.
- Characters of one roster may name different worlds; the director is told
  to arrange how they meet and may do it badly.
- A character without a `setting` in a roster that has no custom worldview
  is told to live in the present day by rule 5, and carries no `world`.
- `lucky` scales three kinds and decides no game: mahjong, poker, bets and
  challenges still have no winner.
- An engine before this version reads an array `setting` as absent
  (`modern`), rejects `spec_version` `"1.7"` and ignores the four keys.
- A worldview text inserted by a transaction still open while a round commits may wait for the owner's next interval to reset, not the next tick.

## 7. Tests

- **Parsing:** a string as today; an array of two to five; unknown keys,
  non-strings and repeats dropped; more than five cut to the first five; one
  left reads as the single world; none left reads `modern`; `"1.7"` accepted.
- **Combining:** a kind any place among the members has fits; a kind no
  place has does not; a premise over a place brings none of `modern`'s kinds
  (`shang` + `unclothed` has no plane); two premises alone read `modern`'s
  list; each of the ten premises alone fits what it fits today;
  `dream` among them; `unclothed` among them takes every clothes path, kind
  and refusal with it, in either order; `savanna` among them takes the
  toilets; `communist_utopia` + `modern` shops; each key reading with its
  world among the members and absent without; the naturism reading and the
  torn line with and without `unclothed` beside `battle_maidens`.
- **The scene line:** a composite's joined line in card order; a single
  world's line unchanged.
- **No change for a single world:** each of the sixty-five, as a string and
  as a one-element array, fits exactly the kinds it fits today.
- **The World system:** `world` on each character with a known `setting`, a
  composite's joined line, none without; the rule with a custom worldview
  and a `world`, the byte-identical payload with a custom worldview and no
  `world`, the rule and the missing `worldview` key without a custom text;
  an owner without a worldview claimed, directed, storied and scanned; a
  `setting` change and a roster change resetting nothing; writing and
  deleting the custom text resetting once.
- **The keys:** the five sentences and their order; `lucky` scaling the
  three kinds and no other; `loves_stealing` over `risky` on
  `commit_crime_together`; wrong shapes read as absent; a prompt without the
  keys byte-identical.

## 8. Rulings

**Owner's:** composite worlds of two to five; the union with a prohibition
winning; the World system following the card's world with the custom
worldview kept, each character bringing her own world; the four keys;
v2.12.

**Engine's calls** (open to overturn): `setting` as string or array, and
how a malformed array reads; which ten worlds are premises and that a
premise brings no list; what counts as a prohibition (the two rules
that say something does not exist) and that a lack is none; any member's key
reading holding; ` + ` in the scene line; no class for a composite; the
`world` field, its text and that a card without a `setting` carries none;
every wording of §3.2 and that the custom worldview wins a conflict;
the reply payload naming the author's world only;
worldview-less owners running with no config switch; the reset rules of
§3.3; the four key names, values and sentences; `lucky` scaling the three
mishap kinds; `cute` and `funny` reading nothing; `loves_stealing` reading
`commit_crime_together` as `love`.

## 9. Left to the builder

- The type that replaces `Setting` in `PersonaTraits` and how the dozen
  readers ask it; `Setting` itself, its lists and its tests stay.
- The SQL of the World system's claim, story and town scans that require a
  worldview row today, and where the hash of "no custom text" is computed.
- How the scene line's text is reached from `art_metadata` alone (the
  roster and story structs hold no full persona), and how the reply's post
  gets its author's `art_metadata`.
- The round's freshness guard for an owner without a row (§3.3).
- Every exhaustive match, DTO, OpenAPI description and table test a new
  key or shape must join.

## 10. Delivery

One code PR into `dev`. Then a docs PR: `docs/eros-character/eros-character-v1.7.md`,
`docs/world-system.md`, `docs/life-events-needs.md`, `docs/api-reference.md`,
`docs/deploying.md`, a migrating guide for §3.3, and every language those
pages exist in. An issue on the client side covers the card editor (several
worlds, the four keys) and the worldview screen. Then v2.12.0.
