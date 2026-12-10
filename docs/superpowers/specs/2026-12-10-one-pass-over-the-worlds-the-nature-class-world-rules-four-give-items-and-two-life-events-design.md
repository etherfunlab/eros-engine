# One pass over the worlds, the nature class, world rules, four give items and two life events — Design

- **Date:** 2026-12-10
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: breaking for
  `art_metadata.setting` (fourteen released world keys go, one changes its
  meaning, one becomes a premise; §3.3), additive otherwise (thirty-eight
  new `setting` values, four `give` items, two drawable life-event kinds, one
  line in the wardrobe steward's payload). No new route, frame, config key
  or card key.
- **Owner:** enriquephl (sole dev)
- **Release:** v3.0.0, with card v1.7 (v2.12 is not released; card v1.7
  ships once, with this world list)
- **Builds on:** `2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-design.md`
  (composite worlds, places and premises, prohibitions, a world's reading of
  a card key), `2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md`
  (the sixty-five worlds), `2026-12-09-world-classes-six-together-actions-leaf-makeup-thunder-design.md`
  (classes, base lists, the follow-on prior of thunder),
  `2026-12-01-ask-wear-design.md` and the wardrobe steward's specs.

## 1. Intent

1. **One pass over every world.** Eighty-five more were asked for; with the
   sixty-five released a day earlier that made a hundred and fifty, many of
   them the same world under another name, or a premise nothing in the
   engine would show. Every one was held to one test (§2) and eighty-nine
   remain: seventy places and nineteen premises.
2. **A fifth class, `nature`:** life lived off the land. Unlike the other
   four it has an effect of its own, on how she dresses and on how she sees
   getting by.
3. **World rules.** A world may now carry a line for the wardrobe steward,
   beside more prohibitions, key readings and weights.
4. **Four give items:** an instrument, and an album on cassette, CD or vinyl.
5. **Two life events:** a flash of inspiration, and creating.

**Goals.** The above. **Non-goals.**

- No new card key and no new `spec_version`: card v1.7 carries the worlds.
- No alias for a world key that goes: it reads as an unknown key does.
- No world whose premise removes her say: the judge, her refusals and their
  costs stay as they are in every world.
- No rule reaches the judge, the picture composer, the voice prompt or the
  scene director beyond the scene line every world has.

**Anti-goal.** A card whose world is untouched by §3.3 and names none of the
new worlds gets byte-for-byte the prompts, draws, refusals and thresholds it
gets today, except where a new item or kind is itself in play.

## 2. What a world on a card is for

The owner's principle: **the world on a card only decides which setting one
character lives in.** A finer worldview is written in the card's `backstory`
or in the World system's worldview. Two rules follow.

- **A world names no present-day place.** No key or line is a country, a
  region or a city of today. An era or a civilisation of the past is a
  setting (`shang`, `edo`, `ancient_rome`).
- **A world that can be put together from the others goes.** That is: from
  one remaining world and text; from a composite of remaining worlds; or
  from a composite and text. A world stays when it carries a rule no card
  can reproduce, a list no other has, or a line no other covers.
- **A premise stays only when the engine can show it or the card's text
  cannot carry it.** A premise that would be a line and nothing else, or
  that a sentence in the card says as well, is not a world.

## 3. The worlds

Shorthand for differences that recur:

- **PREWAR:** removes `taking_selfie`, `gaming`, `disco_together`,
  `on_high_speed_rail_together`.
- **INDUSTRIAL:** `industrial_revolution`'s adds and removes.
- **RENAISSANCE**, **CLASSICAL:** the add lists `renaissance` and
  `ancient_rome` use.
- **as `space`:** `space`'s adds and removes.

A row marked *new* is a key this version adds; every other row is a released
world, unchanged unless §3.3 names it.

### 3.1 Places (70)

**The modern class (20).** Released, unchanged: `modern`,
`industrial_revolution`, `wartime_spy`, `communist_utopia`,
`monster_trainer`, `dream`, `upheaval`, `war_torn`, `rebuilding`,
`uncanny_powers`, `outbreak`, `boom_years`. New:

| key | line | difference |
|---|---|---|
| `doomsday_eve` | 审判日就要到来的末日前夕 | |
| `iron_curtain` | 冷战年代，铁幕两侧互相提防 | PREWAR |
| `great_depression` | 大萧条的年代，百业凋敝 | PREWAR; adds `on_a_carriage` |
| `great_leap` | 大跃进的年代，全民炼钢，吃公社食堂 | PREWAR |
| `crime_city` | 犯罪横行的阳光都市，人人都想捞一票 | adds `fighting_together` |
| `late_qing` | 清朝末年，洋人的黑船开到了家门口 | INDUSTRIAL |
| `beastfolk_town` | 人与兽人混居的市井小城，日子邋遢散漫 | |
| `cataclysm` | 大灾变降临的一年，山崩海啸，人人逃难 | adds `on_the_road` |

**The fantasy class (34).** Released, unchanged: `fantasy`, `mythology`,
`battle_maidens`, `mmorpg`, `paleolithic`, `ancient`, `medieval`, `shang`,
`renaissance`, `age_of_discovery`, `ancient_rome`, `ancient_greece`,
`ancient_egypt`, `wizard_school`, `literati`, `dawn_of_creation`,
`dark_age`, `body_cult`, `arabian_nights`. Released, with a new line (§3.3):
`savanna`, `rainforest`. From three released worlds (§3.3): `harmony`. New:

| key | line | difference |
|---|---|---|
| `ninja_village` | 忍者的隐里 | |
| `fairy_tale` | 童话世界，公主、城堡与会说话的动物 | adds `watching_show` |
| `vikings` | 维京海盗的时代 | |
| `vedic` | 吠陀时代 | adds `watching_show` |
| `edo` | 江户幕府的时代 | RENAISSANCE |
| `mesopotamia` | 两河流域的美索不达米亚 | CLASSICAL |
| `dinosaur_age` | 恐龙横行的时代 | removes `on_a_carriage` |
| `atlantis` | 亚特兰蒂斯，人人耽于享受：泡汤、按摩、桑拿、美酒、烟草与药草，没有武器，爱穿漂亮衣服，爱照镜子 | CLASSICAL; removes `fighting_together` |
| `slave_feudal` | 奴隶制的封建社会，主人与奴隶界限分明 | adds `watching_show` |
| `silk_road` | 西域丝绸之路上的驼队与绿洲城邦 | RENAISSANCE |
| `mesoamerica` | 玛雅、阿兹特克的古文明城邦 | adds `watching_show` |
| `land_of_the_dead` | 亡灵的国度，逝者在节日里与家人团聚 | adds `watching_show` |

**The scifi class (7).** Released, unchanged: `steampunk`, `wasteland`,
`space`, `last_train`. New:

| key | line | difference |
|---|---|---|
| `atompunk` | 原子朋克 | |
| `deep_space` | 人类在太空航行与定居的时代：深空飞船、星际舰队与月球基地 | as `space` |
| `mecha_war` | 人类驾驶巨型人形兵器迎击来敌的时代，从地球的要塞都市打到太空殖民地 | as `space` |

**The cyber class (2).** Released: `cyberpunk`, unchanged; `digital`, with a
new line (§3.3).

**The nature class (7).** §4.

### 3.2 Premises (19)

A premise has no list: alone it reads `modern`'s (`unclothed`, as before,
`modern`'s without `saw_clothes`), and in a composite it brings its line and
its rules (card v1.7 §2.2).

Released, unchanged: `unclothed`, `artists`, `philosophers`, `economists`,
`eternal_night`, `eternal_day`, `survival_crisis`. Released, with a new line
(§3.3): `technocracy`. A released place that becomes a premise (§3.3):
`alien_arrival`. New:

| key | line | rule |
|---|---|---|
| `police_state` | 警察国家，处处有人盯着 | |
| `penguin_rule` | 企鹅统治人类的世界 | |
| `time_currency` | 时间就是货币的世界，寿命可以买卖 | |
| `drinkers` | 人人爱喝酒、味觉灵敏的世界 | key reading (§5.2) |
| `eros_first` | 性爱至上的世界，人人把欢爱看作头等大事 | key reading (§5.2) |
| `no_underwear` | 没有人穿内衣的世界 | clothing (§5.3) |
| `no_outerwear` | 没有人穿外衣的世界，只穿内衣、泳装、浴袍、浴巾和性感睡衣 | clothing (§5.3) |
| `leaf_clothes` | 只能用树叶当衣服的世界 | clothing (§5.3) |
| `no_firearms` | 没有热兵器的世界 | prohibition (§5.1) |
| `always_raining` | 雨下个不停的世界 | weight (§5.4) |

### 3.3 What changes among the released sixty-five

| world | what happens | in its place |
|---|---|---|
| `hellenistic` | goes | `ancient_greece`, and the era in the card's text |
| `racing` | goes | `modern`, and the racing in the card's text |
| `high_fantasy` | goes | `fantasy`, and the elves and dwarves in the card's text |
| `agrarian` | goes | `nature` for a village of today; `ancient` and text for the plough and the loom (the same list `agrarian` had) |
| `uploaded` | goes into `digital`, whose line becomes 电子未来，人人都是活在数据里的数字生命 | `digital` (the same list) |
| `card_duelists` | goes | `modern`, and the duels in the card's text |
| `anime` | goes | `modern`, and the style in the card's text |
| `cooking_duels` | goes | `renaissance` (the same list), and the duels in the card's text |
| `ai_rule`, `simulation` | go | `cyberpunk` (the same list), and the premise in the card's text |
| `scientists` | goes into `technocracy`, whose line becomes 理工至上，人人崇尚科学与数学，工程师与科学家说了算 | `technocracy` |
| `harmony_ru`, `harmony_dao`, `harmony_fo` | become one world, `harmony`: 大同世界，天下为公，讲信修睦; fantasy, adds `watching_show` | `harmony`, and the school in the card's text |
| `steppe` | moves to the nature class and to the present: 草原上的游牧人家，逐水草而居 (§4) | `ancient` and text for the nomads of old (the same list `steppe` had) |
| `drowned_world`, `frozen` | move to the nature class; their lists stay to the kind | |
| `alien_arrival` | becomes a premise; alone it reads as before | |
| `savanna` | line becomes 大草原上的部落生活，没有厕所 | |
| `rainforest` | line becomes 雨林深处的部落生活 | |

A key that goes is an unknown key: a card that still writes it reads as
`modern`, with no scene line and no `world` in the World system. The other
forty-three released worlds are untouched, lists, lines and rules.

### 3.4 Asked for and not added

Fifty of the eighty-five worlds asked for are not keys. Each is
written with a remaining world and the card's text, and the migrating guide
gives the recipe.

- **Present-day places** (§2): Poland, the Baltic, Hawaii, Kazakhstan,
  Mongolia, the Caucasus, Berlin, Scotland, Java, Mexico, Macau, Portugal.
  A city is `modern`; herders on the grassland are `steppe`; a fishing
  village or an island is `seaside`; a mountain village is `nature`. The
  place goes in `backstory`, and `timezone` sets her clock.
- **An era with a place's name:** interwar Vienna (`great_depression`), the
  Balkan powder keg (`war_torn`), Victorian Hong Kong (`late_qing`), the
  Republic of China (`upheaval`), the Holy Roman Empire and the feudal wars
  (`medieval`), Babylon (`mesopotamia`), the Dutch East India Company and the
  pirates (`age_of_discovery`), the matriarchal tribe (`paleolithic`).
- **A world another already is:** the superheroes (`uncanny_powers`), the
  galactic war (`space`), the twisted fairy tale (`fairy_tale`), the manga
  artists (`artists`), mathematics supreme (`technocracy`), the alien visitor
  (`modern` and `species`), the global village (`modern`), the analog era
  (`boom_years` with `loves_money: false`), the investiture of the gods
  (`["shang", "mythology"]`).
- **Two that became one:** the two ninja villages (`ninja_village`), Maya and
  Aztec (`mesoamerica`), the fortress city and the mecha war (`mecha_war`),
  the starship explorers and the moon base with deep space (`deep_space`).
- **A premise the card's text carries, or that nothing would show** (§2):
  total surveillance, the doll land, the social
  experiment, the gatherers without meat, zen, a world gone mad, a world
  where nobody can speak, a world without cameras, without computers, of
  women only, of men only, where everyone is armed, where everyone swears,
  where everyone flatters. Each is any remaining world and
  a sentence in the card: `backstory` for the world, `speech_style` for how
  she talks.

One more world asked for was there already: the electronic future of light
and grids is `digital`.

## 4. The nature class

The owner's definition: the natural world; primary industries (farming,
herding, fishing, hunting, forestry) carry life; it may have modern
technology, be touched by fantasy, or come after a collapse; on the whole it
is close to modern; and the class bears on how she dresses and on her
philosophy of getting by.

### 4.1 The base list

`modern`'s base without `disco_together`, `on_high_speed_rail_together`,
`admiring_art` and `house_viewing_together`, with `on_the_road` and
`on_a_carriage`.

### 4.2 The worlds

| key | line | difference |
|---|---|---|
| `nature` *(new)* | 大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生 | |
| `steppe` | 草原上的游牧人家，逐水草而居 | |
| `seaside` *(new)* | 海边与海岛的渔村，靠打渔与大海为生 | |
| `remote_island` *(new)* | 与世隔绝的小岛 | removes `on_a_plane`, `on_a_train`, `business_trip`, `on_a_carriage` |
| `wild_west` *(new)* | 西部牛仔的年代 | adds `fighting_together`; removes `taking_selfie`, `gaming`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving` |
| `drowned_world` | 陆地全部沉没，人类在海上漂流求生 | its list stays `on_a_cruise`, `fighting_together` |
| `frozen` | 冰封的世界，人类在冰雪里求生 | its list stays `cycling_together`, `car_buying_together`, `driving`, `on_the_road`, `fighting_together` |

A world before industry does not join, whatever its spirit: the base is
close to modern, and `savanna`, `rainforest`, `paleolithic`,
`dawn_of_creation`, `vikings` and `dinosaur_age` would gain phones and
planes. They stay in the fantasy class.

### 4.3 The two effects

With a place of the nature class among her worlds:

- **Dress.** The wardrobe steward's payload carries, in `[世界规则]` (§5.3):
  `她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走`. No `ask_wear`
  style is refused.
- **Philosophy.** Her trait sentences gain one, after `funny`'s:
  `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`

Both hold for the place, not for the class of a composite (a composite has
none): one nature place among the members is enough. No other class has an
effect.

## 5. World rules

A world may carry any of four things beyond its line and its list. In a
composite every member's rules hold together (card v1.7 §2.2).

### 5.1 Prohibitions

Card v1.7 has two (no clothes, no toilets). This version adds:

| world | what does not exist | what follows |
|---|---|---|
| `no_firearms` | firearms | a `give` of `gun` is refused before the judge at no cost |
| `atlantis` | weapons | `fighting_together` never fits (so `fight_together` is refused before the judge at no cost); a `give` of `knife` or `gun` is refused the same way |
| `no_underwear`, `no_outerwear`, `leaf_clothes` | kinds of clothes | §5.3 |

A prohibition wins over whatever another member has.

### 5.2 A world's reading of a card key

| world | key | reads |
|---|---|---|
| `drinkers` | `alcoholic` | absent reads `true`; a written value stands |
| `eros_first` | `sex_addict` | absent reads `true`; a written value stands |

Each holds for every reader of the key, as `outbreak`'s reading of
`hygienic` does.

### 5.3 A line for the wardrobe steward

A world may carry one clothing line. The steward's payload gains a
`[世界规则]` section holding it, after `[穿衣倾向]`; a composite with several joins them
with `；` in the card's order. Three worlds' lines are rules that also
exclude `ask_wear` styles: an ask for an excluded style is refused before
the judge at no cost.

| world | steward line | `ask_wear` styles that remain |
|---|---|---|
| `no_underwear` | 这个世界没有人穿内衣 | every style but `underwear` and `lingerie` |
| `no_outerwear` | 这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣 | `underwear`, `lingerie`, `sexy_pajamas`, `swimsuit`, `bathrobe`, `towel` |
| `leaf_clothes` | 这个世界的衣服只有树叶做的 | `leaves`, `leaf` |
| a nature place (§4.3) | 她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走 | every style |

In a composite the styles that remain are those every rule allows. In
`no_underwear` the `underwear` card key rolls nothing and its leaning is left
out of `[穿衣倾向]`. A `custom` style is refused under `no_outerwear` and
`leaf_clothes`. `strip`, `ask_strip` and a clothing `gift` are untouched.
With `unclothed` among the members the steward is not asked at all, as today.

### 5.4 Weights

| world | kind | weight |
|---|---|---|
| `always_raining` | `raining` | three times; `snowing` is never drawn |
| `artists` | `flash_of_inspiration`, `creating` (§7) | three times each |

## 6. Four give items

| item | word | measure |
|---|---|---|
| `instrument` | 乐器 | 件 |
| `cassette` | 录音带 | 盒 |
| `cd` | CD | 张 |
| `vinyl` | 黑胶唱片 | 张 |

Each is a valuable, as `flower`, `artwork` and `camera` are: no curve and no
lingering effect, no need moved, no habit roll; a `loves_money` persona reads
the give as `love` in the taste roll; an accepted give writes the journal
row every give writes and no possession. They can be given in every world.
`music_taste` does not read them.

## 7. Two life events

| kind | label | category | weight | cooldown | lasts | place | cue |
|---|---|---|---|---|---|---|---|
| `flash_of_inspiration` | 灵光一闪 | `short` | 2 | 24 h | 30 min | neutral | `（你突然灵光一闪，有了个点子。）` |
| `creating` | 在创作 | `short` | 2 | 24 h | 1 h | indoor | `（你正在创作。）` |

Both are told, never offline, carry no picture on their own message, fit
every world, have no gate and are not told in the `emotional` tone. During
`traveling_together` the cues are `（你们一起出来玩，你突然灵光一闪，有了个点子。）`
and `（你们一起出来玩，你正在创作。）`; during her own background each opens
with the background, as every incident's does. `flash_of_inspiration` leads
to `creating` as a follow-on prior (factor 3), as `raining` leads to
`thundering`, without a gate: `creating` is drawn on its own too. In
`artists` both weigh three times (§5.4).

## 8. Approaches

**The pass.** One test for every world, old and new (chosen), against
keeping the released sixty-five as they were and judging only the new ones:
the released worlds were a day old and unadopted, and half the duplicates
ran between an old world and a new one. No alias for a key that goes: an
alias keeps the duplicate alive in every table and document.

**The nature class.**

1. **A class with a list close to modern's and two effects carried by its
   places** (chosen). It fits the owner's "on the whole close to modern", and
   the effects ride the two channels this version opens anyway.
2. **A premise `nature` laid over any place**: rejected. A premise has no
   list, and the point of the class is that life off the land has its own:
   no disco, the road and the cart.
3. **Every tribal world moved in too**: rejected. Their lists are
   pre-industrial; the nature base would hand them phones.

**How a rule reaches her clothes.**

1. **A line in the steward's payload, and the excluded styles refused**
   (chosen). The steward already decides what she wears from labelled
   inputs.
2. **The engine writing her line**, as for `unclothed`: rejected. "Nothing
   on" is one line; "anything but underwear" is a choice among many.
3. **Filtering the wardrobe the steward reads**: rejected. Stored outfits
   are free text.

**The album.** Three items against one `album` with a format field: give
items carry no fields.

## 9. Known and accepted

- A card written for v2.11.3 with a key that goes reads as `modern` until it
  is rewritten; `steppe` cards gain the present day.
- `steppe`, `seaside` and `nature` have one list and no rule; they differ by
  the line the scene director reads.
- The nature sentence does not reach the voice prompt.
- With the steward off, no clothing line dresses her; the refusals still
  hold.
- A clothing line does not rewrite an outfit stored earlier, nor the card's
  own `clothing` text.
- `atlantis` forbids the fight beside her and the two weapons as gifts; a
  spar and a hunt remain.
- `great_leap` and `slave_feudal` are backdrops like
  any era: nothing about them reaches a prompt but the line.
- The scene director reads a world's line and nothing of the card's text, so
  a place written in `backstory` reaches the reply and the World system's
  directors, not the scene director.
- An engine before this version reads the new `setting` values as `modern`,
  rejects the four items, and never draws the two kinds.

## 10. Tests

- **The worlds:** eighty-nine keys parse and no other; the fourteen keys
  that went parse as unknown; each place's class and bound list written out
  against §3 and §4; each premise alone reading `modern`'s list and bringing
  none to a composite; the forty-three untouched released worlds unchanged;
  each scene line.
- **The nature class:** the base list; the seven worlds' lists
  (`drowned_world` and `frozen` to the kind as before); the two effects with
  a nature place alone and among the members of a composite, in either
  order; neither with no nature place; no `ask_wear` refused.
- **Prohibitions:** each row of §5.1, alone and over a place that has the
  thing; the refusals before the judge and their zero cost.
- **Key readings:** `alcoholic` in `drinkers` and `sex_addict` in
  `eros_first`, absent, `true` and `false`, at every reader.
- **Clothing line:** the line for each of the four and two joined; the
  styles refused and allowed per rule and per pair; `custom`; the
  `underwear` key silent in `no_underwear`; a payload without the line when
  no world has one, byte-identical; `unclothed` still bypassing the steward.
- **Weights:** `raining` and `snowing` in `always_raining`; the two creative
  kinds in `artists`.
- **Items and kinds:** wire names, words, measures, valuables, the
  `loves_money` roll; the kinds' names, labels, lengths, cooldowns, places,
  cues, the prior, never offline, no picture.

## 11. Rulings

**Owner's:** the principle of §2 and its three rules; every deletion, merge,
premise and move of §3 and §4 (decided group by group from the list the
pass produced); the nineteen premises that went because nothing would show
them, they are not needed, or the card's text carries them; the released worlds taking part with no alias; the nature
class, its definition and that it bears on dress and philosophy; `nature`,
`steppe` and `seaside` as its three landscapes; the notes the request
attached to a world; card v1.7 shipping once, with v3.0.

**Engine's calls** (open to overturn): every key, line and difference of a
new or merged world; the nature base list; the wording of the nature line
and sentence and their place; the four kinds of rule and which world carries
which; every rule's wording and reach; `[世界规则]` in the steward's payload; the styles each clothing
rule leaves; the two key readings; the
weights; three album items and their words; the two kinds' weights, lengths,
cues and prior; `vedic` in place of a key with a country's name; the recipes
of §3.4.

## 12. Left to the builder

- Whether the worlds stay match arms or become one table of rows; the fit
  tests must still write each world's list out.
- How the existing fit tests, written for sixty-five worlds, are rewritten
  for the worlds that went, merged, moved or changed sort: each remaining
  released world untouched by §3.3 keeps its pinned row.
- Where the nature sentence joins the trait sentences and how its
  absence leaves today's bytes; where `[世界规则]` joins the steward's
  payload and how the style refusals join `world_ruled_out`.
- Every exhaustive match, DTO, OpenAPI description and table test a world,
  item or kind must join or leave.

## 13. Delivery

Two code PRs into `dev`, one after the other: the world list with the
nature class's list, the prohibitions, key readings and weights, the items
and the kinds; then the clothing line and the nature class's two effects. Then a docs PR: the card page v1.7 (the world tables, the
principle of §2 in the worlds section and in the guidance for an agent),
`docs/life-events-needs.md`, `docs/api-reference.md`, `docs/model-config.md`,
`docs/world-system.md`, every language they exist in, and the migrating
guide renamed for v3.0.0 with the recipes of §3.3 and §3.4. An issue for the
client side. Then v3.0.0.
