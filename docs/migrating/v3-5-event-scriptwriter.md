# Migrating to v3.5: the event scriptwriter

**Applies to:**
- every deployment: migration `0113` must run before the new image starts;
- deployments that turn the scriptwriter on: add its groups in a later deploy than the code;
- clients that validate the event object against a closed schema: one more key, `beats_left`;
- code that embeds the crates: two return types changed and a config struct has a new field.

A client that ignores unknown keys has nothing to change.

The other notes for this release: [card 2.0 and phases](v3-5-card-2-0-phases.md), [the migration baseline](v3-5-migration-baseline.md).

**Design:** [`2026-12-29-event-scriptwriter-design.md`](../superpowers/specs/2026-12-29-event-scriptwriter-design.md)

## 1. Run the migration first

`0113` creates `engine.persona_event_scripts` and `engine.persona_event_beats`. It rewrites no row, and the previous image can keep serving on the migrated schema. Without the tables the new image fails every archive of a relationship and every erase, with the feature off too.

An image refuses a database that carries a migration it does not know, so `migrate` from an earlier image fails after this one ran.

## 2. Turn it on in a second deploy

The scriptwriter is off until `[tasks.event_script]` has a group ([configuration](../model-config.md#tasksevent_script--the-event-scriptwriter-opt-in)). Deploy the code first and add the groups later. While machines of the previous image still serve, an erase or an archive one of them handles does not know the two tables and leaves a script a new machine wrote. With no group configured during the swap, there is none to leave.

The example block in `examples/model_config.toml` is commented out. Its prompt has not been tuned on a live model: try it on your own before you enable it for users.

## 3. What a client can do with it

| To | Do |
|---|---|
| know whether she has more to tell | read `beats_left` on `event` and `background_event` from [`GET …/effects`](../api-reference.md#get-v2compsessionsession_ideffects). It is `0` on the events route's own response, because the script is written after the event starts: read the route again a little later |
| have her tell the next part | call [`POST …/open`](../api-reference.md#post-v2compsessionsession_idopen) with `occasion: "event_beat"` and a new `open_key` |
| pace the parts | keep your own timer: the engine sets no gap |

`greeting: null` means there is nothing to tell now. On a streamed call keep the message only once its `done` arrives, as for every streamed opener. The row's `occasion` in both history routes is `event_beat`.

With no client change her replies still read the script; she just never tells the next part on her own.

## 4. Crate API

- `eros-engine-store`: `EventRepo::place_together_in_tx` returns the row it wrote, or `None`; `ChatRepo::set_action_response` returns `StoredResponse { chem_fell, placed }`.
- `eros-engine-llm`: `TaskConfig` has a new public field, `groups`.

## Rollback

Take the groups out of the config to turn the feature off; the tables can stay. After going back to an earlier image, an erase does not remove scripts already written. Repeat it once the new image is back.
