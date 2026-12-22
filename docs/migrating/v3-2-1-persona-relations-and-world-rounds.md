# Migrating to v3.2.1: relations between personas, and how World system rounds run

**Applies to:**
- deployments that enroll users in the World system: the director's input, its output and its prompt change for every owner with two or more personas, and so does when a round runs;
- operators who wrote their own `filter_prompt` for `[tasks.world_director]`;
- clients that want to state, show or edit what two personas are to each other;
- clients that show who is in a user's world.

A deployment that uses none of these sees no change: with no relation, the chat, group and stories prompts are byte-identical to v3.2.0's.

**Two migrations**, `0102` and `0103`. Run them before the new image starts. Without them the new image still replies, without relations and with a warning in the log, but its director and story rounds fail, the relations routes answer `500`, and the erase route fails after committing its tombstone. The old image runs unchanged on the migrated schema.

The other notes for this release: [her asks, the bath after sex together, body wash and hot tub](v3-2-1-life-choices-2-0.md).

**Design:** [`2026-12-22-persona-relations-frith-and-philia-design.md`](../superpowers/specs/2026-12-22-persona-relations-frith-and-philia-design.md). The rules are in [Relations between personas](../world-system.md#relations-between-personas).

## Relations between personas

Two of a user's personas can now have a relation, in two parts:

- **Frith**, the given bond: a fixed text a client writes ("sisters", "colleagues"). It works everywhere, with or without the World system. The engine never writes it.
- **Philia**, the grown bond: with the World system on, the world director says what happened between two personas and grades it, and the engine moves a bond line, a chemistry line and a relationship status, as it does between a persona and the user.

### What changes for an enrolled owner nobody touches

- **Relations start over.** Until now what two personas were to each other lived inside `world_states.seed`, free JSON the director rewrote each round. It now has rows of its own. Seeds are not migrated: two personas with no Frith start as strangers, even where an old seed describes them as friends, and the director is told that `relationships` wins over the seed. Write a Frith for each pair whose relation should carry on.
- **The director reads and writes more.** For a roster of two or more, the payload gains `relationships`, rule 2 tells it to keep relations out of `seed`, and two new rules describe `pairs`, an optional array in its reply. An entry of `pairs` that cannot be read is dropped alone; a reply without `pairs` is as valid as before. A roster of one is unchanged.
- **The town reads them too.** The comment round's rule 2 reads `relationships` in place of the seed, and an author's reply carries her own relations.
- **Personas read what they grew to be.** 1:1 chat gains an `[acquaintances]` block, and a group speaker a few words on each member's line, once there is something to say. A persona reads her own side only.

### What an operator does

- **`filter_prompt` of `[tasks.world_director]`:** remove anything that asks for relations or a relationship graph in `seed`; the engine's rules say the opposite. The [example](../../examples/model_config.d/world.toml) has the new wording.
- **`max_tokens`:** leave room for `pairs`, at most one short entry per pair that met. The example goes from 4096 to 6144.
- **Turning it off:** there is no switch of its own. With no Frith written nothing is read from it; Philia follows `WORLD_DISABLED`, `WORLD_PROMPT_DISABLED` and enrollment.

### What a client adds

| Route | What |
|---|---|
| `GET /v2/comp/instance/{instance_id}/relations` | a persona's relations: `frith`, and `philia` by labels, for an enrolled user |
| `PUT /v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith` | create or replace, `{ "content", "kin" }` |
| `DELETE` on the same path | remove |

Set `kin: true` for family: no romance grows between the two. The engine cannot read that out of the text.

Bodies and status codes are in [the API reference](../api-reference.md#persona-relations).

## How rounds run

- **The roster follows recent chat.** World Memories takes the eight personas the user chatted with most recently, instead of the eight created first. For an owner with more than eight, the cast changes over time; a persona that drops out has no digest until the user's next chat with her. World Stories has no such cap any more: every persona chatted with inside `active_window_hours` gets rounds. For an owner with more than eight active personas this can mean more story calls.
- **A reply that is no use tries the fallback.** When a director's reply does not parse, or does not come within 100 seconds, the round calls the next model of the task's `fallback` once. A task with no `fallback` makes one call, as before.
- **A failed round waits.** 15 minutes after the first failure in a row, then twice as long each time, at most 6 hours. It used to be claimed again at the next tick. `failed_rounds` and `retry_after` on `engine.world_states` and `engine.persona_story_insights` show it; set `retry_after` to `NULL` to try at the next tick.
- **An owner's first round deletes nothing.** It used to delete the stories written before it.

`GET /world/{user_id}/roster` lists the personas in the user's world and whether each one's story is advancing now. See [the API reference](../api-reference.md#world-roster).

## Rolling back

The v3.2.0 image runs on the migrated schema. It ignores the three new tables and the two new columns, so its rounds claim failed rows at every tick again and its director writes relations into `seed` again. Rows of Frith and Philia stay and are read again after the next upgrade.
