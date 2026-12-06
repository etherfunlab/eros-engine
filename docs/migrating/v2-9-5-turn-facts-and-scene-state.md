# Migrating to v2.9.5: one set of facts per turn, and her place and outfit in one row

**Applies to:**
- deployments (one migration, a new table that chat turns read and write, with any task on or off);
- deployments with their own composer `filter_prompt` or wardrobe steward `filter_prompt`;
- deployments that read `engine.chat_images_events`, `engine.chat_scene_events` or the erase response;
- crate users who call `SceneEventRepo`, archive relationships or erase users through `eros-engine-store`.

Migration `0093` creates `engine.chat_scene_state`, one row per persona instance holding where she is and what she last wore, and drops one index of `engine.chat_scene_events`. A 1:1 chat turn now builds its facts once, after the judge and the scene director, and the reply, the wardrobe steward, the image composer and the scene secretary all read them. Nothing on the wire changes: no route, frame, field, action, event kind, card key or config key, and the OpenAPI document is unchanged. Each picture's audit `inputs` gain one key, `last_place`, and the erase response's `deleted` map gains one key, `chat_scene_state`.
**Design:** [`2026-12-04-turn-facts-and-scene-state-design.md`](../superpowers/specs/2026-12-04-turn-facts-and-scene-state-design.md)

The other notes for this release are [fkk on together actions and five actions in the thrill group](v2-9-5-fkk-and-thrill-moves.md) and [the sauna's ladder, a pair at chemistry tier 5 and fkk on ask_wear](v2-9-5-sauna-ladder-and-ask-wear-fkk.md).

The rules are in:
- [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in), [the scene director](../model-config.md#taskspde_scene--the-scene-director-opt-in), [the scene secretary](../model-config.md#tasksscene_extraction--the-scene-secretary-opt-in) and [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns);
- [asking her to change](../life-events-needs.md#asking-her-to-change) and [what she wears in the water](../life-events-needs.md#what-she-wears-in-the-water);
- [the picture's audit row](../llm-audit.md#enginechat_images_events) and [the scene table](../llm-audit.md#scene-director-and-secretary);
- [clearing a conversation](../api-reference.md#delete-compinstanceinstance_idsessions), [erasure](../insights.md#erasure) and [what BYOC stores](../byoc.md#what-is-stored).

## What a deployment must do

1. **Run `migrate` before the new image starts.** `0093` creates `engine.chat_scene_state`: primary key `instance_id`, a foreign key to `engine.persona_instances` `ON DELETE CASCADE`, no other index. It revokes the table from `anon` and `authenticated` where those roles exist and enables row-level security with no policy. It also drops `idx_chat_scene_events_notes`, the partial index of the note read this release removes. The table starts empty and nothing backfills it: the first turn of each instance after the deploy reads no place and no outfit, and the scene director works from the transcript. The previous image names no such table, so it keeps working against the new schema while machines are swapped.
2. **Name `[刚才所在]` in your own composer prompt.** With the scene director on, the picture of a turn the director gave no scene gets the place carried from before in a section of its own, `[刚才所在]`, where `[此刻所在]` would sit; the two are never both present. The built-in composer prompt names it in its list of sections, `A [刚才所在] section, when present, says where the character was a short while ago.`, and in one paragraph: `When a [刚才所在] section is present and nothing newer says where the character is, set the picture there. [此刻状态] and the recent scene win over it.` A deployment with its own composer `filter_prompt` should add the same; without it the section arrives unexplained. With the director off the section never appears.
3. **Name `[刚才所在]` in your own steward prompt.** The steward's payload carries the same section in the same place. The shipped example (`examples/model_config.toml`, `examples/model_config.d/decision.toml`) reads it in two lines: `读她的外观、穿搭设定、衣柜、上次穿着、此刻所在或刚才所在、此刻状态、时间和最近的对话,` and `按 [此刻所在]（没有时看 [刚才所在]）、[此刻状态] 和 [此刻时间] 穿:在家、出门、睡前、运动各不一样;`. Copy the same into your own steward prompt if the director is on.
4. **Add the clothing rule to your own composer prompt** ([below](#the-built-in-composer-prompt-and-the-appearances-outfit)).

## An image that starts before the migration

Until `0093` runs, the new image:

- **chats on.** The read at a turn's start and the writes of the place and the outfit fail with a warning, and the turn goes on as if nothing were stored: no place or outfit is carried, and the director's `[上次所在]` is `（无）`.
- **cannot archive a relationship.** `DELETE /comp/instance/{instance_id}/sessions` fails and archives nothing.
- **cannot complete an erasure.** The erase route commits the tombstone and then fails; a repeat call once the table exists completes the erasure.
- **loses a secretary row that carries a place.** The row and the place are written in one transaction, so both are lost, with a warning. A row without an answer, or with `（无）`, is written.

## What changes without action

**The reply, on a 1:1 chat turn**

- **`正在经历` counts the event the turn starts.** An accepted together action takes its slot and reads 「{label}（刚开始）」; a stored event still reads its remaining time.
- **One clothing resolver for the reply and the picture.** Her outfit line (`此刻的穿着`) and her picture's `[此刻穿着]` take the same sources in the same order: the engine's clothing (an accepted `ask_wear`'s line, her clothing in a passion act, the outfit kept into the water or the line the water or naturism gives her), then the plan's clothing; then, for the picture, the steward's answer and then the ask's line; for the reply, the ask's line and then the carried outfit. The engine's clothing is worked out on every reply turn, not only on one that draws, so a text turn in a hot spring names the swimsuit the picture would wear.
- **An accepted `ask_wear` dresses the reply of its own turn.** The old outfit is not carried on that turn: the reply names the new outfit when the engine or the style's words give one, and none otherwise. With the steward on, `favorite` and an ask without a style name none, since the steward's answer reaches only the picture. This holds with or without a picture.
- **One swimsuit per event.** The tier-1 swimsuit (`Tankini top` or `Bralette bikini`) is picked once per event, from the user message that placed it, so the reply and every picture of the event, a group picture included, name the same garment. An accepted `ask_wear` of `swimsuit` picks once, for its own turn.

**The composer, the steward and the secretary**

- **`[刚才所在]`**, with the scene director on, on the picture of a turn the director gave no scene ([above](#what-a-deployment-must-do)). The audit row records it as `inputs.last_place`.
- **The picture the user sent.** The composer's and the steward's `[对方最新消息]` and the secretary's `[用户消息]` lead with the preamble the reply reads for the picture the user sent: its description (`[用户发送了一张图片]`, then `画面：…` and the other lines), or the placeholder `[用户发送了一张图片，但内容无法识别]` when it was not described or the description could not be stored. A `reply_image` turn does not describe the picture, and its line has no preamble.

**Outside the 1:1 turn** (a group turn, her own messages, the text sent with an edited picture) the reply's prompt and every payload are unchanged, with two exceptions: an event message's picture gets `[刚才所在]` when its text gets `刚才所在`, and a group picture's tier-1 swimsuit is the event's ([one swimsuit per event](#what-changes-without-action)). The built-in composer prompt is one text for every picture, so its sentences about `[刚才所在]` reach those pictures too; they apply only when the section is present.

**Across turns: the scene state**

- **The director's scene is stored before `final`.** It is written once her reply exists and before the `final` frame, on the text path and on the picture-only path, so the next turn's `[上次所在]` has it whether or not the secretary has answered, and when the secretary's chain is exhausted. The secretary's answer with a place replaces it; an answer of `（无）` leaves it.
- **A carried outfit outlasts an event picture.** What the engine dresses her in for an event (the water's line, naturism, a passion act) is not stored. After a hot spring, a reply inside the 45 minutes carries the outfit she had before it, and the steward's `[上次穿着]` reads that outfit, not the water's line. A picture of the event that kept what she changed into stores that outfit, as the picture of the ask did.
- **A turn the queue runs after a later one reads as absent what the later one wrote.** The async queue runs a session's newest message first; a place or outfit that later turn wrote reads as absent to the earlier turn, where it read the one from before. A fact the later turn did not write reads as before.
- **Archiving a relationship ends the carried place and outfit.** A new conversation on the instance starts with neither.
- **An erased user carries nothing.** For an erased user who keeps chatting, the row is not written, since the session no longer counts as live.
- The 45 minutes of an outfit are measured from when it was written to the turn's moment, as before.

**Reading the audit**

- Each composer row's `inputs` in `engine.chat_images_events` gains `last_place`: what `[刚才所在]` said, `""` when the section was absent, which is every row while the director is off. The image-edit endpoint's rows keep their own shape.
- `inputs.latest_user_msg` includes the preamble on a turn whose user sent a picture.
- Both audit tables are still written on every turn they were written on before. The engine no longer reads `engine.chat_scene_events` back; her place is `engine.chat_scene_state.place`. It reads `engine.chat_images_events` back for two things only: the lower half of an accepted `topless` and the outfit kept into the water.

## The store crate

- **New: `eros_engine_store::scene_state`.** `SceneStateRepo` with `before` (the place and the outfit as a turn at its moment reads them, each with its age in seconds), `set_place_if_live` and `set_outfit_if_live` (upserts that land only while the given session is live and no later turn holds the fact); `upsert_place`, the guarded place upsert for a caller's own transaction; `SceneBefore`, `StoredPlace` (`place`, `seconds_ago`), `StoredOutfit` (`clothing`, `source`, `wear`, `seconds_ago`) and `OutfitWrite` (`clothing`, `source`, `wear`).
- **Removed: `SceneEventRepo::last_note` and `LastNote`.** Read her place with `SceneStateRepo::before`.
- **Changed: `SceneEventRepo::record_if_live`** takes a third argument, `place: Option<&str>`. With a place, the place upsert runs in the row's transaction, stamped by the row's `message_id`; `None` writes the row alone.
- `SessionArchiveRepo::archive_relationship` deletes the instance's `chat_scene_state` row, and `ErasureRepo::erase_user` deletes the rows of the user's persona instances; its report's `deleted` map has one more key, `chat_scene_state`.
- `ImageComposeEventRepo::last_worn` and `LastWorn` are unchanged.

## Rolling back

Redeploy the previous image; there is nothing to undo in the database. The previous image reads her place from the secretary's rows and her outfit from the picture rows, which this release keeps writing, and ignores the table, which can stay. Do not run the previous image's `migrate` step once `0093` is applied: it refuses a database with a migration it does not know. Its note read runs without `idx_chat_scene_events_notes`, over the `(instance_id, created_at DESC)` index.

While the previous image runs, an archive or an erasure leaves the instance's row in place. On a return to this release, a new conversation on an instance archived meanwhile starts from the place and the outfit stored before the rollback (the director reads an old place as old, and the 45 minutes drop the rest), and the rows of a user erased meanwhile stay until the erase route is called again.

## The built-in composer prompt and the appearance's outfit

The built-in composer prompt has this paragraph:

> CLOTHING (critical): the appearance section describes the character's body and may also describe an outfit the character usually wears. That outfit is NOT what the character wears in this picture; only when [此刻穿着] is （无） may it be used. Describe the face, hair, body and build from the appearance section, and state the character's clothing exactly once, as the other paragraphs decide it. Never write that the character wears, or is dressed in, a garment, legwear or footwear that only the appearance section mentions. When the character wears nothing (什么都没穿), write that the character is completely naked and put no garment on the character.

A deployment with its own composer prompt should add the same rule. The rule governs the composer's subject only: the final image prompt is the style preset, the card's `appearance` verbatim and the subject (`compose_image_prompt` in `crates/eros-engine-server/src/pipeline/handlers.rs`), so an outfit written in a card's `appearance` still reaches the image model on every picture. Keep a card's `appearance` to face, hair, body and build, and put her clothes in `clothing` and `wardrobe`, which the wardrobe steward reads ([character card 1.3](../eros-character/eros-character-v1.3.md#art_metadata)).
