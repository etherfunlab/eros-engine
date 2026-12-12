# Migrating to v3.0.0: the world list, the nature class and world rules

**Applies to:**
- downstreams that author character cards, or hold cards written for v2.11.3 or earlier;
- clients that list the worlds, the give items or the event kinds;
- deployments with their own `filter_prompt` for the wardrobe steward;
- crate users who match on `Setting`, `WorldClass`, `GivenItem` or `EventKind`.

No migration, route, frame, config key or card key. `art_metadata.setting` breaks against v2.11.3: fourteen world keys are gone and read as an unknown key does, `steppe` now means herders on the grassland today, `alien_arrival` is a premise, and five worlds have a new scene line. Thirty-eight world keys are new, which makes eighty-nine: seventy places and nineteen premises. A fifth class of worlds, `nature`, changes how she dresses and adds a sentence to her reply prompt. Some worlds carry rules: two refuse weapons, two read a card key their own way, three rule out kinds of clothes, two weigh life events. A `give` has four new items, and life events two new kinds.

**Design:** [`2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-give-items-and-two-life-events-design.md`](../superpowers/specs/2026-12-10-one-pass-over-the-worlds-the-nature-class-world-rules-four-give-items-and-two-life-events-design.md)

The other notes for this release are [the World system follows the card, and character card 1.7](v3-0-0-world-system-follows-the-card.md).

v3.0.1 removed four more keys, `edo`, `great_leap`, `late_qing` and `war_torn`, which leaves eighty-five worlds; the rows below that named one now name what replaces it ([`ask_wear_accessory`, four worlds removed, and character card 1.7.1](v3-0-1-accessory-and-four-worlds.md)).

v3.0.2 removed six more, `doomsday_eve`, `cataclysm`, `iron_curtain`, `literati`, `savanna` and `mythology`, added the premise `no_toilets`, and made `ancient`, `nature`, `uncanny_powers` and `crime_city` premises, which leaves eighty worlds; the rows below that say what to write name what replaces a key that went ([worlds into premises, eight premises, and character card 1.7.2](v3-0-2-worlds-into-premises.md)).

The rules are in:
- [the character card](../eros-character/eros-character-v1.7.md#the-worlds) (every world, its class, its list and its line; the world rules);
- [her world](../life-events-needs.md#her-world), [world rules](../life-events-needs.md#world-rules), [several worlds](../life-events-needs.md#several-worlds) and [an idea, and creating](../life-events-needs.md#an-idea-and-creating);
- [the send route](../api-reference.md#post-compchatsession_idmessagestream) (the give items, the refusals) and [the events route](../api-reference.md#post-v2compsessionsession_idevents) (the kinds);
- [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) and [the picture's audit row](../llm-audit.md#enginechat_images_events).

## The principle

**The world on a card only decides which setting one character lives in.** A finer worldview is written in the card's `backstory`, or in the World system's [worldview](../world-system.md#worldview).

- **A world names no present-day place.** No key and no line is a country, a region or a city of today. An era or a civilisation of the past is a setting (`shang`, `vikings`, `ancient_rome`).
- **A world that the others and the card's text can say is not a key.** That is one remaining world and text, several worlds in an array, or both.
- **A premise is a key only when the engine shows it or the card's text cannot carry it.**

So a world that is not in the list is written with the list and the card's text. The tables below say how.

## The keys that went, moved or changed

A key that went is an unknown key: a card that still writes it reads as `modern`, has no world in the scene tasks' `[角色]` line and carries no `world` in the World system's payloads. There is no alias. In an array it is dropped and the other members stand.

| v2.11.3 key | Now | Write instead |
|---|---|---|
| `hellenistic` | gone | `ancient_greece`, and the era in the card's text |
| `racing` | gone | `modern`, and the racing in the card's text |
| `high_fantasy` | gone | `fantasy`, and the elves and dwarves in the card's text |
| `agrarian` | gone | `nature` for a village of today; `ancient`, and the plough and the loom in the card's text, for the farming age (`ancient` has the list `agrarian` had) |
| `uploaded` | gone into `digital` | `digital`, which has the same list and whose line now says it: 电子未来，人人都是活在数据里的数字生命 |
| `scientists` | gone into `technocracy` | `technocracy`, whose line is now 理工至上，人人崇尚科学与数学，工程师与科学家说了算 |
| `harmony_ru`, `harmony_dao`, `harmony_fo` | one world, `harmony` | `harmony` (大同世界，天下为公，讲信修睦; the `fantasy` class with `watching_show`), and the school in the card's text |
| `card_duelists` | gone | `modern`, and the duels in the card's text |
| `anime` | gone | `modern`, and the style in the card's text |
| `cooking_duels` | gone | `renaissance`, which has the same list, and the duels in the card's text |
| `ai_rule`, `simulation` | gone | `cyberpunk`, which has the same list, and the premise in the card's text |
| `steppe` | kept, with another meaning: 草原上的游牧人家，逐水草而居, the grassland of today, in the `nature` class | `steppe` for herders today; `ancient`, and the nomads in the card's text, for the nomads of old (`ancient` has the list `steppe` had) |
| `alien_arrival` | kept, as a premise | nothing: alone it reads as it did, `modern`'s list. In an array it now brings its line and no list |
| `drowned_world`, `frozen` | kept, in the `nature` class | nothing: each keeps its list to the kind, and gains the nature class's two effects (below) |
| `savanna` | kept; line now 大草原上的部落生活，没有厕所 | nothing |
| `rainforest` | kept; line now 雨林深处的部落生活 | nothing |

`harmony_dao` and `harmony_fo` had the `fantasy` class's list alone; `harmony` adds `watching_show`, as `harmony_ru` did. The other forty-three worlds of v2.11.3 keep their list, their line and their rules.

## Writing a place or a premise that is not a world

### A place of today

A city is `modern`. Herders on the grassland are `steppe`, a fishing village or an island is `seaside`, and a mountain village is `nature`. The place itself goes in `backstory`, and `timezone` sets her clock.

| Where she lives | `setting` | `timezone` |
|---|---|---|
| Poland | `modern` for a city, `nature` for a mountain village | `Europe/Warsaw` |
| the Baltic | `modern` for a city, `seaside` for a fishing village | `Europe/Tallinn`, `Europe/Riga` or `Europe/Vilnius` |
| Hawaii | `seaside`, or `modern` for a city | `Pacific/Honolulu` |
| Kazakhstan | `steppe` for herders, `modern` for a city | `Asia/Almaty` |
| Mongolia | `steppe` for herders, `modern` for a city | `Asia/Ulaanbaatar` |
| the Caucasus | `nature` for a mountain village, `modern` for a city | `Asia/Tbilisi`, `Asia/Yerevan` or `Asia/Baku` |
| Berlin | `modern` | `Europe/Berlin` |
| Scotland | `modern` for a city, `nature` for a village in the hills, `seaside` for an island | `Europe/London` |
| Java | `modern` for a city, `nature` for a mountain village, `seaside` for a fishing village | `Asia/Jakarta` |
| Mexico | `modern` for a city, `nature` for a mountain village, `seaside` for a fishing village | `America/Mexico_City` for the centre of the country |
| Macau | `modern` | `Asia/Macau` |
| Portugal | `modern` for a city, `seaside` for a fishing village | `Europe/Lisbon` |

```json
"art_metadata": {
  "setting": "seaside",
  "timezone": "Europe/Lisbon",
  "hometown": "Porto",
  "backstory": "She lives in a fishing village on the coast of Portugal, an hour north of Lisbon, and sells the morning's catch at the quay."
}
```

- **`backstory` is where the place is written.** The card's `hometown` is where she is from, not where she lives.
- **Who reads it.** Her reply prompt reads `backstory` and `hometown`, and the World system's directors take the card's `art_metadata` whole. The scene director and the scene secretary read only the world's line: for the card above they are told 海边与海岛的渔村，靠打渔与大海为生, and not Portugal. A place that must reach the scene has to come up in the conversation.
- **`timezone`** is her clock: the hour in her replies, her birthday, the hours she invites the user to a meal, and the months it can snow.

### An era with a place's name

| The world | `setting` |
|---|---|
| interwar Vienna | `great_depression` |
| the Balkan powder keg | `upheaval` |
| Victorian Hong Kong | `industrial_revolution` |
| the Republic of China | `upheaval` |
| the Holy Roman Empire, the feudal wars | `medieval` |
| Babylon | `mesopotamia` |
| the Dutch East India Company, the pirates | `age_of_discovery` |
| the matriarchal tribe | `paleolithic` |

The place, the years and who rules go in `backstory`.

### A world another already is

| The world | `setting` |
|---|---|
| the superheroes | `uncanny_powers` |
| the galactic war | `space` |
| the twisted fairy tale | `fairy_tale` |
| the manga artists | `artists` |
| mathematics supreme | `technocracy` |
| the alien visitor | `modern`, with `species: "alien"` |
| the global village | `modern` |
| the analog era | `boom_years`, with `loves_money: false` for a character who does not love money |
| the Shang court with its gods | `["shang", "fantasy"]`, with the gods in `backstory` |
| the electronic future of light and grids | `digital` |

What is particular about it goes in `backstory`.

### Two that became one

| The worlds | `setting` |
|---|---|
| the two ninja villages | `ninja_village` |
| Maya, Aztec | `mesoamerica` |
| the fortress city, the mecha war | `mecha_war` |
| the starship explorers, the moon base, deep space | `deep_space` |

Which village, which people or which ship goes in `backstory`.

### A premise the card's text carries

Each of these is any remaining world and a sentence in the card: `backstory` for the world, `speech_style` for how she talks.

| The premise | Where the sentence goes |
|---|---|
| total surveillance; the doll land; the social experiment; the gatherers without meat; zen; a world gone mad; a world without cameras; a world without computers; a world of women only; a world of men only; a world where everyone is armed | `backstory` |
| a world where nobody can speak; a world where everyone swears; a world where everyone flatters | `backstory` for the world, `speech_style` for how she talks |

No sentence of the card moves a weight, a roll or a gate. A card that needs the engine to act on a premise uses a world that carries the rule: no firearms is `no_firearms`, no clothes is `unclothed`.

## What else is new

- **The nature class.** Seven places: `nature`, `steppe`, `seaside`, `remote_island`, `wild_west`, `drowned_world` and `frozen`. Its base list is `modern`'s without `disco_together`, `on_high_speed_rail_together`, `admiring_art` and `house_viewing_together`, and with `on_the_road` and `on_a_carriage`. With one of its places among her worlds, the wardrobe steward is told 她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走, and her reply prompt gains the sentence 你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。 No `ask_wear` style is refused there.
- **Worlds that refuse weapons.** In `no_firearms` a `give` of `gun` is refused before the judge at no cost. In `atlantis` so are a `give` of `knife` or `gun` and the user's `fight_together`; a spar and a hunt remain.
- **Worlds that read a card key.** In `drinkers` an absent `alcoholic` reads as `true`, and in `eros_first` an absent `sex_addict`. A card that writes `true` or `false` keeps what it writes.
- **Worlds that rule out clothes.** `no_underwear`, `no_outerwear` and `leaf_clothes` each give the wardrobe steward a line and refuse, before the judge and at no cost, an `ask_wear` of a style the rule leaves out. `no_underwear` leaves every style but `underwear` and `lingerie`; `no_outerwear` leaves `underwear`, `lingerie`, `sexy_pajamas`, `swimsuit`, `bathrobe` and `towel`; `leaf_clothes` leaves `leaves` and `leaf`. An ask with no style is not refused; `custom` is refused under `no_outerwear` and `leaf_clothes`.
- **Worlds that weigh events.** In `always_raining`, `raining` weighs three times and `snowing` is never drawn. In `artists`, the two new kinds weigh three times each.
- **Four give items.** `instrument` (件, 乐器), `cassette` (盒, 录音带), `cd` (张, CD) and `vinyl` (张, 黑胶唱片). Each is a valuable: no lingering effect, no need moved, no habit roll, and a persona who loves money takes it two times in three before the judge. They can be given in every world.
- **Two life-event kinds.** `flash_of_inspiration` (灵光一闪, `short`, 30 min) and `creating` (在创作, `short`, 1 h). Both are told, never offline, carry no picture and fit every world. A flash of inspiration makes creating three times as likely for 48 hours.

## Clients

1. **The world list.** Offer the eighty-nine keys of [the character card](../eros-character/eros-character-v1.7.md#the-worlds), and take the fourteen that went out of any picker. A picker that groups them has five classes and the premises. A premise is meant to be laid over a place in an array `setting`; alone it reads `modern`'s list.
2. **Cards you hold.** Rewrite every card whose `setting` is one of the fourteen keys, by the table above. Check every `steppe` card: it now lives on the grassland of today, with phones, buses and planes; a card that meant the nomads of old becomes `ancient` with the nomads in its text. A sealed BYOC card is rewritten and sealed again by whoever seals it.
3. **Places and premises that are not worlds.** Where a user asks for a country, a city, a school or a work of fiction, write it into `backstory` and choose the world by the tables above; set `timezone` for a place of today.
4. **Refusals that cost nothing.** A `give` of `gun` or `knife`, a `fight_together` and an `ask_wear` of a style can now come back refused because of her world, with `action_response` `refuse` and no tier dropped, as a together action her world lacks does. A client that offers these can hide them by the card's `setting`.
5. **Four give items.** Add `instrument`, `cassette`, `cd` and `vinyl` to the valuables.
6. **Two event kinds.** Add `flash_of_inspiration` and `creating` to the event catalog, with their labels. Both are drawable, so a `kinds` filter may name them.
7. **Cards.** No key and no `spec_version` is new: `"1.7"` carries the world list, and a card of any accepted version is read with it.
8. Nothing else changes: the frames, the routes and the other fields are as they were.

## Deployments

Nothing to run: no migration and no config key.

1. **Find the stored genomes that name a key that went**, and `steppe`, before the new image serves:

   ```sql
   SELECT id, name, art_metadata->>'setting' AS setting
   FROM engine.persona_genomes
   WHERE art_metadata->>'setting' IN (
     'hellenistic', 'racing', 'high_fantasy', 'agrarian', 'uploaded',
     'scientists', 'harmony_ru', 'harmony_dao', 'harmony_fo',
     'card_duelists', 'anime', 'cooking_duels', 'ai_rule', 'simulation',
     'steppe'
   );
   ```

   Rewrite them by the table above. Left as they are, the fourteen read as `modern`: the persona draws `modern`'s life events, accepts what `modern` accepts, and names no world to the scene tasks or the World system.
2. **The nature class.** A persona in `steppe`, `drowned_world` or `frozen` gains the nature sentence in her reply prompt on upgrade, and the wardrobe steward, where it runs, dresses her by the nature line.
3. **Your own wardrobe steward prompt.** The steward's payload has a new section, `[世界规则]`, after `[穿衣倾向]` and before `[衣柜]`, only for a persona whose worlds have a clothing line. The shipped example prompt names it in its list of inputs and has one line for it: `有 [世界规则] 时,那是她所在的世界对穿着的规定,先照它来:它不让穿的不穿,哪怕 [穿搭设定]、[衣柜] 或 [上次穿着] 里有;`. A custom `filter_prompt` should carry one too; without it the steward still receives the section and is told nothing about it. The picture's audit row records the section as `inputs.wardrobe.world_rules`.
4. **With the steward off**, no clothing line dresses her: the three clothing worlds then only refuse the styles they rule out.
5. **The story director** reads the two new kinds as it reads every told kind.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **A new world key reads as `modern`**, alone, and is dropped from an array. A card rewritten from `agrarian` to `nature`, or from `harmony_ru` to `harmony`, reads as `modern` there: keep the old cards until the upgrade is settled.
- **`steppe` is the nomads of old again**, in the `fantasy` class, and `alien_arrival` a place.
- **A `give` of `instrument`, `cassette`, `cd` or `vinyl` is rejected** with a `422`. A stored turn that carries one comes back from the history routes without its action: they drop a stored action that does not parse and return the message itself.
- **An async turn queued by this release with a `give` of one of the four items, and driven by the previous image, runs as a plain turn**, with none of its queued parameters, because they no longer parse. Let the queue drain before you roll back.
- **The two kinds are never drawn**, and a `kinds` that names one is a `422`. An event row of either kind is skipped wherever the previous image reads one; neither lasts more than an hour.
- **No world rule applies**: nothing is refused for a world but what v2.11.3 refused, `alcoholic` and `sex_addict` read as the card writes them, the steward's payload has no `[世界规则]`, and no nature sentence is said.

## Crate users

In `eros-engine-core`:
- `events::Setting` loses fourteen variants (`Hellenistic`, `Racing`, `HighFantasy`, `Agrarian`, `Uploaded`, `Scientists`, `HarmonyRu`, `HarmonyDao`, `HarmonyFo`, `CardDuelists`, `Anime`, `CookingDuels`, `AiRule`, `Simulation`) and gains thirty-eight; `Setting::ALL` grows from 65 to 89. An exhaustive `match` changes its arms.
- `events::WorldClass` gains `Nature`; `Setting::class` returns it for the seven places.
- New on `Setting` and on `Worlds`: `has_firearms`, `has_weapons`, `alcoholic` and `sex_addict` (each key as the world reads it), and `wears(WearStyle)`. New on `Setting`: `clothing_line`. New on `Worlds`: `clothing_lines` and `lives_off_the_land`.
- `EventKind::fits` is `false` for `FightingTogether` with a world without weapons among the worlds, and `pde::world_ruled_out` also refuses a `Give` of `Gun` or `Knife` and an `AskWear` of a style the worlds do not leave.
- `events::EventKind` gains `FlashOfInspiration` and `Creating`; `ALL` grows from 85 to 87, and `SPECIAL` stays at 67.
- `types::GivenItem` gains `Instrument`, `Cassette`, `Cd` and `Vinyl`, all valuables.

The server crate's `GivenItemDto` gains the four items, and `EventKindDto` the two kinds.
