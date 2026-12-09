# Eros character card — v1.7

An Eros character card is a JSON document that describes one character. It is
the plaintext a downstream seals and sends with each request against a
bring-your-own-character (BYOC) instance; see [byoc.md](../byoc.md) for the
sealing and the routes.

v1.7 has exactly the fields of a persona genome, so a persona seed file
([`examples/personas/*.toml`](../../examples/personas/)) converts to a card field
for field: the top-level keys go into `data`, the `[art_metadata]` table into
`data.art_metadata`.

The same card is the body of the service routes that create and overwrite a persona genome
([`POST /svc/v1/genomes`](../api-reference.md#post-svcv1genomes)).

## Document

```json
{
  "spec": "eros-character",
  "spec_version": "1.7",
  "data": {
    "name": "Aria",
    "system_prompt": "You are Aria, a 27-year-old rare-books librarian …",
    "tip_personality": "warm-but-reserved",
    "art_metadata": {
      "gender": "female",
      "age": 27,
      "timezone": "America/Chicago",
      "birthday": "11-03",
      "appearance": "late-20s woman, auburn hair often loosely tied back, green eyes"
    }
  }
}
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `spec` | string | yes | Always `"eros-character"`. |
| `spec_version` | string | yes | `"1.7"`. A `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"`, `"1.5"`, `"1.6"`, `"1.6.1"` or `"1.6.2"` card is read the same way. |
| `data.name` | string | yes | Non-blank. The character's name wherever the engine names her. |
| `data.system_prompt` | string | yes | Non-blank. The character definition, placed in the reply prompt as written. |
| `data.tip_personality` | string \| null | no | How she closes a tip turn. Absent, null or blank: no closing line. |
| `data.art_metadata` | object | no | Character settings, below. Absent means `{}`. |

Unknown keys at the top level or in `data` are rejected. The whole document is
at most 64 KiB of UTF-8.

## `art_metadata`

An open object. The engine reads the keys below and ignores any other key. A
value of the wrong shape reads as absent.

| Key | Type | Meaning |
|---|---|---|
| `gender` | string | `male` or `female`; any other word is rendered as written. |
| `age` | integer, or a string holding one | Her age. |
| `species` | string | `human`, `alien`, `beastkin`, `elf`, `deity`, `cyborg`, `robot`, `android`, `zombie`, `angel`, `half_demon`, `half_demon_beast`, or any other word. Absent means human. Each named word but `human` reaches her identity sentence and iron rule ⓪ as a label of its own (the three newest: `angel` 天使 / angel, `half_demon` 半魔 / half-demon, `half_demon_beast` 半魔半兽 / half-demon, half-beast); any other word renders as written. `robot` and `android` are machines: the prompt calls her no AI assistant rather than no AI, and life events never give her a period or a visit to the toilet ([life-events-needs.md](../life-events-needs.md#gates)), nor does she accept the user's `toilet_together`. Any other word but `human` gives her no period unless `period` is `true`. |
| `planet` | string | Free text. `earth` or absent renders no planet. |
| `hometown` | string | Free text. |
| `timezone` | string | IANA zone of her clock. Absent: the request's `user_timezone`, else `Asia/Singapore`. Her clock also sets the hours she invites the user to a meal or a formal dinner ([life-events-needs.md](../life-events-needs.md#a-meal-or-a-formal-dinner)). |
| `birthday` | string | `"MM-DD"` on her clock. |
| `mbti` | string | MBTI type. |
| `backstory` | string | Free text. |
| `speech_style` | string | Free text. |
| `quirks` | array of strings | Habits and tics. |
| `topics` | array of strings | What she likes to talk about. |
| `appearance` | string | Visual description seeded into image prompts. Keep it to face, hair, body and build: an outfit written here is sent to the image model on every picture, and clothes belong in `clothing` and `wardrobe`, which the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads. |
| `clothing` | string | Her dressing brief, free text: what she usually wears, at home and out, what she never wears, anything the wardrobe steward should hold to. The engine does not parse it. Read only by the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in), as its `[穿搭设定]` section; it reaches no other prompt, and without the steward it has no effect. It is not `wardrobe`: `wardrobe` lists the clothes she owns, `clothing` says how she dresses from them. |
| `lucky_color` | string | Her lucky colour, free text, trimmed; blank reads as absent. The reply prompt says it after her identity (`你的幸运色是{lucky_color}。`), in a 1:1 turn, a group speaker's turn and a message she sends on her own, and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as its `[幸运色]` section. The voice prompt, the judge and the image composer do not read it. |
| `possessions` | array of strings | Things she owns, merged with the instance's item rows. |
| `wardrobe` | array of strings | Clothes she can wear, merged with the instance's item rows. |
| `moody` | boolean | Whether her moods run high: `true` makes an emotional reply three times as likely, `false` a third as likely, and weighs the thirteen conflict life events the same way ([life-events-needs.md](../life-events-needs.md#conflict-by-target)). Read by the chat tone draw ([model-config.md](../model-config.md#tones--chat-tones-chat-task-only)) and by life events; it reaches no prompt. |
| `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking` | boolean | Whether she smokes, drinks, uses weed, drinks coffee, loves good food, has a sweet tooth, a taste for salt, a taste for spice, loves hot pot, loves something cold, loves milk tea, loves to cook: how fast her craving for what she's hooked on builds, what it names, and how she takes a `give` of the thing each key is for (`cigarette`, `alcohol`, `herb`, `coffee`, `cuisine`, `dessert`, `ice_treat`, `milk_tea`; `salty` and `spicy` are the key of no item, `hotpot` the key of the `hotpot_together` action, `cooking` the key of the `cook_together` action), or the user's ask to smoke, smoke weed, drink, eat hot pot or cook with her. A treat of the user's (`treat_meal`, `treat_milk_tea`), the user's ask that she treat (`ask_treat_meal`, `ask_treat_milk_tea`), a barbecue (`bbq_together`) and seafood (`seafood_together`) are read as a `give` of `cuisine` or `milk_tea`. `smoking`, `alcoholic` and `drug` set to `true` also let life events draw her smoking, drinking and smoking weed. See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `diet` | boolean | Whether she is on a diet: `true` makes her turn down a `give` of `food`, `cuisine`, `dessert` or `ice_treat`, a `hotpot_together`, a `cook_together`, a `bbq_together`, a `seafood_together`, and a meal the user treats her to or asks her to treat (`treat_meal`, `ask_treat_meal`), two times in three, whatever her other keys say. Soup and drinks, `milk_tea` included, pass. It is not a habit: it does not move her craving. See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `dance`, `naturism`, `risky` | string | Each `love`, `neutral` or `dislike`; absent or any other value reads as `neutral`. How she takes a kind of action: `dance` a dance (`ask_dancing`, `dance_together`), `naturism` a naturism together action or an `ask_wear` of `underwear` (while the `underwear` key is `neutral`), `towel`, `leaves`, `leaf` or `naked_apron` (in `battle_maidens` and `body_cult` a `neutral` or absent `naturism` reads as `love`, and in `unclothed` it reads none of them: [the worlds](#the-worlds)), `risky` a thrill together action (a `fight_together` or `spar_together` only while `fighting` is `neutral`, a `commit_crime_together` only without `loves_stealing: true`), an `ask_wear` of `topless`, or a `bet` when `bet` is `neutral`. `love` makes her accept two times in three before the judge is asked, `dislike` refuse two times in three. `risky` is read the same way on a `sex_together` asked without protection, together with `is_virgin` ([the passion group](../life-events-needs.md#the-passion-group)). They reach no prompt. See [life-events-needs.md](../life-events-needs.md#what-she-loves-and-dislikes). |
| `reading` | string | `love`, `neutral` or `dislike`; absent or any other value reads as `neutral`. Whether she loves to read. `love` adds 你爱看书。 to the reply prompt, `dislike` 你不爱看书。 ([the trait sentences](#the-trait-sentences)). Life events weigh the `reading` event 3 times with `love` and a third with `dislike` ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `bet` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves a bet. `love` adds 你爱打赌。, `dislike` 你不爱打赌。. With `love` or `dislike` it is the key a `bet` action reads before the judge, in place of `risky`; with `neutral` the `bet` is `risky`'s. With `love` or `dislike` it is also the key the user's `play_mahjong` and `play_poker` read; with `neutral` the two games roll nothing, and `risky` does not read them ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `traditional`, `loves_family` | boolean | `traditional: true` adds 你看重传统价值，比如一夫一妻、孝道。, `loves_family: true` adds 你很爱家人。. Nothing else reads them. |
| `loves_money` | boolean | `true` adds 你很爱钱。, and she takes a `tip`, or a `give` of a valuable (an item that leaves no lingering effect: `car`, `jewelry`, `book` and the rest), two times in three before the judge is asked, as a `love` key accepts; a consumable is not read, nor is a treat of the user's. She pays reluctantly: she turns down the user's `ask_treat_meal` and `ask_treat_milk_tea` two times in three before the judge, in the same roll as her habit keys ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). In `boom_years` the key reads as `true` unless the card writes `false` ([the worlds](#the-worlds)). |
| `fear_cold` | boolean | `true` adds 你怕冷。. It lowers the taste the user's `ski_together` and `ski_naked_together` are read by one step, so with `risky` and `naturism` neutral she turns them down two times in three before the judge ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)); she keeps a coat over her shoulders when the engine has her naked on dry land, in every world but `unclothed` ([the coat](../life-events-needs.md#the-coat)); and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as 怕冷. |
| `fear_heat` | boolean | `true` adds 你怕热。. She turns down the user's `sauna_together`, `hot_spring_together`, `sunbathe_together` and `hotpot_together` two times in three before the judge, and `hot_spring_naked_together` one step lower than `naturism` reads it ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)); life events weigh `want_hot_spring` and `want_sauna` a third ([life-events-needs.md](../life-events-needs.md#persona-settings)); and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as 怕热. |
| `narcissistic` | boolean | `true` adds 你很自恋。, and life events weigh `taking_selfie` 3 times ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `decorum` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she minds looking presentable. `love` adds 你爱体面，随时重视形象和专业。, `dislike` 你不在乎体面。, and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads them as 爱体面 and 不在乎体面. `love` also keeps her dressed while she does her makeup, where any other value has her half undone ([doing her makeup, changing clothes](../life-events-needs.md#doing-her-makeup-changing-clothes)). |
| `politics` | string | Her political stance: `left`, `right`, `anarchist`, `utopian` or `apolitical`; absent or any other value adds nothing. It adds one sentence: 你的政治立场偏左。, 你的政治立场偏右。, 你共情无政府主义者。, 你向往乌托邦。 or 你不太懂政治。. Nothing else reads it: not the judge, the image tasks, life events or model routing, whose `allow_politics` trait is unrelated. No sentence tells her when to raise the subject or avoid it. |
| `empathy` | boolean | `true` adds 你很有同理心，能体会别人的感受。, `false` 你不太有同理心，很难体会别人的感受。 ([the trait sentences](#the-trait-sentences)). Nothing else reads it. |
| `carsick` | boolean | `true` adds 你容易晕车。, and the cue of three life events, `on_a_bus`, `on_a_taxi` and `on_a_carriage`, closes with 你晕车了，有点难受。 ([life-events-needs.md](../life-events-needs.md#on-the-move)). It moves no weight: she rides as often as she would without it. |
| `avoidant` | boolean | Her attachment: `true` avoidant, `false` anxious, absent secure. `true` adds 你是回避型依恋：关系越近，你越想退开一点。, `false` 你是焦虑型依恋：你容易患得患失，害怕被冷落。. It sets how many judged turns her `confess`, `partner_up` and `propose` count ([the romantic choices](../life-events-needs.md#the-romantic-choices)), and how many end a cold war ([the cold war](../life-events-needs.md#the-cold-war)). |
| `likes_butt`, `likes_chest`, `likes_legs` | boolean | What she likes in a partner. `true` adds 你喜欢对方的屁股。, 你喜欢对方的胸。, 你喜欢对方的腿。. Nothing else reads them. |
| `music_taste` | string | Her taste in music, free text, trimmed; blank reads as absent. The reply prompt says it after the lucky-colour sentence (`你的音乐品味是{music_taste}。`), and while a `singing_together` or `disco_together` is under way, the event's entry in the reply prompt's `正在经历` line carries it ([life-events-needs.md](../life-events-needs.md#while-it-lasts)). Nothing else reads it. |
| `gaming` | string | What she plays: `nintendo`, `microsoft`, `sony`, `arcade`, `retro` or `none`; absent or any other value adds nothing. It adds one sentence: 你爱玩任天堂的游戏。, 你爱玩微软 Xbox 的游戏。, 你爱玩索尼 PlayStation 的游戏。, 你爱玩街机。, 你爱玩老游戏，比如雅达利和世嘉的。 or 你不玩电子游戏。. Life events weigh the `gaming` event 3 times with one of the first five and never draw it with `none` ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `love_animal` | string | The animal she loves: `dog`, `cat`, `cow`, `sheep`, `chicken`, `bird`, `penguin`, `monkey`, `human`, `none` or `scare`; absent or any other value adds nothing. It adds one sentence: 你喜欢狗。, 你喜欢猫。, 你喜欢牛。, 你喜欢羊。, 你喜欢鸡。, 你喜欢鸟。, 你喜欢企鹅。, 你喜欢猴子。, 你最喜欢的动物是人。, 你对动物没什么感觉。 or 你怕动物。. Life events weigh `animal_encounter` 3 times with one of the first eight, and `bird_encounter` 3 times too with `bird`; `human`, `none` and `scare` move no weight, and no value rules either event out ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `underwear` | string | `love`, `neutral` or `dislike`, read as `reading` is. `love` adds 你爱穿好看的内衣。, `dislike` 你不爱穿内衣。. With `love` or `dislike` it is the key an `ask_wear` of `underwear` or `lingerie` reads before the judge, the `underwear` style in place of `naturism` ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)), and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads them as 爱穿好看的内衣 and 不爱穿内衣. |
| `fighting` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves a fight. `love` adds 你爱打架。, `dislike` 你不爱打架。. With `love` or `dislike` it is the key the user's `fight_together` and `spar_together` read before the judge, in place of `risky`; with `neutral` they are `risky`'s. Her world comes first: where it has no `fighting_together`, a `fight_together` is refused whatever `fighting` says. It reads neither a quarrel nor a hunt ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `camping` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves camping. `love` adds 你爱露营。, `dislike` 你不爱露营。. With `love` or `dislike` it is the key the user's `camp_together` reads before the judge ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `lucky` | boolean | Whether luck is on her side. `true` adds 你运气一向很好。, `false` 你运气一向很差。 ([the trait sentences](#the-trait-sentences)). Life events weigh the three mishaps `got_bumped`, `got_lost` and `missed_ride` a third with `true` and 3 times with `false` ([life-events-needs.md](../life-events-needs.md#persona-settings)). It decides no game: a bet, a challenge, mahjong and poker have no winner. |
| `cute` | boolean | `true` adds 你很可爱。. Nothing else reads it. |
| `loves_stealing` | boolean | `true` adds 你爱偷东西。, and she takes the user's `commit_crime_together` two times in three before the judge is asked, as a `love` key accepts, whatever `risky` says ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). It reads no other action. |
| `funny` | boolean | `true` adds 你爱搞笑。. Nothing else reads it. |
| `health` | string | `weak`, `normal` or `strong`. Read by life events. |
| `period` | boolean | Whether she has a period. Absent: a female human has one, a female of any other species none. `true` or `false` decides for a female who is not a machine; a machine, and a persona whose `gender` is not `female`, never has one. Read by life events, by the user's sex and water actions during her period, and by her asks ([her cycle](../life-events-needs.md#her-cycle)). |
| `prefer_trip` | boolean | Read by life events. |
| `prefer_events` | array of strings | Read by life events. |
| `homesick` | boolean | Read by life events. |
| `is_virgin` | boolean | Read by life events, and by the chat tone: with `true` she is never answered in the `erotic` tone below chemistry tier 4. With `true` she also turns down a `sex_together` asked without protection two times in three before the judge is asked, unless `risky` is `love`, which cancels it ([the passion group](../life-events-needs.md#the-passion-group)). |
| `sex_addict` | boolean | Read by life events: only `true` draws `having_sex` and `masturbating`. Read by the chat tone draw too: with `tones.erotic` above 0, `true` gives an everyday turn a 1 in 8 chance of the `erotic` tone from chemistry tier 3. |
| `hygienic` | boolean | Whether she loves being clean. Read by life events, and by when she asks the user to take a bath together. In `outbreak` an absent key reads as `true` ([the worlds](#the-worlds)). |
| `employed` | string | `free`, `part_time` or `full_time`: how much of her day is work. Absent or any other value reads as `part_time`. Read by life events, and by the chat tone draw: `full_time` is career-minded, so with `tones.focused` above 0, a turn that may draw a tone, off work and with no incident under way, is `focused` 1 time in 8 ([at work](../life-events-needs.md#at-work)). |
| `outdoorsy` | string | `outdoor`, `neutral` or `indoor`: whether she leans outdoors or stays in. Absent or any other value reads as `neutral`. Read by life events. |
| `setting` | string, or an array of two to five strings | The world she lives in, one of sixty-five words ([the worlds](#the-worlds)), or two to five of them in an array, which she lives in all at once ([several worlds](#several-worlds)); absent or any other value reads as `modern`. Each world is in one of four classes, which the engine derives from `setting` and which is no key of the card ([the worlds](#the-worlds)). Twenty-eight life-event kinds are bound to a world, and each world has a list of the ones it has; `strip`, `streaking` and `changing_clothes` fit every world but `unclothed` ([life-events-needs.md](../life-events-needs.md#her-world)). What follows is said of one world, and a card of several reads each of them as [several worlds](#several-worlds) says. Read by life events, which never draw a kind her world lacks; by the user's `fight_together`, `cycle_together`, `disco_together`, `view_house_together`, `high_speed_rail_together` and `buy_car_together`, each refused before the judge when her world lacks its event, in `unclothed` by the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of clothing, and in `savanna` by the user's `toilet_together`, each refused the same way; by what she wears, 什么都没穿 in every picture and reply in `unclothed` and torn in a fight or a spar in `battle_maidens`; by the taste roll on a naturism action in those two worlds and in `body_cult`; by the `hygienic` key in `outbreak` and the `loves_money` key in `boom_years`; and by the [scene director](../model-config.md#taskspde_scene--the-scene-director-opt-in) and the scene secretary, whose `[角色]` line names her world. |

The last eleven are accepted on a BYOC instance, where only four have an effect:
`setting`, on the user's actions her world rules out, on what she wears in
`unclothed` and `battle_maidens`, on the taste roll in those two worlds and in
`body_cult`, on `loves_money` in `boom_years`, and on the scene tasks' `[角色]`
line; `employed`, on the `focused` tone off work; and
`sex_addict` and `is_virgin`, on the `erotic` tone, `is_virgin` also on a
`sex_together` asked without protection. BYOC does not serve life events yet.

### The worlds

`setting` is `modern` (the default, class `modern`), `fantasy` (class
`fantasy`), or one of sixty-three more:

| Value | World | Class |
|---|---|---|
| `cyberpunk` | A neon city run by corporations. | `cyber` |
| `wasteland` | After the end of the world. | `scifi` |
| `steampunk` | Brass, steam and gaslight. | `scifi` |
| `digital` | An electronic future of light and grids. | `cyber` |
| `monster_trainer` | Creatures their trainers catch, raise and battle. | `modern` |
| `ancient` | Antiquity. | `fantasy` |
| `medieval` | The Middle Ages. | `fantasy` |
| `renaissance` | The Renaissance. | `fantasy` |
| `age_of_discovery` | The age of sail and discovery. | `fantasy` |
| `industrial_revolution` | Steam, factories and railways. | `modern` |
| `mmorpg` | The adventure world of an online role-playing game. | `fantasy` |
| `racing` | A modern world that turns on motor racing. | `modern` |
| `steppe` | The steppe, among nomads. | `fantasy` |
| `ancient_rome` | Ancient Rome. | `fantasy` |
| `ancient_greece` | Ancient Greece. | `fantasy` |
| `ancient_egypt` | Ancient Egypt. | `fantasy` |
| `hellenistic` | The Hellenistic age. | `fantasy` |
| `paleolithic` | The Old Stone Age. | `fantasy` |
| `mythology` | A world of gods and myths. | `fantasy` |
| `shang` | The Shang court of the lake of wine and the forest of meat. | `fantasy` |
| `space` | A space age where aliens have come and samurai are still about. | `scifi` |
| `communist_utopia` | The communist world of great harmony. | `modern` |
| `dream` | A dream, where anything can happen. | `modern` |
| `wartime_spy` | The world of the Second World War's secret agents. | `modern` |
| `unclothed` | An era in which clothes do not exist. | `modern` |
| `battle_maidens` | The battle maidens' land, whose fighters do not mind being seen. | `fantasy` |
| `wizard_school` | Wizards and a school of magic, hidden from ordinary eyes. | `fantasy` |
| `high_fantasy` | An epic continent of elves, dwarves and humans, with a dark power gathering. | `fantasy` |
| `technocracy` | A society run by engineers and scientists. | `modern` |
| `literati` | An age that puts the scholar above the soldier. | `fantasy` |
| `upheaval` | Turbulent years between an old order and a new one. | `modern` |
| `war_torn` | Years of unending war. | `modern` |
| `rebuilding` | A new era just after a war, with everything to rebuild. | `modern` |
| `alien_arrival` | An alien fleet is on its way, and mankind lives on a countdown. | `modern` |
| `uploaded` | Everyone is digital life, a mind living in data. | `cyber` |
| `dawn_of_creation` | The age when the world had just been made. | `fantasy` |
| `card_duelists` | A world where a card duel settles everything. | `modern` |
| `cooking_duels` | A world where a cooking duel settles everything. | `fantasy` |
| `drowned_world` | All land has sunk, and people drift on the sea. | `scifi` |
| `agrarian` | A farming age of the plough and the loom. | `fantasy` |
| `savanna` | Tribal life on the savanna, a world without toilets. | `fantasy` |
| `uncanny_powers` | A modern city where people with strange powers duel in secret. | `modern` |
| `artists` | A world where everyone is an artist. | `modern` |
| `philosophers` | A world where everyone is a philosopher. | `modern` |
| `scientists` | A world where everyone is a scientist. | `modern` |
| `economists` | A world where everyone is an economist. | `modern` |
| `dark_age` | A dark age of fallen civilisation. | `fantasy` |
| `eternal_night` | The sun no longer rises. | `modern` |
| `eternal_day` | The sun never sets. | `modern` |
| `frozen` | A world of ice, where people survive in the snow. | `scifi` |
| `anime` | The world inside an animation. | `modern` |
| `rainforest` | Tribal life deep in the rainforest. | `fantasy` |
| `harmony_ru` | The Confucian world of great harmony. | `fantasy` |
| `harmony_dao` | The Daoist world of great harmony. | `fantasy` |
| `harmony_fo` | The Buddhist world of great harmony. | `fantasy` |
| `outbreak` | A virus and the walking dead; everyone keeps very clean. | `modern` |
| `survival_crisis` | Mankind is near extinction, and having children is put above everything. | `modern` |
| `body_cult` | A city-state that worships the body and likes to show it. | `fantasy` |
| `ai_rule` | A world ruled by AI. | `cyber` |
| `last_train` | After the end of the world, all of mankind lives on one train that never stops. | `scifi` |
| `boom_years` | The boom years of neon and city pop; everyone loves money. | `modern` |
| `simulation` | A virtual reality woven by machines, which a few have woken from. | `cyber` |
| `arabian_nights` | The golden age of the caliphs, as the Thousand and One Nights tell it. | `fantasy` |

The class groups the worlds: `modern` from the Industrial Revolution on,
`fantasy` for fantasy and every age before it, `scifi` for science fiction and
steampunk, `cyber` for cyberpunk. It carries the part of the list of
world-bound kinds its worlds share, and each world adds or removes kinds from
it. It is not a card key: the engine derives it from `setting`, and an absent
or unknown `setting` is `modern`.

No world takes the name of a franchise: a card that means a particular one
says so in its `system_prompt`. The world decides which of the twenty-eight
world-bound life-event kinds she has, and nothing else is written per world
but for what two worlds do to her clothes and to `naturism`, and one rule each
in four more: no cue, label or
item word changes with it, and the judge, the image composer, the voice prompt
and the wardrobe steward do not read it. What a world's line says of its
people beyond those rules reaches the scene tasks through the line and moves
no weight, roll or gate, and no world's premise removes her say: the judge
still decides, and a refusal of hers costs what it costs anywhere.

- **`unclothed`** has the `modern` class's list without `saw_clothes`, and never
  draws `strip`, `streaking` or `changing_clothes`. She wears 什么都没穿 in every picture and every reply,
  a group speaker's and a message she sends on her own included, over every
  other line, so the wardrobe steward is never asked; no coat, swimsuit, towel,
  sauna ladder or half undress applies, and the user's `fkk` changes nothing
  she wears. The user's `ask_wear`, `strip`, `ask_strip` and a `gift` of
  `kind: clothing` are refused before the judge at no cost. `naturism` reads no
  action, while `fear_cold` and `fear_heat` still apply.
- **`battle_maidens`** has the `fantasy` class's list. A `naturism` that is
  `neutral` or absent reads as `love`. While `fighting_together` or
  `sparring_together` is under way, the turn that starts it included, her clothing line in the picture and the reply reads
  `{line}，在战斗中被撕破了大半`, or `衣服在战斗中被撕破了大半` with no line;
  什么都没穿 and the coat line stay as they are, and the stored outfit and the
  picture's `inputs.clothing` keep the untorn line. A hunt tears nothing.
- **`outbreak`** reads an absent `hygienic` as `true`. A card that writes
  `true` or `false` keeps what it writes.
- **`boom_years`** reads `loves_money` as `true` unless the card writes
  `false`: her reply prompt has 你很爱钱。, and the rolls of that key apply.
- **`body_cult`** reads a `naturism` that is `neutral` or absent as `love`, as
  `battle_maidens` does, and takes nothing else from it: a fight or a spar
  tears nothing.
- **`savanna`** has no toilets: life events never draw `using_toilet`, and the
  user's `toilet_together` is refused before the judge at no cost.

Her trait sentences (`decorum`, `underwear`, `fear_cold` and the rest) and the
card's `wardrobe` stay as the card writes them in every world, but for
`loves_money` in `boom_years`. The kinds each
world has, every world's rules, and the words of the scene tasks' line, are in
[life-events-needs.md](../life-events-needs.md#her-world).

#### Several worlds

`setting` may be an array of two to five worlds in place of one word:

```json
"setting": ["shang", "unclothed"]
```

She then lives in all of them at once: a place and its era, with the others
laid over it. The engine reads the array in the card's order, drops an unknown
word, a value that is not a string and a repeat, and keeps the first five that
remain. One left is that world, exactly as if the card had written the word;
none left reads as `modern`. The engine rejects no card for an array of
another length.

A world is a **place** (an era, a land, a genre) or a **premise**: a statement
about how things are, with no era or land of its own. Ten of the sixty-five
are premises: `unclothed`, `technocracy`, `artists`, `philosophers`,
`scientists`, `economists`, `eternal_night`, `eternal_day`, `card_duelists`
and `survival_crisis`. Alone, a premise reads as the table and the rules above
say, with the list it has. Among several worlds it brings its line and its
rules, and no list.

| What | How several worlds read it |
|---|---|
| The world-bound life-event kinds | She has a kind when any place among her worlds has it. A premise adds none: `shang` with `unclothed` has no plane and no selfie. Worlds that are all premises have `modern`'s list. `dream` has every world-bound kind, so an array with `dream` has them all. |
| What a world lacks | A lack takes nothing from the others: `fantasy` has no plane and `communist_utopia` no shopping, and with `modern` beside it each has what `modern` has. |
| No clothes | `unclothed` among them holds for them all, wherever it stands in the array: she wears 什么都没穿 as in `unclothed` alone, `strip`, `streaking`, `changing_clothes` and `saw_clothes` are never drawn, and the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of `kind: clothing` are refused before the judge at no cost. |
| No toilets | `savanna` among them holds for them all: `using_toilet` is never drawn, and the user's `toilet_together` is refused before the judge at no cost. |
| A card key a world reads its own way | Any member's reading holds: an absent `hygienic` reads as `true` with `outbreak` among them; `loves_money` reads as `true` unless the card writes `false` with `boom_years`; a `naturism` that is `neutral` or absent reads as `love` with `battle_maidens` or `body_cult`; a fight or a spar tears her clothes with `battle_maidens`. No clothes comes first: with `unclothed` among them `naturism` reads no action and nothing is torn. |
| The scene tasks' `[角色]` line | Names every member in the card's order, joined by ` + ` after one `世界：`: `世界：酒池肉林的商朝 + 没有衣服存在的纪元`. |
| The class | Several worlds have none: a class only writes the list of a single world. |

The two rows of prohibitions are the only rules by which one member decides for
the others: each says that something does not exist. The order of the array
matters to the scene line and to nothing else. The same rules, with the kinds
of each world, are in [life-events-needs.md](../life-events-needs.md#several-worlds).

### The trait sentences

Twenty-five keys add one sentence each to the reply prompt: `reading`, `bet`,
`traditional`, `loves_family`, `loves_money`, `fear_cold`, `fear_heat`,
`narcissistic`, `decorum`, `politics`, `empathy`, `carsick`, `avoidant`,
`likes_butt`, `likes_chest`, `likes_legs`, `gaming`, `love_animal`,
`underwear`, `fighting`, `camping`, `lucky`, `cute`, `loves_stealing` and
`funny`, in that order. They come last beside her identity: after her
origin, the lucky-colour sentence and the music-taste sentence
(`你的音乐品味是{music_taste}。`), each of which is there only when the card
has its key. A taste key adds its sentence for `love` and `dislike` and none
for `neutral`; a boolean adds its sentence only for `true`, except `empathy`,
`avoidant` and `lucky`, which add one for `false` too, and `loves_money` in
`boom_years`, which adds it unless the card writes `false`; `politics`, `gaming` and
`love_animal` add one only for one of their own words; a value of the wrong
shape adds nothing. A card with none of them gets the prompt it gets without
them.

Every reply prompt that carries her identity carries them, and the music-taste
sentence with them: a 1:1 turn, a group speaker's turn and a message she sends
on her own, on a BYOC instance too. The voice prompt, the judge, the image
composer and the scene tasks do not read them. `dance`, `naturism`, `risky`
and the habit keys add no sentence.

## Versions

- **1.7** lets `setting` be an array of two to five worlds, and adds the
  `lucky`, `cute`, `loves_stealing` and `funny` keys. Nothing else about the
  document changes.
- **1.6.2** added thirty-seven values of `setting`, from `wizard_school` to
  `arabian_nights`, and no key. It is documented in
  [eros-character-v1.6.2.md](eros-character-v1.6.2.md).
- **1.6.1** added the `empathy`, `carsick`, `avoidant`, `likes_butt`,
  `likes_chest`, `likes_legs`, `music_taste`, `gaming`, `love_animal` and
  `underwear` keys, the `species` words `angel`, `half_demon` and
  `half_demon_beast`, and twenty-four values of `setting`; two more values of
  `setting`, `unclothed` and `battle_maidens`, and the `fighting` and `camping`
  keys came after it without a new version. It is documented in
  [eros-character-v1.6.1.md](eros-character-v1.6.1.md).
- **1.6** added the `cooking` habit key. It is documented in
  [eros-character-v1.6.md](eros-character-v1.6.md).
- **1.5** added the `reading`, `bet`, `traditional`, `loves_family`,
  `loves_money`, `fear_cold`, `fear_heat`, `narcissistic`, `decorum` and
  `politics` keys and the `milk_tea` habit key. It is documented in
  [eros-character-v1.5.md](eros-character-v1.5.md).
- **1.4** added the `hotpot` and `ice` habit keys and the `lucky_color` key. It
  is documented in [eros-character-v1.4.md](eros-character-v1.4.md).
- **1.3** added the `clothing` key. It is documented in
  [eros-character-v1.3.md](eros-character-v1.3.md).
- **1.2** added the `sugar`, `salty` and `spicy` habit keys, the `diet` key, and
  the `dance`, `naturism` and `risky` keys. It is documented in
  [eros-character-v1.2.md](eros-character-v1.2.md).
- **1.1** added the `gluttony` habit key and the `setting`, `hygienic`,
  `employed`, `outdoorsy` and `moody` keys. It is documented in
  [eros-character-v1.1.md](eros-character-v1.1.md).
- **1** is the first version, documented in [eros-character-v1.md](eros-character-v1.md).

The engine still accepts `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"`, `"1.5"`, `"1.6"`, `"1.6.1"` and `"1.6.2"`, and reads
every key, every `setting` value and an array `setting` on those cards too, since `art_metadata` is an open object.

The engine reads `spec` and `spec_version` first and rejects a pair it does
not know. A later version of this format raises `spec_version`; a card in
another format carries that format's own `spec` value.

## Guidance for an LLM agent writing a card

This section is addressed to an agent that writes or edits cards on someone's
behalf. It says how to decide. What each field, key and world does is in the
sections above and is not repeated here.

**Decide every key.**

- Go through every key and reach a conclusion on each. A key is there so that
  the conclusion is fixed once, on the card, and read the same way every time;
  a key skipped because the list is long leaves that judgment to be guessed
  again on every turn.
- "No particular leaning" is a conclusion too. It is what you write after
  looking at the key, not what a key you did not look at happens to say.
- Deciding every key is not pushing every key away from neutral. Write what
  the description supports; where it shows nothing, the conclusion is to leave
  the key out, which reads as the key's default.
- Where the description leaves a required field open, choose what fits the
  idea and say what you chose.

**Know what a key costs before you write it.**

- A taste key set to `love` or `dislike` settles two asks in three, of the
  actions it reads, before the judge is consulted, whatever the mood of the
  conversation. Write one only when the character really is like that.
- A key that adds [a sentence to her reply prompt](#the-trait-sentences) speaks
  on every turn, so write it when it is true of her, not because it is
  available.
- For a habit key, `false` is not the same as leaving it out: `false` says she
  keeps away from it, and she turns down a give or an ask the key reads two
  times in three.
- Never guess `politics`. Set it only when the description says where she
  stands.

**Keep each fact in one place.**

- `appearance` is the body: face, hair, build. How she dresses as a habit goes
  in `clothing`, and the clothes she owns in `wardrobe`. What she is wearing
  right now goes nowhere on the card.
- A key that adds a sentence to her reply prompt is not said again in
  `system_prompt` or `backstory`, unless the trait is part of her story: the
  engine already says it on every turn. A key that adds no sentence (`dance`,
  `naturism`, `risky`, the habit keys and others) moves what she does, not how
  she describes herself: if it should colour her talk, say so in
  `system_prompt`.
- `system_prompt` is written in the second person, to the model that will play
  her, and contradicts nothing the keys say.

**Choosing her world.**

- Choose the world for what should happen to her (the events she draws, what
  can be asked of her), not for its name. Read the world tables before
  choosing: [the worlds](#the-worlds), and the kinds each has in
  [life-events-needs.md](../life-events-needs.md#her-world).
- [Several worlds](#several-worlds) are a place with premises laid over it. One
  place is the usual case; two places make sense only when her life really
  spans both. A prohibition (`unclothed`, `savanna`) holds whatever the other
  worlds have: add one only when it should hold on every turn.
- A world's line is short on purpose. What is particular about her corner of
  it (the city, the school, the work of fiction it is drawn from) belongs in
  `system_prompt` and `backstory`, not in `setting`: a word that is not one of
  the sixty-five names no world.
- Do not write a key her world already reads for her
  ([the world rules](#the-worlds)), unless she is the exception to her world.

**Limits.**

- Every character is an adult, and `age` says so. Asked for someone younger,
  say so and offer an adult version.
- When editing, change what was asked and keep the rest as it was.
- Check the card against this document before handing it over.
  [The validation rules](#document) cover the envelope only. Inside
  `art_metadata` nothing is rejected: an unknown key is ignored, and a value of
  the wrong shape, or a word a key does not know, reads as absent.
