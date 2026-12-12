# Five accessories, shoes, six card keys, two worlds, windsurfing, five life events, the arrest, the served model, and character card 1.7.3 — design

Release: v3.0.3.

## 1. Intent

- **More of what she can put on.** `ask_wear_accessory` has four accessories. Five join them:
  shoes, socks, stockings, a hat and a tattoo sticker. Shoes can also be given.
- **Six things a card can say she loves.** Activities at sea, water, charity, television, radio
  and jewellery. Each is a taste key, read as the taste keys before it are.
- **Two worlds.** A premise for a world under the sea, and a place of the `cyber` class for the
  world inside a video game.
- **One more thing to do together, and five more things that happen in her day.** Windsurfing;
  and she watches television, listens to the radio, reads a newspaper, wants to play in the
  water, wants to swim.
- **A thief gets caught.** A persona who loves stealing runs into the police more often, and
  one time in three she is arrested and asks the user to bail her out. A user who declines does
  not hear from her for twelve hours.
- **The model that answered is on record.** A provider can serve one model id with another
  model. The streamed chat reply records the id the deployment asked for, so the generations
  ledger cannot show the change. A new column holds the model the provider's response named.
- **The card's version follows its keys and its world list.** That is card 1.7.3.

## 2. Goals, non-goals, anti-goals

Goals:

- `ask_wear_accessory` takes `shoes`, `socks`, `stockings`, `hat` and `tattoo_sticker`;
- `give` takes `shoes`;
- the card keys `sea_activities`, `water`, `charity`, `tv`, `radio` and `jewelry`;
- the premise `undersea` and the place `video_game`;
- the action `windsurf_together` and its event `windsurfing_together`;
- the life events `watching_tv`, `listening_to_radio`, `reading_newspaper`,
  `want_to_play_water` and `want_to_swim`;
- `police_encounter` weighs three times for a persona who `loves_stealing`; the life choice
  `bail_out`; the status `taken_away`;
- `engine.llm_generations.served_model`;
- `spec_version` `"1.7.3"` is accepted, and the card's document is `eros-character-v1.7.3.md`.

Non-goals:

- taking an accessory off, a world rule or a threshold for an accessory, an accessory she must
  own;
- a naked windsurf;
- a charity action or event;
- an invitation that follows from `want_to_play_water` or `want_to_swim`;
- the absence sentences on any of the five life events: three are states and two are wishes,
  and the twenty-six incident kinds of v3.0.2 are unchanged;
- bail that costs anything, an affinity cost for a decline, an arrest of a persona who does not
  love stealing, an arrest written by the events route;
- a change to what `llm_generations.model` holds on any path, or a backfill of `served_model`;
- a change to any event cue.

Anti-goals:

- an accessory turn that changes her clothes;
- a card written before 1.7.3 that reads differently;
- a generation row lost because the provider named no model.

## 3. Approaches

**Shoes, socks and stockings: accessories or `ask_wear` styles.** A style changes what she has
on; an accessory is layered over it and goes with that outfit. Shoes over a maid outfit are the
second. They are accessories, as the user listed them.

**What a card key that names something she loves does.** Three were considered.

1. *A reply sentence and nothing else.* The least code. A persona who loves television watches
   it no more often than one who dislikes it.
2. **Chosen.** A reply sentence, and the key reads what already exists for its subject: the draw
   weighs the life events of that subject three times for `love` and a third for `dislike`, as
   `reading` does; the taste roll reads the actions of that subject, as `fighting` and `camping`
   do. A key with no event and no action of its subject (`charity`) is a sentence alone.
3. *A new mechanism per key* (a need, a threshold). Nothing in the request asks for one.

**Where a world has television, radio and newspapers.** One rule per world would be eighty-two
decisions. The three kinds are bound to worlds through the class lists, as `gaming` is:
television is where video games are, plus `atompunk`; radio is where television is, plus the
worlds of the radio age and the wasteland; newspapers are in the `modern` and `nature` classes,
plus `steampunk` and `atompunk` (§9.2).

**When she asks for bail.** The events route writes an event's row and its message in one
insert, and every choice she puts to the user is written after a judged turn of the user's.
Two were considered: a second message written by the events route right after the police
message, outside its response, or the ask on the user's next judged turn. The user chose the
second: no change to the events route, and she asks only a user who is there.

**How the answering model is recorded.** Three were considered.

1. **Chosen.** A new nullable column, `served_model`, written on every path with the model of
   the response as the engine's client reports it. `model` is left as it is on every path. On
   the paths that already record the response's model in `model`, the two columns hold the same
   word; a reader has one column to read for "who answered".
2. *`served_model` on the streamed reply alone.* No repeated word. A reader has to know which
   paths leave it empty and read `model` there instead.
3. *`model` becomes the configured entry on every path, `served_model` the answering one.* The
   cleanest pair. It changes what `model` holds for thirty-odd call sites and for every query
   written against it.

**How the work is done.** One code pull request on a feature branch, written test-first, read
by a fresh reviewer and by codex before it merges; the documents in a pull request of their
own; then the release.

## 4. Accessories

Five join `mask`, `necklace`, `earrings` and `lipstick`.

| `accessory` | What it is | Worn phrase | Verb | Refusal |
|---|---|---|---|---|
| `shoes` | 鞋子 | 穿着鞋子 | 穿上 | 不穿 |
| `socks` | 袜子 | 穿着袜子 | 穿上 | 不穿 |
| `stockings` | 丝袜 | 穿着丝袜 | 穿上 | 不穿 |
| `hat` | 帽子 | 戴着帽子 | 戴上 | 不戴 |
| `tattoo_sticker` | 纹身贴纸 | 贴着纹身贴纸 | 贴上 | 不贴 |

- Everything else is as v3.0.1 has it for the four: the general group, no threshold, no world
  rule, nothing she must own; the action's line is 想让你{verb}{name}; the outcomes are
  （accept：{verb}；refuse：{refusal}）; `[此刻状态]` gains 刚{verb}对方想看的{name}，正在给对方看;
  the worn phrase is appended to her clothing line, and `inputs.accessory` records the wire name.
- `necklace` and `earrings` now read the `jewelry` key in the taste roll (§6.3). No other
  accessory reads a key.

## 5. `give`: `shoes`

| item | word | measure |
|---|---|---|
| `shoes` | 鞋 | 双 |

A valuable, as `handbag` is: no curve and no lingering effect, no need moved, no habit roll; a
`loves_money` persona reads the give as `love` in the taste roll; an accepted give writes the
journal row every give writes and no possession. It can be given in every world. Giving shoes
and asking her to wear shoes are unrelated.

## 6. Six card keys

Each is a taste under `art_metadata`: `"love"`, `"neutral"` or `"dislike"`. Absent, or any
other value, reads as `neutral`. Each is one reply sentence for `love` and one for `dislike`,
placed after `funny` and before the nature class's sentence, in the order of this table.

| Key | `love` | `dislike` | The draw | The taste roll |
|---|---|---|---|---|
| `sea_activities` | 你爱海上活动，比如冲浪、潜水、出海。 | 你不爱海上活动。 | `want_to_see_sea`, `on_a_boat`, `on_a_cruise` | `surf_together`, `windsurf_together`, `scuba_dive_together` (§6.1) |
| `water` | 你爱玩水。 | 你不爱下水。 | `want_to_play_water`, `want_to_swim` | `swim_together` (§6.2) |
| `charity` | 你热心公益，愿意帮助有需要的人。 | 你对公益不感兴趣。 | — | — |
| `tv` | 你爱看电视。 | 你不爱看电视。 | `watching_tv` | — |
| `radio` | 你爱听广播。 | 你不爱听广播。 | `listening_to_radio` | — |
| `jewelry` | 你爱珠宝首饰。 | 你不爱珠宝首饰。 | — | a `give` of `jewelry`, `necklace` or `gem`; an `ask_wear_accessory` of `necklace` or `earrings` (§6.3) |

**The draw.** A kind in the column weighs three times within its category for `love` and a
third for `dislike`, beside every factor it already has.

### 6.1 `sea_activities` in the taste roll

`surf_together`, `windsurf_together` and `scuba_dive_together` read `sea_activities` when it is
`love` or `dislike`, and `risky` otherwise, as `fight_together` reads `fighting` ahead of
`risky`. The naked sea actions (`surf_naked_together`, `free_dive_together`) keep reading
`naturism`.

### 6.2 `water` in the taste roll

`swim_together` reads `water` when it is `love` or `dislike`, and nothing otherwise, as today.
`skinny_dip_together` keeps reading `naturism`.

### 6.3 `jewelry` in the taste roll

- A `give` of `jewelry`, `necklace` or `gem` reads `jewelry` when it is `love` or `dislike`,
  ahead of `loves_money`; with a neutral key a `loves_money` persona reads `love`, as today.
- An `ask_wear_accessory` of `necklace` or `earrings` reads `jewelry` when it is `love` or
  `dislike`, and nothing otherwise.

## 7. Two worlds

Eighty-two values: fifty-seven places and twenty-five premises.

| Value | Sort | Class | What it is | Scene line |
|---|---|---|---|---|
| `undersea` | premise | `modern` | The world is under the sea, and people live in the water. | 海底的水世界，人们生活在水下 |
| `video_game` | place | `cyber` | The world inside a video game. | 电子游戏里的世界 |

- **`undersea`** brings no list, as every premise but `ancient` and `nature`: beside a place
  the place's list stands, and alone it reads `modern`'s. Its rule: with `undersea` among her
  worlds `raining`, `snowing`, `thundering` and `want_to_see_sea` are never drawn. Nothing else
  reads it. A card pairs it with a place: `["atlantis", "undersea"]`, `["fantasy", "undersea"]`.
- **`video_game`** has the `cyber` class's base list, with nothing added or removed, as
  `cyberpunk` has. `mmorpg` stays what it is, the adventure world of an online role-playing
  game, in the `fantasy` class.

## 8. `windsurf_together`

```json
{ "type": "windsurf_together" }
```

Everything `surf_together` is, with its own words:

- its event is `windsurfing_together`, short, one hour, never drawn, never told;
- the thrill group: the group's threshold, its taste (`sea_activities`, else `risky`, §6.1);
- in the water: the swim-outfit ladder, the outfit kept into the water, and every list of kinds
  that holds `surfing_together` because she is in the water holds it too;
- the action's line is 想和你一起玩帆板; the event's label is 和对方一起玩帆板;
- it fits every world, as `surf_together` does.

It has no naked counterpart. So with `fkk` both of them are bare, whatever the pair, as in every
together kind that has none; `surf_together` with `fkk` goes half-and-half for a compatible pair
because `surf_naked_together` exists.

## 9. Five life events

### 9.1 The kinds

| kind | label | category | weight | cooldown | lasts | place | cue |
|---|---|---|---|---|---|---|---|
| `watching_tv` | 在看电视 | `short` | 2 | 12 h | 1 h | indoor | `（你正在看电视。）` |
| `listening_to_radio` | 在听广播 | `short` | 2 | 24 h | 30 min | neutral | `（你正在听广播。）` |
| `reading_newspaper` | 在看报纸 | `short` | 1 | 24 h | 30 min | neutral | `（你正在看报纸。）` |
| `want_to_play_water` | 想去玩水 | `short` | 1 | 72 h | 1 h | outdoor | `（你现在很想去玩水。）` |
| `want_to_swim` | 想去游泳 | `short` | 1 | 72 h | 1 h | neutral | `（你现在很想去游泳。）` |

- All five are told, never offline, carry no picture on their own message, have no gate, are
  not told in the `emotional` tone, and have no cue of their own during `traveling_together`.
  During her own background each opens with the background, as every kind's cue does.
- None carries the absence sentences (§2).
- In hospital or after surgery, `watching_tv`, `listening_to_radio` and `reading_newspaper` are
  likelier, as `reading` and `gaming` are (a follow-on prior, factor 3).
- `want_to_play_water` and `want_to_swim` fit every world and read no need.
- The card keys of §6 weigh `watching_tv` (`tv`), `listening_to_radio` (`radio`) and the two
  wishes (`water`). `reading` does not read `reading_newspaper`: it is about books.

### 9.2 The worlds of the three

`watching_tv`, `listening_to_radio` and `reading_newspaper` are bound to worlds, as `gaming` is.
A world has a kind when its class's base has it or the world adds it, unless the world removes
it; `dream` has all three. Thirty-one kinds are now bound.

| kind | In the base of | Added by | Removed by |
|---|---|---|---|
| `watching_tv` | `modern`, `cyber`, `nature` | `space`, `deep_space`, `mecha_war`, `atompunk` | `industrial_revolution`, `wartime_spy`, `upheaval`, `rebuilding`, `great_depression`, `wild_west`, `frozen`, `drowned_world` |
| `listening_to_radio` | `modern`, `cyber`, `nature` | `space`, `deep_space`, `mecha_war`, `atompunk`, `wasteland` | `industrial_revolution`, `wild_west`, `drowned_world` |
| `reading_newspaper` | `modern`, `nature` | `steampunk`, `atompunk` | `frozen`, `drowned_world` |

So television is in every world that has `gaming`, and in `atompunk`; `frozen` keeps the radio
and so still has the list `wasteland` has; a premise beside a place brings none of them, and
alone reads its class's base, as with every bound kind.

## 10. The arrest

### 10.1 The police come more often

`police_encounter` weighs three times within its category for a persona whose `loves_stealing`
reads `true`, as her worlds read it: the card's `true`, or an absent key in `crime_city`. No
other persona's weight changes.

### 10.2 `bail_out`

A new life choice. She has been arrested and asks the user to bail her out.

It is asked after a judged turn of the user's, where every choice is, when all of these hold:

- her `loves_stealing` reads `true`;
- the newest `police_encounter` of the instance that has started did so no more than one hour
  before the check, which runs once the turn's affinity is written;
- that event's roll hits: one event in three, fixed by the event's id, so the same event gives
  the same answer on every turn;
- no `bail_out` was asked in any session of the instance since that event started;
- she is not with the user: no together event in her foreground, no trip together;
- the deployment has ghosting on (`[tasks.pde_decision].ghosting`, on by default): a decline is
  twelve hours of silence, and a deployment that switched silence off gets no arrest;
- the runway every ask needs is clear: nothing pending in the instance, no separation, no date,
  a 1:1 text session of a genome instance.

It is checked first among her asks, since it has an hour; an ask it writes is pending and closes
the runway for the others. It does not read the relationship: no tier, no scope, and a cold war
does not hold it back.

| | What happens | What she is told |
|---|---|---|
| The ask | the message and the choice row, as every ask | `（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）` |
| `accept` | her foreground event ends; no event is placed | `（对方答应保释你，你被放出来了。）` |
| `decline` | `taken_away` is placed for twelve hours from the answer, ending her foreground event, and the choice links to it | `（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）` |
| words, or no answer in 24 hours | nothing, as with every choice: `ignored`, or lapsed | — |

Neither answer moves a line of the relationship or its status.

### 10.3 `taken_away`

A special kind, as `taking_space` is: parsed and stored, never drawn, never told, never posted
through the events route.

| kind | label | category | lasts | offline |
|---|---|---|---|---|
| `taken_away` | 被带走了 | `mid` | 12 h | every persona |

While it lasts she does not reply, no other foreground kind is drawn, and she puts no choice
to the user, as during a separation. After it she reads
what the user sent as she does after every offline stretch:
被带走关了一阵，对方那时发来的消息你现在才看到.

## 11. The served model

Migration `0098`:

```sql
ALTER TABLE engine.llm_generations ADD COLUMN served_model text;
```

- `served_model` is the model of the response, as the engine's client reports it for this
  generation: the `model` field of the response body, or of the stream's frames. From a provider
  declared in the model config it carries the `@provider` suffix, as `model` does on the paths
  that record the response's model.
- It is written by every call site that writes a generation row.
  - A non-streamed call writes what it writes to `model` today. When a declared provider names
    no model the client reports the configured id, and so does `served_model`.
  - A streamed call keeps the last model a frame named, per hop: the turn's reply, live or
    filtered, the streamed output filter, the streamed proactive message, and the streams that
    already keep it. `NULL` when no frame named one, but on the standalone compose stream,
    which falls back to the configured id for `model` and does the same here.
  - A BYOK hop is written as the others are.
- `model` is unchanged on every path: the configured chain entry on the streamed chat reply,
  the streamed proactive message and the streamed output filter; the response's model
  everywhere else.
- `NULL` on every row written before 0098. A row is written whether or not a model was named.
- The tracing line `openrouter: call completed` gains `served_model`.
- No index, no foreign key: it points at no table.

Deploy order: the migration runs before the new image serves, as with every migration. An old
image against the new column still writes its rows; a new image against the old table fails its
generation writes, which the engine survives (the write is fail-open) and the ledger does not.

## 12. Character card 1.7.3

- `spec_version` `"1.7.3"` is accepted beside every earlier value, and every earlier card is
  read the same way.
- Against 1.7.2: the six keys of §6, the worlds `undersea` and `video_game`, and what
  `loves_stealing` now also does (§10). No other field changes.
- `docs/eros-character/eros-character-v1.7.3.md` is the card's document; the documents that
  link to the card link to it, and the earlier card documents point at it.

## 13. Documents

In a pull request of their own, after the code:

- the card document (§12);
- `api-reference` (the five accessories, `shoes`, `windsurf_together`, the five event kinds,
  `taken_away`, the choice `bail_out`, the number of worlds);
- `life-events-needs` (the events and their worlds, the action, the keys, the two worlds, the
  arrest);
- `llm-audit` (`served_model`, and what `model` holds on each path);
- `byoc`, `group-chat`, `affinity-model`, `deploying` and `model-config` where they list
  actions, card versions, world counts or migrations;
- `docs/migrating/v3-0-3-…md`, English only: the migration and its order, the column, the new
  wire values, card 1.7.3, and for crate users the new variants.

`openapi.json` is regenerated with the code.

## 14. Known and accepted

- A world that rules out kinds of clothes does not refuse shoes, socks or stockings, and in
  `unclothed` the line can read 一丝不挂，穿着丝袜: accessories have no world rule (v3.0.1).
- `undersea` alone reads `modern`'s list, planes included; the card's document says to pair it.
- `undersea` leaves the swim wishes and every water action as they are.
- On every path but the three streamed ones of §11, `served_model` and `model` hold the same
  word, and where a declared provider names no model both hold the configured id.
- A user who answers the bail ask in words, or not at all, loses nothing, and she is not taken
  away.
- The hour of §10.2 is counted to the judged turn, so a user who answers the police message
  later than that is never asked.
- `windsurf_together` with `fkk` is bare for every pair (§8).
- Asking for bail starts a new streak of judged turns, as every ask of hers does, so her warm
  asks and the cold war count from it.
- Two judged turns racing each other, with the user's answer landing between them, can ask
  twice for one event: the check and the write are not one step, as for every ask.
- `listening_to_radio` in `wartime_spy`, with television removed, is the only place the two
  kinds part within the `modern` class beside the three era worlds.
- `charity` moves nothing but the reply.

## 15. Tests

- The five accessories round-trip, and each has its words, outcomes and state line.
- `shoes` round-trips as a give, is a valuable, and has its measure and word.
- Each key's sentences; each key's draw factor on its kinds and on no other; each taste-roll
  reading, with the precedence of §6.1 and §6.3.
- `undersea` is a premise of the `modern` class and `video_game` a place of `cyber`; the counts
  of §7; `undersea` never draws the four kinds, beside a place too; `video_game` has
  `cyberpunk`'s list.
- `windsurf_together` places `windsurfing_together`, is in the thrill group, and is in every
  water list `surfing_together` is in.
- The five kinds' rules, labels and cues; the table of §9.2 world by world; the hospital prior.
- `police_encounter` weighs three times for a persona who loves stealing, by the card and by
  `crime_city`, and once for any other.
- `bail_out`: asked only for a thief, only within the hour, only for an event whose roll hits,
  once per event; an accept ends her foreground and places nothing; a decline places
  `taken_away` for twelve hours and links it; an ignored ask places nothing; the three cues.
- `taken_away` is special, offline for every persona, never told, and has its aftermath text.
- A generation row carries `served_model` from a streamed reply whose provider names another
  model than the one configured; a fallback hop whose frames name none writes its row with
  `NULL`, whatever the hop before it named; the store writes and reads the column, `NULL`
  included.
- `"1.7.3"` is accepted and `"1.7.4"` is not.

## 16. Left to the builder

- where the streamed paths keep the frame's model;
- how the event's id gives one in three;
- the store query for the newest `police_encounter` and for an ask since it started;
- how the accessory's refusal word is derived;
- which tests of the world tables are extended and which are new.

## 17. Decided by the user, and calls made in this design

Decided by the user: the five accessories (with `necklace` and `earrings`, which were already
there); `shoes` as a give; the six things the keys name; a premise for the undersea world; a
`cyber` world for games; windsurfing as the surf to add; the five life events, `watching_tv`
short; the served model recorded in a new column with `model` left alone; that a persona who
loves stealing meets the police more often; the arrest at one in three after a police event, for
a persona who loves stealing only, asked after the user's next message, an accept as bail and a
decline as twelve hours taken away and offline, an unanswered ask doing nothing; card 1.7.3 and
v3.0.3; that the work goes from the written design straight to release.

Calls made here, open to change: every wire name (`shoes`, `socks`, `stockings`, `hat`,
`tattoo_sticker`, `sea_activities`, `water`, `charity`, `tv`, `radio`, `jewelry`, `undersea`,
`video_game`, `windsurf_together`, `windsurfing_together`, the five kinds, `served_model`);
every Chinese word, phrase and sentence; that the keys are tastes with a `dislike`; what each
key reads in the draw and in the taste roll, `charity` reading nothing; `jewelry` ahead of
`loves_money`; `undersea`'s rule and its `modern` class; `video_game` with the plain `cyber`
list; no naked windsurf; all five kinds `short`, with their weights, cooldowns and lengths; the
world table of §9.2; the hospital prior; no absence sentences on the five; `served_model` on
every path and with the `@provider` suffix; the order of the six sentences; `windsurf_together`
bare under `fkk`; the factor of three on `police_encounter`; the names `bail_out` and
`taken_away` and their words; the one-hour window and that it is the instance's newest police
event; the roll fixed by the event's id; `bail_out` first among her asks and asked in a cold
war; that an accept ends her foreground event; no line moved by either answer.
