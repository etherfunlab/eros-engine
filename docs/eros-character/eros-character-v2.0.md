# Eros character card — v2.0

An Eros character card is a JSON document that describes one character. It is
the plaintext a downstream seals and sends with each request against a
bring-your-own-character (BYOC) instance; see [byoc.md](../byoc.md) for the
sealing and the routes.

v2.0 has exactly the fields of a persona genome, so a persona seed file
([`examples/personas/*.toml`](../../examples/personas/)) converts to a card field
for field: the top-level keys go into `data`, the `[art_metadata]` table into
`data.art_metadata`, the `[[phases]]` tables into `data.phases`.

The same card is the body of the service routes that create and overwrite a persona genome
([`POST /svc/v1/genomes`](../api-reference.md#post-svcv1genomes)).

## Document

```json
{
  "spec": "eros-character",
  "spec_version": "2.0",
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
| `spec_version` | string | yes | `"2.0"`. A `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"`, `"1.5"`, `"1.6"`, `"1.6.1"`, `"1.6.2"`, `"1.7"`, `"1.7.1"`, `"1.7.2"`, `"1.7.3"`, `"1.7.4"`, `"1.7.5"` or `"1.7.6"` card is read the same way. |
| `data.name` | string | yes | Non-blank. The character's name wherever the engine names her. |
| `data.system_prompt` | string | yes | Non-blank. The character definition, placed in the reply prompt as written. |
| `data.tip_personality` | string \| null | no | How she closes a tip turn. Absent, null or blank: no closing line. |
| `data.art_metadata` | object | no | Character settings, below. Absent means `{}`. |
| `data.phases` | array | no | What she is told while the relationship stands somewhere ([phases](#phases)). Absent, `null` or `[]` means none. |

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
| `hometown` | string | Free text: where she is from. The reply prompt says it with her origin (`故乡是 {hometown}。`). Where she lives now goes in `backstory`. |
| `timezone` | string | IANA zone of her clock. Absent: the request's `user_timezone`, else `Asia/Singapore`. A valid zone written here also gives her a night's sleep, six hours of every day on that clock ([her sleep](#her-sleep)), the hours she invites the user to a meal or a formal dinner ([life-events-needs.md](../life-events-needs.md#a-meal-or-a-formal-dinner)), and the two hours around her bedtime in which she asks the user to fall asleep together ([life-events-needs.md](../life-events-needs.md#the-romantic-choices)); the two fallbacks set her clock and give her none of these. |
| `chronotype` | string | Which six hours of her day she sleeps: `normal`, 01:00 to 07:00 on her clock, or `nightowl`, 04:00 to 10:00. Absent or any other word reads as `normal`. Read only when `timezone` is a valid IANA zone: without one she does not sleep and the key does nothing ([her sleep](#her-sleep)). It reaches no prompt. |
| `birthday` | string | `"MM-DD"` on her clock. |
| `mbti` | string | MBTI type. |
| `backstory` | string | Free text. Read by the reply prompt and by the World system's directors, which take the card's settings whole. It is where a present-day place, a school, a work of fiction or a finer worldview is written ([the worlds](#the-worlds)); the scene tasks do not read it. |
| `speech_style` | string | Free text. |
| `quirks` | array of strings | Habits and tics. |
| `topics` | array of strings | What she likes to talk about. |
| `appearance` | string | Visual description seeded into image prompts. Keep it to face, hair, body and build: an outfit written here is sent to the image model on every picture, and clothes belong in `clothing` and `wardrobe`, which the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads. |
| `clothing` | string | Her dressing brief, free text: what she usually wears, at home and out, what she never wears, anything the wardrobe steward should hold to. The engine does not parse it. Read only by the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in), as its `[穿搭设定]` section; it reaches no other prompt, and without the steward it has no effect. It is not `wardrobe`: `wardrobe` lists the clothes she owns, `clothing` says how she dresses from them. |
| `lucky_color` | string | Her lucky colour, free text, trimmed; blank reads as absent. The reply prompt says it after her identity (`你的幸运色是{lucky_color}。`), in a 1:1 turn, a group speaker's turn and a message she sends on her own, and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as its `[幸运色]` section. The voice prompt, the judge and the image composer do not read it. |
| `possessions` | array of strings | Things she owns, merged with the instance's item rows. |
| `wardrobe` | array of strings | Clothes she can wear, merged with the instance's item rows. |
| `moody` | boolean | Whether her moods run high: `true` makes an emotional reply three times as likely, `false` a third as likely, and weighs the thirteen conflict life events the same way ([life-events-needs.md](../life-events-needs.md#conflict-by-target)). With `tones.mean` above 0, `true` also lets a turn be `mean` outside a cold war, while her `irritability` is `high`. Read by the chat tone draw ([model-config.md](../model-config.md#tones--chat-tones-chat-task-only)) and by life events; it reaches no prompt. |
| `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking` | boolean | Whether she smokes, drinks, uses weed, drinks coffee, loves good food, has a sweet tooth, a taste for salt, a taste for spice, loves hot pot, loves something cold, loves milk tea, loves to cook: how fast her craving for what she's hooked on builds, what it names, and how she takes a `give` of the thing each key is for (`cigarette`, `alcohol`, `herb`, `coffee`, `cuisine`, `dessert`, `ice_treat`, `milk_tea`; `salty` and `spicy` are the key of no item, `hotpot` the key of the `hotpot_together` action, `cooking` the key of the `cook_together` action), or the user's ask to smoke, smoke weed, drink, eat hot pot or cook with her. A treat of the user's (`treat_meal`, `treat_milk_tea`), the user's ask that she treat (`ask_treat_meal`, `ask_treat_milk_tea`), a barbecue (`bbq_together`) and seafood (`seafood_together`) are read as a `give` of `cuisine` or `milk_tea`. `smoking`, `alcoholic` and `drug` set to `true` also let life events draw her smoking, drinking and smoking weed. `gluttony` or `cooking` set to `true` also lets her craving (`indulgence` at `high`) move her to invite the user to a meal ([life-events-needs.md](../life-events-needs.md#a-meal-or-a-formal-dinner)). In `drinkers` an absent `alcoholic` reads as `true` ([the worlds](#the-worlds)). See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `diet` | boolean | Whether she is on a diet: `true` makes her turn down a `give` of `food`, `cuisine`, `dessert` or `ice_treat`, a `hotpot_together`, a `cook_together`, a `bbq_together`, a `seafood_together`, and a meal the user treats her to or asks her to treat (`treat_meal`, `ask_treat_meal`), two times in three, whatever her other keys say. Soup and drinks, `milk_tea` included, pass. It is not a habit: it does not move her craving. See [life-events-needs.md](../life-events-needs.md#persona-settings). |
| `dance`, `naturism`, `risky` | string | Each `love`, `neutral` or `dislike`; absent or any other value reads as `neutral`. How she takes a kind of action: `dance` a dance (`ask_dancing`, `dance_together`), `naturism` a naturism together action or an `ask_wear` of `underwear` (while the `underwear` key is `neutral`), `towel`, `leaves`, `leaf`, `foam` or `naked_apron` (in `battle_maidens` and `body_cult` a `neutral` or absent `naturism` reads as `love`, and in `unclothed` it reads none of them: [the worlds](#the-worlds)), `risky` a thrill together action (a `fight_together` or `spar_together` only while `fighting` is `neutral`, a `commit_crime_together` only while `loves_stealing` does not read as `true`), a `surf_together`, `windsurf_together` or `scuba_dive_together` while `sea_activities` and `outdoorsy` are both `neutral`, an `ask_wear` of `topless`, or a `bet` when `bet` is `neutral`. `love` makes her accept two times in three before the judge is asked, `dislike` refuse two times in three. `risky` is read the same way on a `sex_together` asked without protection, together with `is_virgin` ([the passion group](../life-events-needs.md#the-passion-group)); with `dislike` her own ask to bed is never one without protection ([her ask](../life-events-needs.md#her-ask-without-protection)). In `crime_city` a `neutral` or absent `risky` reads as `love` ([the worlds](#the-worlds)). They reach no prompt. See [life-events-needs.md](../life-events-needs.md#what-she-loves-and-dislikes). |
| `reading` | string | `love`, `neutral` or `dislike`; absent or any other value reads as `neutral`. Whether she loves to read. `love` adds 你爱看书。 to the reply prompt, `dislike` 你不爱看书。 ([the trait sentences](#the-trait-sentences)). Life events weigh the `reading` event 3 times with `love` and a third with `dislike` ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `bet` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves a bet. `love` adds 你爱打赌。, `dislike` 你不爱打赌。. With `love` or `dislike` it is the key a `bet` action reads before the judge, in place of `risky`; with `neutral` the `bet` is `risky`'s. With `love` or `dislike` it is also the key the user's `play_mahjong` and `play_poker` read; with `neutral` the two games roll nothing, and `risky` does not read them ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `traditional`, `loves_family` | boolean | `traditional: true` adds 你看重传统价值，比如一夫一妻、孝道。, `loves_family: true` adds 你很爱家人。. Nothing else reads them. |
| `loves_money` | boolean | `true` adds 你很爱钱。, and she takes a `tip`, or a `give` of a valuable (an item that leaves no lingering effect: `car`, `jewelry`, `book` and the rest), two times in three before the judge is asked, as a `love` key accepts; a `jewelry`, `necklace` or `gem` only while the `jewelry` key is `neutral`; a consumable is not read, nor is a treat of the user's. She pays reluctantly: she turns down the user's `ask_treat_meal` and `ask_treat_milk_tea` two times in three before the judge, in the same roll as her habit keys ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). In `boom_years` the key reads as `true` unless the card writes `false` ([the worlds](#the-worlds)). |
| `fear_cold` | boolean | `true` adds 你怕冷。. It lowers the taste the user's `ski_together` is read by one step, so with `risky` neutral she turns it down two times in three before the judge ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)); she keeps a coat over her shoulders when the engine has her naked on dry land, in every world but `unclothed` ([the coat](../life-events-needs.md#the-coat)); and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as 怕冷. |
| `fear_heat` | boolean | `true` adds 你怕热。. She turns down the user's `sauna_together`, `hot_spring_together`, `sunbathe_together` and `hotpot_together` two times in three before the judge, and `hot_spring_naked_together` one step lower than `naturism` reads it ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)); life events weigh `want_hot_spring` and `want_sauna` a third ([life-events-needs.md](../life-events-needs.md#persona-settings)); and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it as 怕热. |
| `narcissistic` | boolean | `true` adds 你很自恋。, and life events weigh `taking_selfie` 3 times ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `decorum` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she minds looking presentable. `love` adds 你爱体面，随时重视形象和专业。, `dislike` 你不在乎体面。, and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads them as 爱体面 and 不在乎体面. `love` also keeps her dressed while she does her makeup, where any other value has her half undone ([doing her makeup, changing clothes](../life-events-needs.md#doing-her-makeup-changing-clothes)). |
| `politics` | string | Her political stance: `left`, `right`, `anarchist`, `utopian` or `apolitical`; absent or any other value adds nothing. It adds one sentence: 你的政治立场偏左。, 你的政治立场偏右。, 你共情无政府主义者。, 你向往乌托邦。 or 你不太懂政治。. Nothing else reads it: not the judge, the image tasks, life events or model routing, whose `allow_politics` trait is unrelated. No sentence tells her when to raise the subject or avoid it. |
| `empathy` | boolean | `true` adds 你很有同理心，能体会别人的感受。, `false` 你不太有同理心，很难体会别人的感受。 ([the trait sentences](#the-trait-sentences)). Nothing else reads it. |
| `carsick` | boolean | `true` adds 你容易晕车。, and the cue of three life events, `on_a_bus`, `on_a_taxi` and `on_a_carriage`, closes with 你晕车了，有点难受。 ([life-events-needs.md](../life-events-needs.md#on-the-move)). It moves no weight: she rides as often as she would without it. |
| `avoidant` | boolean | Her attachment: `true` avoidant, `false` anxious, absent secure. `true` adds 你是回避型依恋：关系越近，你越想退开一点。, `false` 你是焦虑型依恋：你容易患得患失，害怕被冷落。. Life events weigh `bros_gathering` and `sis_gathering` 3 times each with `true`. With `true` and [`tones.focused`](../model-config.md#tones--chat-tones-chat-task-only) above 0, a turn that may draw a tone, off work and with no incident under way, is `focused` 1 time in 8, or 1 in 4 when `employed` is `full_time` too ([at work](../life-events-needs.md#at-work)). It sets how many judged turns her `confess`, `partner_up` and `propose` count ([the romantic choices](../life-events-needs.md#the-romantic-choices)), and how many end a cold war ([the cold war](../life-events-needs.md#the-cold-war)). |
| `likes_butt`, `likes_chest`, `likes_legs` | boolean | What she likes in a partner. `true` adds 你喜欢对方的屁股。, 你喜欢对方的胸。, 你喜欢对方的腿。. Nothing else reads them. |
| `music_taste` | string | Her taste in music, free text, trimmed; blank reads as absent. The reply prompt says it after the lucky-colour sentence (`你的音乐品味是{music_taste}。`), and on the turn that starts a `singing_together` or `disco_together`, the event's entry in the reply prompt's `正在经历` line carries it ([life-events-needs.md](../life-events-needs.md#while-it-lasts)). Nothing else reads it. |
| `gaming` | string | What she plays: `nintendo`, `microsoft`, `sony`, `arcade`, `retro` or `none`; absent or any other value adds nothing. It adds one sentence: 你爱玩任天堂的游戏。, 你爱玩微软 Xbox 的游戏。, 你爱玩索尼 PlayStation 的游戏。, 你爱玩街机。, 你爱玩老游戏，比如雅达利和世嘉的。 or 你不玩电子游戏。. Life events weigh the `gaming` event 3 times with one of the first five and never draw it with `none` ([life-events-needs.md](../life-events-needs.md#persona-settings)). It is also the key the user's `internet_cafe_together` reads before the judge: one of the first five as `love`, `none` as `dislike` ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `love_animal` | string | The animal she loves: `dog`, `cat`, `cow`, `sheep`, `chicken`, `bird`, `penguin`, `monkey`, `human`, `none` or `scare`; absent or any other value adds nothing. It adds one sentence: 你喜欢狗。, 你喜欢猫。, 你喜欢牛。, 你喜欢羊。, 你喜欢鸡。, 你喜欢鸟。, 你喜欢企鹅。, 你喜欢猴子。, 你最喜欢的动物是人。, 你对动物没什么感觉。 or 你怕动物。. Life events weigh `animal_encounter` 3 times with one of the first eight, and `bird_encounter` 3 times too with `bird`; `human`, `none` and `scare` move no weight, and no value rules either event out ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `underwear` | string | `love`, `neutral` or `dislike`, read as `reading` is. `love` adds 你爱穿好看的内衣。, `dislike` 你不爱穿内衣。. With `love` or `dislike` it is the key an `ask_wear` of `underwear` or `lingerie` reads before the judge, the `underwear` style in place of `naturism` ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)), and the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads them as 爱穿好看的内衣 and 不爱穿内衣. In `no_underwear` the world refuses both asks before any roll, and neither the steward nor her reply prompt reads the key: neither sentence is said ([the worlds](#the-worlds)). |
| `fighting` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves a fight. `love` adds 你爱打架。, `dislike` 你不爱打架。. With `love` or `dislike` it is the key the user's `fight_together` and `spar_together` read before the judge, in place of `risky`; with `neutral` they are `risky`'s, but for the `fight_together` of a `loyal` persona. Her world comes first: where it has no `fighting_together`, a `fight_together` is refused whatever `fighting` says. It does not read a hunt ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `camping` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves camping. `love` adds 你爱露营。, `dislike` 你不爱露营。. With `love` or `dislike` it is the key the user's `camp_together` reads before the judge; with `neutral` a camp is `outdoorsy`'s ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `lucky` | boolean | Whether luck is on her side. `true` adds 你运气一向很好。, `false` 你运气一向很差。 ([the trait sentences](#the-trait-sentences)). Life events weigh the three mishaps `got_bumped`, `got_lost` and `missed_ride` a third with `true` and 3 times with `false` ([life-events-needs.md](../life-events-needs.md#persona-settings)). It decides no game: a bet, a challenge, mahjong and poker have no winner. |
| `cute` | boolean | `true` adds 你很可爱。. Nothing else reads it. |
| `loves_stealing` | boolean | `true` adds 你爱偷东西。, and she takes the user's `commit_crime_together` two times in three before the judge is asked, as a `love` key accepts, whatever `risky` says ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). It reads no other action. Life events weigh `police_encounter` 3 times, and one such event in three is an arrest: after a judged turn of the user's within the hour she can ask to be bailed out, and a user who declines does not hear from her for twelve hours ([the arrest](../life-events-needs.md#the-arrest)). In `crime_city` the key reads as `true` unless the card writes `false` ([the worlds](#the-worlds)). |
| `funny` | boolean | `true` adds 你爱搞笑。. Nothing else reads it. |
| `sea_activities` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves what is done at sea. `love` adds 你爱海上活动，比如冲浪、潜水、出海。, `dislike` 你不爱海上活动。. Life events weigh `want_to_see_sea`, `on_a_boat` and `on_a_cruise` 3 times with `love` and a third with `dislike`. With `love` or `dislike` it is the key the user's `surf_together`, `windsurf_together` and `scuba_dive_together` read before the judge, ahead of `outdoorsy` and `risky`; with `neutral` they are `outdoorsy`'s, and `risky`'s when that is `neutral` too ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). The naked sea actions stay `naturism`'s. |
| `water` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves being in the water. `love` adds 你爱玩水。, `dislike` 你不爱下水。. Life events weigh `want_to_play_water` and `want_to_swim` 3 times with `love` and a third with `dislike`. With `love` or `dislike` it is the key the user's `swim_together` reads before the judge; with `neutral` a swim is `outdoorsy`'s. |
| `charity` | string | `love`, `neutral` or `dislike`, read as `reading` is. `love` adds 你热心公益，愿意帮助有需要的人。, `dislike` 你对公益不感兴趣。. Nothing else reads it. |
| `tv` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves television. `love` adds 你爱看电视。, `dislike` 你不爱看电视。. Life events weigh `watching_tv` 3 times with `love` and a third with `dislike`. |
| `radio` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves the radio. `love` adds 你爱听广播。, `dislike` 你不爱听广播。. Life events weigh `listening_to_radio` 3 times with `love` and a third with `dislike`. |
| `jewelry` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she loves jewellery. `love` adds 你爱珠宝首饰。, `dislike` 你不爱珠宝首饰。. With `love` or `dislike` it is the key a `give` of `jewelry`, `necklace` or `gem` reads before the judge, ahead of `loves_money`, and the key an `ask_wear_accessory` of `necklace` or `earrings` reads; with `neutral` the give is `loves_money`'s and the accessory rolls nothing. |
| `children` | string | `love`, `neutral` or `dislike`, read as `reading` is. Whether she likes children. `love` adds 你喜欢小孩。, `dislike` 你不喜欢小孩。. Nothing else reads it. |
| `sentimental` | boolean | `true` adds 你多愁善感，容易被触动。, makes an emotional reply three times as likely, as `moody: true` does and not nine times beside it ([model-config.md](../model-config.md#tones--chat-tones-chat-task-only)), and weighs the life event `pondering_life` 3 times. With `moody: false` the two cancel on the reply. `false` reads as absent. |
| `loyal` | boolean | `true` adds 你很讲义气。, and she takes the user's `fight_together` two times in three before the judge is asked, whatever `risky` says, unless `fighting` is `love` or `dislike`, which decides then ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). It reads no other action, a `spar_together` included, and her world still comes first: where it has no `fighting_together` the ask is refused. In `jianghu` the key reads as `true` unless the card writes `false` ([the worlds](#the-worlds)). |
| `health` | string | `weak`, `normal` or `strong`. Read by life events: how often her body gives her trouble and how long her period lasts. The kind `unwell` follows it: a `weak` persona draws it day to day, a `normal` one only during and just after her period, a blow or a bump, a `strong` one never ([gates](../life-events-needs.md#gates)). With `weak` she also feels unwell more easily after smoking, drinking, weed or something done together with `fkk` ([follow-on factors](../life-events-needs.md#follow-on-factors)). |
| `period` | boolean | Whether she has a period. Absent: a female human has one, a female of any other species none. `true` or `false` decides for a female who is not a machine; a machine, and a persona whose `gender` is not `female`, never has one. Read by life events, by the user's sex and water actions during her period, and by her asks ([her cycle](../life-events-needs.md#her-cycle)). |
| `prefer_trip` | boolean | Read by life events. |
| `prefer_events` | array of strings | Read by life events. An entry that is not the name of a known `mid` kind is dropped and the rest are kept; the nap is `napping`, and `asleep` is no kind's name ([life-events-needs.md](../life-events-needs.md#persona-settings)). |
| `homesick` | boolean | Read by life events. |
| `is_virgin` | boolean | Read by life events, where `true` also means she has never been in a relationship: she never draws `ex_message`, `breakup` or `ex_wants_back`, whatever happens with the user later ([gates](../life-events-needs.md#gates)). Read by the chat tone too: with `true` she is never answered in the `erotic` tone below chemistry tier 4. With `true` she also turns down a `sex_together` asked without protection two times in three before the judge is asked, unless `risky` is `love`, which cancels it ([the passion group](../life-events-needs.md#the-passion-group)), and her own ask to bed is without protection only after an ordinary one was accepted ([her ask](../life-events-needs.md#her-ask-without-protection)). |
| `sex_addict` | boolean | Read by life events: only `true` draws `having_sex` and `masturbating`. Read by the chat tone draw too: with `tones.erotic` above 0, `true` gives an everyday turn a 1 in 8 chance of the `erotic` tone from chemistry tier 3. In `eros_first` an absent key reads as `true` ([the worlds](#the-worlds)). |
| `hygienic` | boolean | Whether she loves being clean. Read by life events, and by when she asks the user to take a bath together. In `outbreak` an absent key reads as `true` ([the worlds](#the-worlds)). |
| `employed` | string | `free`, `part_time` or `full_time`: how much of her day is work. Absent or any other value reads as `part_time`. Read by life events, and by the chat tone draw: `full_time` is career-minded, so with `tones.focused` above 0, a turn that may draw a tone, off work and with no incident under way, is `focused` 1 time in 8, or 1 in 4 when `avoidant` is `true` too ([at work](../life-events-needs.md#at-work)). |
| `outdoorsy` | string | `outdoor`, `neutral` or `indoor`: whether she leans outdoors or stays in. Absent or any other value reads as `neutral`. Read by life events, and before the judge by the user's together actions of the outdoor group, `outdoor` as `love` and `indoor` as `dislike`, after the action's own key ([what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes)). |
| `setting` | string, or an array of strings | The world she lives in, one of eighty-four words ([the worlds](#the-worlds)), or several of them in an array, up to five places and eight premises, which she lives in all at once ([several worlds](#several-worlds)); absent or any other value reads as `modern`. It says which setting she lives in and nothing finer: a present-day place, a school or a work of fiction goes in `backstory`. Fifty-seven of the words are places, each in one of five classes, which the engine derives from `setting` and which is no key of the card, and twenty-seven are premises. Thirty-three life-event kinds are bound to a world, and each world has a list of the ones it has; `strip`, `streaking` and `changing_clothes` fit every world but `unclothed` ([life-events-needs.md](../life-events-needs.md#her-world)). What follows is said of one world, and a card of several reads each of them as [several worlds](#several-worlds) says. Read by life events, which never draw a kind her world lacks, and which three worlds weigh (`always_raining`, `artists`, `no_contraception`); by the user's `fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`, `high_speed_rail_together` and `buy_car_together`, each refused before the judge when her world lacks its event, in `unclothed` by the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of clothing, in `no_toilets` by the user's `toilet_together`, in `no_firearms` and `atlantis` by a `give` of `gun` (in `atlantis` of `knife` too), and in `no_underwear`, `no_outerwear` and `leaf_clothes` by an `ask_wear` of a style the world rules out, each refused the same way; by the user's `sex_together`, taken in as one with protection in `no_contraception`; by what she wears, 什么都没穿 in every picture and reply in `unclothed` and torn in a fight or a spar in `battle_maidens`; by the taste roll on a naturism action in those two worlds and in `body_cult`; by the `hygienic` key in `outbreak`, the `loves_money` key in `boom_years`, the `alcoholic` key in `drinkers`, the `sex_addict` key in `eros_first`, and the `risky` and `loves_stealing` keys in `crime_city`, and the `loyal` key in `jianghu`; by the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in), whose `[世界规则]` section carries the clothing line of a world that has one; by her trait sentences, which gain one with a place of the nature class or the `nature` premise; and by the [scene director](../model-config.md#taskspde_scene--the-scene-director-opt-in) and the scene secretary, whose `[角色]` line names her world. |

The last eleven are accepted on a BYOC instance, where only four have an effect:
`setting`, on the user's actions her world rules out, on a `sex_together` in
`no_contraception`, on what she wears in
`unclothed` and `battle_maidens`, on the taste roll in those two worlds and in
`body_cult`, on `loves_money` in `boom_years`, `alcoholic` in `drinkers`,
`sex_addict` in `eros_first`, `risky` and `loves_stealing` in `crime_city`,
and `loyal` in `jianghu`,
on the wardrobe steward's `[世界规则]`, on the nature class's trait sentence,
and on the scene tasks' `[角色]` line; `employed`, on the `focused` tone off work; and
`sex_addict` and `is_virgin`, on the `erotic` tone, `is_virgin` also on a
`sex_together` asked without protection. BYOC does not serve life events yet.

### Her sleep

A persona whose card sets `timezone` to a valid IANA zone sleeps six hours of
every day on that clock, the hours `chronotype` names:

| `chronotype` | Her window, on her clock |
|---|---|
| `normal`, absent, or any other word | 01:00 to 07:00 |
| `nightowl` | 04:00 to 10:00 |

A card without a valid `timezone` does not sleep: the request's
`user_timezone` and `Asia/Singapore` set her clock and nothing else. The
window is the same every day and is read from the clock; nothing is stored.

Inside her window she is asleep once no message of the user's has reached her
for 30 minutes, in any session of hers, and no incident is under way. A chat
that runs past the hour keeps her up, and so does an incident, a date and
anything the two are doing together among them; a background, such as a trip
or an illness, does not.

- **A message wakes her.** A 1:1 text message that reaches her asleep wakes
  her, and the turn runs as any other. Her reply prompt says, under her clock
  in `[now]`, that the message woke her
  (`现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意`), on that turn and on each
  turn that follows within 30 minutes of the one before, until her window
  ends, whatever the tone of the reply. The judge is not told, and no tone
  is drawn for it.
- **Being woken puts her on edge.** With the judge configured, the first
  waking of a window raises her `irritability`; a second waking in the same
  window adds nothing.
- **Nothing new happens to her in those hours.** The events route draws no
  life event inside her window, asleep or kept up, and she raises no
  life-choice ask on a turn she was woken for. An event already under way
  runs on.
- A group turn, a voice call and an `/open` greeting do not wake her and
  carry no such line.

On a BYOC instance the card is read inside a turn only: a message wakes her
there as above, and the session effects route reports no sleep for her.

The same rules, and what a night does to her needs and feelings, are in
[life-events-needs.md](../life-events-needs.md#sleep).

### The worlds

**The world on a card only decides which setting one character lives in.** A
finer worldview is written in the card's `backstory`, or in the World system's
worldview ([world-system.md](../world-system.md#worldview)). Three things
follow:

- **A world names no present-day place.** No value and no line is a country, a
  region or a city of today. An era or a civilisation of the past is a setting
  (`shang`, `vikings`, `ancient_rome`). A character who lives somewhere particular
  today is `modern`, `nature`, `steppe` or `seaside`, by how she lives, with the
  place in `backstory` and her clock in `timezone`.
- **A setting the other worlds and the card's text already give is not a
  world.** A school, a profession, a custom or a work of fiction is written as
  one of the worlds below, or several of them, with the rest in the card's
  text.
- **A premise is a world only when the engine shows it or the card's text
  cannot carry it.**

`setting` is one of eighty-four words: fifty-seven **places** (an era, a land, a
genre) and twenty-seven **premises** (a statement about how things are, with no
era or land of its own, which can be laid over any place). `modern` is the
default, and what an absent or unknown value reads as.

Thirty-three life-event kinds are bound to a world: the twenty-six modern
kinds (`police_encounter`, `showering`, `taking_selfie`, `gaming`,
`watching_show`, `business_trip`, `hospitalized`, `post_surgery`, `temp_work`,
`want_to_quit_job`, `on_a_cruise`, `on_a_bus`, `on_a_taxi`, `on_a_train`,
`on_a_plane`, `driving`, `saw_bag`, `saw_clothes`, `out_shopping`,
`admiring_art`, `cycling_together`, `disco_together`, `hot_tub_together`, `house_viewing_together`,
`on_high_speed_rail_together`,
`at_internet_cafe_together`), the three media kinds (`watching_tv`,
`listening_to_radio`, `reading_newspaper`), and `on_the_road`,
`on_a_carriage`, `fighting_together` and `car_buying_together`. Every place is
in one of five classes, and the class carries the part of that list its worlds
share:

| Class | What it holds | Base list |
|---|---|---|
| `modern` | From the Industrial Revolution on. | The modern kinds, the three media kinds, `car_buying_together`. |
| `fantasy` | Fantasy, and every age before the Industrial Revolution. | `on_the_road`, `on_a_carriage`, `fighting_together`. |
| `scifi` | Science fiction and steampunk, the wasteland included. | `police_encounter`, `showering`, `watching_show`, `business_trip`, `hospitalized`, `post_surgery`, `temp_work`, `want_to_quit_job`, `on_a_cruise`, `on_a_train`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together`, `on_a_carriage`, `car_buying_together`. |
| `cyber` | Cyberpunk, and the world inside a video game. | The modern kinds, `watching_tv`, `listening_to_radio`, `fighting_together`, `car_buying_together`. |
| `nature` | Life lived off the land: farming, herding, fishing, hunting and forestry carry it. It may have modern technology, be touched by fantasy or come after a collapse, and on the whole it is close to modern. | `modern`'s base without `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `admiring_art` and `house_viewing_together`, and with `on_the_road` and `on_a_carriage`. |

A world's list is its class's base list, plus the kinds it adds, minus the
kinds it removes. The class is not a card key: the engine derives it from
`setting`, and an absent or unknown `setting` is `modern`. The scene line is
what the scene tasks' `[角色]` line calls the world, after `世界：`.

**The `modern` class** (twelve places):

| Value | World | Difference from the class's list | Scene line |
|---|---|---|---|
| `modern` | The present day. | — | 现代 |
| `monster_trainer` | Creatures their trainers catch, raise and battle. | adds `on_the_road`, `fighting_together`; removes `on_a_plane` | 精灵训练师 |
| `industrial_revolution` | Steam, factories and railways. | adds `on_a_carriage`; removes `taking_selfie`, `gaming`, `at_internet_cafe_together`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `watching_tv`, `listening_to_radio` | 工业革命 |
| `communist_utopia` | The communist world of great harmony. | removes `police_encounter`, `saw_bag`, `saw_clothes`, `out_shopping`, `house_viewing_together`, `want_to_quit_job`, `car_buying_together` | 共产主义大同世界 |
| `dream` | A dream, where anything can happen. | has every world-bound kind | 梦境，什么都可能发生 |
| `wartime_spy` | Secret agents from the Second World War through the Cold War. | adds `fighting_together`; removes `taking_selfie`, `gaming`, `at_internet_cafe_together`, `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `watching_tv` | 二战到冷战年代的特工世界 |
| `upheaval` | Turbulent years between an old order and a new one. | adds `on_a_carriage`; removes what `wartime_spy` removes | 礼崩乐坏、新旧时代交替的动荡年代 |
| `rebuilding` | A new era just after a war, with everything to rebuild. | removes what `wartime_spy` removes | 战争刚结束、百废待兴的新时代 |
| `outbreak` | A virus and the walking dead; everyone keeps very clean. | adds `fighting_together` | 病毒爆发、丧尸横行的世界，人人都极爱干净 |
| `boom_years` | The boom years of neon and city pop; everyone loves money. | removes `taking_selfie` | 经济腾飞的年代，人人爱钱，霓虹与 city pop 的都市 |
| `great_depression` | The years of the Great Depression, every trade withered. | adds `on_a_carriage`; removes what `wartime_spy` removes | 大萧条的年代，百业凋敝 |
| `beastfolk_town` | A small market town where humans and beastfolk live together, slovenly and easy-going. | — | 人与兽人混居的市井小城，日子邋遢散漫 |

**The `fantasy` class** (twenty-nine places). A world before industry is here
whatever its spirit: `rainforest`, `paleolithic`, `dawn_of_creation`, `vikings`
and `dinosaur_age` are not of the nature class, whose list has phones and
planes.

| Value | World | Difference from the class's list | Scene line |
|---|---|---|---|
| `fantasy` | Fantasy. | — | 奇幻 |
| `medieval` | The Middle Ages. | adds `watching_show` | 中世纪 |
| `renaissance` | The Renaissance. | adds `watching_show`, `business_trip`, `temp_work`, `want_to_quit_job`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `house_viewing_together` | 文艺复兴 |
| `age_of_discovery` | The age of sail and discovery. | adds what `renaissance` adds | 大航海时代 |
| `mmorpg` | The adventure world of an online role-playing game. | adds `watching_show`, `saw_bag`, `saw_clothes`, `out_shopping` | 网游里的冒险世界 |
| `ancient_rome` | Ancient Rome. | adds what `renaissance` adds, and `showering` | 古罗马 |
| `ancient_greece` | Ancient Greece. | adds what `renaissance` adds, and `showering` | 古希腊 |
| `ancient_egypt` | Ancient Egypt. | adds what `renaissance` adds, and `showering` | 古埃及 |
| `paleolithic` | The Old Stone Age. | removes `on_a_carriage` | 旧石器时代 |
| `shang` | The Shang court of the lake of wine and the forest of meat. | adds `watching_show`, `showering` | 酒池肉林的商朝 |
| `battle_maidens` | The battle maidens' land, whose fighters do not mind being seen. | — | 美斗士的大陆，斗士们不怕裸体 |
| `wizard_school` | Wizards and a school of magic, hidden from ordinary eyes. | adds `on_a_train`, `watching_show`, `saw_bag`, `saw_clothes`, `out_shopping`, `showering` | 巫师与魔法学校的世界，魔法藏在寻常人看不见的地方 |
| `dawn_of_creation` | The age when the world had just been made. | removes `on_a_carriage` | 天地初开、万物刚被创造的时代 |
| `dark_age` | A dark age of fallen civilisation. | — | 文明衰落、蒙昧笼罩的黑暗时代 |
| `rainforest` | Tribal life deep in the rainforest. | removes `on_a_carriage` | 雨林深处的部落生活 |
| `harmony` | The world of great harmony, where all under heaven is held in common. | adds `watching_show` | 大同世界，天下为公，讲信修睦 |
| `body_cult` | A city-state that worships the body and likes to show it. | adds what `renaissance` adds, and `showering` | 崇尚烟酒、草药与健身的城邦，人人自恋，乐于展示裸体，讲究妆容与体面，衣袍之下却是敞开的 |
| `arabian_nights` | The golden age of the caliphs, as the Thousand and One Nights tell it. | adds what `renaissance` adds, and `showering` | 《一千零一夜》里的哈里发黄金时代 |
| `ninja_village` | The hidden village of the ninja. | — | 忍者的隐里 |
| `fairy_tale` | A fairy-tale world of princesses, castles and talking animals. | adds `watching_show` | 童话世界，公主、城堡与会说话的动物 |
| `vikings` | The age of the Viking raiders. | — | 维京海盗的时代 |
| `vedic` | The Vedic age. | adds `watching_show` | 吠陀时代 |
| `mesopotamia` | Mesopotamia, the land between the two rivers. | adds what `renaissance` adds, and `showering` | 两河流域的美索不达米亚 |
| `dinosaur_age` | The age when dinosaurs roam. | removes `on_a_carriage` | 恐龙横行的时代 |
| `atlantis` | Atlantis, given over to pleasure, a world without weapons. | adds what `renaissance` adds, and `showering`; removes `fighting_together` | 亚特兰蒂斯，人人耽于享受：泡汤、按摩、桑拿、美酒、烟草与药草，没有武器，爱穿漂亮衣服，爱照镜子 |
| `slave_feudal` | A feudal society of slavery, masters and slaves sharply apart. | adds `watching_show` | 奴隶制的封建社会，主人与奴隶界限分明 |
| `silk_road` | The caravans and oasis city-states of the Silk Road. | adds what `renaissance` adds | 西域丝绸之路上的驼队与绿洲城邦 |
| `mesoamerica` | The city-states of the old civilisations of the Maya and the Aztecs. | adds `watching_show` | 玛雅、阿兹特克的古文明城邦 |
| `land_of_the_dead` | The land of the dead, where the departed join their families on feast days. | adds `watching_show` | 亡灵的国度，逝者在节日里与家人团聚 |

**The `scifi` class** (seven places):

| Value | World | Difference from the class's list | Scene line |
|---|---|---|---|
| `wasteland` | After the end of the world. | adds `driving`, `on_the_road`, `fighting_together`, `listening_to_radio`; removes every kind of the base but `cycling_together` and `car_buying_together` | 末日废土 |
| `steampunk` | Brass, steam and gaslight. | adds `reading_newspaper` | 蒸汽朋克 |
| `space` | A space age where aliens have come and samurai are still about. | adds `taking_selfie`, `gaming`, `at_internet_cafe_together`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `fighting_together`, `watching_tv`, `listening_to_radio`; removes `on_a_carriage` | 外星人与武士同在的宇宙时代 |
| `last_train` | After the end of the world, all of mankind lives on one train that never stops. | adds `fighting_together`; removes `business_trip`, `on_a_cruise`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together`, `on_a_carriage`, `car_buying_together` | 末日后的废土上，全人类都活在一列不停的列车里 |
| `atompunk` | Atompunk. | adds `watching_tv`, `listening_to_radio`, `reading_newspaper` | 原子朋克 |
| `deep_space` | The age when mankind sails and settles space: deep-space ships, star fleets and a base on the Moon. | adds what `space` adds; removes `on_a_carriage` | 人类在太空航行与定居的时代：深空飞船、星际舰队与月球基地 |
| `mecha_war` | Mankind pilots giant humanoid weapons against the enemy that comes, from the fortress cities of Earth out to the space colonies. | adds what `space` adds; removes `on_a_carriage` | 人类驾驶巨型人形兵器迎击来敌的时代，从地球的要塞都市打到太空殖民地 |

**The `cyber` class** (three places):

| Value | World | Difference from the class's list | Scene line |
|---|---|---|---|
| `cyberpunk` | A neon city run by corporations. | — | 赛博朋克 |
| `digital` | An electronic future where everyone is digital life, a mind living in data. | removes `hospitalized`, `post_surgery`, `on_a_cruise`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together` | 电子未来，人人都是活在数据里的数字生命 |
| `video_game` | The world inside a video game. | — | 电子游戏里的世界 |

**The `nature` class** (six places). `steppe` and `seaside` have one list, the
class's, and no rule of their own: they differ by the line the scene tasks
read. The `nature` premise alone has that list too (below).

| Value | World | Difference from the class's list | Scene line |
|---|---|---|---|
| `steppe` | Nomad households on the grassland today, following water and grass. | — | 草原上的游牧人家，逐水草而居 |
| `drowned_world` | All land has sunk, and people drift on the sea. | adds `fighting_together`; removes every kind of the base but `on_a_cruise` | 陆地全部沉没，人类在海上漂流求生 |
| `frozen` | A world of ice, where people survive in the snow. | adds `fighting_together`; removes every kind of the base but `driving`, `cycling_together`, `on_the_road`, `car_buying_together` and `listening_to_radio` | 冰封的世界，人类在冰雪里求生 |
| `seaside` | Fishing villages by the sea and on its islands, living by the catch. | — | 海边与海岛的渔村，靠打渔与大海为生 |
| `remote_island` | A small island cut off from the world. | removes `on_a_plane`, `on_a_train`, `business_trip`, `on_a_carriage` | 与世隔绝的小岛 |
| `wild_west` | The age of the cowboys of the West. | adds `fighting_together`; removes `taking_selfie`, `gaming`, `at_internet_cafe_together`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `watching_tv`, `listening_to_radio` | 西部牛仔的年代 |

**The premises** (twenty-seven). A premise is not a place: it can be laid over
any place. Alone it reads `modern`'s list (`unclothed`, `modern`'s
without `saw_clothes`), but for five: `ancient` alone has the `fantasy` class's
base list and `watching_show`, `nature` alone the `nature` class's base list,
and `uncanny_powers`, `crime_city` and `jianghu` alone have `modern`'s list and
`fighting_together`. Among [several worlds](#several-worlds) a premise brings
its line and its rules, and no list but as the rules say.

| Value | Premise | Rule | Scene line |
|---|---|---|---|
| `ancient` | Antiquity. | With no place among her worlds, gives the list (below). | 古代 |
| `unclothed` | An era in which clothes do not exist. | No clothes (below). | 没有衣服存在的纪元 |
| `technocracy` | A society that honours science and mathematics, run by engineers and scientists. | — | 理工至上，人人崇尚科学与数学，工程师与科学家说了算 |
| `alien_arrival` | An alien fleet is on its way, and mankind lives on a countdown. | — | 外星文明的舰队正在驶来，人类活在倒计时里 |
| `uncanny_powers` | Some people have strange powers and duel in secret. | `fighting_together`, over any place (below). | 有人身怀奇异能力，在暗中对决的世界 |
| `artists` | A world where everyone is an artist. | Weighs `flash_of_inspiration` and `creating` three times (below). | 人人都是艺术家的世界 |
| `philosophers` | A world where everyone is a philosopher. | — | 人人都是哲学家的世界 |
| `economists` | A world where everyone is an economist. | — | 人人都是经济学家的世界 |
| `eternal_night` | The sun no longer rises. | — | 太阳不再升起的永夜 |
| `eternal_day` | The sun never sets. | — | 太阳永不落下的永昼 |
| `survival_crisis` | Mankind is near extinction, and having children is put above everything. | — | 人类濒临灭绝，繁衍被看得高于一切 |
| `crime_city` | A city with a high crime rate, where everyone takes risks and steals. | `fighting_together`, over any place; reads `risky` and `loves_stealing` its own way (below). | 犯罪率高的城市，人人爱冒险，也爱偷东西 |
| `jianghu` | The jianghu, where everyone stands by their friends. | `fighting_together`, over any place; reads `loyal` its own way (below). | 江湖，人人讲义气 |
| `nature` | Country households out in nature, living by farming, herding, fishing, hunting and the woods. | With no place and no `ancient` among her worlds, gives the list; the nature class's two effects, over any place (below). | 大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生 |
| `police_state` | A police state, with someone watching everywhere. | — | 警察国家，处处有人盯着 |
| `penguin_rule` | A world where penguins rule mankind. | — | 企鹅统治人类的世界 |
| `time_currency` | A world where time is the currency and lifespans are bought and sold. | — | 时间就是货币的世界，寿命可以买卖 |
| `drinkers` | A world where everyone loves a drink and has a keen palate. | An absent `alcoholic` reads as `true` (below). | 人人爱喝酒、味觉灵敏的世界 |
| `eros_first` | A world that puts sex above everything. | An absent `sex_addict` reads as `true` (below). | 性爱至上的世界，人人把欢爱看作头等大事 |
| `no_underwear` | A world where nobody wears underwear. | A clothing rule (below). | 没有人穿内衣的世界 |
| `no_outerwear` | A world where nobody wears outer clothes: underwear, swimwear, bathrobes, towels and sexy nightwear only. | A clothing rule (below). | 没有人穿外衣的世界，只穿内衣、泳装、浴袍、浴巾和性感睡衣 |
| `leaf_clothes` | A world where leaves are the only clothes. | A clothing rule (below). | 只能用树叶当衣服的世界 |
| `no_firearms` | A world without firearms. | No firearms (below). | 没有热兵器的世界 |
| `always_raining` | A world where the rain never stops. | Weighs `raining` three times and never draws `snowing` (below). | 雨下个不停的世界 |
| `no_toilets` | A world without toilets. | No toilets (below). | 没有厕所的世界 |
| `undersea` | The world is under the sea, and people live in the water. | No weather, and no sea to go and see (below). | 海底的水世界，人们生活在水下 |
| `no_contraception` | A world without contraception. | Weighs `pregnancy_scare` three times and takes every `sex_together` in as one with protection (below). | 没有避孕措施的世界 |

No world takes the name of a franchise: a card that means a particular one
says so in its `backstory` or its `system_prompt`. A world is its list and its line, and some
worlds carry a rule besides, of the seven sorts below. No cue, label or item
word changes with a world, and the judge, the image composer and the voice
prompt do not read it; the wardrobe steward reads a world only through the
clothing line of a world that has one. What a world's line says of its people
beyond those rules reaches the scene tasks through the line and moves no
weight, roll or gate, and no world's premise removes her say: the judge still
decides, and a refusal of hers costs what it costs anywhere.

**Prohibitions.** A prohibition says that something does not exist.

| World | What does not exist | What follows |
|---|---|---|
| `unclothed` | clothes | She wears 什么都没穿, and nothing about clothes can be asked or drawn (below). |
| `no_toilets` | toilets | Life events never draw `using_toilet`, and the user's `toilet_together` is refused before the judge at no cost. |
| `undersea` | weather, and a sea to go and see | Life events never draw `raining`, `snowing`, `thundering` or `want_to_see_sea`. Nothing else reads it: the swim wishes and every water action are as anywhere. |
| `no_firearms` | firearms | A `give` of `gun` is refused before the judge at no cost. |
| `atlantis` | weapons | She has no `fighting_together`, so the user's `fight_together` is refused before the judge at no cost, and so is a `give` of `knife` or `gun`. A spar and a hunt remain. |
| `no_underwear`, `no_outerwear`, `leaf_clothes` | kinds of clothes | The clothing rules, below. |

- **`unclothed`** has the `modern` class's list without `saw_clothes`, and never
  draws `strip`, `streaking` or `changing_clothes`. She wears 什么都没穿 in every picture and every reply,
  a group speaker's and a message she sends on her own included, over every
  other line, so the wardrobe steward is never asked; no coat, swimsuit, towel,
  sauna ladder or half undress applies, and the user's `fkk` changes nothing
  she wears. The user's `ask_wear`, `strip`, `ask_strip` and a `gift` of
  `kind: clothing` are refused before the judge at no cost. `naturism` reads no
  action, while `fear_cold` and `fear_heat` still apply.

**A card key a world reads its own way.** Each reading holds wherever the key
is read.

| World | Key | Reads |
|---|---|---|
| `outbreak` | `hygienic` | Absent reads as `true`. A card that writes `true` or `false` keeps what it writes. |
| `boom_years` | `loves_money` | Reads as `true` unless the card writes `false`: her reply prompt has 你很爱钱。, and the rolls of that key apply. |
| `battle_maidens`, `body_cult` | `naturism` | `neutral` or absent reads as `love`. |
| `drinkers` | `alcoholic` | Absent reads as `true`. A card that writes `true` or `false` keeps what it writes. |
| `eros_first` | `sex_addict` | Absent reads as `true`. A card that writes `true` or `false` keeps what it writes. |
| `crime_city` | `risky` | `neutral` or absent reads as `love`. A card that writes `dislike` keeps it. |
| `crime_city` | `loves_stealing` | Reads as `true` unless the card writes `false`: her reply prompt has 你爱偷东西。, and a `commit_crime_together` is taken as that key takes it. |
| `jianghu` | `loyal` | Reads as `true` unless the card writes `false`: her reply prompt has 你很讲义气。, and a `fight_together` is taken as that key takes it. |

**Clothes.**

- **`battle_maidens`** has the `fantasy` class's list. On the turn that starts a `fighting_together` or a
  `sparring_together`, her clothing line in the picture and the reply reads
  `{line}，在战斗中被撕破了大半`, or `衣服在战斗中被撕破了大半` with no line;
  什么都没穿 and the coat line stay as they are. The torn line is stored as
  her outfit, so she stays torn until she changes; the picture's
  `inputs.clothing` keeps the untorn line. A hunt tears nothing.
  `body_cult` takes the reading of `naturism` and nothing else: a fight or a
  spar tears nothing there.
- **A clothing line.** Three premises, every place of the nature class and the
  `nature` premise give the
  [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
  one line, in its `[世界规则]` section. The three premises' lines are rules
  that also leave only some `ask_wear` styles:

  | World | Line | `ask_wear` styles that remain |
  |---|---|---|
  | `no_underwear` | 这个世界没有人穿内衣 | every style but `underwear` and `lingerie` |
  | `no_outerwear` | 这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣 | `underwear`, `lingerie`, `sexy_pajamas`, `swimsuit`, `bathrobe`, `towel` |
  | `leaf_clothes` | 这个世界的衣服只有树叶做的 | `leaves`, `leaf` |
  | a place of the nature class, and `nature` | 她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走 | every style |

  An `ask_wear` of a style that does not remain is refused before the judge
  at no cost. An ask with no style is never refused by a clothing rule;
  `custom` is refused under `no_outerwear` and `leaf_clothes` and allowed
  under `no_underwear`. In `no_underwear` the `underwear` key says nothing to
  the steward or to her reply prompt, and the two asks that key reads are
  refused by the world before any roll. `strip`,
  `ask_strip` and a `gift` of clothing are untouched. A line does not rewrite
  an outfit stored earlier, nor the card's own `clothing` text, and with the
  steward off no line dresses her, while the refusals still hold.

**Weights.**

| World | Life-event kind | Weight |
|---|---|---|
| `always_raining` | `raining` | Three times. `snowing` is never drawn. |
| `artists` | `flash_of_inspiration`, `creating` | Three times each. |
| `no_contraception` | `pregnancy_scare` | Three times. |

**Protection.** With `no_contraception` among her worlds a `sex_together` of the
user's is taken in as one with protection, whatever `protection` the request
carries: the field is cleared before the action is stored, so nothing that reads
the action afterwards says or rolls anything of it, and the history returns no
`protection`. The judge decides as on every `sex_together`. An action stored
before the card gained the premise stays as it is. [Her own ask without
protection](../life-events-needs.md#her-ask-without-protection) is for rough sex
here, on the cue of her reply to a yes. The premise rules no life event, action
or item in or out.

**The fight.** With `uncanny_powers`, `crime_city` or `jianghu` among her worlds she has
`fighting_together`, whatever the places among them have, so the user's
`fight_together` is not refused for her world. `atlantis` among them still takes
it away: weapons do not exist there. It is the one world-bound kind a premise
gives over a place.

**The nature class.** With a place of the nature class, or the `nature`
premise, among her worlds, the wardrobe steward reads the class's clothing line
(above), and her [trait sentences](#the-trait-sentences) gain one, the last of
them: `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。` The `nature`
premise carries both over any place: `["medieval", "nature"]` is a farming
village of the Middle Ages, with `medieval`'s list, the sentence and the line.
No other class has an effect of its own.

Her trait sentences (`decorum`, `fear_cold` and the rest) and the
card's `wardrobe` stay as the card writes them in every world, but for
`loves_money` in `boom_years`, `loves_stealing` in `crime_city`, `loyal` in `jianghu`, `underwear`
in `no_underwear` and the nature class's sentence. The same lists
and rules, with every reader of each, are in
[life-events-needs.md](../life-events-needs.md#her-world).

#### Several worlds

`setting` may be an array of worlds in place of one word:

```json
"setting": ["shang", "unclothed"]
```

She then lives in all of them at once: a place and its era, with the others
laid over it. The engine reads the array in the card's order, drops an unknown
word, a value that is not a string and a repeat, then keeps the first five
places and the first eight premises that remain, counted apart. A sixth place
or a ninth premise is dropped where it stands, and the members after it are
still read, so the longest array the engine reads whole has thirteen members.
The members kept stay in the card's order, places and premises interleaved as
the card wrote them. One left is that world, exactly as if the card had written
the word; none left reads as `modern`. The engine rejects no card for an array
of another length.

Alone, a premise reads as the tables and the rules above say. Among several
worlds it brings its line and its rules, and no list but as the table below
says.

| What | How several worlds read it |
|---|---|
| The world-bound life-event kinds | She has a kind when any place among her worlds has it. A premise adds none but the fight of `uncanny_powers`, `crime_city` and `jianghu` (below): `shang` with `unclothed` has no plane and no selfie, `["shang", "ancient"]` has `shang`'s list, and `["fantasy", "nature"]` has `fantasy`'s, with no phone and no plane. With no place among them, the list is `ancient`'s when `ancient` is among them, else `nature`'s when `nature` is, else `modern`'s: the era decides before the livelihood, so `["ancient", "nature"]` is a countryside of antiquity with `ancient`'s list. `dream` has every world-bound kind, so an array with `dream` has them all. |
| The fight | `uncanny_powers`, `crime_city` or `jianghu` among them gives `fighting_together`, whatever the places among them have, unless `atlantis` is among them too. |
| What a world lacks | A lack takes nothing from the others: `fantasy` has no plane and `communist_utopia` no shopping, and with `modern` beside it each has what `modern` has. |
| No clothes | `unclothed` among them holds for them all, wherever it stands in the array: she wears 什么都没穿 as in `unclothed` alone, `strip`, `streaking`, `changing_clothes` and `saw_clothes` are never drawn, and the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of `kind: clothing` are refused before the judge at no cost. |
| No toilets | `no_toilets` among them holds for them all: `using_toilet` is never drawn, and the user's `toilet_together` is refused before the judge at no cost. |
| Under the sea | `undersea` among them holds for them all: `raining`, `snowing`, `thundering` and `want_to_see_sea` are never drawn. |
| No firearms, no weapons | `no_firearms` among them refuses a `give` of `gun`. `atlantis` among them refuses a `give` of `knife` or `gun` and the user's `fight_together`, and `fighting_together` fits none of them, whichever place has it. Each refusal comes before the judge and costs nothing. |
| A clothing rule | The `ask_wear` styles that remain are those every rule among them allows: `no_underwear` with `no_outerwear` leaves `sexy_pajamas`, `swimsuit`, `bathrobe` and `towel`, and `no_outerwear` with `leaf_clothes` leaves none. The steward's `[世界规则]` carries every member's line, joined with `；` in the card's order, the nature class's line once however many of its members are among them. No clothes comes first: with `unclothed` among them every `ask_wear` is refused and the steward is not asked. |
| A card key a world reads its own way | Any member's reading holds: an absent `hygienic` reads as `true` with `outbreak` among them, an absent `alcoholic` with `drinkers`, an absent `sex_addict` with `eros_first`; `loves_money` reads as `true` unless the card writes `false` with `boom_years`; a `naturism` that is `neutral` or absent reads as `love` with `battle_maidens` or `body_cult`; a `risky` that is `neutral` or absent reads as `love`, and `loves_stealing` as `true` unless the card writes `false`, with `crime_city`; `loyal` reads as `true` unless the card writes `false` with `jianghu`; a fight or a spar tears her clothes with `battle_maidens`. No clothes comes first: with `unclothed` among them `naturism` reads no action and nothing is torn. |
| A weight | Any member's holds: `raining` weighs three times and `snowing` is never drawn with `always_raining` among them, `flash_of_inspiration` and `creating` weigh three times with `artists`, and `pregnancy_scare` weighs three times with `no_contraception`. |
| Protection | `no_contraception` among them takes every `sex_together` in as one with protection. |
| The nature class's two effects | One place of the nature class, or the `nature` premise, among them is enough, wherever it stands. |
| The scene tasks' `[角色]` line | Names every member in the card's order, joined by ` + ` after one `世界：`: `世界：酒池肉林的商朝 + 没有衣服存在的纪元`. |
| The class | Several worlds have none: a class only writes the list of a single world. |

The prohibitions are the only rules by which one member takes something from
the others: each says that something does not exist. The fight of
`uncanny_powers`, `crime_city` and `jianghu` is the only kind a premise gives the places
beside it. The order of the array decides which members a cap drops, and
matters besides to the scene line and to the steward's `[世界规则]`, and to
nothing else.

| `setting` | What she lives in |
|---|---|
| `["shang", "fantasy"]` | The Shang court with its gods at hand, the gods written in `backstory`: both lists, which here is `shang`'s. |
| `["ancient", "philosophers"]` | An antiquity of philosophers: no place is among them, so `ancient`'s list. |
| `["medieval", "nature"]` | A farming village of the Middle Ages: `medieval`'s list, the nature class's sentence and the steward's line. |
| `["paleolithic", "nature", "no_toilets"]` | Tribal life in the Old Stone Age: `paleolithic`'s list, the nature class's sentence and line, and no toilets. |
| `["modern", "crime_city"]` | A city of today with a high crime rate: `modern`'s list and `fighting_together`; a `neutral` or absent `risky` reads as `love`, and an absent `loves_stealing` as `true`. |
| `["ancient", "jianghu"]` | The swordsmen of antiquity: `ancient`'s list and `fighting_together`; an absent `loyal` reads as `true`. `["modern", "jianghu"]` is the gangs of today. |
| `["ancient", "no_firearms", "always_raining"]` | Antiquity, where a `give` of `gun` is refused, it rains three times as often and never snows. |
| `["seaside", "no_outerwear"]` | A fishing village whose people wear no outer clothes: `seaside`'s list, the nature class's sentence, and both clothing lines for the steward. |
| `["cyberpunk", "police_state"]` | A neon city under watch: `cyberpunk`'s list and both lines for the scene tasks. |
| `["atlantis", "undersea"]` | Atlantis under the sea: `atlantis`'s list, no weapons, no weather and no sea to go and see. |

The same rules, with the kinds of each world, are in
[life-events-needs.md](../life-events-needs.md#several-worlds).

### The trait sentences

Thirty-four keys add one sentence each to the reply prompt: `reading`, `bet`,
`traditional`, `loves_family`, `loves_money`, `fear_cold`, `fear_heat`,
`narcissistic`, `decorum`, `politics`, `empathy`, `carsick`, `avoidant`,
`likes_butt`, `likes_chest`, `likes_legs`, `gaming`, `love_animal`,
`underwear`, `fighting`, `camping`, `lucky`, `cute`, `loves_stealing`,
`funny`, `sea_activities`, `water`, `charity`, `tv`, `radio`, `jewelry`,
`children`, `sentimental` and `loyal`, in that order, and a place of the nature class or the `nature`
premise among her worlds adds one more after them: `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`
([the worlds](#the-worlds)). They come last beside her identity: after her
origin, the lucky-colour sentence and the music-taste sentence
(`你的音乐品味是{music_taste}。`), each of which is there only when the card
has its key. A taste key adds its sentence for `love` and `dislike` and none
for `neutral`; a boolean adds its sentence only for `true`, except `empathy`,
`avoidant` and `lucky`, which add one for `false` too, and `loves_money` in
`boom_years`, `loves_stealing` in `crime_city` and `loyal` in `jianghu`, each of which adds it unless
the card writes `false`; `politics`, `gaming` and
`love_animal` add one only for one of their own words; a value of the wrong
shape adds nothing. A card with none of them, and no place of the nature class
nor the `nature` premise, gets the prompt it gets without them.

Every reply prompt that carries her identity carries them, and the music-taste
sentence with them: a 1:1 turn, a group speaker's turn and a message she sends
on her own, on a BYOC instance too. The voice prompt, the judge, the image
composer and the scene tasks do not read them. `dance`, `naturism`, `risky`
and the habit keys add no sentence.

## Phases

`data.phases` is an array of phases. A phase is a condition on where the
relationship stands, and text of the author's own that the engine places in
her reply prompt on every turn the condition holds.

```json
"phases": [
  {
    "when": { "bond_tier_max": 2 },
    "beats": [
      { "at": "guidance", "text": "你对他还有戒心，不主动聊自己的事。" }
    ]
  },
  {
    "when": { "bond_tier_min": 4, "status": ["dating", "engaged"], "goodwill_min": 0.2 },
    "beats": [
      { "at": "backstory", "text": "你已经把家里的备用钥匙给了他。" },
      { "at": "guidance",  "text": "你会主动撒娇，也会吃醋。" },
      { "at": "length",    "text": "想说多少说多少，可以写成一小段。" }
    ]
  }
]
```

| Field | Type | Required | Meaning |
|---|---|---|---|
| `when` | object | yes | The condition: at least one of the keys below. |
| `beats` | array | yes | At least one beat. |
| `beats[].at` | string | yes | Where the text goes: `backstory`, `guidance` or `length`. |
| `beats[].text` | string | yes | Not blank. Placed as written, with the whitespace around it trimmed. |

The engine does not read the text. It does not check one phase's text against
another's, or against its own prompt: what the sentences do to the model is
the author's to weigh.

### The condition

Every key of `when` must hold. Bounds are inclusive. There is no `or`, no
`not` and no nesting: an author who wants one or the other writes two phases.

| Key | Type | What it reads |
|---|---|---|
| `bond_min`, `bond_max` | number | The bond line's score, from −0.62 to 1. |
| `chem_min`, `chem_max` | number | The chemistry line's score, from −0.35 to 1. |
| `bond_tier_min`, `bond_tier_max` | integer | The bond tier: −3 to −1, and 1 to 5. No tier is 0. |
| `chem_tier_min`, `chem_tier_max` | integer | The chemistry tier: −2 to −1, and 1 to 5. |
| `goodwill_min`, `goodwill_max` | number | Her goodwill toward the user, from −1 to 1. |
| `fame_min`, `fame_max` | number | The user's fame, from −1 to 1; 0 for a user who has none yet. |
| `status` | array of strings | The relationship status is one of the names listed: `none`, `dating`, `partner`, `peer`, `fwb`, `situationship`, `engaged`, `ex`. |

The lines, the tiers and the status are described in
[affinity-model.md](../affinity-model.md). "Only early on" is
`{ "bond_tier_max": 2 }`; one tier exactly is
`{ "bond_tier_min": 3, "bond_tier_max": 3 }`.

A condition is read on every turn, from where the relationship stood when
the turn began. Nothing is remembered: a phase whose condition stops holding
stops adding its text on that turn, and adds it again when the condition
holds again.

Chemistry is read under the `affinity_scope` the turn's request carries:

- On a turn whose scope is not romance compatible, the chemistry score reads
  as 0 and the tier as 1, whatever the line holds. A request that sends no
  `affinity_scope` runs under the default scope, which is not romance
  compatible: on a deployment that never sends one, a chemistry condition
  reads 0 and tier 1 on every turn.
- The text sent beside an edited picture, and the message with which she
  opens a cold war, are built under the default scope
  whatever the pair's own, so on that one message chemistry reads the same
  way.
- Under an empty scope the reply prompt has no `[relationship]` block, and
  phases are still matched.

### Where a beat's text goes

Phases are tried in the order of the array, and every phase that matches adds
all its beats, in the order written.

| `at` | Where | Several at once |
|---|---|---|
| `backstory` | A line at the end of `[backstory]`, after the card's own `backstory`. | Each on its own line, in order. |
| `guidance` | A bullet under `[additional_guidance]`, after the bullets of the request's `prompt_traits`. | Each its own bullet, in order. |
| `length` | A line after `[output]`, following the deployment's style lines when the turn has any. The `[reply_length]` block, with the engine's limit on sentences and characters, is left out of the prompt. | Only the last one matched is used. |

A `length` text takes the `[reply_length]` block away whole: the engine's
ceiling on sentences and characters is gone for that turn. What asks for
brevity elsewhere in the prompt stays: the lines of the `focused`, `mean` and
`drowsy` tones, and the engine's own `speech_style` on a card that writes
none. Where the deployment sets [`styles`](../model-config.md#styles)
for the turn's tone, its lines come first and the card's line after them.

### Which messages

Every 1:1 text message, in every tone: a reply, a message she sends on her
own, an opening message, an event's first message, the text beside a picture.
A group seat's prompt and a voice prompt read no phase. No other task reads
phases: not the judge, the image tasks, the scene tasks, the wardrobe steward
or the World system. A phase changes how she talks, not what she agrees to.

### What is refused

A card is refused, with a message that names the place and quotes none of the
card, when:

- `phases` is neither an array nor `null`, or a phase is not an object of
  exactly `when` and `beats`;
- `when` is empty or holds a key not listed above;
- a bound is not a number, a tier bound is not an integer, or `status` is not
  a non-empty array of the eight names;
- a `_min` is above its own `_max`;
- `beats` is empty, a beat is not an object of exactly `at` and `text`, `at`
  is not one of the three words, or `text` is blank.

A bound outside a value's range is accepted: it is always true or never true.

## Versions

- **2.0** adds `data.phases` ([phases](#phases)), the first field beside
  `art_metadata` since the first version. What a downstream does before it sends one is in
  [the migrating guide](../migrating/v3-5-card-2-0-phases.md). From v3.5.1 the
  engine also reads the `loyal` key and the `jianghu` premise, under the same
  `spec_version` ([migrating](../migrating/v3-5-1-jianghu-and-loyal.md)); an
  older engine ignores the key and reads `jianghu` as no world.
- **1.7.6** added two keys, `children` and `sentimental`. `gaming` also decides
  how she takes an internet café, `avoidant` moves the `focused` tone, and
  `health` set to `weak` makes her feel unwell more easily after a night out.
  One more life-event kind is bound to a world, `at_internet_cafe_together`,
  which goes wherever `gaming` does. What a downstream changed is in
  [the migrating guide](../migrating/v3-4-internet-cafe-and-card-1-7-6.md). It
  is documented in [eros-character-v1.7.6.md](eros-character-v1.7.6.md).
- **1.7.5** added one value of `setting`, the premise `no_contraception`:
  eighty-three in all. What the premise does is in [the worlds](#the-worlds) and in
  [the migrating guide](../migrating/v3-3-2-recall-domains-limits-views-and-no-contraception.md).
  It is documented in [eros-character-v1.7.5.md](eros-character-v1.7.5.md).
- **1.7.4** added the `chronotype` key, `normal` or `nightowl`: which six
  hours of her day she sleeps. A card that sets a valid `timezone` sleeps
  ([her sleep](#her-sleep)), whatever its version, at `normal` hours when it
  writes no `chronotype`. The life-event kind of a nap is `napping`, in
  `prefer_events` too, where `asleep` names no kind. `moody: true` also lets
  a `mean` turn be drawn outside a cold war while her `irritability` is
  `high`. What a downstream changed is in
  [the migrating guide](../migrating/v3-2-0-need-system-2-0-and-sleep.md). It is
  documented in [eros-character-v1.7.4.md](eros-character-v1.7.4.md).
- **1.7.3** added six taste keys, `sea_activities`, `water`, `charity`, `tv`,
  `radio` and `jewelry`, and two values of `setting`, the premise `undersea`
  and the place `video_game`: eighty-two in all. Three more life-event kinds
  were bound to a world, `watching_tv`, `listening_to_radio` and
  `reading_newspaper`, and `loves_stealing` also brings the police more
  often and can end in an arrest; what a downstream changed is in
  [the migrating guide](../migrating/v3-0-3-keys-worlds-the-arrest-and-served-model.md).
  It is documented in [eros-character-v1.7.3.md](eros-character-v1.7.3.md).
- **1.7.2** had eighty values of `setting`: 1.7.1's without `doomsday_eve`,
  `cataclysm`, `iron_curtain`, `literati`, `savanna` and `mythology`, and with
  `no_toilets`, a premise that carries the rule `savanna` had. `ancient`,
  `nature`, `uncanny_powers` and `crime_city` are premises, and `wartime_spy`
  reaches through the Cold War. An array keeps up to five places and eight
  premises, counted apart. No key is added. What to write in place of a value
  that went, and what changes for a card that writes one of the four, is in
  [the migrating guide](../migrating/v3-0-2-worlds-into-premises.md). `risky`
  and `loves_stealing` read their own way in `crime_city`; nothing else about
  the document changed. It is documented in
  [eros-character-v1.7.2.md](eros-character-v1.7.2.md).
- **1.7.1** had eighty-five values of `setting`: 1.7's without `edo`,
  `great_leap`, `late_qing` and `war_torn`, and no key. What to write in place
  of a value that went is in
  [the migrating guide](../migrating/v3-0-1-accessory-and-four-worlds.md). It is
  documented in [eros-character-v1.7.1.md](eros-character-v1.7.1.md).
- **1.7** let `setting` be an array of two to five worlds, added the
  `lucky`, `cute`, `loves_stealing` and `funny` keys, and had eighty-nine values
  of `setting`: thirty-eight more than 1.6.2, without fourteen of 1.6.2's
  (`hellenistic`, `racing`, `high_fantasy`, `agrarian`, `uploaded`,
  `scientists`, `harmony_ru`, `harmony_dao`, `harmony_fo`, `card_duelists`,
  `anime`, `cooking_duels`, `ai_rule`, `simulation`), with `steppe` as the
  grassland of today and `alien_arrival` as a premise. What to write in place
  of a value that went is in
  [the migrating guide](../migrating/v3-0-0-the-world-list.md). It is
  documented in [eros-character-v1.7.md](eros-character-v1.7.md).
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

The engine still accepts `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"`, `"1.5"`, `"1.6"`, `"1.6.1"`, `"1.6.2"`, `"1.7"`, `"1.7.1"`, `"1.7.2"`, `"1.7.3"`, `"1.7.4"`, `"1.7.5"` and `"1.7.6"`, and reads
every key, every `setting` value above and an array `setting` on those cards too, since `art_metadata` is an open object. It reads `data.phases` on those cards as well. An engine older than v3.5 knows neither `"2.0"` nor `data.phases`, and refuses a card that carries either. A card of any version that writes a `setting` value not among the eighty-four reads as `modern`.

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
- `timezone` gives her a night as well as a clock: with a valid zone she
  sleeps six hours of every day, and a message in those hours wakes her
  ([her sleep](#her-sleep)). Write the zone of where she lives, and leave it
  out only for a character who should have no night.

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

- The world only says which setting she lives in. Choose it for what should
  happen to her (the events she draws, what can be asked of her), not for its
  name. Read the world tables before choosing: [the worlds](#the-worlds), and
  the kinds each has in [life-events-needs.md](../life-events-needs.md#her-world).
- Do not look for a world named after a country or a city: there is none. A
  character of today is `modern`, or `nature`, `steppe` or `seaside` when she
  lives off the land. The place, the school, the work of fiction she is drawn
  from and any finer worldview go in `backstory`, not in `setting`, and
  `timezone` sets her clock: a word that is not one of the eighty-four names no
  world.
- [Several worlds](#several-worlds) are a place with premises laid over it. One
  place is the usual case; two places make sense only when her life really
  spans both. A prohibition (`unclothed`, `no_toilets`, `no_firearms` and the
  rest) holds whatever the other worlds have: add one only when it should hold
  on every turn.
- Do not write a key her world already reads for her
  ([the world rules](#the-worlds)), unless she is the exception to her world.

**Writing phases.**

- A phase is for what changes with the relationship. What is true of her at
  every stage stays in `system_prompt` and `backstory`.
- Write the stages as a ladder of tiers, each closed with a `_max` except the
  last, so that one stage holds at a time. Two phases that both match both
  speak, and the engine does not reconcile them.
- A `length` text replaces the engine's `[reply_length]` limit, on every turn
  its phase holds. Write one only when that stage should sound
  different in length, and say in it how long.
- Do not condition on chemistry for a character whose deployment does not
  run romance: there a chemistry condition never moves
  ([the condition](#the-condition)).

**Limits.**

- Every character is an adult, and `age` says so. Asked for someone younger,
  say so and offer an adult version.
- When editing, change what was asked and keep the rest as it was.
- Check the card against this document before handing it over.
  [The validation rules](#document) cover the envelope and
  [`phases`](#what-is-refused). Inside `art_metadata` nothing is rejected: an
  unknown key is ignored, and a value of the wrong shape, or a word a key does
  not know, reads as absent.
