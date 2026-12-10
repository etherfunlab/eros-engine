# Migrating to v3.0.0: the World system follows the card, and character card 1.7

**Applies to:**
- deployments that enrol owners in the World system, above all those with enrolled owners that have no worldview;
- deployments with their own `filter_prompt` for a World system task;
- clients that author character cards, or that make the user write a worldview;
- crate users who call `WorldRepo`, build `PersonaTraits` by hand, or call `EventKind::fits` or `world_ruled_out`.

No migration, route, frame or config key. One behaviour changes on upgrade: an enrolled owner without a worldview used to be left out of the World system, and now runs it on the worlds its characters' cards name. Character card 1.7 lets `art_metadata.setting` be an array of two to five worlds and adds four keys, `lucky`, `cute`, `loves_stealing` and `funny`. The World system's four payloads gain a `world` field per character.

**Design:** [`2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-design.md`](../superpowers/specs/2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-design.md)

The other notes for this release are [the world list: eighty-nine worlds, the nature class and world rules](v3-0-0-the-world-list.md).

The rules are in:
- [the worldview](../world-system.md#worldview) and [audit and cost](../world-system.md#audit--cost);
- [her world](../life-events-needs.md#her-world), [several worlds](../life-events-needs.md#several-worlds) and [persona settings](../life-events-needs.md#persona-settings);
- [the character card](../eros-character/eros-character-v1.7.md).

## What changes on upgrade

- **Enrolled owners without a worldview start running.** An owner with a row in `engine.world_enrollments` and no row in `engine.world_worldviews`, or a blank one, now gets World Memories director rounds, and story rounds and town comment rounds and replies where `stories_enabled` and `town_enabled` are set. Each costs what it costs for any owner: one director call per `interval_hours`, story calls for the instances chatted with, comment rounds and replies on activity. An owner with no active character costs no call.
- **Their first round is a reset.** It clears whatever World-system rows such an owner still holds from an earlier worldview (the seed, the script fragments, the story data, the unpublished posts), as a change of worldview does, and stamps the era start. Published posts and their comments stay as feed history.
- **Their chat prompts gain the World system's blocks.** Once rounds have written a digest and fragments, the replies of that owner's characters carry `[world_memories]`, and `[world_stories]` with stories on, unless `WORLD_PROMPT_DISABLED` or `WORLD_STORIES_PROMPT_DISABLED` is set.
- **Enrolment is the only switch.** No config key keeps worldview-less owners idle. To keep an owner idle, delete its `engine.world_enrollments` row.
- **The "enrolled owner has no worldview" warning is gone** from the world sweeper's log.
- **A custom worldview over cards that name a world.** An owner with a custom worldview whose characters' cards write a known `setting`, `"modern"` included, gets a `world` field on those characters in each payload, and the payload's fixed sentence ends with one more clause that lets the worldview win a conflict. Nothing is reset.
- **Removing the custom text now resets.** Blanking or deleting an owner's worldview row used to stop its rounds. It now resets the world within one tick, and the rounds go on without the text.

## What does not change

- **An owner with a custom worldview whose characters name no world** (no `setting`, or a word the engine does not know) gets byte-for-byte the payloads it got.
- **A card whose `setting` is absent or one string** is read as one world, as before. Which words name a world, and what each world reads, is in [the world list](v3-0-0-the-world-list.md).
- **The chat prompt** reads neither the worldview nor the `world` field. It carries the digests and the recalled fragments, as before.
- **The reset rule for a changed worldview**, and what a reset clears. A card's `setting` changing resets nothing, and neither does a character joining or leaving the roster.
- Nothing in this note changes an example config or a built-in prompt.

## Deployments

Nothing to run: no migration and no config key. Before the new image serves, decide what the owners without a worldview should do.

1. **Count them.**

   ```sql
   SELECT count(*)
   FROM engine.world_enrollments we
   LEFT JOIN engine.world_worldviews ww USING (owner_uid)
   WHERE ww.owner_uid IS NULL OR btrim(ww.content, E' \t\r\n\f\v') = '';
   ```

2. **Delete the enrolment row of every owner that should stay idle**, before the upgrade. An owner left enrolled is claimed on the first tick after the new image starts, up to five owners a tick.
3. **Read your own `filter_prompt`s.** A World system prompt that describes its payload can name the new field: `personas[].world` for the World Memories director and the town comment round, `persona.world` for the story director, `post.world` for the town reply. A payload of an owner without a custom worldview has no `worldview` key; a prompt that tells the model to read `worldview` should allow for its absence. The fixed sentence of each payload and its three wordings are in [the worldview](../world-system.md#worldview).
4. **One accepted limit.** A worldview inserted by a transaction that is still open while a round of that owner commits can wait until the owner's next interval to reset, instead of the next tick.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **Owners without a worldview are idle again.** No round claims them, and the warning returns. The rows their rounds wrote stay, and chat keeps injecting the digests and fragments from them; such an owner's world resets when a worldview is written for it.
- **An array `setting` reads as `modern`.** The card's worlds, their lists and their rules are not read, and the scene tasks' `[角色]` line names no world.
- **`spec_version` `"1.7"` is refused**, on the BYOC routes and the genome write routes. A stored genome is not affected: its `art_metadata` is read as it stands. A sealed BYOC card that says `"1.7"` is refused on every request until the client seals it with an earlier version.
- **The four keys are ignored.**

## Clients

1. **Several worlds.** `art_metadata.setting` is a string, as before, or an array of two to five world keys. A card editor can offer several worlds. The engine reads the array in order, drops an unknown word, a value that is not a string and a repeat, and keeps the first five; it rejects no card for an array of another length. How the worlds combine is in [several worlds](../life-events-needs.md#several-worlds): the lists of the places among them unite, the nineteen premises add no list, and a prohibition among them (`unclothed` and `savanna`, and the ones [the world list](v3-0-0-the-world-list.md) adds) holds for them all.
2. **The worldview screen is no longer mandatory.** A user who writes no worldview gets a world set in the worlds of their characters' cards. A client that blocked enrolment on a worldview, or wrote a default text for every owner, can stop. A text the user does write is laid over the cards' worlds and wins a conflict.
3. **Removing a worldview resets the world.** So does writing one for an owner that ran without. Tell the user before either, as for a change of the text.
4. **Four card keys.** `lucky` (`true` or `false`), `cute`, `loves_stealing` and `funny` (each `true`) add a sentence to her reply prompt. `lucky` also weighs the three mishap events `got_bumped`, `got_lost` and `missed_ride` a third or three times, and `loves_stealing` makes her take a `commit_crime_together` two times in three before the judge.
5. **Cards.** `spec_version` `"1.7"` is accepted beside `"1"` through `"1.6.2"`, on the BYOC routes and the genome write routes, and all are read the same way: a card of an earlier version may write an array `setting` and the four keys.
6. Nothing else changes: the frames, the routes and the other fields are as they were.

## Crate users

In `eros-engine-core`:
- New: `events::Worlds`, the one to five worlds of a card (`from_card`, `of`, `members`, `contains`, `has_clothes`, `has_toilets`, `hygienic`, `loves_money`, `MAX`), with `From<Setting>`; and `Setting::is_premise`.
- `PersonaTraits::setting` is a `Worlds` where it was a `Setting`; a struct literal writes `Setting::Fantasy.into()`. `PersonaTraits` gains `lucky` (`Option<bool>`) and `loves_stealing` (`bool`); a struct literal adds the fields or `..Default::default()`.
- `EventKind::fits` and `pde::world_ruled_out` take `impl Into<Worlds>`; a call that passes a `Setting` compiles as it is.

In `eros-engine-store`:
- `WorldRepo::claim_due` takes a fourth argument, `no_worldview_hash: &str`: the hash the caller stamps for an owner with no custom worldview. An owner needs no worldview row to be claimed.
- `WorldRepo::worldview_state` returns `WorldviewState`, `(Option<String>, Option<String>, Option<DateTime<Utc>>)`: the custom text (`None` for no row or blank content), the stored hash, and the row's `updated_at` (`None` for no row). It no longer returns `None` for an owner without a worldview.
- `WorldRepo::persist_round` takes `worldview_updated_at: Option<DateTime<Utc>>`; `None` means the round read no row, and the round aborts if one has been written since.
- Removed: `WorldRepo::count_enrolled_missing_worldview`.
- `StoryRepo::claim_due`, `WorldTownRepo::list_round_candidates` and `WorldTownRepo::list_reply_candidates` keep their signatures and no longer require a worldview row.
