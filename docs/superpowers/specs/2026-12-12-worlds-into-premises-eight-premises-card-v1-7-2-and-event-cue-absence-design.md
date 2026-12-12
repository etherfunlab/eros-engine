# Worlds into premises, eight premises, character card 1.7.2, and the event cue's absence sentences — design

Release: v3.0.2.

## 1. Intent

- **Composite worlds make some single worlds redundant.** Since card 1.7 a card can live in
  several worlds at once. A world that a premise laid over an existing place can say, with the
  card's text for the rest, no longer needs a key of its own. Six worlds go for that reason, and
  five more stop being places and become premises that can be laid over any place.
- **More premises need more room.** With twenty-four premises, five array members shared by
  places and premises is too few. A card may carry eight premises, about half of them less the
  combinations nobody would write, and its places are counted apart.
- **The card's version follows its world list.** A list of eighty worlds is card 1.7.2.
- **The message she sends when an event of hers starts gets the event's owner wrong**
  ([#693](https://github.com/etherfunlab/eros-engine/issues/693)): the user is cast as the other
  person in it, or the event is handed to the user. The cue says what happened to her and nothing
  about the user. Two sentences added to the cue say that the user was not there and that she is
  now telling them.

## 2. Goals, non-goals, anti-goals

Goals:

- `doomsday_eve`, `cataclysm`, `iron_curtain`, `literati`, `savanna` and `mythology` are gone from
  the world list;
- `crime_city`, `uncanny_powers`, `ancient` and `nature` keep their keys and are premises;
- `no_toilets` is a new premise that carries the rule `savanna` had;
- `wartime_spy` covers the Cold War years too;
- a card's `setting` holds up to five places and up to eight premises;
- `spec_version` `"1.7.2"` is accepted, and the card's document is `eros-character-v1.7.2.md`;
- the cues of twenty-six incident kinds carry the absence sentences (§7).

Non-goals:

- an alias for a removed world, or a rewrite of stored cards;
- any other change to the list, the classes' base lists, or the rules of the worlds that stay;
- the owner header on the reply prompt's `[now]` event lines;
- the wish kinds, `sudden_desire` and `want_quarrel` (a quarrel with the user): a persona who
  takes the user along there is in character;
- a cue that changes with the world, or with the path the message is written on;
- a card key.

Anti-goals:

- a card that writes one of the four converted keys alone having another list of world-bound
  kinds than in v3.0.1;
- `["ancient", …premises]` reading `modern`'s list, with planes and selfies in antiquity;
- an absence sentence while the two are travelling together.

## 3. Approaches

**How a premise that had a list of its own reads.** Until now every premise read `modern`'s list
when no place stood beside it. `ancient` and `nature` had lists of their own, and
`uncanny_powers` and `crime_city` each had one kind more than `modern`.

1. *All four read as the nineteen do*: no list ever. The least code. `"ancient"` alone gets
   planes, and the replacement for `literati` (`["ancient", "philosophers"]`) reads as the present
   day. Rejected by the user.
2. *A third sort of world* between place and premise, with rules of its own for lists. It says the
   same as 3 with one more concept in the card's document. Rejected.
3. **Chosen.** They are premises, and the list rule gains two clauses: with no place among her
   worlds, `ancient` or `nature` gives the list in place of `modern`; and `fighting_together` is a
   rule of `uncanny_powers` and `crime_city`, held wherever they stand. A card that writes one of
   the four alone has the list it had in v3.0.1.

**How the eight are counted.** One cap of eight shared by places and premises is one constant,
but a card with a place has seven premises left. The user chose two caps: five places, as now,
and eight premises, counted apart.

**Where the absence sentences go.** #693 measured four ways of giving the event. Moving the event
into `[now]` had the fewest wrong messages and left the event unmentioned in a third of them. The
sentences are appended inside the cue's brackets, as #693 proposes.

## 4. The world list

### 4.1 Removed

| Value | Why | What a card writes in its place |
|---|---|---|
| `doomsday_eve` | The card's text says it. | The place she lives in, with the coming end in `backstory`; `alien_arrival` beside it when that is what comes. |
| `cataclysm` | The card's text says it. | The place she lives in, with the cataclysm in `backstory`. |
| `iron_curtain` | Merged into `wartime_spy`. | `wartime_spy`, with `police_state` beside it for a watched society. |
| `literati` | `philosophers` over a place says it. | `["ancient", "philosophers"]`, or `["renaissance", "philosophers"]` for the list `literati` had, with the age in `backstory`. |
| `savanna` | The nature class and a premise say it. | `["paleolithic", "nature", "no_toilets"]`, which has the list `savanna` had; `steppe` for a grassland of today. |
| `mythology` | The name leans on religion, and `fantasy` has the same list. | `fantasy`, with the gods in `backstory`. |

A removed value is an unknown word: alone it reads as `modern`, and in an array it is dropped.
There is no alias.

### 4.2 `wartime_spy`

`wartime_spy` is the world of secret agents from the Second World War through the Cold War. Its
list is unchanged (`modern`'s base, adds `fighting_together`, removes `taking_selfie`, `gaming`,
`disco_together`, `on_high_speed_rail_together`). Its scene line becomes
`二战到冷战年代的特工世界`.

### 4.3 Counts

Eighty values: fifty-six places and twenty-four premises.

| Class | Places | Leaves |
|---|---|---|
| `modern` | 12 | `uncanny_powers`, `doomsday_eve`, `iron_curtain`, `crime_city`, `cataclysm` |
| `fantasy` | 29 | `ancient`, `mythology`, `literati`, `savanna` |
| `scifi` | 7 | — |
| `cyber` | 2 | — |
| `nature` | 6 | `nature` |

## 5. Five premises

A premise has no era or land of its own and can be laid over any place. Five join the nineteen.

| Value | Premise | Rule | Scene line |
|---|---|---|---|
| `ancient` | The era is antiquity. | Gives the list when no place does (§5.1). | 古代 |
| `nature` | People live off the land: farming, herding, fishing, hunting and the woods. | Gives the list when no place and no `ancient` does (§5.1); the nature class's two effects (§5.2). | 大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生 |
| `uncanny_powers` | Some people have strange powers and duel in secret. | `fighting_together` (§5.3). | 有人身怀奇异能力，在暗中对决的世界 |
| `crime_city` | A city with a high crime rate, where everyone takes risks and steals. | `fighting_together` (§5.3); reads `risky` and `loves_stealing` its own way (§5.4). | 犯罪率高的城市，人人爱冒险，也爱偷东西 |
| `no_toilets` | A world without toilets. | No toilets (§5.5). | 没有厕所的世界 |

### 5.1 The list when no place gives one

The world-bound kinds she has, read from her worlds:

1. **One world.** Its own list, as now. `ancient` alone has the `fantasy` class's base and
   `watching_show`; `nature` alone has the `nature` class's base; `uncanny_powers` and
   `crime_city` alone have `modern`'s list and `fighting_together`; `no_toilets` alone has
   `modern`'s list. Each of the four converted keys alone has the list it had in v3.0.1. What
   changes for such a card is outside the list: the scene lines of `uncanny_powers` and
   `crime_city` (above), and the two keys `crime_city` now reads its own way (§5.4).
2. **Several worlds with a place among them.** She has a kind when any place among them has it.
   No premise brings a list: `["shang", "ancient"]` has `shang`'s list, and `["fantasy", "nature"]`
   has `fantasy`'s, with no phone and no plane.
3. **Several worlds, none of them a place.** The list is `ancient`'s when `ancient` is among
   them; else `nature`'s when `nature` is; else `modern`'s, as now. The era decides before the
   livelihood: `["ancient", "nature"]` is a countryside of antiquity and has `ancient`'s list.

`dream` among them still has every world-bound kind. The prohibitions still take a kind from all
of them (`unclothed`, `atlantis`).

### 5.2 `nature` and the nature class

The nature class's two effects hold with `nature` among her worlds as they do with a place of the
class: the wardrobe steward's line `她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走`
and the trait sentence `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。` They
hold over any place: `["medieval", "nature"]` is a farming village of the Middle Ages, with
`medieval`'s list, the sentence and the line. The steward's line is still there once, however
many members give it.

The class keeps its name and its base list. Its places are `steppe`, `drowned_world`, `frozen`,
`seaside`, `remote_island` and `wild_west`.

### 5.3 `fighting_together`

With `uncanny_powers` or `crime_city` among her worlds she has `fighting_together`, whatever the
places among them have, so the user's `fight_together` is not refused for her world. `atlantis`
among them still takes it away: weapons do not exist there. This is the one bound kind a premise
gives over a place.

### 5.4 `crime_city` reads two keys its own way

| Key | Reads |
|---|---|
| `risky` | `neutral` or absent reads as `love`, as `naturism` does in `battle_maidens`. A card that writes `dislike` keeps it. |
| `loves_stealing` | Reads as `true` unless the card writes `false`, as `loves_money` does in `boom_years`: her reply prompt has `你爱偷东西。`, and a `commit_crime_together` is taken as that key takes it. |

Each reading holds wherever the key is read, with `crime_city` alone or anywhere among her
worlds. A `crime_city` card of v3.0.1 that writes neither key therefore changes: her reply prompt
gains `你爱偷东西。`, and the taste roll reads `love` on every action that reads `risky` (the
thrill group, a bet, a fight or a spar, a `sex_together` asked without protection) and on a
`commit_crime_together`.

### 5.5 `no_toilets`

The prohibition `savanna` carried: life events never draw `using_toilet`, and the user's
`toilet_together` is refused before the judge at no cost. Among several worlds it holds for them
all. Alone, `no_toilets` has `modern`'s list.

## 6. Five places and eight premises

`setting` is a string, or an array. The engine reads an array in the card's order, drops an
unknown word, a value that is not a string and a repeat, then keeps the first five places and the
first eight premises that remain, each in the card's order. A sixth place or a ninth premise is
dropped where it stands, and the members after it are still read. The longest array the engine
reads whole has thirteen members. One member left is that world; none left reads as `modern`. The
engine rejects no card for an array of another length.

The order of the members that are kept is the card's, places and premises interleaved as the card
wrote them: the scene line and the steward's `[世界规则]` read that order.

Everything else about several worlds is as in card 1.7.1.

## 7. The event cue's absence sentences

Two sentences, appended inside the brackets of the kind's cue, after its own sentence:

- **S1** `对方当时不在场，还不知道这件事。`
- **S2** `你拿起手机，想跟对方说说。`

| Kinds | Appended | Example |
|---|---|---|
| `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`, `scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client`, `got_bumped`, `police_encounter`, `ex_wants_back`, `just_have_sex` | S1 and S2 | `（你刚走在路上，被擦撞了一下。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）` |
| `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client` | S1 | `（你现在对上级憋着火，很想跟上级吵一架。对方当时不在场，还不知道这件事。）` |
| `animal_encounter`, `bird_encounter`, `got_lost`, `missed_ride`, `temp_work`, `ex_message`, `breakup`, `pregnancy_scare`, `period_scare`, `streaking` | S1 and S2 | `（你刚没赶上车。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）` |

- The sentences belong to the kind, not to the path: a kind of the first two rows carries them
  whether the deployment writes its message in the emotional tone or not.
- A background's state and her period still open the cue, before the kind's sentence:
  `（你正在外地出差。你刚没赶上车。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`
- While `traveling_together` is under way she is with the user, and no cue carries a sentence:
  `got_lost` and `missed_ride` keep the cue in which the two are together
  (`（你们一起出来玩，刚迷了路。）`), and each of the other twenty-four kinds has its v3.0.1 cue.
  No together wording is written for them. The sentences are therefore appended where the
  background is known (`event_cue`).
- Every other cue is unchanged.
- `手机` is said in every world, as `顾不上看手机` already is: no cue changes with a world.

**What was measured.** Replays on prompts of a production deployment, four chat models, labels by
a three-model judge panel with no human calibration:

| Kinds | Wrong, v3.0.1 cue | With S1 | With S1 and S2 | Tells the user about her own event, v3.0.1 → chosen |
|---|---|---|---|---|
| The thirteen of the first row (emotional prompt) | 29.1% | 9.3% | 4.5% | 55.2% → 83.1% |
| The three `want_quarrel_*` (emotional prompt) | 15.2% | 8.6% | 9.2% | 70.1% → 78.4% |
| The ten of the third row (default prompt with chat history) | 21.6% | 7.5% | 6.1% | 43.7% → 83.2% |

Known and accepted: with S1 and S2 one of the four models stays near its baseline on the ten
default-path kinds, and messages that do not mention the event rise by a few points on the
thirteen. The aim is fewer wrong messages, not none.

## 8. Character card 1.7.2

- `spec_version` `"1.7.2"` is accepted beside every earlier version: the accept list, its test,
  the doc comments that name the versions, and `openapi.json`, as the 1.7.1 release did. Nothing
  in the engine writes a version.
- `docs/eros-character/eros-character-v1.7.2.md` is the card's document: 1.7.1's with the list of
  §4 and §5, the caps of §6, and no key added. `eros-character-v1.7.1.md` stays as the record of
  1.7.1, and 1.7.2's Versions section names what changed and links the migrating guide.
- A card of any version reads the eighty values and the new caps: `art_metadata` is an open
  object, and the version gates nothing.

## 9. Documents

Documents go in a pull request of their own, after the code.

- `docs/eros-character/eros-character-v1.7.2.md`, and the references to the current card version
  wherever 1.7.1 is named as current (`byoc`, `api-reference`, `deploying`, `model-config`,
  `life-events-needs`, in both languages where both exist).
- `docs/life-events-needs.md` and `.zh.md`: the world list, the classes, the premises, several
  worlds, and the cues of §7.
- `docs/migrating/v3-0-2-worlds-into-premises.md`: the table of §4.1; what changes for a card
  that wrote one of the four converted keys in an array (it no longer brings a list beside a
  place); what changes for a card that wrote `crime_city` alone (§5.4); the caps; `no_toilets`.
- New text in Chinese documents is Simplified Chinese; the spec and the migrating guide are
  English only.
- No document names a present-day place or a franchise, and none refers to a private repository.

## 10. Left to the builder

- How `Worlds` holds thirteen members and counts the two caps.
- Where the list rule of §5.1 and the rule of §5.3 sit in `Worlds::has_bound`, and whether
  `ancient` and `nature` keep their class in `Setting::class`.
- How `Worlds` reads `risky` and `loves_stealing`, after the pattern of `naturism` and
  `loves_money`.
- The tests: every test that pins the list, a count, a removed key, a cap of five or a cue of the
  twenty-six kinds is updated to this design; an assertion is not weakened to pass.
- The split into pull requests. One feature pull request may carry §4 to §8, with `Fixes #693`
  in its squash commit; the documents follow in their own.

## 11. Decided by the user, and calls made in this design

Decided by the user:

- the six removals and their reasons; `iron_curtain` merged into `wartime_spy`;
- `crime_city`, `uncanny_powers`, `ancient` and `nature` become premises; `crime_city` is a city
  with a high crime rate where everyone is `risky` and loves stealing;
- with no place among her worlds, `ancient` and `nature` give their own list;
- `fighting_together` stays with `uncanny_powers` and `crime_city` as a rule;
- eight premises, with places counted apart at five;
- the no-toilets rule lives on as the premise `no_toilets`;
- card 1.7.2;
- S1 and S2 on the ten default-path kinds; the `[now]` owner header is not part of this release.

Calls made in this design, open to correction:

- `ancient` before `nature` before `modern` when no place gives the list (§5.1);
- the nature class's two effects follow the `nature` premise over any place (§5.2);
- `risky` read as `neutral`-or-absent → `love`, and `loves_stealing` as `true` unless `false`,
  with its trait sentence (§5.4);
- the scene lines of `wartime_spy`, `uncanny_powers`, `crime_city` and `no_toilets`;
- the key `no_toilets`;
- the replacements of §4.1 beyond those the user named (`literati`, `mythology`);
- a member beyond a cap is dropped where it stands and later members are still read (§6);
- the sentences belong to the kind whatever the path (§7);
- no sentence while the two are travelling together, and no together wording for those kinds
  (§7);
- a `crime_city` card alone takes the two key readings, so it changes from v3.0.1 (§5.4).
