# Migrating to v2.10.1: the video prompt composer

**Applies to:**
- deployments (one migration, a new table; one opt-in task, `[tasks.chat_video_prompt_compose]`);
- clients that turn her pictures into videos;
- deployments that read the audit tables or the erase response;
- crate users who call `ModelConfig`, build a `VisionRequest` or erase users through `eros-engine-store`.

Migration `0095` creates `engine.chat_video_events`. Two routes are new: one starts a job that writes an image-to-video prompt for a picture she sent, the other reads the job. The engine draws no video, and a job writes no message and changes nothing about the session. Until `[tasks.chat_video_prompt_compose]` is configured both routes answer `501`; no existing route, frame or field changes. The erase response's `blanked` map gains one key, `chat_video_events`.
**Design:** [`2026-12-05-video-prompt-compose-design.md`](../superpowers/specs/2026-12-05-video-prompt-compose-design.md)

The other notes for this release are [the picture of an accepted `ask_wear`](v2-10-1-ask-wear-picture.md), [`chat_reaction`](v2-10-1-chat-reaction.md) and [the half undress of an fkk event](v2-10-1-fkk-half-undress.md).

The rules are in:
- [the two routes](../api-reference.md#post-v2compsessionsession_idmessagemessage_idvideocompose);
- [`[tasks.chat_video_prompt_compose]`](../model-config.md#taskschat_video_prompt_compose--video-prompt-composer-opt-in);
- [the job's table](../llm-audit.md#enginechat_video_events) and [erasure](../insights.md#erasure).

## What it is for

A client that feeds one of her pictures to an image-to-video model already gets a passable clip from the picture and a fixed instruction, because the video model sees the picture. The job writes the part the picture cannot show: the event she was in the middle of, which side led, what she said with the picture, and what the user asks to see. Its answer is one short line of plain English, the action that comes next, how she moves and the camera. It restates nothing visible in the picture, and reads neither her persona nor the conversation around the picture.

## Deployments

### Migration `0095` and deploy order

`0095` creates `engine.chat_video_events`: one row per job, with a foreign key to `engine.chat_messages` `ON DELETE CASCADE`, one to `engine.llm_generations` `ON DELETE SET NULL` and an index on each. It revokes the table from `anon` and `authenticated` where those roles exist and enables row-level security with no policy. The table starts empty.

1. **Run `migrate` before the new image starts.** The previous image names no such table and keeps working against the new schema.
2. **Start the new image.** Until `0095` runs, the new image chats as before, but the erase route commits its tombstone and then fails (a repeat call once the table exists completes the erasure), and with the task configured the start route answers `500`.

### Turning it on

Configure `[tasks.chat_video_prompt_compose]`. A `filter_prompt` is optional: without one the job runs on the built-in prompt. The shipped example block is commented out in `examples/model_config.d/chat_vision.toml` and `examples/model_config.toml`.

- **The models must take an image.** A request that passes the drawn picture sends it to the model as an image block; the engine does not check that the model accepts one. The example uses `x-ai/grok-4.7` with `deepseek/deepseek-v4.1-flash-1017` as its fallback.
- **Reasoning is recommended**, and is a provider body rule scoped to the task, since the example's untargeted rule turns reasoning off for every task. The example carries it, commented out, in `examples/model_config.d/providers.toml`:

  ```toml
  [[providers.openrouter.body]]
  tasks  = ["chat_video_prompt_compose"]
  params = { reasoning = { effort = "medium" } }
  ```

  Reasoning tokens count against the task's `max_tokens`; the example sets `4000`.
- **`timeout_secs`** is the limit of one attempt, `120` when absent; a value outside `1..=3600` refuses boot.
- **Cost.** One call per job, one more per model when an attempt fails. A job is started only by a request to the route.
- **A restart drops the jobs in flight.** A job is a task in the engine's process, not a queued row. A job the engine stopped under stays `pending` in the table and reads `failed` with `error: "abandoned"` once it is older than every attempt's limit plus a minute, 5 minutes with the defaults; the caller asks again.

## Clients

`POST /v2/comp/session/{session_id}/message/{message_id}/video/compose` on an image turn (a history entry with `"image": true`) answers `202 {"job_id", "status": "pending"}`. Both body fields are optional: `image_url`, the picture as drawn, and `content`, what the user wants to see happen. `GET …/video/compose/{job_id}` reads the job: `pending`, then `ok` with `prompt` (Base64 of the UTF-8 text, as the image routes return a composed prompt) or `failed` with `error`.

- **Poll.** No frame and no history field announces the result. A job can run as long as its attempts' limits allow, 4 minutes with the example's two models and the default limit.
- **A job holds one of the user's three in-flight slots until it ends**, the slots the streamed chat turn, voice, image edit and the other generating routes share. A user with three jobs running gets `429` from the next streamed chat turn, so a client starts fewer than three at a time.
- **Each request is a new job.** There is no idempotency key; a repeat for the same picture runs again and is billed again.
- **Pass the drawn picture.** With `image_url` the model sees what the video model will see. Without it the job works from the picture's composed subject, which may differ from what the image model drew.
- **Not for group sessions** (`409`), and not for a BYOC card: the route takes none and works on a BYOC instance without one.

## Reading the database

`engine.chat_video_events` is the job and its audit: `status` is `pending`, `ok` or `exhausted`, `inputs` holds the sections the model was given and whether an image was attached (the URL is not stored), `prompt` the model's answer, and the failure columns what the image audit rows keep. Each answered call is a row of `engine.llm_generations` under the task name `chat_video_prompt_compose`. A row has no user, session or instance column: those follow from `message_id`.

An erasure keeps the user's rows and blanks `inputs`, `prompt` and `last_failure`; the response lists the table under `blanked`. A request on an archived session, or from an erased user, answers `404` and writes no row.

## The crates

- **`eros-engine-store`**: new module `video_events` with `VideoEventRepo` (`insert_pending_if_live`, `finish_if_live`, `get`), `VideoEvent` and `VideoEventFinish`; new `ImageComposeEventRepo::inputs_in_session`, the `inputs` of one picture's audit row. `ErasureRepo::erase_user`'s report has one more key under `blanked`, `chat_video_events`.
- **`eros-engine-llm`**: new `VIDEO_PROMPT_COMPOSE_TASK`, `DEFAULT_VIDEO_PROMPT`, `DEFAULT_VIDEO_TIMEOUT_SECS`, `ResolvedVideoPromptCompose`, `ModelConfig::resolve_video_prompt_compose`, `video_prompt_compose_budget` and `validate_video_prompt_compose`.
- **Changed: `VisionRequest` has one more field, `task: Option<String>`.** `None` is the `chat_vision` task, as before; a name makes the provider body rules and the failure records those of that task. Code that builds the struct adds `task: None`.

## Rolling back

Take the `[tasks.chat_video_prompt_compose]` block out and both routes answer `501`; the table can stay.

To go back to the previous image, redeploy it; there is nothing to undo in the database, and the previous image has neither route. Do not run the previous image's `migrate` step once `0095` is applied: it refuses a database with a migration it does not know. While the previous image runs, an erasure leaves the user's job rows as they are; on a return to this release they are blanked when the erase route is called again.
