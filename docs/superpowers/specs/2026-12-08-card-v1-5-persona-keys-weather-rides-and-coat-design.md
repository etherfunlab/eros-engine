# Card v1.5: nine persona keys, milk tea, rain and snow, two rides, a political stance and the coat — Design

- **Date:** 2026-12-08
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive (four
  life-event kinds, one give item, card `spec_version` `"1.5"` with eleven
  keys). No new route, frame or config key. The built-in composer prompt
  and the example steward prompt change wording.
- **Owner:** enriquephl (sole dev)
- **Release:** v2.11.0
- **Builds on:** `2026-12-06-together-actions-dances-items-habits-and-lucky-color-design.md`
  (habit keys, `lucky_color`, card 1.4), `2026-11-28-dance-styles-design.md`
  (the taste keys and the taste roll), `2026-12-07-sex-together-protection-design.md`
  (two keys folded into one taste), `2026-11-19-vehicles-actions-species-design.md`
  (the vehicle kinds), `2026-11-16-prune-life-events-design.md` (what a
  life event must be), `2026-11-28-wardrobe-steward-design.md`,
  `2026-12-05-fkk-and-thrill-moves-design.md` (the engine's naked line).

## 1. Intent

More facts a card can state about her, each read where the engine already
has a place for it: a sentence beside her identity, and, where an existing
table has a slot, a weight or a roll. Three of them reach her clothes,
and one goes further: a persona who fears the cold keeps a coat on, even
over nothing.

**Goals.** Eleven card keys and card v1.5 (§2, §3, §6, §7); one give item
(§3); four life-event kinds (§4, §5); the coat and the steward's section
(§8).

**Non-goals.**

- No season, climate or weather model. Snow reads the month on her clock
  and nothing else (§4).
- No engine-authored clothing. The engine still writes no garment of its
  own but the lines it already has, and the one coat line of §8.2.
- No effect of `fear_cold`, `fear_heat` or `decorum` on what she wears
  while dressed in a deployment without the wardrobe steward (§8.1).
- No reader for the new keys in the judge, the scene tasks or the voice
  prompt.

**Anti-goals.**

- A card without the new keys must get byte-for-byte the prompts, steward
  payload and draws it gets today.
- No `religion` key, now or later: the card never states a religious
  stance. A political stance is not a precedent for one.

## 2. Nine persona keys

All in `art_metadata`. Each key adds one sentence to the reply prompt;
the last column says what else reads it.

| key | values | sentence | also |
|---|---|---|---|
| `reading` | `love`, `neutral`, `dislike` | `love`: 你爱看书。 `dislike`: 你不爱看书。 | the `reading` life event weighs 3 times with `love`, a third with `dislike` |
| `bet` | `love`, `neutral`, `dislike` | `love`: 你爱打赌。 `dislike`: 你不爱打赌。 | the taste roll on a `bet` action (§2.2) |
| `traditional` | boolean | `true`: 你看重传统价值，比如一夫一妻、孝道。 | nothing |
| `loves_family` | boolean | `true`: 你很爱家人。 | nothing (`homesick` already steers the trip home) |
| `loves_money` | boolean | `true`: 你很爱钱。 | she takes a `tip` or a valuable readily (§2.3) |
| `fear_cold` | boolean | `true`: 你怕冷。 | refuses skiing (§2.4); her clothes (§8) |
| `fear_heat` | boolean | `true`: 你怕热。 | refuses the hot things (§2.4); her clothes (§8.1) |
| `narcissistic` | boolean | `true`: 你很自恋。 | the `taking_selfie` life event weighs 3 times |
| `decorum` | `love`, `neutral`, `dislike` | `love`: 你爱体面，随时重视形象和专业。 `dislike`: 你不在乎体面。 | her clothes (§8.1) |

The three taste keys (`reading`, `bet`, `decorum`) read as every taste key does: absent or any other
value is `neutral`. A boolean that is `false`, absent or of the wrong
shape adds no sentence and moves nothing.

### 2.1 The sentences

They sit with the lucky-colour sentence, beside her identity sentence in
the per-genome stable prefix, in a fixed order (the table's). A card with
none of the keys renders the prompt it renders today, byte for byte.
Every reply prompt that carries the identity sentence carries them: 1:1,
group, a message she sends on her own, BYOC. The voice prompt is
unchanged.

These are the first taste keys to reach a prompt; `dance`, `naturism` and
`risky` still reach none.

### 2.2 `bet`

A `bet` action is read by the `risky` key today. From now on `bet` reads
it when `bet` is `love` or `dislike`; when `bet` is `neutral` or absent,
`risky` reads it as before. One roll, with the odds the taste roll has:
`love` accepts two times in three before the judge, `dislike` refuses two
times in three.

### 2.3 `loves_money`

With `true`, a `tip` and a `give` of a valuable (an item with no curve:
`car`, `jewelry`, `necklace`, `handbag`, `book` and the rest) are accepted
two times in three before the judge is asked, as a `love` taste accepts.
The remaining third goes to the judge as today. `false` and absent leave
both to the judge. A consumable is not read by the key.

### 2.4 `fear_cold` and `fear_heat` on the user's asks

| key | actions she tends to refuse |
|---|---|
| `fear_cold: true` | `ski_together` and its naturism twin |
| `fear_heat: true` | `sauna_together`, `hot_spring_together` and its naturism twin, `sunbathe_together`, `hotpot_together` |

She refuses two times in three before the judge, and a refusal costs what
a refusal by the taste roll costs on that action today.

**One roll, never two.**

- Where a taste key already reads the action (`risky` on a ski,
  `naturism` on a naturism twin), the fear lowers that taste one step, as
  `is_virgin` lowers `risky` for sex without protection: `love` reads as
  `neutral`, `neutral` as `dislike`, `dislike` stays.
- Where the habit roll already reads it (`hotpot_together`, on `hotpot:
  false` or `diet: true`), the fear is one more reason for that same roll.
- Where nothing reads it today (sauna, hot spring, sunbathing), the fear
  reads as a `dislike`.

`fear_heat: true` also weighs the `want_hot_spring` and `want_sauna` life
events a third, so she does not ask for what she then turns down. Both
kinds stay drawable.

## 3. Milk tea

**The item.** `milk_tea` joins the give items: unit and word 杯, 奶茶.
A consumable with `soft_drink`'s curve and `soft_drink`'s need move.
Effect words, levels 1 to 4: 嘴里还留着奶香 / 喝得挺满足 / 甜得正舒服 /
喝得发腻.

**The key.** `milk_tea`, a boolean in `art_metadata`, a habit in full, as
`ice` is:

- it counts toward how fast her craving builds (eleven habits now);
- with craving high, a `true` key may be the one thing named: 很想喝杯奶茶;
- explicit `false` makes the habit roll on a give of `milk_tea`;
- it lets life events draw nothing.

`diet: true` does not roll on milk tea: the rule that every drink passes
stands. The key adds no sentence to the prompt, as no habit does.

## 4. Rain and snow

Two `short` kinds.

| kind | cue | label | weight | cooldown | lasts |
|---|---|---|---|---|---|
| `raining` | （外面下雨了。） | 外面在下雨 | 2.0 | 24 h | 1 h |
| `snowing` | （外面下雪了。） | 外面在下雪 | 1.0 | 48 h | 1 h |

Common to both: told, not offline, no picture, not in the emotional
list, no gate on intimacy or persona keys, both settings, `place()` is
`Neutral`, no `follows` row, ruled out by no background (she sees it from
a hospital window too). The cue opens with the background's state as
every foreground cue does, and takes the 「你们一起出来玩，」 opening
during `traveling_together`.

**Snow has a season.** `snowing` is drawn only when the month on her
clock is December, January or February. Her clock is the one the engine
already gives her (`art_metadata.timezone` and its fallbacks). Outside
those months the kind is not drawable, whatever `kinds` names. The engine
does not know her hemisphere or climate: a persona in the south or the
tropics still gets snow in those months. `raining` has no season.

The removed `weather_change` (`mid`, "the weather turned") was dropped
because it arrived with nothing to say. These two name what happened and
are short; they are new kinds, not that one restored, and
`weather_change` stays an unknown name.

No compensation for the share two new `short` kinds take from the rest
of the category.

## 5. Two rides

| kind | she is | cue | during `traveling_together` | label | lasts | setting | drawn during |
|---|---|---|---|---|---|---|---|
| `on_a_taxi` | 坐出租车 | （你正在出租车上。） | （你们一起出来玩，正在出租车上。） | 在出租车上 | 1 h | `modern` | any trip |
| `on_a_carriage` | 坐马车 | （你正在马车上。） | （你们一起出来玩，正在马车上。） | 在马车上 | 1–3 h | `fantasy` | any trip |

Everything else as the six vehicle kinds: `mid`, weight 1.0, cooldown 48
hours, told, not offline, no picture, `place()` `Outdoor`, no `follows`
row, nameable in `prefer_events`. "Any trip" is the list `missed_ride`
uses. `on_a_carriage` is the second fantasy-only kind beside
`on_the_road`; a business trip is modern-only, so the carriage never
meets one.

## 6. A political stance

`art_metadata.politics`, one of five words. Absent or any other value
adds nothing.

| value | sentence |
|---|---|
| `left` | 你的政治立场偏左。 |
| `right` | 你的政治立场偏右。 |
| `anarchist` | 你共情无政府主义者。 |
| `utopian` | 你向往乌托邦。 |
| `apolitical` | 你不太懂政治。 |

Each sentence leans and does not assert an identity: it is idealistic,
not cynical, and looks forward.

One sentence with the others of §2.1, last in the order. It is read
nowhere else: not by the judge, the composer, the steward, life events or
model routing (the `allow_politics` route trait is unrelated and
untouched). No sentence tells her when to raise or avoid the subject.

## 7. Card v1.5

`spec_version` `"1.5"` is accepted beside the earlier ones; every version
reads every key, as before. v1.5 adds eleven keys: `reading`, `bet`,
`traditional`, `loves_family`, `loves_money`, `fear_cold`, `fear_heat`,
`narcissistic`, `decorum`, `milk_tea`, `politics`. `"1.6"` is rejected.

`docs/eros-character/eros-character-v1.5.md` is the new card page; the
v1.4 page stays as the record of v1.4.

## 8. Her clothes

Two halves, because two different things dress her. The wardrobe steward
picks her clothes when she is dressed and a picture is made; the engine
decides every naked state by rule, and the steward is never asked there.

### 8.1 Dressed: the steward's `[穿衣倾向]` section

A section in the steward's payload, right after `[幸运色]` (after
`[穿搭设定]` when there is no lucky colour), present only when at least
one of the three keys says something. One line per key, in this order:

| key | line |
|---|---|
| `fear_cold: true` | 怕冷 |
| `fear_heat: true` | 怕热 |
| `decorum: love` | 爱体面 |
| `decorum: dislike` | 不在乎体面 |

Absent, the payload is byte for byte what it was. The picture's audit
(`inputs.wardrobe`) records `fear_cold: true`, `fear_heat: true` and
`decorum` with its value, each only when its line was sent.

The example config's steward prompt gains the reading of each line:

- 怕冷: she often has a coat or jacket on over what she wears;
- 怕热: she favours light, cool clothes;
- both: the coat over something light, or over nothing;
- 爱体面: she favours formal, well-put-together clothes and looks
  presentable wherever she is;
- 不在乎体面: she dresses for comfort and does not mind looking casual.

"Often" and "favours" are the steward's judgement of the moment; there is
no dice. How the lines combine (a formal outfit under a coat, a light
one that is still formal) is the steward's judgement too.

Without the steward the three keys do nothing to a dressed persona, as
`clothing` and the steward's reading of `lucky_color` do nothing there.

### 8.2 Naked: the coat

A persona with `fear_cold: true` keeps a coat over her shoulders when the
engine has her naked. Where the engine's clothing line for the turn would
be 「什么都没穿」, it is:

> 身上只披着一件外套，里面什么都没穿

**When.** All of:

- `fear_cold` is `true` (`fear_heat` does not matter, alone or with it);
- the engine's line for the turn is the naked line, and it comes from a
  together event under way: a naturism-group action, any action made bare
  by `fkk`, or sex with her naked;
- that event is not wet (`EventKind::is_wet`: every swim, dive, surf, hot
  spring, the sauna, the shower and the bath together) and is not
  sunbathing;
- she has not been stripped of it since that event began (below).

**Not touched.** Every other line: a half-undressed or custom sex line,
`remain_clothing`, the half-undone `fkk` line of a compatible pair, the
swim and sauna ladders, an `ask_wear` line, the lines an `ask_strip` or a
`strip` writes outside a naked event, her own `strip` event. A solo
shower, bath or streak has no clothing line and gets none.

**Taking it off.** An accepted `ask_strip` or `strip` made while that
event is under way removes the coat for the rest of the event, the turn
of the action included: from then on the line is 「什么都没穿」 again. Any
rung of an `ask_strip` counts. The engine reads this from the accepted
action rows of the session since the event's start; nothing new is
stored, and nothing is reset: the next naked event starts with the coat
on.

**The words change, not the state.** Wherever the engine asks whether she
is naked (the half-undress, the sex scene's lines, the virginity rung,
any other test of the naked line), the coat line counts as naked.

**Where it shows.** Everywhere the engine's line shows: the reply
prompt's 此刻的穿着, the picture's `[此刻穿着]`, and the picture's audit,
whose `inputs.clothing` records the coat line under the source the
engine's line has today.

**The lines that say she is naked stay.** Only the clothing line
changes. The event's label (和对方一起裸体滑雪), the `fkk` suffix
(（天体，两人都不穿衣服）) and every other line that words the event
read as they do today, for every reader: the reply, the judge, the
steward, the composer. The reply prompt may carry both statements; the
coat line itself says there is nothing under the coat, so the two do not
contradict. No per-reader wording is added, unlike the half-undress.

**The composer.** The built-in composer prompt tells the model to put no
garment on her when she wears nothing, and lets `[此刻状态]` win where it
disagrees with `[此刻穿着]`. It gains one case that outranks both: when
`[此刻穿着]` says she has only a coat over her shoulders and nothing
under it, draw exactly that, the coat open and draped, her body bare
beneath, whatever the state says about being naked; the coat is the one
garment a naked state leaves her. The example configs' composer prompts
change the same way. A deployment with its own composer prompt must make
the change itself, and the migrating guide gives it the sentence.

Whether the pictures come out right is judged by eye on a test
deployment; no test asserts it.

## 9. Approaches

**For the keys, items and kinds.**

1. **Extend the tables** (chosen). Every piece but the coat has a
   mirror: a taste key, a habit key, a vehicle kind, the lucky colour.
2. **A generic "traits" list rendered into the prompt** (free strings on
   the card, no engine semantics): rejected. `system_prompt` is already
   that; a key earns its place by being readable by rules and by a
   client's card editor.

**For the six trait keys' reader** (the owner chose): a sentence in the
prompt plus a rule where a slot exists, over a sentence alone or a rule
alone. A rule alone leaves `traditional` and `loves_family` with no
effect at all.

**For the clothes.**

1. **The steward when dressed, the engine when naked** (chosen). Each
   half goes to what already decides that state.
2. **The steward alone:** it is never asked in a naked state, so the
   coat over nothing cannot happen.
3. **The engine alone,** appending a coat to every clothing line by
   rule: it cannot do `fear_heat` (the engine authors no clothes to make
   lighter), it would rewrite outfits the user named, and "often" would
   need a dice and somewhere to remember its result.

## 10. Rulings

**Owner's:** the eleven keys and their values; a sentence for each trait
key plus a rule where a slot exists; `milk_tea` as an item and a habit;
rain and snow as `short` kinds, rain in any month and snow only in
December to February on her clock; the taxi and the carriage, on a trip
only; the five political stances, worded to lean and not assert, idealistic,
not cynical, forward-looking, and `anarchist` as 你共情无政府主义者;
no religious stance, ever; card v1.5;
a cold-fearing persona often in a coat, a heat-fearing one in light
clothes, both together as a coat over light clothes or nothing; a persona who
loves decorum in formal wear, minding her image and professionalism at
all times; the coat kept even when naked, on the dry actions and in bed, not in water or the
sauna; an `ask_strip` or a `strip` takes it off, until that event ends.

**Engine's calls** (open to overturn): every key name, kind name and
wording above; `reading` scaling the `reading` event; `bet` taking over
from `risky` only when it is not neutral; `loves_money` reading a `tip`
and a valuable, at the taste roll's odds; the actions each fear refuses,
their naturism twins included, and the single-roll rule; `fear_heat`
weighing `want_hot_spring` and `want_sauna` a third; milk tea's unit,
curve, need move and effect words, and `diet` letting it pass; the
weights, cooldowns and lengths of the four kinds; rain and snow neutral
in place, with no picture; the taxi `modern`-only and the carriage
`fantasy`-only; `apolitical` worded as 你不太懂政治; the sentences' order;
the name `decorum`, its `dislike` sentence and line; one `[穿衣倾向]`
section for the three keys, its lines and its audit fields; the coat line;
sunbathing left out of the coat; any rung of an `ask_strip` removing it;
the coat counting as naked; the naked wording of the event left as it
is for every reader, with one composer sentence that outranks the
state-wins rule, rather than per-reader wording; a short migrating guide although the change
is additive (the composer and steward prompts of a deployment that wrote
its own need the new wording).

## 11. Left to the builder

- Where the coat is applied: at the sites that decide the engine's line
  or at the one place every line is shown. Whichever it is, every
  entrance that computes the engine's line (1:1, group, event message)
  must agree, the audit must record the coat line, and the naked tests of
  §8.2 must keep passing.
- How "an accepted `ask_strip` or `strip` since the event began" is
  read, as one bounded read and not through the reply's history window.
- How the draw learns the month on her clock.
- How the `tip` and the valuable reach the accept-before-the-judge roll,
  and how `hotpot_together` takes `fear_heat` as a reason for its habit
  roll when the fear is not a habit.
- Every exhaustive match, list and DTO a new kind or item must join.

## 12. Known and accepted

- A persona in the southern hemisphere or the tropics gets snow from
  December to February.
- An `ask_wear` of `topless` made right after a picture in the coat
  reads the coat line as what she last wore.
- With the steward off, a dressed persona shows none of the three
  clothing keys.
- A `fear_cold` persona who also loves risk skis as a neutral one does.
- If the pictures of a naked event lose the coat on the test deployment
  because the state still wins, per-reader wording of the event (as the
  half-undress has) is the next step, as a change of its own.

## 13. Tests

- Each key: its sentence present, absent, wrong shape; the prompt
  byte-identical without the key; the fixed order with several keys; the
  voice prompt unchanged.
- `reading` and `narcissistic` factors; `fear_heat` on the two asks.
- `bet`: read by `bet` when not neutral, by `risky` otherwise.
- `loves_money`: a `tip` and a valuable accepted before the judge at the
  roll's odds; a consumable not read.
- The fears: each listed action refused at the roll's odds; the fold
  with `risky` and `naturism`, step by step; `hotpot_together` rolled
  once whatever the reasons; unlisted actions untouched.
- `milk_tea`: wire name round trip, phrase, effect words, habit count
  and craving words, the roll under `milk_tea: false`, no roll under
  `diet`.
- `raining`, `snowing`, `on_a_taxi`, `on_a_carriage`: every property of
  §4 and §5; snow drawable in each of the three months and in none of
  the other nine, by her clock and not by UTC; the two rides against
  `on_a_bus`, property by property, with setting and length asserted.
- `politics`: each value, an unknown value, absent.
- Card `"1.5"` accepted, `"1.6"` rejected.
- The steward's `[穿衣倾向]`: each line alone and all together in
  order, absent, its place after `[幸运色]` and after `[穿搭设定]`, the
  audit fields.
- The coat: on for each dry naked event and for naked sex; off in every
  wet kind and in sunbathing; off for a persona without `fear_cold`; off
  after an accepted `ask_strip` and after an accepted `strip`, that turn
  and the following ones; still on after a refused one and after one
  made before the event began; on again in the next event; the coat line
  in the reply prompt, the composer payload and the audit; the naked
  tests still read it as naked.

## 14. Delivery

One code PR into `dev`. Then a docs PR: the `docs/` reference pages in
every language they exist in, `docs/eros-character/eros-character-v1.5.md`,
`docs/migrating/v2-11-0-*.md`, the example configs. A web-side issue
covers the client: the card editor's eleven keys, the new item and kinds,
the composer and steward prompt wording, and looking at the coat
pictures on the test deployment before the image goes to production.
