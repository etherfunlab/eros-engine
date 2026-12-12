# Migrating to v3.0.3: five accessories, six card keys, two worlds, the arrest, the served model, and character card 1.7.3

**Applies to:**
- deployments: one migration, run before the new image serves;
- clients that list accessories, give items, together actions, life-event kinds, life-choice kinds or worlds;
- clients that draw her life choices: a new kind, whose decline starts an event;
- downstreams that author character cards;
- anyone who queries `engine.llm_generations`;
- crate users who match on `Accessory`, `GivenItem`, `UserAction`, `EventKind`, `Setting` or `LifeChoiceKind`, or build `PersonaTraits` or `LlmGenerationInsert`.

Everything here is added: no wire value, route, frame or card key is removed or renamed. A card of an earlier version reads as it did but for two things: the police, and the new life-event kinds she can now draw (below). Migration `0098` adds one nullable column.

**Design:** [`2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-events-served-model-and-card-v1-7-3-design.md`](../superpowers/specs/2026-12-13-five-accessories-shoes-six-card-keys-two-worlds-windsurf-five-life-events-served-model-and-card-v1-7-3-design.md)

The rules are in:
- [the character card](../eros-character/eros-character-v1.7.3.md) (the six keys, the worlds);
- [life events](../life-events-needs.md) (the five kinds and their worlds, [the arrest](../life-events-needs.md#the-arrest), the actions);
- [the API reference](../api-reference.md) (the wire values);
- [the LLM audit](../llm-audit.md#llm-generations-ledger) (`served_model`).

## What changes for a card nobody rewrites

- **`police_encounter` weighs three times for a persona who loves stealing**, and one such event in three is an arrest she can ask to be bailed out of ([below](#the-arrest)). That is a card whose `loves_stealing` is `true`, and a card in `crime_city` that does not write `false`.
- **Three new life-event kinds are drawn in the worlds that have them**, and two wishes in every world ([below](#five-life-event-kinds)). A deployment whose client passes an allow-list of kinds to the events route draws none of them until it adds them.

Nothing else moves for a stored card: every new key reads as `neutral` when absent.

## New wire values

| Where | Values | What they are |
|---|---|---|
| `action.accessory` of `ask_wear_accessory` | `shoes`, `socks`, `stockings`, `hat`, `tattoo_sticker` | 鞋子, 袜子, 丝袜, 帽子, 纹身贴纸. Each is layered over what she wears, as `mask`, `necklace`, `earrings` and `lipstick` are. |
| `action.item` of `give` | `shoes` | 鞋, counted in 双. A valuable, as `handbag` is. |
| `action.type` | `windsurf_together` | 想和你一起玩帆板. Everything `surf_together` is: the thrill group, in the water, the swim-outfit ladder. It has no naked counterpart, so with `fkk` both are bare for any pair. |
| life-event `kind` | `watching_tv`, `listening_to_radio`, `reading_newspaper`, `want_to_play_water`, `want_to_swim` | Drawn kinds ([below](#five-life-event-kinds)). |
| life-event `kind` | `windsurfing_together`, `taken_away` | Placed, never drawn: by an accepted `windsurf_together`, and by a declined `bail_out`. `taken_away` is `offline: true`. |
| life-choice `kind` | `bail_out` | [The arrest](#the-arrest). |
| `art_metadata.setting` | `undersea`, `video_game` | A premise and a place ([below](#two-worlds)). |
| `spec_version` | `"1.7.3"` | Accepted beside `"1"` through `"1.7.2"`; all are read the same way. |

An accessory's words follow its verb: the judge reads 想让你穿上鞋子 / 袜子 / 丝袜, 想让你戴上帽子, 想让你贴上纹身贴纸, and her clothing line gains 穿着鞋子, 穿着袜子, 穿着丝袜, 戴着帽子 or 贴着纹身贴纸.

## Six card keys

Each is `love`, `neutral` or `dislike` under `art_metadata`; absent or any other value reads as `neutral`. Each adds one sentence to the reply prompt for `love` and one for `dislike`, after `funny`'s.

| Key | `love` | `dislike` | Life events it weighs (3 times, a third) | Actions it reads before the judge |
|---|---|---|---|---|
| `sea_activities` | 你爱海上活动，比如冲浪、潜水、出海。 | 你不爱海上活动。 | `want_to_see_sea`, `on_a_boat`, `on_a_cruise` | `surf_together`, `windsurf_together`, `scuba_dive_together`: `love` or `dislike` decides in place of `risky`, `neutral` leaves them to `risky` |
| `water` | 你爱玩水。 | 你不爱下水。 | `want_to_play_water`, `want_to_swim` | `swim_together` |
| `charity` | 你热心公益，愿意帮助有需要的人。 | 你对公益不感兴趣。 | none | none |
| `tv` | 你爱看电视。 | 你不爱看电视。 | `watching_tv` | none |
| `radio` | 你爱听广播。 | 你不爱听广播。 | `listening_to_radio` | none |
| `jewelry` | 你爱珠宝首饰。 | 你不爱珠宝首饰。 | none | a `give` of `jewelry`, `necklace` or `gem`, ahead of `loves_money`; an `ask_wear_accessory` of `necklace` or `earrings` |

A key that reads an action settles two asks in three before the judge is asked: an accept for `love`, a refusal for `dislike`.

## Two worlds

Eighty-two worlds: fifty-seven places and twenty-five premises.

| Key | Sort | What it is | Scene line |
|---|---|---|---|
| `undersea` | premise | The world is under the sea, and people live in the water. | 海底的水世界，人们生活在水下 |
| `video_game` | place, `cyber` class | The world inside a video game. | 电子游戏里的世界 |

- `undersea` brings no list: beside a place the place's list stands, and alone it reads `modern`'s. With it among her worlds life events never draw `raining`, `snowing`, `thundering` or `want_to_see_sea`. A card pairs it with a place: `["atlantis", "undersea"]`.
- `video_game` has the `cyber` class's base list, as `cyberpunk` has. `mmorpg` is unchanged.

## Five life-event kinds

| Kind | Label | Lasts | Cue |
|---|---|---|---|
| `watching_tv` | 在看电视 | 1 h | `（你正在看电视。）` |
| `listening_to_radio` | 在听广播 | 30 min | `（你正在听广播。）` |
| `reading_newspaper` | 在看报纸 | 30 min | `（你正在看报纸。）` |
| `want_to_play_water` | 想去玩水 | 1 h | `（你现在很想去玩水。）` |
| `want_to_swim` | 想去游泳 | 1 h | `（你现在很想去游泳。）` |

All five are short, told, never offline and gated on nothing. None carries the sentences v3.0.2 added to the incident cues.

The first three are bound to worlds, which makes thirty-one bound kinds:

| Kind | In the base of | Added by | Removed by |
|---|---|---|---|
| `watching_tv` | `modern`, `cyber`, `nature` | `space`, `deep_space`, `mecha_war`, `atompunk` | `industrial_revolution`, `wartime_spy`, `upheaval`, `rebuilding`, `great_depression`, `wild_west`, `frozen`, `drowned_world` |
| `listening_to_radio` | `modern`, `cyber`, `nature` | `space`, `deep_space`, `mecha_war`, `atompunk`, `wasteland` | `industrial_revolution`, `wild_west`, `drowned_world` |
| `reading_newspaper` | `modern`, `nature` | `steampunk`, `atompunk` | `frozen`, `drowned_world` |

The two wishes fit every world, `undersea` included.

## The arrest

For a persona whose `loves_stealing` reads `true`:

1. `police_encounter` weighs three times.
2. One `police_encounter` in three is an arrest. Which one is fixed when the event is written.
3. When the user's next message is judged within an hour of the start of her newest `police_encounter`, and that event is an arrest, she writes one more message, asking to be bailed out, with a life choice of kind `bail_out`. The full list of conditions is under [the arrest](../life-events-needs.md#the-arrest). It arrives as every ask of hers does: after the turn's reply, on the history routes, with its `life_choice` receipt.

She does not ask while she is with the user (a together event under way, or a trip together), while another choice of hers is pending, or in a deployment that has switched ghosting off (`[tasks.pde_decision].ghosting = false`): a decline is twelve hours of silence, and such a deployment has none.

| The user's answer | What happens |
|---|---|
| `accept` | What she was doing ends. No event starts. |
| `decline` | A `taken_away` event of twelve hours starts, and the response's `event` carries it. She is offline while it lasts, as during any offline event: a text message sent to her gets no reply until it ends, and an action is still answered. |
| a text message, or nothing for 24 hours | The choice becomes `ignored`, or lapses. Nothing else happens. |

Neither answer moves the relationship. She does not ask again about an event she has already asked about, in any of her sessions, and she asks in a cold war too. While she is taken away she puts no other choice to the user.

`event` on the life-choice response was `null` after every decline; after a `bail_out` decline it is the `taken_away` event.

## The served model

`engine.llm_generations` gains `served_model text`, nullable: the model of the response, as the provider named it.

| Path | `model` | `served_model` |
|---|---|---|
| The streamed chat reply, the streamed proactive message, the streamed output filter | the configured chain entry, as before | the last model a frame of that hop named; `NULL` when none did |
| Every other call | the response's model, as before | the same word |

- From a provider declared in the model config both carry the `@provider` suffix.
- Where a declared provider names no model on a non-streamed call, both hold the configured id, as `model` did.
- The standalone compose stream falls back to the configured id in both columns when no frame named a model.
- Rows written before `0098`, and rows an earlier image writes after it, have `NULL`. Nothing is backfilled.

A query that asks which model answered reads `served_model`:

```sql
SELECT model, served_model, count(*)
FROM engine.llm_generations
WHERE task = 'chat_companion' AND created_at > now() - interval '7 days'
GROUP BY 1, 2
ORDER BY 3 DESC;
```

On a streamed chat reply, a row whose two columns differ shows what the provider calls the model that answered the configured id: another model, or the same one under a dated or longer name. On a row this version wrote, a `NULL` says only that no frame named a model.

## Clients

1. **Pickers.** Add the five accessories, `shoes` among the give items, `windsurf_together` among the together actions, and the two worlds: `undersea` among the premises, `video_game` among the places.
2. **Labels.** Add a label for each of the seven new event kinds and for the `bail_out` choice. An unknown kind should already fall back to something neutral.
3. **`bail_out`.** Draw it as any choice of hers, with wording for the two answers: accepting bails her out, declining lets her be taken away. After a decline show her as out of reach for the twelve hours of the `taken_away` event.
4. **An allow-list of event kinds**, if you pass one: add the five drawn kinds you want her to have.
5. **Cards.** Write `spec_version` `"1.7.3"` once the engine is on this version: an earlier image refuses it.

## Deployments

1. **Run `migrate`, then start the new image.** Migration `0098` adds one nullable column with no default and takes its lock for an instant.
   - The previous image names its columns in every write of `engine.llm_generations`, so it keeps working against the new schema.
   - The new image against the old table fails every generation write. The turn is served, since the write is fail-open; the ledger row is lost, and the rows that point at it store `NULL` for their `generation_id`.
2. **A second deployment on the same database** starts its new image only after that `migrate`, for the same reason.
3. Nothing else to run: no config key.

### Rolling back

Redeploy the previous image and leave the column. Do not run the previous image's `migrate` step once `0098` is applied: it refuses a database with a migration it does not know. On the previous image:

- **`spec_version` `"1.7.3"` is refused**, on the BYOC routes and the genome write routes. Stored genomes are not affected.
- **`undersea` and `video_game` are unknown keys**: alone each reads as `modern`, in an array it is dropped.
- **The six keys are ignored.**
- **A stored event of one of the seven new kinds does not read.** The previous image skips an event row whose kind it does not know, wherever it reads one, so a `taken_away` under way no longer keeps her silent there. If the new image may come back before its twelve hours are over, end it first:

  ```sql
  UPDATE engine.persona_events SET ends_at = now()
  WHERE kind = 'taken_away' AND ends_at > now();
  ```
- **A pending `bail_out` cannot be answered on the route.** The previous image cannot read the stored kind and returns a `500` until the ask lapses, 24 hours after she asked.
- **A stored turn whose action the previous image does not know comes back without it.** The history routes drop a stored action that does not parse and return the message itself: a `windsurf_together`, an `ask_wear_accessory` of one of the five, a `give` of `shoes`.
- **`served_model` stays `NULL`** on the rows the previous image writes.

## Crate users

In `eros-engine-core`:
- `types::Accessory` gains `Shoes`, `Socks`, `Stockings`, `Hat` and `TattooSticker`; `Accessory::ALL` grows from 4 to 9, and `Accessory::refusal` is new.
- `types::GivenItem` gains `Shoes`; `types::UserAction` gains `WindsurfTogether`.
- `events::EventKind` gains `WatchingTv`, `ListeningToRadio`, `ReadingNewspaper`, `WantToPlayWater` and `WantToSwim` (`EventKind::ALL` grows from 87 to 92), and `WindsurfingTogether` and `TakenAway` (`EventKind::SPECIAL` from 67 to 69).
- `events::Setting` gains `Undersea` and `VideoGame`; `Setting::ALL` grows from 80 to 82.
- `events::PersonaTraits` gains `sea_activities`, `water`, `tv`, `radio` and `jewelry`, each a `Taste`. A caller that builds the struct field by field adds them.

In `eros-engine-store`:
- `life_choices::LifeChoiceKind` gains `BailOut`, and `LifeChoiceRepo::asked_since` is new.
- `generation::LlmGenerationInsert` gains `served_model`.

Each enum above is matched exhaustively somewhere in the server, so a downstream `match` gains the same arms.
