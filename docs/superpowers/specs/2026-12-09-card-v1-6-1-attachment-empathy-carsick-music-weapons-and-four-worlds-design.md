# Card v1.6.1: attachment, empathy, carsickness, what she likes in a partner, a music taste, two weapons and four worlds — Design

- **Date:** 2026-12-09
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive (two give
  items, four `setting` values, card `spec_version` `"1.6.1"` with seven
  keys). No new route, frame, action, event kind or config key. No prompt
  in the example configs changes.
- **Owner:** enriquephl (sole dev)
- **Release:** v2.11.2
- **Builds on:** `2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md`
  (the trait sentences, the ride kinds),
  `2026-12-06-together-actions-dances-items-habits-and-lucky-color-design.md`
  (`lucky_color`, give items), `2026-11-23-affinity-50-design.md` (her
  status asks, the cold war), `2026-11-08-strip-and-world-setting-design.md`
  (`setting`), `2026-12-03-scene-director-and-secretary-design.md` (the
  role line), `2026-11-28-dance-styles-design.md` (words that follow an
  event's label).

## 1. Intent

More a card can say about her, and more worlds she can live in. Each piece
is read where the engine already has a place for it: a sentence beside her
identity, a number in an existing rule, a line in an existing cue, a
column in an existing table.

**Goals.** Seven card keys and card v1.6.1 (§2–§5); two give items (§6);
four `setting` values (§7).

**Non-goals.**

- No new life-event kind, action or life choice, for any key or world.
- No cue, label or item word rewritten for a world: a steampunk persona's
  train is 火车, as a modern one's.
- No reader for the new keys or the new worlds in the judge, the image
  composer, the wardrobe steward or the voice prompt. The scene director
  reads the world as it does today (§7.2).
- No weight moved by `carsick`: she rides as often as she did.
- No effect of a weapon beyond being given: no event reads that she has
  one, and it is not stored among her possessions, as no give is.
- No change to when a cold war starts, to her break-up ask, or to any ask
  of hers but the three of §4.2.

**Anti-goal.** A card without the new keys, in `modern` or `fantasy`, must
get byte-for-byte the prompts, cues, draws and thresholds it gets today.

## 2. Card v1.6.1

`spec_version` `"1.6.1"` is accepted beside the earlier ones; every
version reads every key, as before. `"1.7"` is rejected.
`docs/eros-character/eros-character-v1.6.1.md` is the new card page; the
v1.6 page stays as the record of v1.6.

v1.6.1 adds seven `art_metadata` keys and four values of `setting`:

| key | type | values |
|---|---|---|
| `empathy` | boolean | `true`, `false` |
| `carsick` | boolean | `true` |
| `avoidant` | boolean | `true` avoidant, `false` anxious, absent secure |
| `likes_butt`, `likes_chest`, `likes_legs` | boolean | `true` |
| `music_taste` | string | free text |
| `setting` | string | `cyberpunk`, `wasteland`, `steampunk`, `digital`, beside `modern` and `fantasy` |

A value of the wrong shape reads as absent, as for every key.

## 3. Sentences

Six keys add one sentence each to the reply prompt, after the ten trait
sentences of v1.5, in this order:

| key | value | sentence |
|---|---|---|
| `empathy` | `true` | 你很有同理心，能体会别人的感受。 |
| `empathy` | `false` | 你不太有同理心，很难体会别人的感受。 |
| `carsick` | `true` | 你容易晕车。 |
| `avoidant` | `true` | 你是回避型依恋：关系越近，你越想退开一点。 |
| `avoidant` | `false` | 你是焦虑型依恋：你容易患得患失，害怕被冷落。 |
| `likes_butt` | `true` | 你喜欢对方的屁股。 |
| `likes_chest` | `true` | 你喜欢对方的胸。 |
| `likes_legs` | `true` | 你喜欢对方的腿。 |

`empathy` and `avoidant` are the first booleans whose `false` speaks.
Absent adds nothing for all six; `false` adds nothing for `carsick` and
the three `likes_` keys.

`music_taste`, trimmed, blank reading as absent, adds
`你的音乐品味是{music_taste}。` right after the lucky-colour sentence and
before the trait sentences (after her origin when she has no
`lucky_color`).

All seven ride with the identity sentence, so every reply prompt that
carries the trait sentences carries them: a 1:1 turn, a group speaker's
turn, a message she sends on her own, BYOC.

`empathy` and the three `likes_` keys are read by nothing else: no
action, tone, picture or judge reads what she likes in a partner.

## 4. `avoidant`

### 4.1 Reading

`Some(true)` avoidant, `Some(false)` anxious, `None` secure: the shape
`moody` and `hygienic` have. Secure is today's behaviour.

### 4.2 How soon she asks to define the relationship

Three asks of hers count warm judged turns since the streak anchor. The
key moves the count; what makes a turn count, every tier bar, cooldown and
gate stay as they are.

| ask | rule today | avoidant | secure | anxious |
|---|---|---|---|---|
| `confess` | the newest N judged turns all qualify | 5 | 3 | 2 |
| `partner_up` | the newest N judged turns all qualify | 5 | 3 | 2 |
| `propose` | N warm turns among the newest 8 | 7 | 5 | 3 |

No other ask reads the key: `sleep_together`, `fall_asleep_together`,
`bathe_together`, `travel_together`, `formal_dinner`, `eat_together` and
`break_up` keep their rules. The sleep ask shares the proposal's window
and keeps its own streak of three.

### 4.3 How long a cold war lasts

A cold war ends when the newest N judged turns after the anchor are all
above the lowest patience level:

| | avoidant | secure | anxious |
|---|---|---|---|
| N | 4 | 3 | 2 |

How a cold war starts is unchanged, for every value. So is everything
while it lasts, and its end by an accepted break-up.

### 4.4 Where it does not reach

A BYOC session has no status ask and no cold war, so there the key is its
sentence alone. A group session makes no ask and starts no cold war of its
own; nothing changes there.

## 5. `carsick` and `music_taste` in an event

### 5.1 Carsick on wheels

With `carsick: true`, the cue of three ride kinds closes with one more
sentence, inside the brackets: `你晕车了，有点难受。`

| kind | alone | on her own trip | during `traveling_together` |
|---|---|---|---|
| `on_a_bus` | （你正在坐大巴。你晕车了，有点难受。） | （你正在短途旅行。你正在坐大巴。你晕车了，有点难受。） | （你们一起出来玩，正在坐大巴。你晕车了，有点难受。） |
| `on_a_taxi` | the same pattern | | |
| `on_a_carriage` | the same pattern | | |

The other ride kinds are not read: driving herself, a train, a plane, a
boat, a cruise, `on_the_road`, `missed_ride`. Nor is any together action
(`high_speed_rail_together`, `cycle_together`). The kind's label while it
lasts (在坐大巴) is unchanged, and so is its weight.

### 5.2 Her music where there is music

While `singing_together` or `disco_together` is under way, its entry in
the reply prompt's `正在经历` carries her taste inside the entry's own
bracket, after the time:

- 和对方一起唱歌（约 1 小时后结束；你的音乐品味：{music_taste}）
- 和对方一起蹦迪（刚开始；你的音乐品味：{music_taste}）

Only that entry changes. The label itself and its `fkk` suffix are
today's, and so are the judge's `[近期事件]`, the image composer's
`[此刻状态]`, the scene tasks and every label on the wire. Without
`music_taste` the entry is today's.

## 6. Two weapons

Two give items, for her to defend herself with:

| item | unit | word |
|---|---|---|
| `knife` | 把 | 防身的刀 |
| `gun` | 把 | 防身的枪 |

Each is a valuable in the engine's sense: no curve, so nothing lingers; it
moves no need; no habit key is its key. The judge decides the give as it
decides a `book`. `loves_money` reads both as it reads every valuable. A
`name` on the give replaces the word, as for every item. Both can be given
in every world.

## 7. Four worlds

### 7.1 The values

`setting` takes four more words. Absent or any other value still reads as
`modern`.

| value | world | the scene director's line |
|---|---|---|
| `cyberpunk` | a neon city run by corporations | 世界：赛博朋克 |
| `wasteland` | after the end of the world | 世界：末日废土 |
| `steampunk` | brass, steam and gaslight | 世界：蒸汽朋克 |
| `digital` | an electronic future of light and grids | 世界：电子未来 |

### 7.2 What reads it

What reads `setting` today, and nothing new:

- **The fit table** (§7.3): a kind that does not fit her world is never
  drawn, whatever the request's `kinds` or her `prefer_events` say, and a
  together action whose event does not fit is refused before the judge at
  no cost.
- **The role line** the scene director and the scene secretary share,
  with the words above.

### 7.3 The fit table

Twenty-seven kinds are bound to a world today. Each new world has or lacks
each of them; every other kind fits all six worlds.

| kind | `cyberpunk` | `wasteland` | `steampunk` | `digital` | `modern` | `fantasy` |
|---|---|---|---|---|---|---|
| `police_encounter` | ✓ | | ✓ | ✓ | ✓ | |
| `showering` | ✓ | | ✓ | ✓ | ✓ | |
| `taking_selfie` | ✓ | | | ✓ | ✓ | |
| `gaming` | ✓ | | | ✓ | ✓ | |
| `watching_show` | ✓ | | ✓ | ✓ | ✓ | |
| `business_trip` | ✓ | | ✓ | ✓ | ✓ | |
| `hospitalized` | ✓ | | ✓ | | ✓ | |
| `post_surgery` | ✓ | | ✓ | | ✓ | |
| `temp_work` | ✓ | | ✓ | ✓ | ✓ | |
| `want_to_quit_job` | ✓ | | ✓ | ✓ | ✓ | |
| `on_a_cruise` | ✓ | | ✓ | | ✓ | |
| `on_a_bus` | ✓ | | | | ✓ | |
| `on_a_taxi` | ✓ | | | | ✓ | |
| `on_a_train` | ✓ | | ✓ | ✓ | ✓ | |
| `on_a_plane` | ✓ | | | | ✓ | |
| `driving` | ✓ | ✓ | | ✓ | ✓ | |
| `saw_bag` | ✓ | | ✓ | | ✓ | |
| `saw_clothes` | ✓ | | ✓ | | ✓ | |
| `out_shopping` | ✓ | | ✓ | | ✓ | |
| `admiring_art` | ✓ | | ✓ | | ✓ | |
| `cycling_together` | ✓ | ✓ | ✓ | | ✓ | |
| `disco_together` | ✓ | | | ✓ | ✓ | |
| `house_viewing_together` | ✓ | | ✓ | | ✓ | |
| `on_high_speed_rail_together` | ✓ | | | ✓ | ✓ | |
| `on_the_road` | | ✓ | | | | ✓ |
| `on_a_carriage` | | | ✓ | | | ✓ |
| `fighting_together` | ✓ | ✓ | | ✓ | | ✓ |

So how she travels on a trip, beside `on_a_boat`, which fits everywhere:

- `cyberpunk`: every vehicle a modern persona has;
- `wasteland`: `on_the_road`, `driving`;
- `steampunk`: `on_a_train`, `on_a_cruise`, `on_a_carriage`;
- `digital`: `on_a_train`, `driving`.

Each kind keeps its own weight. Nothing is rescaled to make a world's
rides add up to what another world's do.

### 7.4 What follows from the table

Nothing else is written per world. What a kind's absence already means
holds for the new worlds too: a persona with no `business_trip` is never
at work on one; one with no `taking_selfie` sends no selfie of her own
accord; `on_a_cruise` needs a leisure trip, as today.

## 8. Approaches

1. **Extend the tables** (chosen). Sentences join the trait list; the
   attachment key is a number in three existing rules and one more; the
   carsick and music lines are appended where the cue and the label are
   already built; the items join the give table; the worlds are four more
   columns of `fits`.
2. **Attachment as a three-word string** (`attachment`: `avoidant`,
   `secure`, `anxious`): rejected. The engine's two-sided keys with a
   neutral middle that says nothing are optional booleans (`moody`,
   `hygienic`, `homesick`); a string adds a word for the state that does
   nothing.
3. **New worlds mapped onto the two existing ones** (cyberpunk and digital
   as `modern`, steampunk and wasteland as `fantasy`): rejected. Steampunk
   would have no train and the wasteland no car, and the worlds would
   differ in nothing but the scene director's line.
4. **Music taste as a list of fixed genres**: rejected. The engine reads
   it nowhere as a category; a fixed list would only limit what a card can
   say.

## 9. Rulings

**Owner's:** the seven keys and card 1.6.1; `empathy` speaking for `true`
and for `false` and read by nothing else; the three `likes_` keys as what
she likes of the other's, a sentence each and nothing more; `carsick` as a sentence and a
line in the cue of the rides on wheels, with no weight moved; `avoidant`
moving how soon she confesses, offers a partnership and proposes (five,
three and two turns) and how long a cold war lasts (four, three and two
turns), with its start untouched; `music_taste` as free text with a
sentence and a place in singing and disco; a knife and a gun as give
items; four worlds, each with its own column of the fit table, as filled
in §7.3.

**Engine's calls** (open to overturn): every key name, item name and
wording above; `wasteland` and `digital` as the names of the two worlds
(the second names no film); absent as secure, with no word for it; the
proposal's seven and three of eight; the three wheeled kinds, and driving
herself not being one; the carsick line leaving the label alone; the music
taste reaching the reply prompt's `正在经历` only; the weapons as valuables read by
`loves_money`, given in every world and to anyone; no rescaling of a
world's ride weights; no world reaching the steward or the composer; no
migrating guide, the change being additive and an older engine reading a
new world as `modern`.

## 10. Left to the builder

- How `empathy` and `avoidant` render a sentence for `false` beside the
  helper that speaks for `true` alone.
- Where the status asks and the cold-war rule take the persona's key, and
  how many judged turns each read now fetches (seven for the avoidant
  proposal still fits its window of eight; five for her confession does
  not fit today's fetch of three).
- Where the three cues take the carsick line, in each of their three
  forms.
- How the reply prompt's `正在经历` entry takes the music taste without
  the judge's and the composer's lines taking it.
- Every exhaustive match, list and DTO a new item or `setting` value must
  join; the compiler and the existing table tests find them.

## 11. Known and accepted

- An anxious persona's cold war can end after two better turns and start
  again on three bad ones.
- An avoidant persona whose pair seldom strings five warm turns together
  may never confess; the user can still ask.
- A `loves_money` persona takes a knife or a gun as readily as a necklace.
- A `fantasy` persona can be given a gun, as she can be given a sports
  car.
- A `wasteland` persona has no work kind, no shopping and no hospital;
  with `employed: full_time` the work kinds she would lean to do not
  exist.
- A `carsick` persona who drives is not sick at the wheel.
- In a group, 对方 in a `likes_` sentence names no one member.
- The cue words stay modern in every world: a `digital` persona's cue
  says 火车.
- An engine before v2.11.2 reads the four new worlds as `modern` and
  ignores the seven keys.

## 12. Tests

- The sentences: each value of each of the six keys, their order after
  the ten, the music sentence after the lucky colour; the prompt byte-identical without
  the keys; wrong shapes read as absent.
- `avoidant`: `confess` and `partner_up` asked at five, three and two
  turns and not one short; `propose` at seven, five and three of eight;
  the sleep ask unmoved; a cold war ending at four, three and two turns
  and starting the same for all three.
- `carsick`: the three kinds in the three forms, with and without the key;
  the other ride kinds unchanged with it.
- `music_taste`: the taste in the two entries of `正在经历`, under way and
  just started; the judge's and the composer's words unchanged; blank
  reads as absent.
- `knife` and `gun`: wire names round trip; unit and word; no curve, no
  need move, a valuable to `loves_money`.
- The worlds: the four words parse; any other still reads `modern`; the
  fit table cell by cell against §7.3; a together action that does not
  fit refused at no cost in each world; the scene director's line for
  each.
- Card `"1.6.1"` accepted, `"1.7"` rejected.

## 13. Delivery

One code PR into `dev`. Then a docs PR: the `docs/` reference pages in
every language they exist in, `docs/eros-character/eros-character-v1.6.1.md`,
the example personas' card snippets where they list keys. A web-side issue
covers the client: the card editor's seven keys and four worlds, and the
two items in the give menu.
