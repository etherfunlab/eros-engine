# Migrating to v3.2.0: her needs and feelings, her night's sleep, and character card 1.7.4

**Applies to:**
- deployments: one migration, run before the new image serves, on a [new baseline](v3-2-0-migration-baseline.md) that a database older than v3.1.4 cannot upgrade onto directly;
- deployments whose `[tasks.pde_decision]` prompt is their own: it has to ask for `signal`;
- clients that read `needs`, wait for the `body_state` frame, name life-event kinds, or read `GET …/effects`;
- downstreams that author character cards, above all cards that set `timezone`;
- anyone who queries `chat_messages.metadata.needs` or `engine.companion_decision_events`;
- crate users of `eros-engine-core`'s `needs`, `tone` and `events`, or of `ChatRepo::latest_needs`.

One wire value is renamed with no alias (`asleep` → `napping`), one field of the judge's verdict is replaced (`needs` → `signal`), and `needs` on the wire gains six keys. Everything else is added.

The other notes for this release: [the migration baseline](v3-2-0-migration-baseline.md), [the profile rebuild, button-only turns and together actions on a vehicle](v3-2-0-profile-rebuild-and-button-only-turns.md).

**Design:** [`2026-12-20-need-system-2-0-design.md`](../superpowers/specs/2026-12-20-need-system-2-0-design.md)

The rules are in:
- [life events and needs](../life-events-needs.md) (her needs and feelings, what moves them, her sleep);
- [the model config](../model-config.md) (the judge's `signal`, the `[需求]` line, what the reply prompt carries);
- [the API reference](../api-reference.md) (the wire values);
- [the character card](../eros-character/eros-character-v1.7.4.md) (`chronotype`).

## What changes for a deployment nobody touches

- **The judge no longer rates her needs.** Before, the judge's verdict carried `needs`, four levels it rated each turn, and between ratings they drifted. Her state is now the engine's own: ten values (four needs and six feelings) that move with what the user's message is, with what she accepts, with her life events and with time. The judge only names the user's message, in `signal`. A deployment whose judge prompt does not explain `signal` still gets the field, because the response format requires it, but the model fills it without guidance: [add the paragraph](#the-judges-verdict-signal-in-needs-out).
- **A card with a `timezone` sleeps.** A persona whose card sets a valid IANA `timezone` is asleep for six hours of every day on that clock, 01:00 to 07:00. In those hours the events route draws nothing for her, and a message that reaches her after half an hour of quiet wakes her: she replies, and the reply is written as someone woken. A card with no `timezone` behaves as before. See [her sleep](#her-sleep).
- **Her feelings reach the reply.** A feeling that is not at rest adds a line to the reply prompt's `[mood]`; `irritability` or `dejection` at `high` shortens the reply by one tier. With `tones.mean` above 0, a `mean` turn can also be drawn outside a cold war: when she is on edge and her patience with the user is low, or when she is on edge and the card says `moody: true`.
- **A give of something she is hooked on eases the craving.** Before, an accepted cigarette, drink, herb, meal, dessert or ice raised `indulgence` and `social` by a level. Now it lowers `indulgence` and raises `social`. Medicine and coffee lower both, as they did.
- **Her needs are said less often.** The reply prompt's `- 此刻的需要：…` line names a need on the turn it arrives at a level, then with a falling chance on each turn it stays there, where before it named every need off `mid` on every turn.
- **Stored ratings carry over.** A rating stored by an earlier version reads as a starting state: each of the four needs in the middle of the level it was rated at, every feeling at rest. Nothing is backfilled.

## Breaking

### `asleep` is `napping`

The life-event kind `asleep` (one to four hours, offline) is `napping` wherever a kind is named:

| Where | Before | Now |
|---|---|---|
| `kinds` of `POST …/events` | `"asleep"` | `"napping"` |
| `event.kind` in every response that carries an event | `"asleep"` | `"napping"` |
| a card's `prefer_events` | `"asleep"` | `"napping"` |

There is no alias: `asleep` is an unknown name now, and is treated as any unknown name is. `asleep_together` keeps its name. The kind's rule is unchanged; in the prompts it reads `小睡` and, once it is over, `小睡了一会儿，对方那时发来的消息你现在才看到`.

Migration `0101` renames the stored rows:

```sql
UPDATE engine.persona_events SET kind = 'napping' WHERE kind = 'asleep';
```

### The judge's verdict: `signal` in, `needs` out

The verdict of `[tasks.pde_decision]` no longer has `needs`. It has `signal`, required by the response format: one label for the user's message, or `null`.

`affectionate`, `playful`, `vulnerable`, `reassuring`, `cold`, `distant`, `conflict`, `hostile`, `struggling`, `fear_separation`, `fear_death`, `fear_concern`, `fear_general`, `neutral`

A label the engine does not know reads as `null`. A deployment with a judge prompt of its own replaces its `needs` paragraph with one for `signal`; the paragraph the shipped example uses is in [`examples/model_config.toml`](../../examples/model_config.toml) (search for `"signal"`). A `needs` the judge still returns is ignored.

The judge context's `[需求]` line is still there, as her state for the judge to read: the three needs as 低 / 中 / 高, `享受=高` when she craves something, and each feeling that is not at rest.

### `needs` has ten keys

`needs` on the `body_state` frame, on `GET …/effects` and in a voice snapshot carries six more keys beside `social`, `emotional`, `outing` and `indulgence`:

`anxiety`, `dejection`, `irritability`, `fear`, `elation`, `play`

Each is `low`, `mid` or `high`. The four needs rest at `mid`; the six feelings rest at `low`.

### `body_state` on every judged turn

With a judge configured, every text turn that reaches the judge sends the `body_state` frame: she has a state from her first judged turn on. A turn silenced before the judge, by an offline event or on goodwill, sends none, as before. Before, a turn sent none while the judge had not yet rated her needs and no effect of a give was at work. A client that read a missing frame as "nothing to show" reads `effects` and the levels instead.

## Her sleep

A persona sleeps when her card's `art_metadata.timezone` is a valid IANA zone. The request's `user_timezone` and the default zone, which her clock falls back to elsewhere, do not make her sleep.

| `art_metadata.chronotype` | Asleep, on her clock |
|---|---|
| `"normal"`, absent, or any other word | 01:00 to 07:00 |
| `"nightowl"` | 04:00 to 10:00 |

Inside those hours she is asleep once no message of the user has reached her for 30 minutes, in any session of hers, and nothing she is in the middle of (a foreground event: a date, something the two do together, an incident of her own) is under way. A chat that runs past the hour keeps her up.

- **A message while she sleeps wakes her, and she replies.** Sleep never silences a turn, and the judge is not told. The reply prompt carries `现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意` under her clock in `[now]`, on that turn and on the turns that follow within 30 minutes of each other. The first waking of a night adds to her `irritability`.
- **Nothing is drawn.** `POST …/events` answers with no event while her clock is inside the window.
- **She asks for nothing.** On a turn whose message woke her she raises no life-choice ask.
- **Her state rests.** Asleep, her mood returns to her temperament three times faster and time away adds nothing to `social`.

Group chat, voice and `/open` are written as before: none of them is told she was woken, and none of them takes the cost.

A deployment that does not want this for a card removes `timezone` from it; her clock then follows the user's.

## Added

| Where | What |
|---|---|
| `GET …/effects` | `sleep`: `{ "asleep": bool, "until": timestamp }`, `null` for a persona who does not sleep. `until` is when she wakes, or, awake, when she next falls asleep with nothing new happening. `changes_at` counts it. |
| `art_metadata` | `chronotype`: `"normal"` or `"nightowl"`. |
| `spec_version` | `"1.7.4"`, accepted beside `"1"` through `"1.7.3"`; all are read the same way. |

## Stored data

- **`chat_messages.metadata.needs`** on a user row is her state after that turn: `{"v": 2, "base": {…}, "mood": {…}, "labels": […], "fear_run": …, "voiced": {…}, "replied": …, "woke_at": …}`, where `base` and `mood` hold the ten values in `0..1`. Levels are not stored: they are read from `base`. A row written by an earlier version holds the four levels (`{"social": "low", …}`) and no `v`.
- **`engine.companion_decision_events`**: a judged turn's `payload` carries `signal` and no `needs`; `inputs.needs` carries the ten levels the judge was shown.

## Clients

- Rename `asleep` to `napping` wherever the client sends or matches a life-event kind.
- Read the six new keys of `needs`, or ignore them: the four old keys keep their meaning.
- Do not read a missing `body_state` frame as a turn with nothing to show.
- A client that shows her status can read `sleep` from `GET …/effects`. `sleep.asleep` is not `offline`: she answers a message sent while she sleeps.

## Deployments

1. Add the `signal` paragraph to the judge prompt if the prompt is your own.
2. Run `migrate`, then start the new image. On a database that lived through v3.1.4 or v3.1.5 it first folds the migration history onto this release's [baseline](v3-2-0-migration-baseline.md), then applies `0101`. An image older than this one skips a `napping` row as an unknown kind, and this image skips an `asleep` row, so a nap under way during the switch is not read by whichever side does not know its name.

### Rolling back

Redeploy the previous image without its `migrate` step: on a database this release has migrated, the previous image's `migrate` fails before changing anything ([the baseline](v3-2-0-migration-baseline.md#rollback)). On the previous image:

- **A stored `napping` event does not read.** To give the rows back their old name:

  ```sql
  UPDATE engine.persona_events SET kind = 'asleep' WHERE kind = 'napping';
  ```
- **A state stored by this version does not read as a rating.** Her needs read as not yet rated, on the wire and in the prompts, until a turn of the previous image stores a rating of its own; that needs its judge prompt to ask for `needs` again.
- **`spec_version` `"1.7.4"` is refused**, on the BYOC routes and the genome write routes. Stored genomes are not affected, and `chronotype` is ignored.
- **Nobody sleeps.**

## Crate users

- `eros_engine_core::drives` (her state and how it moves) and `eros_engine_core::sleep` are new modules.
- `needs`: `Needs` keeps its four fields; `Feelings` and `Levels` (the two, flattened on the wire) are new. `carried`, `next_change` and `after_give` are removed: a state is folded with `drives::advance`, and `next_level_change` finds the next change of a level. A stored value is read with `needs::stored` and written with `needs::snapshot_json`.
- `events`: `EventKind::Asleep` is `EventKind::Napping`.
- `tone`: `emotional_probability` takes `Option<&Levels>`; `mean_probability` takes an `Option<MeanCause>`, from `mean_cause`.
- `eros-engine-store`: `ChatRepo::latest_needs` returns the stored value as `needs::Stored` and skips a row whose `v` it does not know.
