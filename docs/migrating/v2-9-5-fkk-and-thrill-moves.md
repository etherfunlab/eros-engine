# Migrating to v2.9.5: fkk on together actions, and five actions in the thrill group

**Applies to:**
- clients that send together actions, group or label the action types, or treat an event's `message_id` as her message;
- deployments with their own composer `filter_prompt` (one sentence);
- crate users who build an `EventRecord` or read `points_at_the_user`.

This change adds no migration, config key, route, frame, event kind or card key. One optional key on the action, `fkk`, valid on together actions (and on `ask_wear`: [the sauna's ladder and fkk on ask_wear](v2-9-5-sauna-ladder-and-ask-wear-fkk.md)). Five together actions move from the general group to the thrill group. The event row of every together action a user places now points at the user's message that asked, so the event routes return a `message_id` for every such kind. The built-in composer prompt gains one sentence.
**Design:** [`2026-12-05-fkk-and-thrill-moves-design.md`](../superpowers/specs/2026-12-05-fkk-and-thrill-moves-design.md)

The other notes for this release are [the sauna's ladder, a pair at chemistry tier 5 and fkk on ask_wear](v2-9-5-sauna-ladder-and-ask-wear-fkk.md) and [one set of facts per turn](v2-9-5-turn-facts-and-scene-state.md).

The rules are in:
- [the send route](../api-reference.md#post-compchatsession_idmessagestream) (the `fkk` key, what it undresses, the 422);
- [the together-action groups](../life-events-needs.md#together-action-groups), [what a refusal costs](../life-events-needs.md#what-a-refusal-costs) and [what she wears in the water](../life-events-needs.md#what-she-wears-in-the-water);
- [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns) and [refused actions](../affinity-model.md#refused-actions).

## What users will notice

- **Five actions are thrill actions.** `toilet_together`, `smoke_weed_together`, `scuba_dive_together`, `surf_together` and `ski_together`. A refusal drops bond, as for `adventure_together` or `fight_together`: the refusal of a toilet, a weed, a scuba dive or a surf used to drop chemistry, and a refused ski already dropped bond. Each of the five takes the card's `risky` roll before the judge, and the roll decides: with `love` she accepts two times in three whatever the judge answers, with `dislike` she refuses two times in three. A rule that refuses before the judge skips the roll, and a `smoke_weed_together` still takes the `drug` habit roll first. Their naked counterparts, `free_dive_together`, `surf_naked_together` and `ski_naked_together`, stay in the naturism group. What she keeps on in the water, her tone and when a chemistry drop ends the event do not change.
- **They can ask for an action undressed.** `"fkk": true` on a together action. For jogging, hiking, skiing, swimming, a scuba dive, a surf, a hot spring, yoga, horse riding, a dance and a massage, a romance-compatible pair, or one at chemistry tier 5, is half undressed: she keeps what she wears on, loosened and half hanging; for any other pair `fkk` is ignored. Any other together action puts both of them naked, for any pair, except `sex_together`: it gets no undress and no suffix, and `fkk` changes it only with `remain_clothing: true`. The naturism group ignores it. She still decides whether she accepts, and nothing about a refusal, the taste roll or the rules before the judge changes with it.
- **It lasts the event.** Her replies and pictures during the event, in a group or in a message she starts herself too, are worded and dressed the same way. An accepted `ask_wear` on a turn of the event dresses that turn as asked.

## Clients

1. **The key.** `{"type": "jog_together", "fkk": true}`. `false` reads as absent. `fkk` on any action that is neither a together action nor `ask_wear`, with either value, is refused before the stream: `422 unprocessable`, `message` `action.fkk is only for together actions and ask_wear`, `user_message` `动作无效`. A naturism-group action takes the key and ignores it; `sex_together` takes it too, and it changes the picture only with `remain_clothing: true`.
2. **History.** Both history routes return `fkk: true` with the action when the user set it, and omit it otherwise. The async route carries it through the queue.
3. **The five actions.** A client that groups or labels the action types by group, for mature content or for the cost of a refusal, moves the five from general to thrill.
4. **`message_id` on every together kind.** An event a user's together action placed from this release on carries the user's message that asked in `message_id`, where it carried `null` for every kind but the nine earlier ones (`custom_together`, the two dances, a user's `having_sex_together`, and the five wet kinds of [v2.9.3](v2-9-3-ask-wear.md)); rows placed before keep `null`. If you treat an event's `message_id` as her message, exclude every together kind: a row her own ask placed (`bathe_together`, `sleep_together`) still carries `null`. A draw that names such a row's `event_key` returns it with `message: null`.
5. Nothing else changes: the routes, the frames and the other fields are as they were.

## Deployments

Nothing to run for this change: no migration and no config key. The same release's [one set of facts per turn](v2-9-5-turn-facts-and-scene-state.md) carries migration `0093`: run `migrate` before the new image starts, as that guide says.

- **The composer prompt.** With `fkk`, her `[此刻穿着]` (and, for `sex_together`, the `[亲密]` section) can read `…还穿在身上，没有脱掉，只是松开了，松垮地滑落、半挂着`. The built-in composer prompt turns it into a concrete garment state with one sentence: `When [此刻穿着] or [亲密] says a garment is still worn but loosened and half hanging (还穿在身上，没有脱掉，只是松开了，松垮地滑落、半挂着), keep that garment on and write the concrete state it is in for that kind of garment — a strap slipped off the shoulder, buttons undone with the front hanging open, a waistband pushed low. Never write only "half undressed", and never draw the garment fully on or fully off.` A deployment with its own composer `filter_prompt`, each variant of it included, should add the same sentence; without it the line is still read, but the picture may show her fully dressed or naked. The example config only describes the line in a comment, and no example prompt changes.
- **Audit.** For a kind with a naturism counterpart, the picture's `inputs.clothing` and her stored outfit keep the base (the swimsuit, the outfit or `什么都没穿`), never the half-undressed line, which is added when the line is read. For `sex_together` with `fkk` and `remain_clothing: true` the line is her engine clothing, so `inputs.clothing` records it with `clothing_source` `engine`, and her stored outfit does not hold it. A query that reads `inputs` key by key needs no change.
- **Memory and the story director.** The dreaming scan and the story director read the plain activity, so `fkk` is not carried into memory or the story.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **`fkk` is ignored.** The action is the plain one: a client that sends the key gets no error, and a stored `fkk` stays on its row, unread. An event an fkk action placed is worded and dressed as the action without it from the next turn.
- **The five actions are general again**: a refusal of a toilet, a weed, a scuba dive or a surf drops chemistry, and no `risky` roll applies to them.
- **Rows this release placed point at the user's message for every together kind**, and the previous image treats only nine kinds as pointing at the user: `custom_together`, `having_sex_together`, the two dances and the five wet kinds. For a row of any other together kind, its story director reads the user's words that asked as her narration of the event (it already leaves out the naturism and passion kinds, `using_toilet_together` and `asleep_together`), and a draw that names the row's `event_key` returns the user's message as the event's `message`. The event routes return the `message_id` either way.

## Crate users

- `eros_engine_store::events::points_at_the_user` is true for every kind `EventKind::together_group()` names, so `EventRepo::place_together_in_tx` points the row of every together kind a user's action placed at the user's message, and `StoryRepo::life_events` returns `told: None` for each.
- `eros_engine_core::types::Event::UserMessage` gains `fkk: bool` (`#[serde(default)]`), the user's validated `fkk`; a struct literal or an exhaustive field pattern adds it.
- `eros_engine_store::events::EventRecord` gains `fkk: bool`, read from the message `message_id` names by `EventRepo::current` and `by_key`; a struct literal adds the field.
- `eros_engine_core::events::EventKind::together_group()` returns `ActionGroup::Thrill` for `UsingToiletTogether`, `SmokingWeedTogether`, `ScubaDivingTogether`, `SurfingTogether` and `SkiingTogether`, where it returned `General`. `UserAction::refusal_lines()`, `pde::taste_roll` and every other reader of the group follow it.
- New in `eros_engine_core::events`: `Undress` (`Half`, `Naked`), `EventKind::has_naturism_counterpart()` and `EventKind::undressed_by_fkk(fkk, romance_compatible)`. New in `eros_engine_core::types`: `UserAction::fkk_undress(fkk, romance_compatible)`, `stored_action(&action, fkk)`, which builds the object stored in a user row's `metadata.action`, and `stored_fkk(&raw)`, which reads the key back. `UserAction` itself carries no `fkk`: it ignores the key on parse.
- The server crate's `UserActionDto` gains `fkk: Option<bool>`; a struct literal adds the field.
