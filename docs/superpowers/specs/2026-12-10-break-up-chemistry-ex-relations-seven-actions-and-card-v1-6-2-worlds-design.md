# A break-up that costs chemistry, the ex relations, seven actions and card v1.6.2's thirty-seven worlds — Design

- **Date:** 2026-12-10
- **Status:** Approved (the owner ruled the four points of §10 and left every
  other call to the engine)
- **Type:** Engine change. No migration. Wire change: additive (seven
  actions, four never-drawn together kinds, twelve `composed_relation` keys,
  thirty-seven `setting` values, `spec_version` `"1.6.2"`). One behaviour
  change: an accepted break-up now moves chemistry (§2). No new route, frame
  or config key.
- **Owner:** enriquephl (sole dev)
- **Release:** v2.11.3
- **Builds on:** `2026-11-23-affinity-50-design.md` (status, `ex`, the
  break-up), `2026-12-08-affinity-51-design.md` (tier −1, the drop),
  `2026-11-26-more-together-actions-bath-outfit-chemistry-drop-and-custom-together-design.md`
  (a chemistry fall ending an intimate event),
  `2026-11-27-together-action-groups-design.md` (the groups, the nude
  counterparts), `2026-12-09-world-classes-six-together-actions-leaf-makeup-thunder-design.md`
  (the world classes, `bbq_together`, `camp_together`),
  `2026-11-23-hot-spring-fight-challenge-bet-design.md` (`challenge`, `bet`),
  `2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-design.md`
  (a world reading `naturism`), `2026-12-09-card-v1-6-1-design.md` (the card).

## 1. Intent

Four pieces.

1. **A break-up costs chemistry.** `ex` is in the status machine already, but
   a break-up leaves the two lines where they were, so three warm turns later
   she can confess again. An accepted break-up now lands chemistry in tier −1,
   and the way back to `dating` is the whole climb.
2. **The ex relations.** While the status is `ex` the pair is named from a
   table of its own, and her reply prompt carries one line on how she is with
   an ex.
3. **Seven actions.** Four together actions (farming, catching fish, catching
   fish naked, seafood) and three social ones (mahjong, poker, a cooking
   challenge).
4. **Card v1.6.2:** thirty-seven more worlds, three of which change how one
   card key reads and one of which has no toilets.

**Goals.** The above. **Non-goals.**

- No new status, ask or transition: `ex` leads where it leads today.
- No "get back together" ask of its own: from `ex` she confesses, as today.
- Bond is not moved by a break-up.
- No new card key. v1.6.2 is the new `setting` values and nothing else.
- No world whose premise removes her say: every world keeps the judge, her
  refusals and their costs exactly as they are.
- No new world-bound kind; no existing world's list changes.

**Anti-goal.** A pair that never breaks up, on a card without a new
`setting`, gets byte-for-byte the prompts, draws and thresholds it gets
today, except where a new action is itself in play.

## 2. A break-up lands chemistry in tier −1

When a break-up is accepted and the status moves from a breakable status to
`ex` (her `break_up` ask accepted by the user, or the user's `break_up`
action accepted by the judge, a failed or absent judge included), in the same
transaction as the status write:

- If the chemistry score is `0` or above, `intimacy` and `tension` are both
  set to `−0.075`, the middle of tier −1 (`[−0.15, 0)`). A chemistry score
  already below `0` is left as it is: a break-up never raises it.
- Bond, `warmth_grade` and `patience_grade` are untouched. The two endpoints
  are refreshed as after any drop (`warmth` follows chemistry).
- The chemistry balance of the threshold gate (`pending_deltas`) is cleared,
  as a tier drop clears it.
- Time decay runs before the `state_before` snapshot, as in a life-choice
  drop.
- The `relationship` event that records the move to `ex` carries the drop:
  `deltas` and `effective_deltas` (the same figures, no judge ran),
  `effective_line_deltas`, `label_changes`, `state_before`, `state_after`. No
  second event, no new `event_type`.
- `tier_reached` journal rows under 24 hours old that the fall undoes go, as
  on any drop.
- An intimate event of hers under way ends when the felt chemistry tier fell,
  by the rule a decline's drop follows today (`end_intimate_after`).
- A BYOC instance, where a break-up moves no status, drops nothing.

Tier −1 reads as tier 1 everywhere (the affinity 5.1 rule), so after a
break-up every chemistry gate, ladder and label reads the bottom rung, and one
more negative grade can carry the pair into 怨 (tier −2). From `ex` her
confession still needs chemistry leading at tier 3+, unchanged.

This overturns one line of affinity 5.1 ("break-up does not move bond or
chemistry directly"); cold war, life events and tones still move neither.

## 3. The ex relations

### 3.1 The names

While the status is `ex`, the pair's relation name comes from a table of its
own instead of the composed-relation table. Rows are the signed bond tier in
three bands, columns the signed chemistry tier in four. Tier −1 reads as
tier 1, as everywhere.

| bond \ chemistry | −2 | 1 (and −1) | 2–3 | 4–5 |
|---|---|---|---|---|
| **−3, −2** | `severed_ex` 恩断义绝之人 | `estranged_ex` 形同陌路之人 | `ill_fated_ex` 孽缘未了之人 | `love_hate_ex` 相爱相杀的旧人 |
| **1, 2 (and −1)** | `bitter_ex` 不欢而散的旧人 | `parted_ex` 一别两宽的故人 | `lingering_ex` 藕断丝连的旧人 | `rekindled_ex` 旧情复燃的人 |
| **3, 4, 5** | `entangled_ex` 剪不断理还乱的故人 | `amicable_ex` 好聚好散的老友 | `tender_ex` 余情未了的故人 | `mending_ex` 只差破镜重圆的人 |

Every cell has a name. The names follow the owner's naming principle for
composed relations (idioms and allusions over descriptive phrases) and use no
status word (伴侣, 伙伴, 同事, 前任, 未婚, 床伴).

Where it is read:

- **The reply prompt's `[relationship]` block.** The status line is
  `你是用户的前任`, as today. The second line is `论感情，你们现在是{name}`
  with the ex name. A pair that is not romance-compatible reads the
  chemistry-1 column, as it reads chemistry tier 1 today.
- **The API.** `composed_relation` in the affinity snapshot is the ex key
  while the status is `ex`, from the two signed tiers as stored (no
  compatibility read, as today).

Nothing else reads it: the judge's line keeps `前任`; no gate reads a name.

### 3.2 How she is with an ex

While the status is `ex` the `[relationship]` block carries one more line,
after the name and before the cold-war line:

`你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定`

It is in every prompt that carries the block (a 1:1 reply, a group speaker's
turn, a message of her own, the `focused` and `erotic` prompts). No other
status gains a line.

## 4. Four together actions

| action | event | label | lasts | group | refused costs | mirrors |
|---|---|---|---|---|---|---|
| `farm_together` | `farming_together` | 和对方一起种田 | 2–3 h | general | bond | `camp_together` without its taste key |
| `catch_fish_together` | `catching_fish_together` | 和对方一起捕鱼 | 2–3 h | general | bond | `hike_together` |
| `catch_fish_naked_together` | `naked_catching_fish_together` | 和对方一起裸身捕鱼 | 2–3 h | naturism | bond and chemistry | `hike_naked_together` |
| `seafood_together` | `eating_seafood_together` | 和对方一起吃海鲜 | 1 h | general | chemistry | `bbq_together` |

Each takes every rule of the action it mirrors; where the two columns
disagree with the mirror, this table wins. None carries a field. None is
world-bound: all four fit every world. None of the four kinds is drawn.

- **`farm_together`** joins the outdoor actions whose refusal drops bond. No
  taste key reads it.
- **`catch_fish_together`** is catching fish with nets, traps or bare hands,
  apart from `fish_together` (angling). It is not a water action: no swim
  outfit, and her period rolls nothing. `fkk: true` on it reads as its
  naturism counterpart does on `hike_together`.
- **`catch_fish_naked_together`** is its naturism counterpart: the `naturism`
  key rolls before the judge, no romance gate, her reply is `emotional` while
  that tone is on, and `naked_catching_fish_together`'s clothed counterpart is
  `catching_fish_together`. In `unclothed` it behaves as the other naturism
  together actions do there.
- **`seafood_together`** is a habit action as `bbq_together` is: she takes one
  `cuisine`, with the habit roll (`gluttony` `false` or `diet` `true`), the
  needs and the lingering effect of that give.

The words read by the judge, the reply and the composer follow the pattern:
想和你一起种田, 想和你一起捕鱼, 想和你一起裸身捕鱼, 想和你一起吃海鲜.

## 5. Three social actions

Mahjong, poker and a cooking challenge are social actions of the
`challenge` / `bet` family: her answer says whether she takes it up, no
winner is decided, no event is placed, a refusal drops nothing.

| action | the ask's words | accepted / refused | taste read before the judge |
|---|---|---|---|
| `play_mahjong` | 想和你打麻将 | 你答应打麻将 / 你没答应 | `bet` when `love` or `dislike` |
| `play_poker` | 想和你打扑克 | 你答应打扑克 / 你没答应 | `bet` when `love` or `dislike` |
| `challenge_cooking` | 向你发起厨艺挑战 | 你应战了 / 你没应战 | none |

`bet` `neutral` or absent rolls nothing for the two games (`risky` is not
read, unlike `bet` itself). `challenge_cooking` reads no key: `cooking` is a
habit of doing, and a challenge is not a meal. None of the three carries a
field. Each is told to the same readers `challenge` and `bet` are.

## 6. Card v1.6.2: thirty-seven worlds

`spec_version` `"1.6.2"` is accepted and read as every earlier version is.
The card gains `setting` values only.

### 6.1 The worlds

Each world is a key, a class, the line the scene director reads, and its
difference from its class's base list of bound kinds. "RENAISSANCE" and
"CLASSICAL" are the two add lists the existing worlds share (`renaissance`'s
and `ancient_rome`'s); "wasteland's removes" is the list `wasteland` removes.

| key | class | scene line (after `世界：`) | adds | removes |
|---|---|---|---|---|
| `wizard_school` | fantasy | 巫师与魔法学校的世界，魔法藏在寻常人看不见的地方 | `on_a_train`, `watching_show`, `saw_bag`, `saw_clothes`, `out_shopping`, `showering` | |
| `high_fantasy` | fantasy | 精灵、矮人与人类并存的史诗大陆，黑暗势力正在集结 | | |
| `technocracy` | modern | 理工至上，工程师与科学家说了算的社会 | | |
| `literati` | fantasy | 文人至上、重文轻武的时代，如北宋 | RENAISSANCE | |
| `upheaval` | modern | 礼崩乐坏、新旧时代交替的动荡年代 | `on_a_carriage` | `taking_selfie`, `gaming`, `disco_together`, `on_high_speed_rail_together` |
| `war_torn` | modern | 兵马倥偬、战事不断的年代 | `on_a_carriage`, `fighting_together` | as `upheaval` |
| `rebuilding` | modern | 战争刚结束、百废待兴的新时代 | | as `upheaval` |
| `alien_arrival` | modern | 外星文明的舰队正在驶来，人类活在倒计时里 | | |
| `uploaded` | cyber | 所有人都是数字生命，意识活在数据里 | | `digital`'s removes |
| `dawn_of_creation` | fantasy | 天地初开、万物刚被创造的时代 | | `on_a_carriage` |
| `card_duelists` | modern | 一切都靠卡牌对决决定的世界 | | |
| `cooking_duels` | fantasy | 一切都靠料理对决决定的世界 | RENAISSANCE | |
| `drowned_world` | scifi | 陆地全部沉没，人类在海上漂流求生 | `fighting_together` | every kind of the scifi base but `on_a_cruise` |
| `agrarian` | fantasy | 男耕女织的农业时代 | `watching_show` | |
| `savanna` | fantasy | 非洲大草原上的部落生活，没有厕所 | | `on_a_carriage` |
| `uncanny_powers` | modern | 身怀奇异能力的人在暗中对决的现代都市 | `fighting_together` | |
| `artists` | modern | 人人都是艺术家的世界 | | |
| `philosophers` | modern | 人人都是哲学家的世界 | | |
| `scientists` | modern | 人人都是科学家的世界 | | |
| `economists` | modern | 人人都是经济学家的世界 | | |
| `dark_age` | fantasy | 文明衰落、蒙昧笼罩的黑暗时代 | | |
| `eternal_night` | modern | 太阳不再升起的永夜 | | |
| `eternal_day` | modern | 太阳永不落下的永昼 | | |
| `frozen` | scifi | 冰封的世界，人类在冰雪里求生 | `wasteland`'s adds | `wasteland`'s removes |
| `anime` | modern | 二次元，动画里的世界 | | |
| `rainforest` | fantasy | 亚马逊雨林深处的部落生活 | | `on_a_carriage` |
| `harmony_ru` | fantasy | 儒家的大同世界，天下为公，讲信修睦 | `watching_show` | |
| `harmony_dao` | fantasy | 道家的大同世界，小国寡民，无为而治 | | |
| `harmony_fo` | fantasy | 佛家的大同世界，众生平等，慈悲为怀 | | |
| `outbreak` | modern | 病毒爆发、丧尸横行的世界，人人都极爱干净 | `fighting_together` | |
| `survival_crisis` | modern | 人类濒临灭绝，繁衍被看得高于一切 | | |
| `body_cult` | fantasy | 崇尚烟酒、草药与健身的城邦，人人自恋，乐于展示裸体，讲究妆容与体面，衣袍之下却是敞开的 | CLASSICAL | |
| `ai_rule` | cyber | AI 统治人类的世界 | | |
| `last_train` | scifi | 末日后的废土上，全人类都活在一列不停的列车里 | `fighting_together` | `business_trip`, `on_a_cruise`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together`, `on_a_carriage`, `car_buying_together` |
| `boom_years` | modern | 经济腾飞的年代，人人爱钱，霓虹与 city pop 的都市 | | `taking_selfie` |
| `simulation` | cyber | 人类活在机器编织的虚拟现实里，少数人已经醒来 | | |
| `arabian_nights` | fantasy | 《一千零一夜》里的哈里发黄金时代 | CLASSICAL | |

Every one has clothes. `Setting::ALL` grows from twenty-eight to sixty-five.

Worlds asked for under a work's name carry a generic key and line, as
`monster_trainer` and `battle_maidens` do; the card's `system_prompt` names
the work. One world asked for is there already: the aliens-and-samurai world
is `space`.

### 6.2 Four world rules

- **`outbreak`: everyone is clean.** An absent `hygienic` reads as `true`. A
  card that writes `true` or `false` keeps what it writes.
- **`boom_years`: everyone loves money.** `loves_money` reads as `true` unless
  the card writes `false`.
- **`body_cult`: the body is shown.** A `neutral` or absent `naturism` reads
  as `love` in the taste roll, exactly as in `battle_maidens`. Nothing else
  of `battle_maidens` carries over (no torn clothes).
- **`savanna`: no toilets.** `using_toilet` is never drawn, and
  `toilet_together` is refused before the judge at no cost, as an action is
  in a world without its kind.

Each of the first two holds for every reader of the key (sentences, rolls,
weights, thresholds): the world is read where the key is read.

The other thirty-three worlds are their line and their list. The remaining
traits the lines name (vanity, makeup, smoking, the arts, philosophy) reach
the scene director through the line and move no weight, roll or gate.

## 7. Approaches

**The break-up's cost.**

1. **A reset inside the status write** (chosen). Both break-up paths settle
   through one store function; doing the reset there makes it atomic with the
   move to `ex`, and the one `relationship` event tells the whole story.
2. **A refusal-style drop on the turn's own affinity persist**: rejected. Her
   ask is answered outside a turn, so the two paths would diverge, and a
   skipped evaluation could lose the drop.
3. **One tier down, as a refused action**: rejected by the request itself
   (chemistry goes to −1, not down one).

**The ex names.**

1. **A 3 × 4 table of its own** (chosen): enough to tell a bitter ex from a
   lingering one, small enough to name well.
2. **The full 7 × 6 grid again**: rejected. Forty-two more names nobody has
   picked, most of them cells an ex pair rarely sits in.
3. **One fixed name**: rejected. The owner asked for ex relations, and a pair
   climbing back should read differently from one that fell out.

**The three games.** Social actions (chosen) against together actions with an
event: the request lists them apart from the together actions, beside
`challenge` and `bet`, whose shape fits a game played out in the chat.

**The worlds.** The class-and-difference structure exists; each world is one
row. The only choice was how far a world's premise reaches into mechanics:
four rules where the request names a concrete trait or absence (chosen),
against overrides for every adjective in a line (rejected: no reader exists
for most, and each would be a new mechanism).

## 8. Known and accepted

- A `partner` (bond-led, no romance) who breaks up also lands chemistry in
  tier −1.
- A pair whose chemistry was at tier 1 before the break-up falls to tier −1
  all the same.
- `relationship` events of a break-up now carry state and deltas; every other
  `relationship` event is as today.
- Between a break-up and the next turn nothing else changes: no cooldown on
  her confession beyond the climb itself.
- `play_mahjong` and `play_poker` place no event, so no picture shows a game
  under way.
- `rainforest` reads the request's 亚马逊 as the rainforest, not the women
  warriors of myth.
- The three era worlds (`upheaval`, `war_torn`, `rebuilding`) are read as an
  early-modern sequence and sit in the modern class.
- `savanna` alone has no toilets; `paleolithic`, `rainforest` and
  `dawn_of_creation` keep theirs as today.
- An engine before this version rejects the seven actions and
  `spec_version` `"1.6.2"`, reads the new `setting` values as `modern`, and
  reports an ex pair's composed relation from the old table.

## 9. Tests

- **The reset:** from each breakable status, both paths; chemistry at tiers
  5, 3 and 1 lands at `−0.075` on both axes; a score below zero is untouched;
  bond untouched; the balance cleared; the event's fields; a refused break-up
  and every other status change drop nothing; an intimate event under way
  ends; BYOC drops nothing.
- **The ex names:** twelve distinct keys, each cell; tier −1 folded into
  tier 1; no status word; the prompt's two lines and the manner line, their
  order with a cold war on; an incompatible pair reading column 1; the API
  key; every other status reading the old table.
- **The together actions:** wire names, kinds, labels, lengths, groups,
  refusal costs; the naturism counterpart pairing and `fkk`; the seafood give;
  none drawn; none world-bound.
- **The social actions:** wire names, words, outcomes; nothing placed; no
  refusal cost; `bet` `love` / `dislike` rolling the two games and `neutral`
  not; `risky` not read; nothing read for the cooking challenge.
- **The worlds:** each key parses; each class; each world's bound list
  against §6.1; the twenty-eight old worlds unchanged; each scene line; the
  four rules of §6.2 and their absence in every other world;
  `spec_version` `"1.6.2"`.

## 10. Rulings

**Owner's:** chemistry to tier −1 on a break-up; the ex relations wired into
the existing machine; `ex` getting its own names and a line on how she is
with an ex; card v1.6.2 carrying new worlds only, the new actions reading
existing keys; the two worlds asked for under a religion's name becoming
literary backdrops (`arabian_nights`, `dawn_of_creation`); the
survival-crisis world with her refusals intact; the list of actions and
worlds.

**Engine's calls** (open to overturn): `−0.075` and both axes equal; a score
below zero left alone; the drop written on the `relationship` event; ending
an intimate event; the 3 × 4 shape, the twelve names and keys; the manner
line and its place; every action, kind and world key, label and line; the
mirrors of §4 and their costs; catching fish not being a water action; the
three games as social actions, `bet` read and `risky` not, the cooking
challenge reading nothing; each world's class and difference; the four world
rules and that the rest of a line moves nothing; `space` standing for the
aliens-and-samurai world; `rainforest` and the era worlds as read in §8.

## 11. Delivery

Two code PRs into `dev`, one after the other: §6, and §2–§5. Then a docs
PR: `docs/affinity-model.md` (the break-up, the ex names),
`docs/life-events-needs.md` and `docs/api-reference.md` (the actions, the
worlds, the rules), `docs/eros-character/eros-character-v1.6.2.md`, and every
language those pages exist in. A web-side issue covers the client: the seven
actions, the twelve relation keys, the worlds in the card editor. Then
v2.11.3.
