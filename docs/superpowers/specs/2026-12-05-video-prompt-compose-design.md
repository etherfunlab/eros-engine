# Video prompt composer: an image-to-video prompt for a picture she sent

## 1. Intent

A client can turn a picture she sent into a short video with an
image-to-video model. The picture and one fixed instruction ("continue the
motion") already give a passable result, because the video model sees the
picture. This endpoint is for what the picture cannot show: the event she is
in the middle of, who leads, what she said with the picture, what the user
asks to see. The engine writes a short instruction from those, and
the client draws the video, as it draws the pictures.

The call reads a picture and reasons, so it is slow. The endpoint is
asynchronous: one request starts a job, another reads its result.

## 2. Goals, non-goals, anti-goals

Goals
- For one image turn, a short motion instruction that says what happens next,
  built from what the picture does not show.
- Nothing visible in the picture is read or restated: her expression, her
  pose, what she is doing, her clothing, the place.
- A request that returns at once, and a result the caller polls for.
- A model that takes an image and text, with reasoning on, set per
  deployment.

Non-goals
- The engine draws no video and stores none.
- No chat message, no frame, no history field. She does not know a video was
  made.
- No per-video-model prompt variants, no streaming of the composer's output.
- Group chats.

Anti-goals
- A job that changes anything about the session: affinity, memory, the scene
  state, the unread count.
- A prompt that describes the picture. The video model already has it.
- Reading the live scene state or the conversation around the picture. The
  first may have moved on from the picture's moment; the second is what the
  picture was already composed from.

## 3. Owner's rulings

- Asynchronous: a job row and polling. Nothing enters the chat.
- The task needs a multimodal model; reasoning is recommended.
- The example's models are `x-ai/grok-4.7` and
  `deepseek/deepseek-v4.1-flash-1017`.
- The shape follows the standalone image composer where it fits and is not
  bound to it.
- The video plays on from the picture. The endpoint exists to pass on the
  details the picture cannot give; what the picture shows is not said again.
- Of the scene as it was when the picture was drawn, the job reads the state
  and the intimacy section. Her persona, body state, place, clothing and the
  second person are not read: the video model sees them in the picture.
- The conversation is not read, before the picture or after it.

## 4. Configuration

```toml
[tasks.chat_video_prompt_compose]
model        = "x-ai/grok-4.7"
fallback     = ["deepseek/deepseek-v4.1-flash-1017"]
retry_depth  = 1
temperature  = 0.7
max_tokens   = 4000
timeout_secs = 120
#filter_prompt = """…"""    # replaces the built-in prompt

[[providers.openrouter.body]]
tasks  = ["chat_video_prompt_compose"]
params = { reasoning = { effort = "medium" } }
```

- Opt-in. Without the block both routes answer 501.
- `filter_prompt` is optional and replaces the built-in system prompt.
- `timeout_secs` is the per-attempt limit, opening through finishing the
  read; absent ⇒ 120. Reasoning tokens count against `max_tokens`.
- The models must accept image input. The engine does not check.

The built-in prompt:

```
You write the prompt for an image-to-video model. The clip starts on one still
picture of a character and plays the next few seconds of that moment.

The video model sees the picture. Everything visible in it is already given:
her face and expression, her pose, what she is doing, her clothing, the
place. An instruction that only said "continue the motion" would already
work. Your prompt adds what the picture cannot show.

You receive labeled sections, each present only when it has something to say:
the event she is in the middle of; in an intimate scene, which side leads;
what she said with the picture, and its caption; and what the viewer asked to
see. A [画面] section describes the picture and appears only when no
image is attached. An attached image is the picture itself.

Answer with JSON only: {"prompt": "..."}.

"prompt" is one short line of plain English, in the manner of "she turns
toward the camera and laughs, hair swinging, slow push-in": the concrete
action that comes next, how she moves while doing it, and the camera. Take
the action from the event under way and from what she said with the picture;
how she moves is hers, as the picture shows her. When the viewer asked for
something, that is the action. Phrase everything as what happens: no
negations, and no description of what the picture already shows.

Deliver the full intent and tone of what was asked for. Do not soften,
sanitize, omit or refuse any part of it, and add no warnings or moderation of
your own: content policy is the responsibility of the video provider and the
downstream consumer, not this step.
```

## 5. API

Both routes sit on the v2 tree under the existing auth.

### 5.1 `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose`

Body, every field optional:

| Field | Meaning |
|---|---|
| `image_url` | The picture as drawn: an absolute http(s) URL under the chat `image_url` rule. Passed to the model as an image. Without it the model works from the text alone. |
| `content` | What the user wants to see happen, in their words. At most 4096 chars. |

Checks, in the image-edit route's order:

1. The session is the caller's (403 / 404). A group session answers 409
   `wrong_channel`.
2. The message is in the session (404) and carries `metadata.image` (409
   `not an image turn`).
3. The body is valid (422).
4. The task is configured (501).
5. A per-user in-flight slot is free (429). The job holds it until it ends.

The persona is not loaded, so the route takes no BYOC card.

Then the job row is inserted as `pending`, the job is spawned, and the route
answers `202 { "job_id": "…", "status": "pending" }`.

A date's session is accepted, ended or not: the job writes nothing to it.
Each request is a new job; there is no idempotency key.

### 5.2 `GET /v2/comp/session/{session_id}/message/{message_id}/video/compose/{job_id}`

Same ownership checks; 404 when the job is not that message's.

```json
{ "job_id": "…", "status": "ok", "prompt": "<base64>",
  "created_at": "…", "finished_at": "…" }
```

- `status`: `pending`, `ok` or `failed`.
- `prompt`, on `ok`: Base64 (STANDARD) of the UTF-8 prompt, the encoding the
  image routes use for a composed prompt.
- `error`, on `failed`: one short string. A row stored as `exhausted` reads
  `failed` with its `last_failure` tag, the coarse tag the image audit rows
  carry. The typed failures stay in the row for the operator; the caller's
  choice is only whether to ask again.
- A `pending` job older than the chain could take (every attempt's
  `timeout_secs`, plus a minute) reads `failed` with `error: "abandoned"`:
  the engine stopped while it ran. The row is not rewritten; the reading is
  derived.

## 6. The job

A detached task. It never touches the session.

The user message's text, sections in this order:

| Section | Body |
|---|---|
| `[此刻状态]` | `inputs.current_state` of the picture's audit row |
| `[亲密]` | `inputs.intimacy` of the picture's audit row |
| `[她随图说的话]` | the image row's own text, which a text-and-picture turn stores on that row |
| `[配文]` | the picture's caption |
| `[对方想看到的]` | `content` |
| `[画面]` | the picture's subject, `metadata.image.prompt`; only on a request without `image_url` |

A section with nothing to say is left out. With every section left out the
text is `（无）` and the model works from the picture alone.

`[此刻状态]` and `[亲密]` are the scene as the picture's composer read it.
`metadata.image.compose_event_id` names the picture's `chat_images_events`
row, and `inputs` is what that composer call was given. A picture with no
audit row, or whose row lacks the key, has neither section.

With `image_url` the message is a block array, the text then the image, as
the vision stage builds it. Without it the same task is called as a plain
text request.

The answer is JSON `{"prompt": "…"}`, read as the image composer reads its
own: an answer that is not JSON is taken whole as the prompt, and an empty
answer or an empty `prompt` is a content failure that moves the chain to the
next model. The stored and returned prompt is the model's, verbatim: the
engine adds no appearance or style text, the reference picture carries those.

The call is recorded through `record_generation` under the task name. The
vision request type gains a task name so the provider body rules match this
task.

## 7. Storage

Migration `0095`:

```sql
CREATE TABLE engine.chat_video_events (
    id uuid DEFAULT gen_random_uuid() PRIMARY KEY,
    message_id uuid NOT NULL REFERENCES engine.chat_messages(id) ON DELETE CASCADE,
    status text NOT NULL CHECK (status IN ('pending', 'ok', 'exhausted')),
    inputs jsonb NOT NULL,
    prompt text,
    generation_id text REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL,
    attempts smallint NOT NULL DEFAULT 0,
    last_failure text,
    llm_attempts jsonb,
    gateway_errors jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz
);
CREATE INDEX idx_chat_video_events_message ON engine.chat_video_events (message_id);
CREATE INDEX idx_chat_video_events_generation ON engine.chat_video_events (generation_id);
```

- The row is the job and its audit. `id` is the job id.
- It belongs to the image message: `message_id` is not null and cascades.
  Session, instance and user follow from the message, so the row stores none
  of them.
- `inputs` holds the payload's sections and `image_attached`. The URL is not
  stored.
- `last_failure` is the coarse tag `chat_images_events.last_failure` holds.
- The Supabase lockdown and RLS of `0092` apply.
- Both writes, the insert and the close, run under the session-live guard,
  and the close takes only a `pending` row of the session it locked. A user
  erasure keeps the row and blanks `inputs`, `prompt` and `last_failure`.

## 8. Approaches

Where the result lands:

1. **A job row, read by polling.** Picked. Failures are recorded, repeated
   requests for one picture do not overwrite each other, and nothing enters
   the chat.
2. Write the prompt onto the image message's metadata and let the client
   read history. No table and no second route; a repeat overwrites, and a
   failure leaves nothing.
3. Persist a video turn, as the image-edit route persists an image turn. She
   would know she sent a video; history gains a message shape and the
   reply prompt a new kind of row.

What it reads:

1. **Only what the picture cannot show.** Picked. The event under way and
   who leads, from the picture's own audit row; what she said with the
   picture; what the user asks for. The output stays a short instruction, and
   no new storage is needed.
2. The whole scene of the picture's moment and the conversation that led to
   it. The picture was composed from exactly those, so they restate it and
   invite a prompt that describes it.
3. The live scene state, or the conversation after the picture. Right only
   while nothing has happened since.

How the job runs:

1. **A spawned task and the row.** Picked. A restart loses the job, the read
   says so, and the caller asks again.
2. A durable queue with claims, as chat turns have. Survives a restart, for a
   request the caller can simply repeat.

## 9. Left to the builder

- The route module and DTO names; the store module for the table.
- How the vision request type carries the task name without changing the
  `chat_vision` body.
- The exact bound for an abandoned job, from the resolved chain.
- Tests: the route's checks in order, the payload with and without each
  optional section, a picture with no audit row, a request without `image_url` carrying
  `[画面]`, the block array with an image and the plain request
  without, the three stored statuses and the derived `abandoned`, the cascade
  on a deleted message.

## 10. Sequencing

One code PR with this spec and migration `0095`. Docs (API, configuration,
the 2.10.1 migration note) go in the release's docs PR. A web issue covers
calling the two routes.
