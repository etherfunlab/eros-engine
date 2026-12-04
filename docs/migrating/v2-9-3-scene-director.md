# Migrating to v2.9.3: the scene director and the scene secretary

**Applies to:**
- deployments (one migration, a new table; two opt-in tasks, `[tasks.pde_scene]` and `[tasks.scene_extraction]`);
- deployments whose composer or wardrobe steward prompt should place the picture, if they turn the director on;
- deployments that read `engine.chat_images_events` or the erase response, or that serve bring-your-own-character instances;
- clients that match a `final` frame's failed attempts on `task`;
- crate users who call `ModelConfig` directly or read the engine's tables through `eros-engine-store`.

Migration `0092` creates `engine.chat_scene_events`. Nothing on the wire changes: no route, frame, field, action, event kind or card key. Until one of the two tasks is configured every prompt and picture is what it was; each picture's audit `inputs` gain one key, `place`, which is `""`, and the erase response's `blanked` map gains one key, `chat_scene_events`.
**Design:** [`2026-12-03-scene-director-and-secretary-design.md`](../superpowers/specs/2026-12-03-scene-director-and-secretary-design.md)

The other notes for this release are [asking her to change clothes](v2-9-3-ask-wear.md) and [conflict events by target](v2-9-3-conflict-events.md).

The scene director is a task beside the judge whose one answer is where she is in this turn; it goes to the reply prompt, the image composer and the wardrobe steward, so her words and her picture agree on the place. The scene secretary is a task beside the affinity evaluation that writes down, after the turn, where she ended up; the director reads its newest note, and the messages she sends on her own carry it. The rules are in:
- [the scene director](../model-config.md#taskspde_scene--the-scene-director-opt-in), [the scene secretary](../model-config.md#tasksscene_extraction--the-scene-secretary-opt-in) and [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns);
- [the scene table](../llm-audit.md#scene-director-and-secretary) and [the picture's audit row](../llm-audit.md#enginechat_images_events);
- [erasure](../insights.md#erasure), [clearing a conversation](../api-reference.md#delete-compinstanceinstance_idsessions) and [what BYOC stores](../byoc.md#what-is-stored).

## What users will notice

- **Nothing, until the deployment turns a task on.** The secretary alone writes its notes, and only its own next call reads them.
- **With the director on, she is somewhere in each 1:1 chat turn, and her reply and her picture agree on where.** The director decides it from her last place, the events under way, the time and the conversation; when the user's action is accepted and takes her elsewhere, the turn is set where the action takes her.
- **With the secretary on as well, the place carries over.** The next turn starts from where the last one left her, in a new conversation on the same instance too. Her own messages (an opening, an event message, a life choice, a cold-war message, a check-in) say where she just was when the note is no more than 45 minutes old.
- **The place no longer comes from the character-insight chain.** With the director on, her reply prompts stop carrying the `现在的状况` and `人在哪` lines the chain wrote, on every turn.
- **A turn can take a little longer.** The director runs while the judge runs; a turn waits for it only when it outlasts the judge, and with the judge off, every 1:1 chat turn waits for it, up to 15 seconds.

## Clients

1. Nothing changes on the routes, the frames or their fields.
2. **A `final` frame may carry failed attempts whose `task` is `pde_scene`**, after the judge's. A client that matches `task` exhaustively adds it. The secretary's failures never reach a frame.
3. **The character-insight routes** (`GET /comp/instance/{instance_id}/profile`, `GET /v2/comp/instance/{instance_id}/insight/character`) still return `location` and `current_situation`; with the director on, they no longer reach the reply prompt.

## Deployments

### Migration `0092` and deploy order

`0092` creates `engine.chat_scene_events` with five indexes: `(instance_id, created_at DESC)`, a partial index on the same key over the secretary's notes, and one each on `session_id`, `message_id` and `generation_id`. The table references `engine.chat_sessions`, `engine.chat_messages` and `engine.llm_generations`, all `ON DELETE SET NULL`; `instance_id` has no foreign key. It revokes the table from `anon` and `authenticated` where those roles exist and enables row-level security with no policy. The table starts empty, so the migration is quick.

1. **Run `migrate`.** The previous image names no such table, so it keeps working against the new schema.
2. **Start the new image.** Machines can be swapped at any pace. Without the table, the new image loses its scene rows with a warning and reads no note when a task is on, and its erase route fails after committing the tombstone, with the tasks on or off; a repeat call once the table exists completes the erasure.

### Turning the tasks on

Configure `[tasks.scene_extraction]`, `[tasks.pde_scene]`, or both, each with a `filter_prompt` of your own; there is no built-in prompt, and an absent or blank `filter_prompt` leaves the task off without a warning. The shipped example blocks are commented out: the director's in `examples/model_config.d/decision.toml` and `examples/model_config.toml`, after `pde_wardrobe`; the secretary's in `examples/model_config.d/affinity.toml` and `examples/model_config.toml`, after `affinity_evaluation`.

- **Neither needs the other, the judge or the composer.** Turning the secretary on first lets you read its notes in `engine.chat_scene_events` before any reply prompt or the director uses them. The director without the secretary has no last place and works from the conversation alone.
- **The director's answer** is a JSON object `{"now": "…", "after": "…"}`: `now`, where she is as the turn begins; `after`, where an accepted action takes her, empty otherwise. Its payload sections are `[角色]` `[上次所在]` `[此刻状态]` `[刚才]` `[此刻时间]` `[用户动作]` `[最近对话]` `[用户最新消息]`; the secretary's are `[角色]` `[上次所在]` `[本轮场景]` `[此刻状态]` `[此刻时间]` `[用户消息]` `[她的回复]`, and its answer is one line of plain text.
- **The composer and the steward receive `[此刻所在]`** on a 1:1 chat turn's picture the director placed, right after `[此刻状态]`. Neither the built-in composer prompt nor the shipped steward example names it: add a line to your own `filter_prompt`s if you want the picture set there explicitly. Without one the model still receives the section.
- **The reply prompt** gets `- 此刻所在：{scene}` under `[now]`, before `正在经历`, on a turn the director answered, and `- 刚才所在：{scene}` on her own messages and on a 1:1 turn the director did not answer, when the newest note is within 45 minutes. The judge, the filters and the evaluations never see the scene.
- **`[character_state]` drops two lines while the director is on.** `现在的状况` and `人在哪` leave every reply prompt, the director's turns or not, a group speaker's, a date's and her own messages included; `在做的工作` and `提过的人` stay, and the history window still counts the full row.
- **Not on dates, groups, voice or image edits.** Neither task runs on a date's turn, a group turn, a voice turn or the image-edit endpoint; the director does not run for the messages she sends on her own either.
- **Cost and latency.** The director makes one call on every 1:1 chat turn outside a date, including the turns that end without a reply, where the call is cancelled; the secretary one call per such turn that produced a reply or a picture, off the reply path. Each adds one more per model when an attempt fails and the chain moves on. The director has one 15-second budget from its start: its note read takes from it, and at the deadline its chain ends. The secretary has 30 seconds per attempt. Each answered attempt is recorded in `engine.llm_generations` under `pde_scene` or `scene_extraction`.

### Reading the audit

- **`engine.chat_scene_events`** holds one row per director call a turn joined (`role = 'director'`) and one per secretary call whose session was still live when its chain ended (`role = 'secretary'`): `status`, `scene`, the request's sections as sent in `payload` (a director row adds `now`, `after` and `used`), `generation_id`, and the failed attempts in `llm_attempts` / `gateway_errors`. A `pde_scene` generation can have no scene row: a turn that ended without a reply cancelled the call. See [the scene table](../llm-audit.md#scene-director-and-secretary).
- **Each picture's `inputs`** in `engine.chat_images_events` gains `place`: the composer's `[此刻所在]`, or `""` when it had none, which is every row while the director is off. The image-edit endpoint's rows keep their own shape. A query that reads `inputs` key by key needs no change.
- **The erase route** blanks `scene` and `payload` of the user's persona instances' rows in the new table, and its response's `blanked` map lists `chat_scene_events`, `0` when there was nothing to do.

### Bring-your-own-character instances

With either task on, the scene rows' `payload.role` keeps the card's name, gender, age and world setting, on a BYOC instance as on any other, and the engine reads back the secretary's `scene` and its time, which are model output, not a field of the card ([what BYOC stores](../byoc.md#what-is-stored)). With both off, nothing is written.

### Rollback

**The feature:** remove the two `filter_prompt`s (or the two blocks) and deploy the config. The table can stay; nothing reads it once both tasks are off, and the reply prompts carry `现在的状况` and `人在哪` again.

**The image:** roll back without running the previous image's `migrate`, which refuses a database that has `0092` applied (an applied migration it does not know). The table can stay. The previous image ignores both blocks, writes no scene rows and reads none, and does not blank the table on an erase: a user erased while it runs keeps their scene rows' `scene` and `payload` until the erase is called again on this release or later. The `place` key stays on the picture rows the new image wrote.

## Crate users

- `eros_engine_llm::model_config` gains `SCENE_DIRECTOR_TASK` (`"pde_scene"`), `SCENE_SECRETARY_TASK` (`"scene_extraction"`), `ResolvedScene` (`model`, `fallback_model`, `temperature`, `max_tokens`, `prompt`, `retry_depth`, `sampling`), and on `ModelConfig` `scene_director_enabled()`, `resolve_scene_director()`, `scene_secretary_enabled()` and `resolve_scene_secretary()`. `KNOWN_CHAT_TASKS` includes both names.
- `eros_engine_store::scene` is a new module: `SceneEventRepo` with `record`, `record_if_live` (writes only while the session is live, and its user not erased) and `last_note` (the newest note before the turn's moment); `SceneEventInsert`; `LastNote` (`scene`, `seconds_ago`); `ROLE_DIRECTOR` and `ROLE_SECRETARY`.
- `eros_engine_store::erasure` blanks `chat_scene_events` by persona instance, so its `blanked` map has one more entry.
- Nothing is removed or changed in shape.
