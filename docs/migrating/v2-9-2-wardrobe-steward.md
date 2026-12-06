# Migrating to v2.9.2: the wardrobe steward

**Applies to:**
- deployments (one migration, an index; one opt-in task, `[tasks.pde_wardrobe]`);
- deployments whose judge or group director prompt writes `clothing`, if they turn the steward on;
- downstreams that author character cards;
- deployments that read `engine.chat_images_events`, or that serve bring-your-own-character instances;
- crate users who call `ModelConfig` or `ImageComposeEventRepo` directly.

Migration `0091` replaces an index on `engine.chat_images_events`; neither image depends on it. Nothing on the wire changes: no route, frame, field, action or event kind. Until `[tasks.pde_wardrobe]` is configured every prompt and picture is what it was; each picture's audit `inputs` gain one key, `clothing_source`. Character card 1.3 adds one key, `art_metadata.clothing`.
**Design:** [`2026-11-28-wardrobe-steward-design.md`](../superpowers/specs/2026-11-28-wardrobe-steward-design.md)

The wardrobe steward is a task beside the judge whose one answer is what she is wearing in the picture about to be drawn. Its answer is the composer's `[此刻穿着]`, and for 45 minutes after that picture later replies carry it as her outfit. The rules are in:
- [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) and [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns);
- [the character card](../eros-character/eros-character-v1.3.md);
- [the picture's audit row](../llm-audit.md#enginechat_images_events) and [what BYOC stores](../byoc.md#what-is-stored).

## What users will notice

- **Nothing, until the deployment turns the steward on.**
- **With it on, a task of its own dresses her in each picture nothing else has dressed her for.** It reads the card's dressing brief, her wardrobe, what she wore in her last picture and what she is doing, under the deployment's own prompt.
- **Her replies are told what she has on: what the steward put on her in her newest picture of the last 45 minutes, when the steward dressed that picture.** Past that, or before her first picture, the reply has no outfit line, so her words and a picture drawn beside them may not agree on her clothes.

## Deployments

### Migration `0091` and deploy order

`0091` creates `idx_chat_images_events_instance_time` on `engine.chat_images_events (instance_id, created_at DESC)` and drops the single-column `idx_chat_images_events_instance`; the new index leads with `instance_id`, so it still serves that foreign key. It serves the steward's read of her last picture. The index is built without `CONCURRENTLY`, inside the migration's transaction: while it builds, writes to `engine.chat_images_events` wait and reads do not. Dropping the old index, in the same transaction, then takes an `ACCESS EXCLUSIVE` lock on the table until the commit: reads and writes both wait for that moment, and the drop itself first waits for any open transaction on the table. A picture's audit write gives up after two seconds and is dropped with a warning, without failing the turn, so a picture composed during a long build can be late by up to two seconds and leave no audit row. The build takes longer the larger the table.

1. **Run `migrate`.** The previous image names no index, so it keeps working against the new schema.
2. **Start the new image.** Machines can be swapped at any pace. The new image does not need the index either: without it, the steward's read runs slower.

### Turning the steward on

Configure `[tasks.pde_wardrobe]` with a `filter_prompt` of your own; there is no built-in prompt. The shipped example block is commented out in `examples/model_config.d/decision.toml` and `examples/model_config.toml`, after `pde_decision` and `chat_product_qa`.

- **It needs the composer.** A block with a `filter_prompt` and no `[tasks.chat_image_prompt_compose]` is inert, and boot logs one WARN. An absent or blank `filter_prompt` leaves it off, without a WARN.
- **It takes over from the judge's `clothing`.** With the steward on, the judge's verdict `clothing` and the group director's `clothing` are not used, in the reply or in the picture. The engine does not check your prompts: take the `clothing` field out of the judge prompt and the director prompt. The judge still sees `[你的衣柜]`, and the reply still lists her wardrobe.
- **It is asked only when nothing else has dressed her.** The engine's own clothing (naturism, sex, the swimsuit ladder, a towel), a named `outfit`, an accepted `strip` or `ask_strip`, and a `strip` event all come first, and a turn that draws nothing makes no call.
- **The outfit line in the reply now comes from the steward.** The line inside `[character_state]` is the turn's own clothing when there is one, else what the steward put on her in her newest picture of the last 45 minutes, else absent. It reaches every reply prompt that has the line, a group speaker's and the messages she sends on her own included, except the text reply sent with an edited picture.
- **Cost and latency.** One more call per picture the steward is asked about, and one more per model when an attempt fails and the chain moves on; each answered attempt is recorded in `engine.llm_generations` under `pde_wardrobe`. Its call runs right before the composer's, wherever the composer runs, so on a text-and-picture turn it stays under the text reply with the composer. A chain that gives no answer leaves the slot `（无）` and the picture ships.
- **Cards.** Give the characters a dressing brief in `art_metadata.clothing` (below). Without one the steward dresses her from the rest of its payload.

### Reading the image audit

Each picture's `inputs` in `engine.chat_images_events` gains `clothing_source` (`engine`, `plan` or `steward`: who dressed her; absent when the slot was `（无）`), written with the steward on or off, and, when the steward was asked, `wardrobe`: `{status, generation_id, brief, items, last_worn, now}`. The steward's failed attempts join the row's `llm_attempts` / `gateway_errors` under `task = "pde_wardrobe"`, ahead of the composer's. A query that reads `inputs` key by key needs no change. See [the picture's audit row](../llm-audit.md#enginechat_images_events).

### Bring-your-own-character instances

With the steward on, two storage facts in [byoc.md](../byoc.md#what-is-stored) change, on a BYOC instance as on any other:
- the engine reads back, from `engine.chat_images_events`, a picture's clothing slot, its source and its time; these are the engine's own output or the caller's input, and no field of the card is read back;
- the image audit keeps, of a card, the `appearance` and, when the steward was called for a picture, the card's `clothing` brief and the wardrobe list (`inputs.wardrobe.brief`, `inputs.wardrobe.items`).

With the steward off, both statements stand as they were.

### Rollback

Roll back the image; the index can stay, since the previous image ignores it. Its `migrate` refuses a database that has `0091` applied (an applied migration it does not know), so roll back without running the previous image's `migrate`. The previous image ignores a `[tasks.pde_wardrobe]` block and dresses her from the judge's `clothing` again, so put the field back in the judge prompt if you took it out. It refuses a card that says `"spec_version": "1.3"`; a `clothing` key on an older card is ignored by it. The audit keys the new image wrote stay on their rows, and nothing in the previous image reads them.

## Clients

1. **Cards.** `spec_version` `"1.3"` is accepted beside `"1"`, `"1.1"` and `"1.2"`, and all four are read the same way. `art_metadata.clothing` is a free-text string: how she dresses, at home and out, what she never wears. It is read only by the steward; a value that is not a string reads as absent, and without the steward it has no effect. It is not `wardrobe`, the list of clothes she owns.
2. **The genome routes** take the same card, so a downstream that authors personas through `POST /svc/v1/genomes` can send the key there too.
3. Nothing else changes: the routes, the frames and the fields are as they were. A `final` frame may carry failed attempts whose `task` is `pde_wardrobe`; a client that matches `task` exhaustively adds it.

## Crate users

- `eros_engine_llm::model_config` gains `WARDROBE_TASK` (`"pde_wardrobe"`), `ResolvedWardrobe`, and on `ModelConfig` `wardrobe_prompt_set()`, `wardrobe_enabled()` and `resolve_wardrobe()`. `KNOWN_CHAT_TASKS` includes the task name.
- `eros_engine_store::image_events` gains `LastWorn` (`clothing`, `source`, `minutes`) and `ImageComposeEventRepo::last_worn(instance_id, driving_message, now, window_minutes)`, the read behind `[上次穿着]` and the carried outfit.
- Nothing is removed or changed in shape.
