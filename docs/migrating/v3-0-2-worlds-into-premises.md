# Migrating to v3.0.2: worlds into premises, eight premises, character card 1.7.2, and the event cue

**Applies to:**
- downstreams that author character cards, or hold cards that name `doomsday_eve`, `cataclysm`, `iron_curtain`, `literati`, `savanna` or `mythology`, or `ancient`, `nature`, `uncanny_powers` or `crime_city` in an array, or `crime_city` at all;
- clients that list the worlds;
- anyone who reads or replays the request of the message she sends when an event of hers starts;
- crate users who match on `Setting`, or use `Worlds::MAX` or `PersonaTraits`.

No migration, route, frame, config key or card key. `art_metadata.setting` breaks against v3.0.1: six world keys are gone and read as an unknown key does, `ancient`, `nature`, `uncanny_powers` and `crime_city` are premises now, and `no_toilets` is a new premise that carries the rule `savanna` had. That leaves eighty worlds, fifty-six places and twenty-four premises. An array keeps up to five places and eight premises, counted apart. `crime_city` reads `risky` and `loves_stealing` its own way, so a `crime_city` card changes even alone. The stage cue of the message she sends when an incident of hers starts now says that the user was not there ([#693](https://github.com/etherfunlab/eros-engine/issues/693)). Character card 1.7.2 differs from 1.7.1 by the world list and the caps; no key is added or removed.

**Design:** [`2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-event-cue-absence-design.md`](../superpowers/specs/2026-12-12-worlds-into-premises-eight-premises-card-v1-7-2-and-event-cue-absence-design.md)

The rules are in:
- [the character card](../eros-character/eros-character-v1.7.2.md#the-worlds) (every world, its class, its list and its line; the world rules; [several worlds](../eros-character/eros-character-v1.7.2.md#several-worlds));
- [her world](../life-events-needs.md#her-world), [world rules](../life-events-needs.md#world-rules) and [several worlds](../life-events-needs.md#several-worlds);
- [how she tells it](../life-events-needs.md#how-she-tells-it) (the cue).

## The six keys that went

A key that went is an unknown key, as in v3.0.0: a card that still writes it reads as `modern`, has no world in the scene tasks' `[角色]` line and carries no `world` in the World system's payloads. In an array it is dropped and the other members stand. There is no alias.

| Key | Why | Write instead |
|---|---|---|
| `doomsday_eve` | The card's text says it. | The place she lives in, with the coming end in `backstory`; `alien_arrival` beside it when that is what comes |
| `cataclysm` | The card's text says it. | The place she lives in, with the cataclysm in `backstory` |
| `iron_curtain` | Merged into `wartime_spy`. | `wartime_spy`, which now reaches through the Cold War: it has `iron_curtain`'s list and `fighting_together`. `police_state` beside it for a watched society |
| `literati` | `philosophers` over a place says it. | `["ancient", "philosophers"]`, or `["renaissance", "philosophers"]` for the list `literati` had, with the age in `backstory` |
| `savanna` | The nature class and a premise say it. | `["paleolithic", "nature", "no_toilets"]`, which has the list `savanna` had and no toilets, and also the nature class's sentence and steward line; `steppe` for a grassland of today |
| `mythology` | The name leans on religion, and `fantasy` has the same list. | `fantasy`, with the gods in `backstory` |

`wartime_spy` is the world of secret agents from the Second World War through the Cold War. Its list is unchanged; its scene line is now 二战到冷战年代的特工世界.

The `modern` class now has twelve places, the `fantasy` class twenty-nine and the `nature` class six. The other worlds keep their list, their line and their rules, but for what follows.

## Four worlds that are premises now

`ancient`, `nature`, `uncanny_powers` and `crime_city` keep their keys and are premises, which can be laid over any place.

| Key | Scene line |
|---|---|
| `ancient` | 古代 |
| `nature` | 大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生 |
| `uncanny_powers` | 有人身怀奇异能力，在暗中对决的世界 |
| `crime_city` | 犯罪率高的城市，人人爱冒险，也爱偷东西 |

- **Alone, the list stays.** Each has the list it had in v3.0.1: `ancient` the `fantasy` class's base and `watching_show`, `nature` the `nature` class's base, `uncanny_powers` and `crime_city` `modern`'s and `fighting_together`. What changes for a card that writes one alone is outside the list: the scene lines of `uncanny_powers` and `crime_city` (above), and the two keys `crime_city` reads (below).
- **Beside a place, no list.** A premise brings no list. `["shang", "ancient"]` has `shang`'s list, and `["fantasy", "nature"]` has `fantasy`'s, with no phone and no plane; in v3.0.1 each had both lists. A card that wants a member's kinds writes a place that has them.
- **With no place, `ancient`, then `nature`, then `modern`.** When none of her worlds is a place, the list is `ancient`'s when `ancient` is among them, else `nature`'s when `nature` is, else `modern`'s. The era decides before the livelihood: `["ancient", "nature"]` is a countryside of antiquity with `ancient`'s list, where v3.0.1 gave both lists. `["ancient", "philosophers"]` has `ancient`'s list, as in v3.0.1.
- **The fight.** With `uncanny_powers` or `crime_city` among her worlds she has `fighting_together`, whatever the places among them have, so the user's `fight_together` is not refused for her world. `atlantis` among them still takes it away. It is the one world-bound kind a premise gives over a place: `["modern", "crime_city"]` has `modern`'s list and `fighting_together`.
- **`nature` over any place.** With `nature` among her worlds the wardrobe steward reads the nature class's line, `她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走`, and her trait sentences end with `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`, over any place: `["medieval", "nature"]` is a farming village of the Middle Ages, with `medieval`'s list, the sentence and the line. The line is there once, however many members of the class give it.

### `crime_city` reads two keys its own way

| Key | Reads |
|---|---|
| `risky` | `neutral` or absent reads as `love`. A card that writes `dislike` keeps it. |
| `loves_stealing` | Reads as `true` unless the card writes `false`. |

Each reading holds wherever the key is read, with `crime_city` alone or anywhere among her worlds. A `crime_city` card that writes neither key therefore changes from v3.0.1, alone as in an array: her reply prompt gains `你爱偷东西。`, and the taste roll reads `risky` as `love` wherever it reads `risky` (on a `sex_together` asked without protection that `love` is folded with `is_virgin` as usual) and reads `love` on a `commit_crime_together`. In `crime_city` `risky` never reads as `neutral`: a card writes `dislike` for her to refuse two times in three wherever `risky` decides the roll, and `loves_stealing: false` to leave a `commit_crime_together` to `risky`.

## `no_toilets`

A new premise, 没有厕所的世界, with the prohibition `savanna` had: life events never draw `using_toilet`, and the user's `toilet_together` is refused before the judge at no cost. Among several worlds it holds for them all. Alone it has `modern`'s list.

## Five places and eight premises

The engine reads an array in the card's order and drops an unknown word, a value that is not a string and a repeat, as before. It then keeps the first five places and the first eight premises that remain, counted apart; in v3.0.1 it kept the first five members of either sort. A sixth place or a ninth premise is dropped where it stands, and the members after it are still read, so the longest array read whole has thirteen members. The members kept stay in the card's order, places and premises interleaved as the card wrote them, which is the order of the scene line and the steward's `[世界规则]`. The engine rejects no card for an array of another length.

A stored array of more than five members that are not all places may keep more of them than it did: six premises, for one, are now all kept.

## The event cue

When an incident of hers starts, the message she sends is generated with a stage cue as the final `user` turn of the request. The cues of twenty-six incident kinds now close, after the kind's own sentence, with `对方当时不在场，还不知道这件事。`, and twenty-three of them then with `你拿起手机，想跟对方说说。`:

| Kinds | Added | Example |
|---|---|---|
| `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`, `scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client`, `got_bumped`, `police_encounter`, `ex_wants_back`, `just_have_sex`, `animal_encounter`, `bird_encounter`, `got_lost`, `missed_ride`, `temp_work`, `ex_message`, `breakup`, `pregnancy_scare`, `period_scare`, `streaking` | both | `（你刚走在路上，被擦撞了一下。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）` |
| `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client` | the first | `（你现在对上级憋着火，很想跟上级吵一架。对方当时不在场，还不知道这件事。）` |

- The sentences belong to the kind, whether the message is told in the `emotional` tone or not.
- A background's state and her period still open the cue: `（你正在外地出差。你刚没赶上车。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`.
- While `traveling_together` is under way she is with the user, and no cue carries them: `got_lost` and `missed_ride` each keep their own cue in which she and the user are together (`got_lost`'s is `（你们一起出来玩，刚迷了路。）`), and every other kind has its cue without them.
- Every other cue is unchanged, `want_quarrel` and `sudden_desire` included. No cue changes with her world.

The sentences keep the message to what happened to her, told to a user who was not there. The cue is never stored, and no route, frame or row changes.

## Clients

1. **The world list.** Offer the eighty keys of [the character card](../eros-character/eros-character-v1.7.2.md#the-worlds): take the six out of any picker, add `no_toilets`, and move `ancient`, `nature`, `uncanny_powers` and `crime_city` among the premises if the picker sorts places from premises.
2. **The caps.** A picker that builds an array allows up to five places and eight premises.
3. **Cards you hold.** Rewrite every card whose `setting` names one of the six, by the table above. Look again at a card that writes one of the four beside a place, which no longer has that member's list, and at a `crime_city` card that writes neither `risky` nor `loves_stealing`. A sealed BYOC card is rewritten and sealed again by whoever seals it.
4. **Cards.** `spec_version` `"1.7.2"` is accepted beside `"1"` through `"1.7.1"`, on the BYOC routes and the genome write routes, and all are read the same way, with 1.7.2's world list and caps.
5. Nothing else changes: the frames, the routes and the fields are as they were.

## Deployments

Nothing to run: no migration and no config key.

1. **Find the stored genomes that name a key that went**, alone or in an array, before the new image serves:

   ```sql
   SELECT id, name, art_metadata->'setting' AS setting
   FROM engine.persona_genomes
   WHERE art_metadata->'setting' ?| array['doomsday_eve', 'cataclysm', 'iron_curtain', 'literati', 'savanna', 'mythology'];
   ```

   Rewrite them by the table above. Left as they are, a lone key reads as `modern`: the persona draws `modern`'s life events and names no world to the scene tasks or the World system.
2. **Find the genomes whose reading changes without a removed key:** an array that names one of the four converted keys, a `crime_city` card that leaves `risky` or `loves_stealing` to its world, and an array longer than five members.

   ```sql
   SELECT id, name, art_metadata->'setting' AS setting
   FROM engine.persona_genomes
   WHERE (jsonb_typeof(art_metadata->'setting') = 'array'
          AND art_metadata->'setting' ?| array['ancient', 'nature', 'uncanny_powers', 'crime_city'])
      OR (art_metadata->'setting' ? 'crime_city'
          AND (coalesce(art_metadata->>'risky', '') NOT IN ('love', 'dislike')
               OR jsonb_typeof(art_metadata->'loves_stealing') IS DISTINCT FROM 'boolean'))
      OR CASE WHEN jsonb_typeof(art_metadata->'setting') = 'array'
              THEN jsonb_array_length(art_metadata->'setting') > 5 END;
   ```

   Nothing has to change: these cards read as the sections above say. Rewrite one only where the new reading is not what it means.
3. **The event message.** Its request ends with the longer cue. A deployment's own system prompts need no change.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **`spec_version` `"1.7.2"` is refused**, on the BYOC routes and the genome write routes. A stored genome is not affected. A sealed BYOC card that says `"1.7.2"` is refused on every request until the client seals it with an earlier version.
- **The six keys read as worlds again.** A card rewritten by the table above reads what it names on either image, except for `no_toilets` (next item).
- **`no_toilets` is an unknown key**: alone it reads as `modern`, with toilets; in an array it is dropped and the other members stand, so `["paleolithic", "nature", "no_toilets"]` has `paleolithic`'s and `nature`'s lists and toilets.
- **The four read as places again**, with their v3.0.1 lines: in an array beside a place each brings its list, and `crime_city` no longer reads `risky` or `loves_stealing`. `wartime_spy` has its v3.0.1 line.
- **An array keeps its first five members again**, places and premises together.
- **The cues are as in v3.0.1**, without the two sentences.

## Crate users

In `eros-engine-core`:
- `events::Setting` loses `DoomsdayEve`, `Cataclysm`, `IronCurtain`, `Literati`, `Savanna` and `Mythology`, and gains `NoToilets`; `Setting::ALL` shrinks from 85 to 80. An exhaustive `match` loses six arms and gains one.
- `Setting::is_premise` is `true` for `Ancient`, `Nature`, `UncannyPowers` and `CrimeCity` too, and for `NoToilets`. `Setting::class` still gives `Ancient` the `fantasy` class and `Nature` the `nature` class. `Setting::has_toilets` is `false` for `NoToilets` alone.
- `Worlds::MAX` is gone. `Worlds::PLACES` (5) and `Worlds::PREMISES` (8) cap the places and the premises apart, and `Worlds::of` keeps the first of each, in the slice's order.
- `Setting::risky`, `Setting::loves_stealing`, `Worlds::risky` and `Worlds::loves_stealing` are new: each takes what the card writes and returns the key as the world, or her worlds, read it. `PersonaTraits::risky` and `PersonaTraits::loves_stealing` hold the keys as her worlds read them, so a caller that builds `PersonaTraits` itself reads the card through these.
- `EventKind::fits` on a `Worlds` follows the list rule and the fight rule above, and `Worlds::lives_off_the_land` is `true` with `Nature` among the worlds, over any place.

The server crate accepts `spec_version` `"1.7.2"`.
