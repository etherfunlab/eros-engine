# API reference

[English](api-reference.md) · [中文](api-reference.zh.md)

A live, browsable reference is at **`/docs`** on any running instance (Scalar UI generated from utoipa annotations).

This page is a hand-written summary of the endpoints worth knowing. The Scalar UI is the authoritative spec.

## Authentication

Every `/comp/*` and `/bff/v1/*` endpoint requires `Authorization: Bearer <Supabase JWT>`. The token's `alg` header selects the validator: asymmetric signatures (ES256/RS256/EdDSA) are checked against the project's JWKS, resolved from `SUPABASE_JWKS_URL` or derived from `SUPABASE_URL` — this is the default for Supabase projects since the 2025 JWT Signing Keys rollout. Legacy HS256 against a shared `SUPABASE_JWT_SECRET` is still accepted for deployments that have not migrated; at least one of the two sources must be configured or the server fails to boot. The `sub` claim must be a UUID; that becomes the user_id for the request.

When the deployment sets `CALLER_SECRET`, every bearer-authenticated endpoint also requires `x-caller-secret: <one of its secrets>`. It is checked before the bearer: a missing or wrong value is `403` with `code: caller_forbidden` in the coded body, whether or not a token was sent. `/healthz`, `/docs` and `/svc/v1/*` never require it. See [Deploying](deploying.md).

`/healthz` and `/docs` are public. `/svc/v1/*` is a third class: admitted by a shared secret header, never by a bearer token — see [Service endpoints](#service-endpoints).

## Public endpoints

### `GET /healthz`

Liveness. No auth.

```bash
curl http://localhost:8080/healthz
```

```json
{
  "status": "ok",
  "service": "eros-engine",
  "version": "1.0.x",
  "timestamp": "2026-05-05T19:06:05.309302232+00:00"
}
```

`version` is the running build's crate version (compiled in from `CARGO_PKG_VERSION`), so it tracks the deployed release.

## Chat lifecycle

### `POST /comp/chat/start`

Open a new chat session against a persona genome. The server creates a `persona_instance` for `(genome_id, jwt_user_id)` if it doesn't already exist, then a `chat_session` referencing that instance.

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"genome_id":"11d6a45a-1fd9-4fe6-a943-3f049035eb68"}' \
  http://localhost:8080/comp/chat/start
```

```json
{
  "session_id": "5f7e…",
  "instance_id": "…",
  "persona_name": "Aria",
  "is_new": true
}
```

`is_new=false` if you call `/start` again with the same `genome_id` for the same user — the engine resumes the existing session rather than creating a duplicate.

Optional `channel` field: `"text"` (default) or `"voice"`. Start/resume is
channel-scoped — a voice-channel start never resumes a text session (and
vice versa). Voice clients must obtain their session here with
`"channel": "voice"` before calling the voice turn endpoint.

Optional `force_new` field: when `true`, skip resume entirely and always
create a fresh session (`is_new: true`), even if a resumable one exists for
this user × instance × channel. Default `false`/omitted keeps the normal
resume-or-create behavior. Recommended for voice calls — start every call
with `{"channel": "voice", "force_new": true}` so each call gets its own
session instead of continuing a previous one. `POST /comp/chat/start` has no
built-in rate limit, so deployments that expose `force_new` may want
request-level rate limiting downstream.

Optional `instance_id` field: an explicit `persona_instance` id. When absent,
the server picks (or auto-creates) the user's instance for the supplied
`genome_id`; `genome_id` is required only when `instance_id` is absent.
`instance_id` may name a bring-your-own-character instance (see
[byoc.md](byoc.md)): the session opens with no card and no caller secret, and
`persona_name` is `null` because only the card holds the name. The field is
always present in the response; it is a string for a genome instance.

Optional `is_demo` field: marks the new session as a demo. Persisted to the
session's `metadata.is_demo` and read by the affinity pipeline to multiply
positive judge scores by `AFFINITY_DEMO_BOOST` (default `1.4`), so meters
move visibly within a demo's turn budget. Ignored when resuming an existing
session.

### `POST /comp/chat/{session_id}/message/stream`

Streaming chat turn. Returns `text/event-stream` with the
`meta → delta* → done → final` state machine described in the
[SSE streaming chat 0.2 design spec](superpowers/specs/2026-05-19-sse-streaming-chat-0.2-design.md).

The body **must** include `client_msg_id` (26..36 ASCII-printable chars,
any UUID or ULID). Replays of the same `(session_id, client_msg_id)`
reconstruct the original frames from the database without re-calling
OpenRouter; the key never expires.

```bash
curl -N -X POST \
  -H "Authorization: Bearer $JWT" \
  -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{"content":"hi","client_msg_id":"01J3333333333333333333333A"}' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

Sample frames (one JSON object per `data:` line):

```text
data: {"type":"meta","message_id":"01J...","action_type":"reply","model":"x-ai/grok-4.20"}

data: {"type":"delta","message_id":"01J...","content":"你好"}

data: {"type":"done","message_id":"01J...","truncated":false,"usage":{"prompt_tokens":12,"completion_tokens":4,"total_tokens":16},"generation_id":"gen-abc"}

data: {"type":"final","filtered":false,"prompt_injected":null,"tier":null,"retries_chat":0,"retries_filter":0}
```

The generation is detached from the connection: if the client disconnects mid-turn, the reply still completes and persists to history (pick it up via history or Supabase Realtime), and a turn that fails after disconnect usually leaves a `system_error` row (exceptions under **A failed turn in history** below). Stream turns are recorded in the same queue table as the async endpoint (single attempt, no background retry).

Frame fields worth noting:

- **`meta`** — `message_id`, `action_type`, `model` (the configured id of the hop that answers, or its display name; may be omitted), `continues_from` (optional — the previous message id when this turn continues a retry chain), and `image_withheld` (`true` when the turn was ruled to have a picture and the request had no `image` block, omitted otherwise; see [a withheld picture](#a-withheld-picture)). `action_type` is one of `reply` | `ghost` | `reply_image` | `reply_text_image` | `product_qa` (a plain-text reply is reported as `reply`, not `reply_text` — there is no `reply_text` on the wire). `product_qa` marks an out-of-character product answer; it is sent only when a turn answered before v3.4 is replayed, and such a row is excluded from companion context/memory. Clients must tolerate unknown `action_type` values (new ones may be added without a major-version bump).
- **`done`** — `truncated`, `usage` (after `OPENROUTER_USAGE_HIDDEN_KEYS` filtering; always present — `null` when not applicable), `generation_id` (OpenRouter id; always present — `null` when not applicable), and `ghost_fallback` (bool; omitted when `false`). `ghost_fallback: true` marks a reply that resolved empty and was delivered as a silent fallback — this is **not** an `action_type=ghost` turn, and it leaves the ghost counters untouched. The cause is recorded on the persisted row's `metadata.fallback_reason`. A turn that promises a photo (`action_type=reply_text_image`) is exempt: an empty text half is an image-only reply, not silence, so it reports `ghost_fallback: false`, carries no `fallback_reason`, and the trailing `image_request` still fires.
- **`final`** — turn summary: `filtered` (bool — was the reply output-filtered), `prompt_injected` (array of the trait tags that injected this turn, or `null`), `tier` (echo of the request `tier`, or `null`), `retries_chat` (zero-based index of the chat attempt that succeeded), `retries_filter` (index of the filter-model attempt that served), and — since v1.4.0 — `llm_attempts` / `gateway_errors` (both **omitted when empty**; see below).
- **`speaker_session_id`** (on `meta`, group turns only) — the member session that speaks this message; omitted on 1:1 turns, so 1:1 frames are unchanged.
- **`cast`**, **`speaker_error`** — group turns only; see [group-chat.md](group-chat.md#one-turn). A 1:1 stream never emits them.
- **`reasoning`** — `content`: a piece of the PDE judge's reasoning text (`{"type":"reasoning","content":"…"}`). Zero or more, sent first, ahead of `action_response`, `body_state` and the first `meta`. They appear only on a turn that asks the judge, and only when its model returns reasoning. The judge is asked about an action no rule or roll settled, and about a picture on an ordinary turn that can have one. A body rule can turn reasoning on, and `reasoning = { enabled = false }` or `{ exclude = true }` turns it off (see [model-config.md](model-config.md)). When the judge returns none, the 1:1 frame sequence is unchanged. The content is display-only and decides nothing; whether to show it in full, collapsed or as a "thinking" indicator is the client's choice. When the judge falls back to another model, that model's reasoning keeps appending; no reset frame is sent. A group turn's director streams the same frame before `cast`. The judge's and the director's frames carry no `message_id`.
- **`reasoning` with `message_id`** — the reply's own reasoning: `{"type":"reasoning","message_id":"01K…","content":"…"}`, where `message_id` is that reply's, as on its `meta` and `delta`. It appears whenever the chat model returns reasoning (a body rule controls it, per tone if wanted; see [model-config.md](model-config.md)). A reply's reasoning normally comes before its first `delta`: after its `meta`, or ahead of it on a turn whose output filter holds the reply text until generation ends. A provider that sends reasoning after text still has it forwarded. When an attempt fails and the chain falls back, the next attempt's frames carry the next attempt's `message_id`; an attempt that fails before its `meta` leaves reasoning under an id no other frame names, so a client drops reasoning still pending when `final` arrives. Display only, not stored, not re-sent on a replay.
- **`action_response`** — on a turn that carries an `action` only: `user_message_id` and `response` (`"accept"` | `"refuse"`). Sent once, before the first `meta`, and re-sent on an idempotent replay (`reasoning` frames are not persisted and are not re-sent). Clients must tolerate frame types they do not know. A turn that then ends in `error` did not take effect, and history carries no `response` for it.
- **`sources`** — `message_id` and `sources`, the web pages found for that message, each `{title, url}`. Only on a turn sent with [`web_search`](#web-search) whose reply searched. Sent once, right before that message's `done`, and re-sent on an idempotent replay.
- **`body_state`** — the persona's state this turn's reply was written with: `user_message_id`; `effects`, the accepted gives still at work, newest first, each `{item, name?, quantity, level, phase, step, steps}` (`level` 1–4, `phase` `rising` | `peak` | `fading`, `step` of `steps`), `[]` when none; and `needs`, her needs and feelings as ten keys, each `low` | `mid` | `high`: the four needs `social`, `emotional`, `outing` and `indulgence`, which rest at `mid` (`indulgence` at `high` for a persona with a habit), and the six feelings `anxiety`, `dejection`, `irritability`, `fear`, `elation` and `play`, which rest at `low`; `null` when her state is not known (it is kept only on a deployment with a [judge prompt](model-config.md#her-needs-and-feelings), from her first turn on; see [life-events-needs.md](life-events-needs.md)). Sent once, when effects are at work or her state is known, after `action_response` (if any) and before the first `meta`, and re-sent on an idempotent replay (a replay reads the stored row, which holds this message's label once it is applied, so its levels can differ from the ones the reply was written with). On a deployment with a judge prompt, every 1:1 turn that gets past the offline and goodwill ghosts carries it, whether or not the judge was asked, also when no effect is at work and every level is at rest. A turn ghosted while she is offline, or on goodwill, carries none.

**A failed turn in history.** A turn that ends in `error` did not take effect: affinity did not move, and an action turn's user row carries no `response`. It usually also leaves a `system_error` notice whose `user_message_id` names that user row. It leaves none when a failed reply attempt was already saved before the turn failed: the reply chain ran out with no fallback phrase to serve (none is configured, or the chain is BYOK-only, see [byok.md](byok.md)), or the turn timed out after a hop had already failed. The queue row then settles `done`, and history keeps each failed attempt's assistant row: empty, or the partial text it streamed. An async turn runs the same pipeline but gets up to `CHAT_QUEUE_MAX_ATTEMPTS` attempts: one that fails before any reply attempt was saved is retried, and only its last attempt is settled as above. One that fails after a reply attempt was saved is not retried.

**Filtered turns stream too.** A tier set to `output_filter = "inline"` is an
ordinary streamed turn: the reply model softens its own reply and nothing is
rewritten. When the rewriting `output_filter` arms for
a turn (see [model-config.md](model-config.md)), the rewrite reaches the
client as ordinary `delta` frames, not as one block at the end — the engine
holds back the first 120 characters of the filter model's output long enough
to validate them, then streams the rest as it arrives. If an attempt fails
after it has already emitted text, the turn supersedes that bubble instead of
continuing it:

```text
data: {"type":"done","message_id":"01J...","truncated":true,"usage":null,"generation_id":null}

data: {"type":"meta","message_id":"01K...","action_type":"reply"}
```

— followed by a fresh `delta*` → `done` for the next attempt: either the next
filter model, or, if the chain exhausts, the fail-open original. `continues_from`
is absent here — unlike the retry-chain case above, the superseded partial was
never persisted, so there is no row to continue from. The superseded bubble
itself never appears in history on reload; only the reply that finally serves
does. `final.filtered` is `true` whenever the client received any rewritten
text this turn, including a bubble that was later superseded and fell open to
the original.

**`final.llm_attempts` / `final.gateway_errors` — the non-fatal failure
channel.** Every LLM attempt that failed this turn, across the seven chains
whose failure changes what you received: the chat model chain, the input
filter, the output filter, the PDE judge, the
[scene director](model-config.md#taskspde_scene--the-scene-director-opt-in),
the image prompt composer, and the
[wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in). Both
keys are omitted entirely when there were none, so a clean turn is byte-identical
to what you receive today. The element shapes are documented in
[llm-audit.md](llm-audit.md#failed-attempts-llm_attempts--gateway_errors) — the
frame serialises the identical structures the audit columns hold.

```text
data: {"type":"final","filtered":false,"prompt_injected":null,"tier":null,"retries_chat":1,"retries_filter":0,"llm_attempts":[{"task":"chat_companion","model":"x-ai/grok-4.20","http_status":529,"provider_code":"529","message":"code=529: Overloaded"}]}
```

> **Do not render these as an error.** A turn carrying them may have been served
> perfectly normally — the example above is a turn whose primary model returned
> `529` and whose fallback answered, which the user experienced as an ordinary
> reply. They exist so a consumer can alert and account without the reader
> seeing anything.

Three cases carry them: a **recovered** turn (a later hop served — the reply is
real and complete); a **pseudo-ghost** turn (the whole chain exhausted and a
canned phrase was served as a normal reply, `metadata.fallback_reason =
"stream_failure"` on the persisted row — to the end user this looks like an
ordinary short reply, and this frame is the only signal that it is not); and a
**garble-repaired** turn (`metadata.fallback_reason = "garble_repaired"`, the
reply salvaged from a garbled hop). `chat_vision` and affinity-eval failures
never ride this frame by design — both are fail-open and land in their own audit
tables. A **replayed** turn emits `final` with both lists empty, the same way it
recomputes `retries_chat` / `tier` / `prompt_injected` rather than reading them
off the row; query `engine.chat_messages` for a replayed turn's failures.

Concurrent active streams per user are capped at 3. The keep-alive heartbeat
(`: ping`) is emitted every 15 s so reverse-proxies don't time out the
idle connection.

Pre-stream errors (HTTP 4xx/5xx before the first SSE byte) carry a JSON
body with `code`, `message`, `user_message` and — for
`409 duplicate_in_progress` / `409 duplicate_failed` — an
`original_user_message_id`. `duplicate_in_progress` means the same
`(session_id, client_msg_id)` is still generating (back off and re-POST);
`duplicate_failed` means that turn terminally failed and a same-id retry can
never succeed — send a fresh `client_msg_id`. See the
[spec](superpowers/specs/2026-05-19-sse-streaming-chat-0.2-design.md#13-pre-stream-errors-http-status-json-body)
for the full code table.

**This endpoint is text-channel only.** A `session_id` belonging to a
voice-channel or group session is rejected with `409 wrong_channel` before any
row is persisted — it writes text-channel messages, and letting them land in a
voice conversation would interleave both channels in one transcript. Voice turns go
to [`POST /comp/voice/{session_id}/turn/stream`](#post-compvoicesession_idturnstream)
instead, and group turns to [`POST /v2/comp/group/{group_id}/message/stream`](#group-chat).
The gate mirrors the voice endpoint's, so the two channels are
symmetric: neither endpoint will write into the other's sessions.

**Dates and the send routes.** This route and the async route also take a
date's sub-session (`channel = 'activity'`) while the date runs: that is where
the date's turns go. While a date of the persona runs, her 1:1 text sessions
take nothing. These refusals come before anything is written:

| Status | Code | When |
|---|---|---|
| 409 | `activity_in_progress` | a date of the persona is under way and the session is one of her 1:1 text sessions; or a `date` action is sent while a date runs, to its sub-session included |
| 409 | `activity_ended` | the session is a date's sub-session and the date has ended |
| 409 | `activity_settling` | a date of the persona has ended and another request is settling it; send again shortly |
| 409 | `choice_pending` | a `date` action while any session of the persona holds a pending, unexpired life choice |
| 400 | `byoc_unsupported` | a `date` action on a BYOC instance's session |

A date that has ended and is not settled yet is settled by the next send to one
of the persona's 1:1 text sessions, before that turn starts; the send waits for
one judge call. A send under a `client_msg_id` the session already holds is a
retry and is answered from what is stored, whatever the date's state. See
[activities.md](activities.md).

Once the first SSE byte has been written, terminal failures arrive as an
in-band `error` frame and the stream closes; the HTTP response has already
committed `200 OK`.

**`error` frame fields.** `code`, `retryable`, `message`, `user_message`, plus —
since v1.4.0 — `upstream_status` and `provider_code`, both omitted when absent.

```text
data: {"type":"error","code":"rate_limited","retryable":true,"message":"…","user_message":"…","upstream_status":429,"provider_code":"429"}
```

`upstream_status` is the provider's own HTTP status, verbatim, and appears only
when the provider actually answered. A gateway-layer failure (timeout, transport
drop, decode failure) has no status the provider returned, so both fields are
absent there. `provider_code` is the provider's own error code when its body
carried one.

`code` is derived from the failure rather than hardcoded, which brings two values
alive that were declared and **never constructed** before v1.4.0:

| Failure | `code` |
|---|---|
| Provider answered `429` | `rate_limited` **(new)** |
| Provider answered any other status | `upstream_unavailable` |
| Gateway `open_timeout` / `total_timeout` / `idle_timeout` | `timeout` **(new)** |
| Gateway `config` (local misconfiguration) | `internal` |
| Gateway `transport` / `decode` / `chain_exhausted` | `upstream_unavailable` |
| Whole-turn generation budget exceeded (`CHAT_QUEUE_GEN_TIMEOUT_SECS`) | `generation_timeout` **(new)** |

Add arms for `rate_limited`, `timeout`, and `generation_timeout`; all three
carry `retryable: true`, so a default arm that reports a permanent failure is
now wrong. `generation_timeout` is distinct from `timeout`: `timeout` is a
single upstream call's own gateway-level deadline, while `generation_timeout`
is the detached stream task's whole-turn wall-clock budget expiring — it can
fire even when every individual upstream call so far succeeded, just
cumulatively too slowly.

**Optional: tier selection.** The body may include a `tier` string —
type `String`, regex `^[a-z0-9_]{1,32}$` (returns `400` if malformed).
Selects the per-tier model and `allow_traits` from `model_config.toml`
(`[tasks.chat_companion.tiers.<tier>]`). An unknown or absent tier falls
back to the task default block (a warn is logged). Example:

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "tier": "gold"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**Optional: per-request prompt traits.** The body may include a
`prompt_traits` array — see [prompt-traits.md](prompt-traits.md). Example:

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "prompt_traits": [
          {"tag": "nsfw_boost", "text": "<your injection text here>"}
        ]
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

Limits: ≤ 8 entries, `tag` matches `[a-z0-9_]{1,32}`, `text` ≤ 2000 chars
(non-blank). Violations return `400 BadRequest` as a pre-stream error.

**Optional: memory injection scope.** The body may include a `memory_scope`
string to control which memory layers are injected into the prompt. Accepted
values:

| Value | Injected |
|-------|----------|
| `full` | Views of every category + shared memory + relationship memory |
| `neutral_and_relationship` | Neutral views + shared memory + relationship memory **(default)** |
| `relationship_only` | Relationship memory only; no views, no shared memory |
| `neutral_only` | Neutral views only |
| `insights_only` | Views of every category only |
| `none` | No memory injection but the limits |

- **Views** are how the user regards people and things. The neutral ones are `values`, `life`, `friendship`, `world` and `taste`; `love` and `kink` need `full` or `insights_only` ([Insights](insights.md#chat-prompt)).
- **Shared memory** is what the relationship scan drew from the user's talk with any of their personas and filed in the shared layer, recalled by similarity. What it labels as their situation or health is private, as memory, to the persona who heard it. [The label alone decides](memory-layers.md#dreaming), and [the world system](memory-layers.md#who-else-reads-the-shared-layer) can still carry something of it to the others.
- **Relationship memory** is this persona's own: recalled lines of the user plus, on 1:1 prompts, what the user told her about their situation, the relationship's arc, latest episodes, nearest journal moments and anniversary lines ([Memory layers](memory-layers.md#relationship_memories)).
- **The [limits](memory-layers.md#limits)** the user stated are injected under every value, `none` included.

`memory_scope` is a ceiling. Within it, the relationship's affinity narrows what is injected: `love` and `kink` views need a tier on the chemistry line, and how many shared memories and lines of the user are recalled grows with the higher tier. A new relationship gets the views that have no affinity gate (where a deployment sets [the sources a view needs](insights.md#chat-prompt), only those that have enough of them, each line shown by chance), the user's limits, what the user told this persona about their situation, and one line of the user's; it recalls no shared memory. The limits, the situation lines, the arc, the episodes and the journal are not gated: they render at every tier. See [Memory layers → Affinity gate](memory-layers.md#affinity-gate).

> **Important (#40 mitigation):** The default `neutral_and_relationship` is
> intentionally narrower than the pre-#40 behavior (which injected everything).
> Omitting `memory_scope` is **not** equivalent to the old behavior — it
> applies the narrowed default. Use `full` explicitly if you need the
> full-injection behavior.

**Optional: affinity injection scope.** The body may include an
`affinity_scope` value to control which of the six affinity axes are injected
into the prompt. Accepted values:

- Named presets: `"bond"` **(default)** — warmth + intimacy + tension;
  `"chemistry"` — trust + intrigue + patience; `"bond_and_chemistry"` / `"full"` — all six axes; `"none"` — no affinity injection.
- Axis array: any subset of `["warmth", "trust", "intrigue", "intimacy", "patience", "tension"]`.

> **Important (#40 mitigation):** The default `bond` (3 axes) is intentionally
> narrower than the pre-#40 behavior (which injected all six axes). Omitting
> `affinity_scope` is **not** equivalent to the old behavior. Use
> `"bond_and_chemistry"` or `"full"` explicitly if you need all axes.

> **Since 1.3.0 the field does not steer scoring.** The 3.1 write-side
> steering (1.2.1) is retired: `affinity_scope` gates prompt injection and
> `length_score` and has no effect on scoring. The `affinity_scope` a turn
> records also decides whether the pair can be asked a romantic life choice
> ([romantic compatibility](#post-v2compsessionsession_idlife-choiceschoice_id)).
> See [Affinity model → Scope steering: retired](affinity-model.md#affinityrs-vs-scopers).

Example using both fields:

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "memory_scope": "full",
        "affinity_scope": "bond_and_chemistry"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**Optional: quote.** The body may include `reply_to_message_id` — the UUID of a
`chat_messages` row in this session that this turn replies to. When it
resolves, the quoted line is rendered into the reply prompt as a `[quote]`
block (its text, whether the persona or the user said it, and how long ago),
and the anchor is recorded on the persisted user row's
`metadata.reply_to_message_id`, from which both history routes echo it back.

**A quote points at one line; it does not rewind the conversation.** The
history window is the same newest-N with or without it, so quoting something
from last week costs the model nothing that was said since. A
present-but-unresolvable id (unknown, or belonging to another session) does not
fail the request and does not change the context either: the turn simply runs
without a `[quote]` block, and the row's `metadata.reply_to_error` is set to
`"not_found"`.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "wait, about that earlier plan",
        "client_msg_id": "01J3333333333333333333333A",
        "reply_to_message_id": "3cc06c53-9d2e-4f8a-b3c1-0a1b2c3d4e5f"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**Optional: user locale.** Three optional strings tell the engine where the
user is. The prompt reads them from the turn alone; send them on every turn.
(The relationship scan keeps the last valid `user_timezone` a text turn
carried, to date its transcript and journal; see
[Memory layers → Relationship memory](memory-layers.md#relationship-memory).)

- `user_timezone` — IANA timezone (`Asia/Taipei`). The prompt's `[now]` clock
  uses the persona's own `art_metadata.timezone` first, then this, then
  `Asia/Singapore`. It also dates the user-side holiday line: holidays on the
  user's local date and the six days after it
  (`对方那边今天是平安夜；明天是Christmas Day。`), stated as facts, and the
  relationship's anniversary lines (`今天是你们认识满 3 个月的日子。`),
  which render only with it. The persona's birthday line (`3 天后是你的生日。`) is dated on the same
  persona clock as `[now]`.
- `user_country` — ISO 3166-1 alpha-2 (`TW`), as the client received it. Absent
  ⇒ derived from `user_timezone`. Unknown ⇒ no public holidays.
- `user_region` — ISO 3166-2 subdivision without the country prefix (`CA`,
  `ENG`). Read only beside `user_country`. Unknown ⇒ national holidays.

Invalid values never fail the turn: an unparseable timezone is treated as
absent. The raw values are recorded on the user row's metadata.

**Optional: user language.** `user_language` is the language the user reads, as a
BCP 47 tag: `ja`, `pt-BR`, `zh-Hant`. For Chinese name the script, `zh-Hans` or
`zh-Hant`; a bare `zh` leaves it to the model. The [World Town](world-system.md#the-users-clock-and-language)
writes its posts and comments in it. Without it on any of the user's 20 newest
messages, the engine detects the language of what they write. The chat prompt does
not read it: a character answers in the language she is spoken to. A value that is
not a language, with a script and a region at most, is treated as absent and
never fails the turn; a valid one is recorded on the user row's metadata.
The async endpoint and the group send take the same field.

**Optional: user gender.** `user_gender` is the user's gender, `"male"` or
`"female"`. Only the image composer reads it: when one of the events under way
is something she does with the user (`traveling_together`, `on_a_date` or any
`…_together` kind, the one an accepted together action places this turn
included), or the [cooldown](life-events-needs.md#the-cooldown-of-a-together-action) of an outdoor, thrill or passion kind or of
a free dive is running, the composer is told it, so a picture that shows the user draws them
as that gender (see
[model-config.md](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns));
in a 1:1 picture of a `sex_together` that names no `active`, it also decides who leads
([the passion group](life-events-needs.md#the-passion-group)).
The judge, the reply prompt, romance compatibility and every gate ignore it. Any
other value, a non-string included, reads as absent and never fails the turn.
The async endpoint takes it too; image edit does not. It is kept in the turn's
queue row (`chat_turn_queue.params`), so a turn run from the queue or revived
after a deploy draws as asked, and in the composer's audit `inputs` as
`partner_gender`; it is not recorded on the user row.

<a id="web-search"></a>
**Optional: web search.** `web_search: true` lets this turn's reply look something up on
the web. Default `false`. The model decides whether the message needs a search: a
question about last night's game gets one, small talk does not. A turn that searches
takes longer to its first `delta` and costs more, one search charge on top of the tokens.

```json
{ "content": "昨晚的决赛谁赢了", "client_msg_id": "01J…", "web_search": true }
```

The switch asks, it does not promise: the reply searches when the model and provider that
answer have a [search configured](model-config.md#web-search), and is written without one
otherwise. It never fails the turn. It has no effect on a [BYOK](byok.md) reply, or with a
persona whose world has no internet, such as a fantasy one. The async endpoint takes it
too, and a burst answered as one takes the newest message's. The group, voice and image
edit routes do not.

The pages found, `[{"title": "…", "url": "https://…"}]`, come as the `sources` frame and as
`sources` on the reply's history entry, where an async client reads them. She does not read
out links or name sources; showing them is the client's choice. They are what the search
returned, not a claim that the reply used each. URLs are always `http` or `https`; a title is
the page's own text, to be rendered as plain text. The text of the pages is not stored.

Holidays come from three sources: the thirteen Chinese lunisolar festivals
(`tyme4rs`, every user), the country's public holidays (`py-holidays-rs`,
in-lieu days off and political days — national, founding, war, revolution
and remembrance days, elections — dropped), and four fixed dates — 02-14 情人节
and 12-24 平安夜 for everyone, plus 01-01 新年快乐 and 12-25
`Season's Greetings` when none of that day's names contains `New Year` /
`Christmas`. The async endpoint and image edit accept the same three fields.

**Optional: OpenRouter audit passthrough.** The body may include an
`audit` object that rides directly to OpenRouter as wire-level `user` /
`session_id` / `metadata` — see [llm-audit.md](llm-audit.md). Example:

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "audit": {
          "user": "u_<hash>",
          "session_id": "conv_xyz",
          "metadata": { "feature": "chat", "plan": "pro" }
        }
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

Caps: `audit.user` and `audit.session_id` ≤ 256 chars; `audit.metadata`
≤ 16 keys, key matches `[A-Za-z0-9_.-]{1,64}`, value is a string ≤ 512
chars. Violations return `400 BadRequest` as a pre-stream error.

**Optional: action.** The body may include `action` — something the user does to
the persona besides talking. The persona accepts it or not; a refusal costs the
relationship up to one tier on each line the action touches, less at high goodwill and, on chemistry, at a high bond tier (`give`, `gift`, the thrill together actions, `scuba_dive_together`, `surf_together`, `windsurf_together`, the bathing actions `shower_together`, `bath_together`, `hot_spring_together` and `sauna_together`, an `ask_wear` of `topless`
and the outdoor `jog_together`, `hike_together`, `fish_together`, `cycle_together`,
`ride_horse_together`, `camp_together`, `farm_together` and `catch_fish_together` → bond; `hike_naked_together`,
`ride_horse_naked_together`, `catch_fish_naked_together` and a `sex_together` with a `name` → bond and chemistry; every other
physical or custom action → chemistry), and a refused `tip`, `bluff`, `threaten`, `trick`, `challenge`, `bet`, `play_mahjong`, `play_poker`, `challenge_cooking`, `propose` or `break_up` costs nothing, as does a together action her world rules out, her period refuses, or the vehicle she is on or a `temp_work` that holds the front rules out ([a together action while she rides](life-events-needs.md#on-the-move), [the middle ground](life-events-needs.md#the-middle-ground)), and, in
`unclothed`, an `ask_wear`, `strip`, `ask_strip` or `gift` of clothing, in `no_firearms` a `give`
of `gun`, in `atlantis` a `give` of `knife` or `gun`, and in `no_underwear`, `no_outerwear` or
`leaf_clothes` an `ask_wear` of a style the world rules out (see
[affinity-model.md](affinity-model.md#refused-actions)). The stored answer also
moves the user's [fame](affinity-model.md#fame), one value shared by all their
relationships: every refusal costs `0.01`, whatever it costs the lines, and an
accept adds `0.01` to `0.03` by the action; `tip` and `break_up` move it neither
way.

| `type` | fields |
|---|---|
| `give` | `item`: one of the categories below (required); `name`: optional, 1–32 chars; `quantity`: optional, 1–99, default 1 |
| `kiss`, `hug`, `touch`, `lick`, `french_kiss`, `hug_from_behind`, `tease`, `pat`, `wink`, `blink`, `ask_massage`, `photo`, `strip`, `ask_strip`, `shower_together`, `bath_together`, `body_wash_together`, `hot_tub_together`, `sauna_together`, `toilet_together`, `smoke_together`, `fall_asleep_together`, `walk_together`, `smoke_weed_together`, `jog_together`, `yoga_together`, `stargaze_together`, `ride_horse_together`, `streak_together`, `drink_together`, `hot_spring_together`, `fight_together`, `workout_together`, `swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `cycle_together`, `hike_together`, `ski_together`, `adventure_together`, `play_with_fire_together`, `sing_together`, `free_dive_together`, `commit_crime_together`, `fish_together`, `ride_horse_naked_together`, `yoga_naked_together`, `hike_naked_together`, `hot_spring_naked_together`, `massage_together`, `massage_naked_together`, `disco_together`, `rock_climb_together`, `mushroom_together`, `sunbathe_together`, `view_house_together`, `hotpot_together`, `high_speed_rail_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`, `cook_together`, `spar_together`, `buy_car_together`, `camp_together`, `bbq_together`, `hunt_together`, `farm_together`, `catch_fish_together`, `catch_fish_naked_together`, `seafood_together`, `internet_cafe_together` | none |
| every together action and `ask_wear`, besides their own fields | `fkk`: optional, `true` \| `false`; a `422` on any other action (below) |
| `ask_dancing`, `dance_together`, `dance_naked_together` | both optional: `style`, which dance: one of `ballroom`, `courtly`, `sexy`, `tiktok`, `house`, `hiphop`, `flamenco`, `oriental`, `indian`, `arabic`, `ballet`, `jazz`, `latin`, `tango`, `cossack`, `austronesian`, `indigenous`, `african`, `kpop`, `pole`, `folk`, `contemporary`, `geisha`, `disco`, `street`, `breaking`, `popping`, `locking`, `waacking`, `voguing`, `krump`, `shuffle`, `hula`, `turkish`, `taike`, `belly`, or `custom`; `name`: the dance in the user's own words, 1–32 chars after trimming, required with `style: "custom"` and refused with any other style or none |
| `ask_wear` | both optional: `style`, which outfit: one of `home`, `casual`, `sportswear`, `work_uniform`, `underwear`, `lingerie`, `swimsuit`, `formal`, `gown`, `military`, `favorite`, `folk`, `summer`, `winter`, `maid`, `kimono`, `qipao`, `hawaiian`, `towel`, `bathrobe`, `topless`, `pajamas`, `sexy_pajamas`, `hanfu`, `court_dress`, `yuppie`, `gentleman`, `jk_uniform`, `jersey`, `yukata`, `leaves`, `leaf`, `foam`, `ninja`, `samurai`, `nurse`, `nun`, `monk`, `naked_apron`, or `custom`; `name`: the outfit in the user's own words, 1–32 chars after trimming, required with `style: "custom"` and refused with any other style or none. Refused with a non-blank `outfit` in the request |
| `ask_wear_accessory` | `accessory`: one of `mask`, `necklace`, `earrings`, `lipstick`, `shoes`, `socks`, `stockings`, `hat`, `tattoo_sticker` (required); `accessory` on any other action, and `style`, `name` or `fkk` on this one, are `422`s |
| `sex_together` | all optional: `name`, the act, 1–100 chars after trimming, or `name_base64`, the same as base64 (STANDARD) of UTF-8 text, not both; `active`: `user` \| `persona`; `remain_clothing`: `false` (default) \| `true` \| `{"active": …, "passive": …}`, each side `full_naked` \| `half_naked` \| `{"custom": "…"}` \| `{"custom_base64": "…"}`, custom text bounded and decoded as `name`; `ignore_orientation`: `false` (default) \| `true`; `protection`: `true` (default) \| `false`, asked without protection (the passion group, below) |
| `bluff`, `threaten`, `trick`, `challenge`, `bet`, `play_mahjong`, `play_poker`, `challenge_cooking` | none |
| `propose`, `break_up` | none |
| `custom` | `text`: required, 1–100 chars |
| `custom_together` | `text`: required, 1–100 chars, validated as `custom`'s is |
| `tip` | `amount_usd`: required, finite, `> 0` and `≤ 1_000_000_000` |
| `gift` | `kind`: `item` \| `clothing` (required); `name`: required, 1–64 chars |
| `date` | `duration`: `short` (1 h) \| `mid` (4 h), required; `place`: required, 1–40 chars; `content`: required, 1–120 chars; neither may hold a line break or a control character |

**What `give` hands over.** Consumables linger on the persona (below). Valuables do not, and they do not join her items: `gift` is the action for something she keeps. `cash` is money handed over in person, counted in notes, and is only read back: `tip` is the action that carries an amount, so a `give` of `cash` is refused before the stream (`422 unprocessable`, `message` `action.item cash is not accepted; use tip`), while a stored one still reads as it was, on the history routes too. `cuisine` is a proper dish or meal; `food` is something to eat. `dessert` is something sweet; `ice_treat` is something frozen and sweet; `soup` is a bowl of soup; `milk_tea` is a cup of milk tea. `instrument` is a musical instrument (乐器), and `cassette` (录音带), `cd` (CD) and `vinyl` (黑胶唱片) an album on each. `shoes` (鞋) is a pair of shoes; giving them and asking her to wear `shoes` (`ask_wear_accessory`) are unrelated. Two worlds refuse a weapon before the judge runs, with or without the LLM judge, and at no cost: a `give` of `gun` in `no_firearms`, and a `give` of `knife` or `gun` in `atlantis` (`art_metadata.setting`, or an array with it; [world rules](life-events-needs.md#world-rules)). Every other item can be given in every world.

| group | `item` (unit) |
|---|---|
| consumable | `cigarette` (支), `alcohol` (杯), `medicine` (片), `food` (份), `soft_drink` (瓶), `tea` (杯), `coffee` (杯), `herb` (包), `cuisine` (道), `dessert` (份), `soup` (碗), `ice_treat` (份), `milk_tea` (杯) |
| valuable | `watch` (块), `gem` (颗), `gold` (块), `camera` (台), `cash` (张), `antique` (件), `artwork` (件), `handmade` (份), `credit_card` (张), `flower` (朵), `jewelry` (件), `car` (辆), `motorcycle` (辆), `boat` (艘), `horse` (匹), `bicycle` (辆), `sports_car` (辆), `off_road_vehicle` (辆), `truck` (辆), `necklace` (条), `handbag` (个), `book` (本), `knife` (把), `gun` (把), `instrument` (件), `cassette` (盒), `cd` (张), `vinyl` (张), `shoes` (双) |

**Lingering effects of a `give`.** An accepted consumable keeps affecting the persona on the next `min(quantity, 5)` text turns of the session; the turn that accepts it is not one of them. Each turn the persona is at one step of a curve, at a level from 1 to 4:

| turns | front: `cigarette`, `food`, `soft_drink`, `tea`, `cuisine`, `dessert`, `soup`, `ice_treat`, `milk_tea` | back: `alcohol` | middle: `medicine`, `coffee`, `herb` |
|---|---|---|---|
| 1 | 3 | 1 | 3 |
| 2 | 3 1 | 1 3 | 3 3 |
| 3 | 3 2 1 | 1 2 3 | 1 3 1 |
| 4 | 3 2 2 1 | 1 2 2 3 | 1 3 3 1 |
| 5 | 3 3 2 2 1 | 1 2 2 3 3 | 1 2 3 2 1 |
| quantity > 5 | 4 3 3 2 1 | 1 2 3 4 4 | 1 3 4 2 1 |

A turn is a user message of the text session or of one of its dates' sub-sessions; voice calls do not count, and there is no time limit. The state reaches the judge, the reply prompt and the image composer, and the caller through the `body_state` frame and [`GET /v2/comp/session/{session_id}/effects`](#get-v2compsessionsession_ideffects). Each consumable words its level in its own way, from the lightest to the strongest: a `milk_tea` reads 嘴里还留着奶香, 喝得挺满足, 甜得正舒服 and 喝得发腻. A refused give has no effect. An accepted `smoke_together`, `smoke_weed_together`, `drink_together` or `hotpot_together` lingers as a give of one `cigarette`, `herb`, `alcohol` or `cuisine`, with no `name`; an accepted `treat_meal`, `ask_treat_meal`, `cook_together`, `bbq_together` or `seafood_together` as one `cuisine`, and a `treat_milk_tea` or `ask_treat_milk_tea` as one `milk_tea`. Design: [lingering effects spec](superpowers/specs/2026-10-12-given-item-lingering-effects-design.md), [give categories spec](superpowers/specs/2026-10-13-give-categories-design.md).

**A give of something she does not use.** The persona's `art_metadata.smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `hotpot`, `ice`, `milk_tea` and `cooking` say whether she smokes, drinks, uses weed, drinks coffee, loves good food, has a sweet tooth, loves hot pot, loves something cold, loves milk tea and loves to cook, and `art_metadata.diet` whether she is on a diet (table [below](#post-v2compsessionsession_idevents)). A `give` of `cigarette`, `alcohol`, `herb`, `coffee`, `cuisine`, `dessert`, `ice_treat` or `milk_tea` whose key is `false`, and a `give` of `food`, `cuisine`, `dessert` or `ice_treat` to a persona whose `diet` is `true`, is rolled once before the judge runs. One time in three the turn goes on as usual. Otherwise the response is `refuse`, with or without the LLM judge: the `action_response` frame and the `response` the history routes return say `refuse`, the give leaves no effect, and it costs the bond line a tier like any refused give. The judge is told the outcome (see [model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge)). A `smoke_together`, `smoke_weed_together` or `drink_together` is rolled the same way, as a give of one `cigarette`, `herb` or `alcohol`; a `treat_meal`, `ask_treat_meal`, `bbq_together` or `seafood_together` as a give of one `cuisine`, and a `treat_milk_tea` or `ask_treat_milk_tea` as a give of one `milk_tea`; a `hotpot_together` when `hotpot` is `false`, `diet` is `true` or `fear_heat` is `true`, and a `cook_together` when `cooking` is `false` or `diet` is `true` (`gluttony` reads neither); and an `ask_treat_meal` or `ask_treat_milk_tea` also when `loves_money` is `true`; once whichever reasons apply. A refusal costs the chemistry line a tier for a `smoke_together`, `drink_together`, `hotpot_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`, `cook_together`, `bbq_together` or `seafood_together`, and the bond line for a `smoke_weed_together`, a thrill action. A habit key that is `true` or absent never rolls, nor does a `diet` that is `false` or absent, nor any other item or action; a `soup` never rolls, and a `milk_tea` rolls only on its own key, never on a diet.

**Social actions.** For `bluff`, `threaten` and `trick` the response says whether she falls for it: `accept` is 信了, 被吓到了 or 上当了, and `refuse` is 没信, 没吃这一套 or 识破了. For `challenge` and `bet` it says whether she takes the user up on it: `accept` is 应战了 or 答应打这个赌, and `refuse` is 没应战 or 没答应. No winner is decided; what the challenge or the bet is, the user says in the message. `play_mahjong`, `play_poker` and `challenge_cooking` ask her to a game of mahjong, a game of poker or a cook-off, and are answered the same way: `accept` is 答应打麻将, 答应打扑克 or 应战了, and `refuse` is 没答应 or 没应战. The judge and her reply read 想和你打麻将, 想和你打扑克 and 向你发起厨艺挑战. They place no event, so no picture shows a game under way, and no winner is decided. Her `bet` key, when `love` or `dislike`, is rolled before the judge on the two games; `risky` is not read, and nothing is rolled on the cooking challenge (below). As for every action, an undecided response is `accept`. Seeing through one, or turning one down, costs nothing; the affinity judge grades the turn as it grades any other.

**Strip.** `strip` is the user undressing her, and only a romance-compatible pair can have it accepted: a chemistry axis in `affinity_scope` on this turn, whatever `memory_scope` says. Any other pair's `strip` is refused before the judge runs, with or without the LLM judge, and drops the chemistry line a tier like any refused physical action; [a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5) is not refused, and the judge decides. An accepted `strip` undresses her this turn: her clothing reads 衣服被对方脱掉了, or 「{outfit}」被对方脱掉了 over a named `outfit`, in her reply and in the picture. With image capability it comes back as her picture, like a photo (below). In a world without clothes (`art_metadata.setting` `"unclothed"`), `strip` and `ask_strip` are refused before the judge runs, with or without the LLM judge, and cost nothing ([a world without clothes](life-events-needs.md#a-world-without-clothes)).

**Asking her to strip.** `ask_strip` is the passive form of `strip`: the user asks her to undress, and she does it herself. Every rule is `strip`'s: refused before the judge for a pair that is not romance-compatible (and not at chemistry tier 5), decided by the judge otherwise, a refusal dropping chemistry, her picture on an accept. Accepted, how far she goes is set by the pair's chemistry tier, and reads as her clothing this turn, in her reply and in the picture: tier 1 自己脱了外套 (over a named `outfit`, 自己脱了外套，里面还穿着「{outfit}」), tier 2 自己脱到只剩内衣, tier 3 自己脱到只剩内裤，上身用手遮着 (自己脱到只剩内裤 for a persona who is not female), tier 4 自己全脱了，用手遮着, tier 5 自己全脱了，不遮不掩; a pair that is not romance-compatible, which gets here only at tier 5, goes as far as tier 3. The next turn she is dressed as usual. During a dry together event that has her naked, an accepted `ask_strip` or `strip` takes off the coat a persona who fears the cold keeps on, for the rest of the event (what she wears in the water, below). The judge is told what a yes means at that tier ([model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge)).

**Asking her to change.** `ask_wear` asks her to change into an outfit: a `style`, `custom` with the outfit in the user's own `name`, or, without a style, whatever she likes. A style is checked against the action's own list: a style name that is only a dance style is an unknown style on `ask_wear`, and one that is only a wear style is an unknown style on a dance, each a `422`; `folk` (民族舞 on a dance, 民族服装 on `ask_wear`) and `custom` are valid on both. A `name` without `custom` and an `ask_wear` sent with a non-blank `outfit` (one of the two dresses her) are `422`s too. Each style is in an action group, which sets its rules as a together action's group does: `underwear`, `towel`, `leaves`, `leaf` (a few leaves over her and nothing else), `foam` (foam over her and nothing else) and `naked_apron` are naturism (the `naturism` key rolls, or for `underwear` the `underwear` key when it is `love` or `dislike`; her reply is `emotional`), `lingerie` and `sexy_pajamas` are passion (refused before the judge for a pair that is not romance-compatible, by the test `strip` uses and with no bypass but chemistry tier 5; past that gate `lingerie` is rolled on the `underwear` key when it is `love` or `dislike`; her reply is `emotional`), `topless` is thrill (the `risky` key rolls), and every other style, `custom` and no style are general. A refusal drops chemistry, or bond for `topless`. In `unclothed` every `ask_wear`, with a style or without, is refused before the judge and costs nothing ([a world without clothes](life-events-needs.md#a-world-without-clothes)). Three more worlds refuse, the same way, the styles their rule leaves out: `no_underwear` refuses `underwear` and `lingerie`; `no_outerwear` every style but `underwear`, `lingerie`, `sexy_pajamas`, `swimsuit`, `bathrobe` and `towel`; `leaf_clothes` every style but `leaves` and `leaf`. `custom` is refused under the last two, an ask without a style under none, and with several of them among her worlds only the styles every rule leaves remain ([world rules](life-events-needs.md#world-rules)). It places no event, and an accepted one is not an `erotic` moment. Accepted with image capability, the turn comes back as her picture, dressed for the ask over any event under way. Her later replies carry what she changed into for up to 45 minutes, until a newer picture stores another outfit, and a swimsuit, a towel or, into a hot spring or a sauna, a bathrobe or a yukata stays on through a swim, sunbathing, scuba dive, surf, windsurf, hot spring or sauna together the user starts in that time (what she wears in the water, below). With `fkk: true` she wears the outfit half undressed on the accepted turn (fkk, below). The history routes return `style` and `name` as sent. The styles' words and groups are in [life-events-needs.md](life-events-needs.md#asking-her-to-change); who writes what she wears in the picture is in [model-config.md](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in).

**Asking her to put something on.** `ask_wear_accessory` asks her to put one accessory on over what she wears: `mask` (口罩), `necklace` (项链), `earrings` (耳环), `lipstick` (口红), `shoes` (鞋子), `socks` (袜子), `stockings` (丝袜), `hat` (帽子) or `tattoo_sticker` (纹身贴纸). Her clothes stay as they are. It is in the general group: no world refuses it, `unclothed` and the clothing rules included, and a refusal drops chemistry. One card key rolls it: `art_metadata.jewelry`, when it is `love` or `dislike`, on a `necklace` or `earrings` (what she loves and dislikes, below). The judge reads the ask with the accessory's own verb, 想让你戴上项链, 想让你涂上口红, 想让你穿上鞋子 (袜子, 丝袜), 想让你戴上帽子, 想让你贴上纹身贴纸, with that verb for an accept (戴上, 涂上, 穿上, 贴上) and 不戴, 不涂, 不穿 or 不贴 for a refusal. It places no event and needs no item she owns. Accepted with image capability, the turn comes back as her picture. Accepted, with or without a picture, her clothing this turn is a base followed by the accessory: 女仆装，戴着项链 (涂着口红, 穿着鞋子, 穿着袜子, 穿着丝袜, 戴着帽子, 贴着纹身贴纸). The base is the first of the engine's clothing for the turn (the water, a naked event, a passion act, a world without clothes), her stored outfit from the last 45 minutes and the wardrobe steward's answer; over her stored outfit the steward is not asked. A base that already has the phrase is left as it is, and without a base no line is written. The picture stores the line as any picture does, so later replies and pictures carry the accessory for as long as they carry that outfit; a second accessory is added after the first, and a later `ask_wear` replaces the line. An accessory over the engine's clothing for an event lasts that turn only. An `ask_wear_accessory` sent with a non-blank `outfit` is a `422` (`action ask_wear_accessory takes no outfit`). The history routes return `accessory` as sent.

**Dance styles.** `ask_dancing`, `dance_together` and `dance_naked_together` may say which dance, with `style` (and `name` for `custom`). The style is wording only: it is named to the judge and to her (想和你一起跳探戈, 想看你跳「竹竿舞」), on the dance's event while it lasts and in the picture's state, and it changes no rule. The history routes return `style` and `name` as sent. The style's words are in [life-events-needs.md](life-events-needs.md#dance-styles).

**What she loves and dislikes.** Ten card keys, `art_metadata.dance`, `naturism`, `risky`, `bet`, `underwear`, `fighting`, `camping`, `sea_activities`, `water` and `jewelry` (each `"love"`, `"neutral"` or `"dislike"`), are rolled once before the judge on the actions they read: `dance` on `ask_dancing` and `dance_together`, `naturism` on every naturism together action and an `ask_wear` of `underwear` (unless `underwear` is `love` or `dislike`), `towel`, `leaves`, `leaf`, `foam` or `naked_apron` (in `battle_maidens` and `body_cult` a `neutral` or absent `naturism` reads as `love`; in `unclothed` it reads none of them, [her world](life-events-needs.md#her-world)), `risky` on every thrill together action (`adventure_together`, `commit_crime_together`, `play_with_fire_together`, `fight_together`, `toilet_together`, `smoke_weed_together`, `ski_together`, `disco_together`, `rock_climb_together`, `mushroom_together`, `spar_together`, `hunt_together`, `streak_together`) and an `ask_wear` of `topless` (in `crime_city` a `neutral` or absent `risky` reads as `love`), and a `bet` on `bet` when it is `love` or `dislike`, on `risky` otherwise; a `play_mahjong` or `play_poker` on `bet` when it is `love` or `dislike`, and on nothing otherwise; a `fight_together` or `spar_together` likewise on `fighting` when it is `love` or `dislike`, on `risky` otherwise; a `camp_together` on `camping`; an `ask_wear` of `underwear` or `lingerie` on `underwear` when it is `love` or `dislike`; a `surf_together`, `windsurf_together` or `scuba_dive_together` on `sea_activities` when it is `love` or `dislike`; a `swim_together` on `water` when it is `love` or `dislike`; every action of the outdoor group, when no key of its own has it, on `outdoorsy` (`outdoor` as `love`, `indoor` as `dislike`), and the three sea actions on `risky` when that is `neutral` too; a `give` of `jewelry`, `necklace` or `gem`, and an `ask_wear_accessory` of `necklace` or `earrings`, on `jewelry` when it is `love` or `dislike`, ahead of `loves_money` for the give. `art_metadata.loves_stealing: true` (in `crime_city`, any value but `false`) reads a `commit_crime_together` as `love`, in place of `risky`. `art_metadata.loyal: true` (in `jianghu`, any value but `false`) reads a `fight_together` as `love` in place of `risky`, while `fighting` is `neutral`; it does not read a `spar_together`. `art_metadata.loves_money: true` (in `boom_years`, any value but `false`) reads a `tip`, and a `give` of a valuable (above), as `love`, a `jewelry`, `necklace` or `gem` only while `jewelry` is `neutral`; it is also one more reason for the habit roll of an `ask_treat_meal` or `ask_treat_milk_tea` (above), never of the user's own `treat_meal` or `treat_milk_tea`. `fear_cold: true` lowers the taste of `ski_together` one step, and `fear_heat: true` that of `hot_spring_naked_together`, and reads `sauna_together`, `hot_spring_together` and `sunbathe_together` as `dislike`; a `hotpot_together` takes `fear_heat` as one more reason for its habit roll (above). An action is rolled once, whatever reads it. With `love` she accepts two times in three; with `dislike` she refuses two times in three, as a give of something she does not use is refused, and the refusal costs what any refusal of that action costs. The rest of the time, and with `neutral` or no key, the judge decides. A rule that refuses before the judge (a pair that is not romance-compatible, her world, her period, her status) comes first, and so does the habit roll of a `smoke_weed_together`: the `risky` roll runs only when that did not refuse. A `sex_together` asked without protection is rolled the same way, on `risky` and `is_virgin` together (the passion group, below). An action no rule refused and no taste roll decided is rolled once more, on the relationship's [goodwill](affinity-model.md#goodwill) and the user's [fame](affinity-model.md#fame) together: with `net = 0.3 × goodwill + 0.3 × fame`, above 0 she accepts with a chance of `net`, below 0 she refuses with a chance of `|net|`, and the refusal costs what any refusal of that action costs. A turn whose `fkk` undresses the pair, and any `sex_together`, are rolled on goodwill alone, and her cycle changes the roll on a `sex_together` (the passion group, below; [what goodwill changes](affinity-model.md#what-goodwill-changes)); `break_up` and `propose` are left to the judge. See [life-events-needs.md](life-events-needs.md#what-she-loves-and-dislikes).

**Passion gestures.** `french_kiss`, `tease`, `lick`, `touch` and `ask_massage` (the user asks her to give them a massage) carry the passion attribute. One from a pair that is not romance-compatible, by the same test as `strip`'s, is refused before the judge runs, with or without the LLM judge, and drops the chemistry line a tier like any refused physical action; nothing takes it past that gate but chemistry tier 5 ([a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5)). Accepted, her reply may be `erotic` (below). None of them places an event or is a picture turn. The rules are in [life-events-needs.md](life-events-needs.md#the-passion-attribute).

**Together actions.** `shower_together`, `bath_together` and `sauna_together` ask her to shower, bathe or take a sauna with the user, and sixty more ask her to do something else with the user (table below); `custom_together` asks her to do something the user names (below). Each is in a group (general, naturism, thrill, outdoor or passion), and the group decides whether her reply is `emotional`, what her picture wears and, but for the actions and kinds named below, what a refusal costs and whether a chemistry drop ends the event ([together-action groups](life-events-needs.md#together-action-groups)). The judge decides. A refusal drops bond for a thrill action (`adventure_together`, `commit_crime_together`, `play_with_fire_together`, `fight_together`, `toilet_together`, `smoke_weed_together`, `ski_together`, `disco_together`, `rock_climb_together`, `mushroom_together`, `spar_together`, `hunt_together`, `streak_together`), for the outdoor group's `scuba_dive_together`, `surf_together` and `windsurf_together`, for `shower_together`, `bath_together`, `hot_spring_together` and `sauna_together` (bathing together is an everyday activity with no sexual meaning), and for `jog_together`, `hike_together`, `fish_together`, `cycle_together`, `ride_horse_together`, `camp_together`, `farm_together` and `catch_fish_together`; bond and chemistry for the naturism counterparts `hike_naked_together`, `ride_horse_naked_together` and `catch_fish_naked_together`, and for a `sex_together` with a `name`; chemistry for every other together action, `body_wash_together` and `hot_tub_together` included. A `sex_together` from a pair that is not romance-compatible, as for `strip`, unless it says `ignore_orientation: true` or the pair is at chemistry tier 5 ([life-events-needs.md](life-events-needs.md#a-pair-at-chemistry-tier-5)), a `body_wash_together` or a `hot_tub_together` from such a pair below chemistry tier 5, which no field takes past the gate, and a `toilet_together` to a machine persona (`art_metadata.species` `"robot"` or `"android"`), are refused before the judge runs, with or without the LLM judge. So is a together action whose event does not fit the persona's world: a `fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`, `high_speed_rail_together` or `buy_car_together` to a persona whose world (`art_metadata.setting`; absent reads `"modern"`) lacks its event ([her world](life-events-needs.md#her-world)), and a `toilet_together` in `no_toilets`, a world without toilets ([world rules](life-events-needs.md#world-rules)); that refusal drops no line. `atlantis`, a world without weapons, has no `fighting_together`, whatever other world the card names beside it. The others, the other naturism actions included, have no such rule: naturism is not a romantic act, so the judge decides them for any pair, and without the LLM judge, or when its call fails, they are accepted. During her period ([her cycle](life-events-needs.md#her-cycle)), a `sex_together`, or a together action that happens in water (`swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `hot_spring_together`, `shower_together`, `bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`, `hot_spring_naked_together`), that these rules did not refuse is rolled before the judge: two times in three it is refused, with or without the LLM judge, and that refusal drops no line; otherwise the judge decides as on any day. An accepted one writes an event, with her stored answer in one transaction and keyed on the user's message, so a re-driven turn places it once. Each lasts 30 minutes but `asleep_together`, 1 to 4 hours:

| action | event |
|---|---|
| `shower_together` | `showering_together` |
| `bath_together` | `bathing_together` |
| `body_wash_together` | `body_washing_together` |
| `hot_tub_together` | `hot_tub_together` |
| `sauna_together` | `sauna_together` |
| `toilet_together` | `using_toilet_together` |
| `smoke_together` | `smoking_together` |
| `fall_asleep_together` | `asleep_together` |
| `sex_together` | `having_sex_together` |
| `walk_together` | `walking_together` |
| `smoke_weed_together` | `smoking_weed_together` |
| `jog_together` | `jogging_together` |
| `yoga_together` | `yoga_together` |
| `stargaze_together` | `stargazing_together` |
| `ride_horse_together` | `horse_riding_together` |
| `streak_together` | `streaking_together` |
| `drink_together` | `drinking_together` |
| `hot_spring_together` | `hot_spring_together` |
| `fight_together` | `fighting_together` |
| `workout_together` | `working_out_together` |
| `swim_together` | `swimming_together` |
| `scuba_dive_together` | `scuba_diving_together` |
| `surf_together` | `surfing_together` |
| `windsurf_together` | `windsurfing_together` |
| `cycle_together` | `cycling_together` |
| `hike_together` | `hiking_together` |
| `ski_together` | `skiing_together` |
| `dance_together` | `dancing_together` |
| `adventure_together` | `adventuring_together` |
| `play_with_fire_together` | `playing_with_fire_together` |
| `sing_together` | `singing_together` |
| `free_dive_together` | `free_diving_together` |
| `commit_crime_together` | `committing_crime_together` |
| `fish_together` | `fishing_together` |
| `ride_horse_naked_together` | `naked_horse_riding_together` |
| `yoga_naked_together` | `naked_yoga_together` |
| `hike_naked_together` | `naked_hiking_together` |
| `hot_spring_naked_together` | `naked_hot_spring_together` |
| `dance_naked_together` | `naked_dancing_together` |
| `massage_together` | `massaging_together` |
| `massage_naked_together` | `naked_massaging_together` |
| `disco_together` | `disco_together` |
| `rock_climb_together` | `rock_climbing_together` |
| `mushroom_together` | `eating_mushrooms_together` |
| `sunbathe_together` | `sunbathing_together` |
| `view_house_together` | `house_viewing_together` |
| `hotpot_together` | `eating_hotpot_together` |
| `high_speed_rail_together` | `on_high_speed_rail_together` |
| `treat_meal` | `eating_together` |
| `treat_milk_tea` | `drinking_milk_tea_together` |
| `ask_treat_meal` | `eating_together` |
| `ask_treat_milk_tea` | `drinking_milk_tea_together` |
| `cook_together` | `cooking_together` |
| `spar_together` | `sparring_together` |
| `buy_car_together` | `car_buying_together` |
| `camp_together` | `camping_together` |
| `bbq_together` | `barbecuing_together` |
| `hunt_together` | `hunting_together` |
| `farm_together` | `farming_together` |
| `catch_fish_together` | `catching_fish_together` |
| `catch_fish_naked_together` | `naked_catching_fish_together` |
| `seafood_together` | `eating_seafood_together` |
| `internet_cafe_together` | `at_internet_cafe_together` |
| `custom_together` | `custom_together` |

`having_sex_together` and `asleep_together` are incidents. Every other one is a [cooldown](life-events-needs.md#the-cooldown-of-a-together-action): while it runs no event is drawn, and after the turn that starts it no prompt names it but the scene director's and the scene secretary's, for an outdoor, thrill or passion kind and a free dive. Starting any of them ends an incident and a cooldown under way and leaves a background going; a [middle-ground](life-events-needs.md#the-middle-ground) event with room behind it is not ended and goes on behind. None takes her offline: she answers during `asleep_together` too. Accepted inside a date, it places nothing: the date's `on_a_date` is left alone and the date goes on. `having_sex_together` and `asleep_together` show as `event` on [`GET …/effects`](#get-v2compsessionsession_ideffects) while they last; during a cooldown `event` is `null`. With image capability the accepted turn comes back as her picture (below), and the picture shows the event. An accepted `smoke_together`, `smoke_weed_together` or `drink_together` also counts as a `give` of one `cigarette`, `herb` or `alcohol` for the habit roll (above), the needs it moves and its lingering effect (above), and for nothing else: a refusal of a `smoke_together` or `drink_together` drops chemistry, not bond, and a `smoke_weed_together` is a thrill action, whose refusal drops bond. An accepted `hotpot_together` counts as a `give` of one `cuisine` for the needs it moves and its lingering effect, and its habit roll reads `hotpot`, `diet` and `fear_heat` (above). `treat_meal` and `treat_milk_tea` have the user treat her to a meal or a milk tea, `ask_treat_meal` and `ask_treat_milk_tea` ask her to treat the user, and `cook_together` asks her to cook with the user: general-group actions that take the habit roll, as `drink_together` and `hotpot_together` do. An accepted meal or cooking counts as a `give` of one `cuisine`, and a milk tea as one of `milk_tea`, whoever pays, for the needs and the lingering effect, and for the habit roll of all but `cook_together`, which reads `cooking` and `diet` (above). The event reads the same whoever pays (和对方一起吃饭, 和对方一起喝奶茶); who pays is in the action's words. `spar_together` is a friendly bout between the two, a thrill action that fits every world; in `battle_maidens` it tears her clothes as `fight_together` does. `buy_car_together` fits only a world that has `car_buying_together` and gives her nothing; `loves_money` does not read it. `camp_together` is an outdoor action, so a refusal drops bond. An accepted `bbq_together` counts as a `give` of one `cuisine` for the habit roll, the needs and the lingering effect, as a `treat_meal` does. `hunt_together` is a thrill action and tears nothing. None of the five happens in water or has a naturism counterpart. `farm_together` is an outdoor action, as `camp_together` is. `catch_fish_together` is catching fish with nets, traps or bare hands (angling is `fish_together`): an outdoor action, as `hike_together` is, and not a water action. `catch_fish_naked_together` is its naturism counterpart, as `hike_naked_together` is of `hike_together`: the `naturism` key is rolled, her reply is `emotional` while that tone is on, and a refusal drops bond and chemistry. An accepted `seafood_together` counts as a `give` of one `cuisine` for the habit roll, the needs and the lingering effect, as a `bbq_together` does. None of the four is bound to a world or happens in water. `windsurf_together` is everything `surf_together` is, with its own words (想和你一起玩帆板, 和对方一起玩帆板): an outdoor-group action, in every world and in water, dressed by the swim-outfit ladder; it has no naturism counterpart. `body_wash_together` is the two washing each other with their own bodies (想和你一起洗泡泡浴，用身体帮彼此搓洗) and `hot_tub_together` the two soaking in a hot tub (想和你一起泡按摩浴缸): each is in the passion group and has a sexual meaning, so a pair that is not romance-compatible is refused (above), a refusal drops chemistry and a chemistry drop ends the event (below); no taste key is rolled, and the engine writes no clothing for either. `body_wash_together` fits every world; `hot_tub_together` fits only a world that has it, the worlds that have a disco. The rules are in [life-events-needs.md](life-events-needs.md#showering-bathing-and-the-sauna-together).

**fkk.** A together action may carry `fkk: true`, to do it undressed, and an `ask_wear` may, to ask for the outfit half undressed; `false` reads as absent. Any other action that carries the key, with either value, is refused before the stream: `422 unprocessable`, `action.fkk is only for together actions and ask_wear`. An accepted request stores the key beside the action in the user row's `metadata.action` (`{"type": "jog_together", "fkk": true}`), only when it is `true`; the async route carries it through the queue, and both history routes return it with the action. `fkk` changes what the judge, her reply and the picture pipeline (the scene director, the wardrobe steward and the composer) are told, and nothing else: the group, what a refusal costs, the taste roll, every rule that refuses before the judge, the period roll, the tone gates and the event's duration are those of the action without it, and the judge still decides whether she accepts. In `unclothed` it changes nothing she wears: she wears 什么都没穿 throughout ([a world without clothes](life-events-needs.md#a-world-without-clothes)). How far it undresses depends on the action and the kind it places:

| the action | `fkk: true` |
|---|---|
| `jog_together`, `hike_together`, `scuba_dive_together`, `hot_spring_together`, `yoga_together`, `ride_horse_together`, `dance_together`, `massage_together` or `catch_fish_together` (the kinds with a naked counterpart), from a romance-compatible pair or [a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5) | half undressed: she keeps what she wears on, half undone |
| the same nine, from any other pair | ignored: her reply, the event's line and the picture are those of the action without it |
| every other together action but the passion and naturism groups' and `streak_together` (`custom_together`, `sauna_together`, `swim_together`, `ski_together`, `surf_together` and `windsurf_together` are among them), from any pair | both naked |
| a naturism-group action, `streak_together`, `body_wash_together` or `hot_tub_together` | ignored, whatever the value: neither is an error |
| `ask_wear`, any style but `topless`, `leaf` and `foam`, from a romance-compatible pair or one at chemistry tier 5 | half undressed, on the accepted turn only: the outfit she changes into, half undone |
| `ask_wear` from any other pair, or of `topless`, `leaf` or `foam` | ignored: the ask is the plain one |
| `sex_together` | its own table, below |

A half undress goes over what she wears: her `[此刻穿着]`, in the picture and in her reply's outfit line, reads `{base}，解开了一半`. The base is what she would wear without `fkk`: the swimsuit or towel the water gives her, an outfit she kept into it, or, on a dry kind, the clothing the request's `outfit`, the wardrobe steward or her carried outfit gives; it reads 衣服 when none does, and a base that is already 什么都没穿 (the ladder's top step) stays as it is. Both naked reads 什么都没穿 over every source, the sauna's line included. The pair's compatibility is the one `strip` reads, from the request's own scopes: a half undress takes a pair that is romance-compatible or at chemistry tier 5, both naked takes any pair. That line is the one place a picture is told of a half undress, and it is hers: nothing in the payload says what the partner wears, and the composer dresses the partner for the activity. The line reaches a text model, which has to turn it into a concrete garment state for the image model: the built-in composer prompt does, and a deployment with its own composer prompt needs the same sentence ([model-config.md](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)).

An fkk action and event take a suffix in what the models read. Both naked is `（天体，两人都不穿衣服）` for every reader: the judge's `[用户动作]` and `[近期事件]`, her reply's account of the action, the history rows and the event's label (her state block and a picture's `[此刻状态]`). A half undress is worded for who reads it. The judge's `[用户动作]` and `[近期事件]` read `（天体，衣服还穿着，只解开一半）`. Her reply reads `（天体）` on the action marker of its history rows, on its account of the action and on the event's label in her state block; her outfit line says the rest. A picture's `[此刻状态]` and `[对方最新消息]`, the wardrobe steward's included, and every transcript (the judge's, a picture's `[最近场景]` and a date's) read the plain action with no suffix. The dreaming scan and the story director read the plain activity: memory keeps the activity, not the undress. The event row points at the user's message that asked and reads `fkk` back from it, so whatever names the event after its first turn words it the same way: the scene tasks during a cooldown, every reader during an `asleep_together`. The undress is applied on the turn that starts the event, and for as long as an `asleep_together` lasts. The picture of the starting turn stores the line as shown, half undress included, as her outfit, and she wears that until she changes ([the line is stored](life-events-needs.md#the-line-is-stored)); the picture's audit `inputs.clothing` keeps the base. For `sex_together` with `remain_clothing: true` the line is the engine's own clothing for her, with `fkk` or without, so `inputs.clothing` records it as shown with `clothing_source` `engine`, and her stored outfit does not hold it. An accepted `ask_wear` dresses its turn as asked, during the cooldown of an fkk event as at any time.

On `ask_wear` the key places nothing that lasts. The ask's words take the half-undress suffix as any action's do: 想让你换上女仆装（天体，衣服还穿着，只解开一半） for the judge, 想让你换上女仆装（天体） for her reply and its history rows, and the plain ask for the steward, the composer and a transcript; accepted, that turn's `[此刻穿着]` and her reply's outfit line read the outfit the ask gives with the half-undressed line after it, 衣服 when the ask gives none. The picture's `inputs.clothing`, her stored outfit and every later turn hold the outfit alone, and an outfit kept into the water is kept whole ([asking her to change](life-events-needs.md#asking-her-to-change)).

For `sex_together`, `fkk` adds no suffix, and only with `remain_clothing: true` does it change anything: `remain_clothing: true` keeps her as she was when the user asked for the act, and `fkk` half undoes that. Both show in her `[此刻穿着]`, in the picture and in her reply's outfit line on a 1:1 turn, and in the user's side of the picture's `[亲密]`, for any pair, an `ignore_orientation` one included ([the passion group](life-events-needs.md#the-passion-group)):

| `remain_clothing` | `fkk` | her | the user |
|---|---|---|---|
| `false` (default) | any | 什么都没穿 | 什么都没穿 |
| `true` | absent or `false` | what she had on; 穿着衣服 when nothing is known | 什么都没穿 when she is; otherwise 穿着衣服 |
| `true` | `true` | what she had on, then `，解开了一半`; 什么都没穿, 半裸 and a line already half undone stay as they are; `衣服，解开了一半` when nothing is known | 什么都没穿 when she is; otherwise `衣服，解开了一半` |
| `{"active": …, "passive": …}` | any | her side as given | the user's side as given |

What she had on is read from the event under way at the user's message that asked, and read again on every turn of the act's event; nothing is stored. It is 什么都没穿 after a `sex_together` with the defaults and during an `asleep_together` whose ask carried `fkk`; her side of a `sex_together` given per side; what a `sex_together` that itself had `remain_clothing: true` showed her in; and otherwise, a cooldown included, her stored outfit, when it was inside the 45-minute window at that message, which after a together action is what its start dressed her in. For a persona whose `art_metadata.fear_cold` is `true`, it is the coat line `身上只披着一件外套，里面什么都没穿` where she was shown in it, unless an accepted `ask_strip` or `strip` took the coat off since. `remain_clothing: true` carries that coat and never puts a fresh one on, `fkk` leaves it as it is, and an accepted `ask_strip` or `strip` during the act takes it off ([the coat](life-events-needs.md#the-coat)).

**Together, in the user's own words.** `custom_together` carries a `text` and asks her to do that with the user. Nothing rules it out before the judge, and a refusal drops chemistry. Accepted, it places a `custom_together` event whose `message_id` is the user's message that asked, where an event she tells names hers. So does every event a user's together action places, whatever its kind; the `text` of a `dancing_together` or `naked_dancing_together` is the words of the dance's style (`null` for a dance without one). The words are read from that message (`metadata.action.text`) and kept nowhere else: the event view carries them as `text` (below), and on the turn that starts it her state block and a picture's `[此刻状态]` print them as 和对方一起：「{text}」. Without the message, `text` is `null` and the label reads 和对方一起做一件事. A client that fetches a message or an image request by an event's `message_id` skips every kind whose `message_id` is the user's ([events](#post-v2compsessionsession_idevents)).

**The passion group.** `sex_together`, `body_wash_together` and `hot_tub_together` are in it; the last two carry no field, and the rest of this paragraph is about `sex_together`. Its fields are all optional. Three reach the prompts and her picture, nothing else: `name` (or `name_base64`) names the act, `active` says who leads, `remain_clothing` what each side still wears. A refused `sex_together` with a `name` drops bond and chemistry, one without drops chemistry. The engine ships no act names; the client passes its own with each request, and an example such as `{"type": "sex_together", "name": "姿势甲"}` uses a placeholder. `name` and `name_base64` together, base64 that does not decode, decoded bytes that are not UTF-8, or a name or custom text outside 1–100 characters after decoding is a `422`, as is an unknown key inside the `remain_clothing` object. `ignore_orientation: true` takes the ask past the romance gate (the judge still decides); it is meant for debugging and changes no cost. `protection: false` asks for it without protection; absent or `true` it is with, and nothing about the action changes. Without protection, and when no earlier rule has refused the ask (the romance gate), her `risky` and `is_virgin` keys are rolled once before the judge, as the keys of [what she loves and dislikes](life-events-needs.md#what-she-loves-and-dislikes) are: `risky: "love"` accepts two times in three, `is_virgin: true` or `risky: "dislike"` refuses two times in three at the cost of any refusal, and `love` with `is_virgin: true` rolls nothing. The rest of the time, and with neither key, the judge decides on a line that says the ask is without. [Her cycle](life-events-needs.md#her-cycle) is read on the ask. On her period, one with protection is refused two times in three before the judge, at no cost; one without is not, and the roll on goodwill then adds the user's fame where it is above 0 and only accepts. On [her ovulation day](life-events-needs.md#her-ovulation-day) the roll on goodwill accepts three times as often, at most always, with protection or without, and her reply to an accepted ask is told that the two want it rough. Nothing in a response or a frame says so. Accepted without protection, it raises her `play` on its own turn, where she has a state ([gives move needs](life-events-needs.md#gives-move-needs)). Without `active`, a male `user_gender` with a female persona has the user lead, a female one with a male persona has the persona lead, and the user leads otherwise. The judge and the reply read the marker 想和你上床, or 想和你上床：「{name}」 with a name; without protection, 想和你上床，不戴套 and 想和你上床，不戴套：「{name}」. On a 1:1 chat picture the act is the `[此刻状态]` label (和对方上床：「{name}」), her side of `remain_clothing` is her `[此刻穿着]`, and a `[亲密]` section names who leads and what the user wears; group and event pictures read 什么都没穿 and the plain label. For a persona whose `art_metadata.fear_cold` is `true`, 什么都没穿 reads 身上只披着一件外套，里面什么都没穿 (below); with `remain_clothing: true` no coat is put on, and one she already had on stays (above). The action is stored on the user row as any action is, and an accepted one's `having_sex_together` event has that user message as its `message_id`, so later pictures in the event read the same act. Both history routes return the act as `name_base64` and custom clothing as `custom_base64`, never in plain text, whatever the request sent, and `protection` only as `false`, on an ask sent without; the event view carries no act (`text` is `null`). `protection` adds no picture section: `[此刻穿着]` and `[亲密]` are as with protection, and the composer meets the words only in the marker, where its `[最近场景]` and `[对方最新消息]` quote the user's row. For a persona with `"no_contraception"` among her worlds the engine clears `protection` before it stores the action, so a `sex_together` is taken in and returned as one with protection, whatever the request carries ([world rules](life-events-needs.md#world-rules)). The rules are in [life-events-needs.md](life-events-needs.md#the-passion-group).

**An intimate event can end early.** Every naturism kind but `showering_together` and `bathing_together` (`free_diving_together`, `naked_horse_riding_together`, `naked_yoga_together`, `naked_hiking_together`, `naked_hot_spring_together`, `naked_dancing_together`, `naked_massaging_together`, `naked_catching_fish_together`) and every passion kind (`body_washing_together`, `hot_tub_together`, `having_sex_together`), whoever asked for them, end when the chemistry tier falls from something the user did after the event started: a refused action, a close of the chemistry [window](affinity-model.md#windows) that carries the line across a tier edge, her ask that the user declines, or an accepted break-up (below). Its `ends_at` becomes that moment. Nothing is told and no message is written; a background and her cycle go on. A fall that time decay alone made, the turn that placed the event, an earlier turn whose write lands late, a bond drop, a move between chemistry tier 1 and tier −1, a turn inside a date and a date's settlement end nothing. A client that scheduled anything on one of these events' `ends_at` re-reads events after a turn ([`GET …/effects`](#get-v2compsessionsession_ideffects)).

**What she wears in the water.** On the turn that starts a naturism kind, `swimming_together`, `sunbathing_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together` or `sauna_together`, and while `having_sex_together` lasts, the engine writes the composer's `[此刻穿着]` itself, over a group director's `clothing` and a named `outfit`: 什么都没穿 for a naturism kind and for sex (a 1:1 chat picture of sex reads the act's clothing instead); in a swim, sunbathing or a hot spring, a swimsuit that follows the persona's `art_metadata.gender`, the pair's romance compatibility, her virginity and the chemistry tier, nothing on from chemistry 0.95; in a sauna, a ladder over the pair's compatibility and the chemistry tier, from a bathrobe (身上只穿着一件浴袍) through a towel and a loose towel to nothing on for a romance-compatible pair at tier 5; a hot spring wears a towel when her gender is neither `female` nor `male`, 身上只松松地裹着一条浴巾 for a romance-compatible pair and 身上只裹着一条浴巾 otherwise. A pair that is not romance-compatible, at chemistry tier 5, is dressed as a compatible pair at tier 3 ([a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5)). The tables are in [life-events-needs.md](life-events-needs.md#what-she-wears-in-the-water). The pair is read from the request's own scopes: the turn's `affinity_scope`, a group speaker's `member_scopes`, an event request's `affinity_scope`. The accepted turn's own picture counts, and so does a picture drawn in a date, where the kind is her state for that turn only. On a 1:1 chat turn her reply's clothing line names the same. The picture of the starting turn stores the line as her outfit, and from the next picture on she wears that, or what the wardrobe steward or the user changes her into ([the line is stored](life-events-needs.md#the-line-is-stored)). Her wardrobe is not touched, and no other kind is dressed, bar an event the user's `fkk` undresses (above) and her own `doing_makeup` or `changing_clothes`, which half undo her line for any pair, makeup aside for a persona whose `art_metadata.decorum` is `love` ([doing her makeup, changing clothes](life-events-needs.md#doing-her-makeup-changing-clothes); [the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)). A persona whose `art_metadata.fear_cold` is `true` keeps a coat on where the engine has her naked in a together event on dry land, sunbathing and the sauna aside: the line reads 身上只披着一件外套，里面什么都没穿, still counts as naked, and shows in her reply, the picture's `[此刻穿着]` and the picture's audit `inputs.clothing`, until an accepted `ask_strip` or `strip` takes it off ([the coat](life-events-needs.md#the-coat)). When she changed first, a swim, sunbathing, scuba dive, surf, windsurf, hot spring or sauna together keeps what she changed into instead: a swimsuit or a towel in all seven, a bathrobe or a yukata in a hot spring or a sauna. The engine reads it from her newest picture in the 45 minutes before the user's message that placed the event, and an `ask_wear` accepted during the cooldown changes her as at any time ([when she changed first](life-events-needs.md#when-she-changed-first)). In `unclothed` none of these lines is written: she wears 什么都没穿 in every picture and reply, with no coat ([a world without clothes](life-events-needs.md#a-world-without-clothes)).

**Bed and a proposal.** `sex_together`, `fall_asleep_together` and `propose` ask her to bed, to fall asleep together and to marry the user: her own `sleep_together`, `fall_asleep_together` and `propose` asks ([life choices](#post-v2compsessionsession_idlife-choiceschoice_id)) made the other way round. Once she has accepted the user's `sex_together` in a session, or in a date of it, she never asks `sleep_together` in that session herself, and once she has accepted the user's `fall_asleep_together`, never `fall_asleep_together`; a refused one settles nothing, and an ask of hers already pending stays as it is. While the pair is in the water or in bed (the cooldown of a `swimming_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together`, `showering_together`, `bathing_together`, `body_washing_together`, `hot_tub_together`, `free_diving_together` or `naked_hot_spring_together` running, or `having_sex_together` under way) she does not ask `sleep_together`: nothing is settled and no cooldown starts, so the next judged turn after it ends may ask. Her own `bathe_together` is asked only after sex together: the `having_sex_together` that an accepted `sex_together`, or the user's yes to her `sleep_together`, places ([life choices](#post-v2compsessionsession_idlife-choiceschoice_id)). An accepted `sex_together` outside a date places `having_sex_together`, which ends her virginity as the draw sees it ([events](#post-v2compsessionsession_idevents)). The user may ask any of them again; the judge decides each time.

**The relationship status.** `propose` and `break_up` move the pair's [relationship status](affinity-model.md#relationship-status). Neither is a together action: they place no event and are not picture turns, and a refusal drops no line. Before the judge, `propose` is refused unless the status is `dating`, `fwb` or `situationship`, and `break_up` unless the status is breakable (`dating`, `partner`, `fwb`, `situationship`, `engaged`): with or without the LLM judge, the response is `refuse` and nothing changes. Otherwise the judge decides. An accepted `propose` makes the pair `engaged`. For `break_up` the response says whether she agrees to it, 同意分手 or 不同意分手: accepted, the pair is `ex`, a cold war ends, and the chemistry line lands in tier −1 (with a chemistry score at `0` or above, both its axes at `−0.075`; a score already below `0` stays, and bond is not touched; [what a break-up costs](affinity-model.md#what-a-break-up-costs)); refused, the status stays and a cold war starts unless one is on. The status moves when the answer is stored, on this session, or on a date on the session the invitation was sent in; the snapshot routes then report it. On a BYOC instance no status moves: `propose` goes to the judge from any status and moves nothing, and `break_up` is always refused.

**A photo she lets you take.** An accepted `photo` on a turn whose request carries `image`, in a deployment with `[tasks.chat_image_prompt_compose]` configured, is answered as `reply_text_image`: her words, then one `image_request` built on her face reference, composed from the scene. This holds with or without the LLM judge. An accepted `strip` or `ask_strip` is answered the same way, and so is an accepted `ask_dancing` (the user asks her to dance for them; the picture is of her dancing), an accepted `ask_wear` (the picture is of her in what she changed into) and any accepted together action. A refused `photo`, `strip`, `ask_strip`, `ask_dancing`, `ask_wear` or together action, or one without that image capability, is a text reply. When only the `image` block is missing on an accepted one, the reply carries [`image_withheld`](#a-withheld-picture). `image.force = true` still makes the turn `reply_image`, and on a refusal the picture follows the refusal.

**Emotional replies.** While the deployment has
[`tones.emotional`](model-config.md#tones--chat-tones-chat-task-only) above 0, a turn carrying
`french_kiss`, `tease`, `hug_from_behind`, `touch`, `strip`, `ask_strip`, a naturism or passion together action
(`shower_together`, `bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`, `ride_horse_naked_together`, `yoga_naked_together`, `hike_naked_together`, `hot_spring_naked_together`, `dance_naked_together`, `massage_naked_together`, `catch_fish_naked_together`, `sex_together`),
an `ask_wear` of `underwear`, `towel`, `leaves`, `leaf`, `foam`, `naked_apron`, `lingerie` or `sexy_pajamas`, `propose`, `break_up`, `threaten` or `tip` is answered in
the `emotional` tone, accepted or refused: the reply is written from the persona, the action and
her response, without the chat history, the `[user_profile]` section or the affinity conclusions. The
response itself is decided as above. The reply's rows carry `metadata.tone = "emotional"`. A
turn without an action may draw a tone instead
([tones](model-config.md#tones--chat-tones-chat-task-only)); its assistant rows carry
`metadata.tone` (`"mean"`, `"drowsy"`, `"erotic"`, `"emotional"`, `"focused"` or `"default"`) only when a draw was made.

**Erotic replies.** While the deployment has
[`tones.erotic`](model-config.md#tones--chat-tones-chat-task-only) above 0, her reply to a
`sex_together`, `body_wash_together` or `hot_tub_together` she accepts may be written in the `erotic` tone instead: an `emotional` reply that is
also told who the user is to her. So may her reply to a passion gesture she accepts (`french_kiss`,
`tease`, `lick`, `touch`, `ask_massage`), her reply when the user accepts her `sleep_together`,
`bathe_together`, `body_wash_together` or `hot_tub_together` ask, the message `sudden_desire` sends when it starts (an ask in its place excepted), and an everyday turn of a
persona whose `sex_addict` is `true`. The pair has to be romantically compatible on that message's
`affinity_scope`, so the answer to her ask should carry the scope the chat turns carry. Such a
message's rows carry `metadata.tone = "erotic"`.

**Mean and drowsy replies.** Two more tones apply to a turn without an action. While the
deployment has [`tones.mean`](model-config.md#tones--chat-tones-chat-task-only) above 0 and the
pair's [cold war](affinity-model.md#the-cold-war) is on, her reply may be written in the `mean` tone:
the default reply, kept short, with an edge. Outside a cold war the same roll is made while her
`irritability` is `high` and either her patience with the user already reads low (`patience` in
`affinity_scope` and under 0.35) or her card sets `art_metadata.moody` to `true`. While it has `tones.drowsy` above 0, her first text
reply after an `asleep_together` or `having_sex_together` event ended may be written in the
`drowsy` tone: she just woke beside the user, and answers without the chat history. The rows carry
`metadata.tone = "mean"` or `"drowsy"`.

**A message while she sleeps.** A persona whose card sets a valid IANA `art_metadata.timezone` sleeps
six hours of every day on that clock, and [`GET …/effects`](#get-v2compsessionsession_ideffects) says
whether she is asleep (`sleep`). A 1:1 text message that reaches her asleep wakes her, and the turn runs
as any other: she replies. The judge is not told, so her sleep adds no way for a turn to go silent. Her
reply is written knowing the message woke her (现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意), and so
are her replies to the messages that follow it inside her sleeping hours, each within 30 minutes of the
one before. With the LLM judge, the first waking of a night raises her `irritability`. This is not the
`drowsy` tone, and the waking itself does not depend on the judge. A group turn, a voice turn and
`/open` do not wake her and carry no such line.

**A date.** `date` asks her out. An engine gate runs first: none for `short`,
bond at tier 2 for `mid`, and never while she is offline, on another date, or has a
`temp_work` in front during a background ([the middle ground](life-events-needs.md#the-middle-ground)); a
failed gate is a refusal, and the judge is not asked. Refused, the turn is an
ordinary one that costs nothing. Accepted, the turn's `final` frame carries
`activity`: `id`, `sub_session_id`, `duration`, `place`, `content`, `status`,
`started_at` and `ends_at`. The date runs in that sub-session for its
`duration` from her reply, while her 1:1 text sessions pause; its turns are sent
to `sub_session_id`, and it ends on the clock or through
[the end route](#post-v2compsessionsession_idactivitiesactivity_idend). The
invitation is text only: no picture, and `image.force` is ignored. The
mechanism end to end is in [activities.md](activities.md).

With an action, `content` may be empty, and it can be combined with
`image_url` and `image`. Every value violation (bounds, missing
`item`/`text`/`amount_usd`/`kind`/`name`/`duration`/`place`/`content`/`accessory`, a `sex_together` name or custom clothing that is malformed as above) is a `422` with `code: "unprocessable"`; a body whose `type`, `item`, `accessory` or `duration` is not one of the
listed values is rejected as unparseable JSON (also `422`). The action is stored on the user
row and returned by both history routes as `action`, with `response` once the
turn has taken effect; a `sex_together`'s act and custom clothing come back as
`name_base64` and `custom_base64` only.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "来，陪我喝点",
        "client_msg_id": "01J4444444444444444444444A",
        "action": {"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2}
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

A tip never reaches a model as a number: the judge and the reply see what it
is worth (one of seven things it would buy, from a drink to a country) and how
much it feels like to the persona. The engine records `amount_usd` and never
verifies payment; what happens to the money of a refused tip is the caller's
decision.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "",
        "client_msg_id": "01J3333333333333333333333A",
        "action": {"type": "tip", "amount_usd": 9.99}
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

An accepted `gift` joins the persona's items (`kind: "item"`) or wardrobe
(`kind: "clothing"`), and she knows it from the next turn on; a refused one
joins nothing. A persona whose `art_metadata.setting` is `"unclothed"`, or an
array with it, refuses a `gift` of `kind: "clothing"` before the judge runs, at
no cost. Like a tip,
the engine trusts the field: a caller that sells gifts must strip a
client-supplied `gift` and settle a refused one itself.

**Optional: outfit.** `outfit` names what the persona wears this turn,
typically an entry of her wardrobe (see the items routes below); it is not
checked against it. 1–64 chars after trim, no line-break or control
characters (`422` otherwise); blank reads as absent. With an outfit, the
reply and any picture this turn wear it. Without one, the
[wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
dresses her in a picture when it is on, and her reply
wears her stored outfit, when it was stored in the last 45 minutes and the
steward dressed it. With the steward off, nothing names her clothing but
the engine's own cases above, and a picture is composed without an outfit. With
the steward on or off, a reply without clothing of
its own also wears her stored outfit when it is what she changed into for an
accepted `ask_wear` (above). An `ask_wear` or `ask_wear_accessory` sent with a non-blank
`outfit` is a `422`. A persona whose `art_metadata.setting` is `"unclothed"`,
or an array with it, wears 什么都没穿 whatever `outfit` says
([a world without clothes](life-events-needs.md#a-world-without-clothes)).

**Optional: image input (vision).** The body may include `image_url` — an
absolute `http(s)` URL with a host, no embedded whitespace, ≤ 2048 chars. When
present, the engine runs a vision *describe* pre-stage (the `chat_vision` task)
and feeds the description into the reply. A malformed URL returns `422 Unprocessable
Entity` (`code: "unprocessable"`) as a pre-stream error. Vision is active only
if `[tasks.chat_vision]` is configured with a non-blank `filter_prompt` (see
[model-config.md](model-config.md)).

When the model picked to answer is listed in `[tasks.chat_companion].vision_models`,
the reply model is sent the picture itself and the describe runs after the reply,
for later turns ([model-config.md](model-config.md#a-reply-model-that-reads-the-picture-itself)).
The user row then carries `metadata.image_seen: true`, and `metadata.vision` once
the describe has landed. The engine fetches nothing and stores no picture: the URL
has to stay readable by the model provider until the reply and the describe are
done, which is seconds after the turn.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "what is in this picture?",
        "client_msg_id": "01J3333333333333333333333A",
        "image_url": "https://example.com/cat.jpg"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**Optional: companion image reply.** The body may include an `image` object —
`ImageReplyParams` — to request or force a companion-generated image this turn.
The block decides whether a picture is delivered, not whether one is ruled on:
send `image: {}` to have it with the engine's built-in defaults, or **omit the
block and the turn is answered in text or not at all**. The caller's own per-turn
policy (a quota, a price) stays with the caller.

<a id="a-withheld-picture"></a>
**A withheld picture.** When the turn is ruled to have a picture, or she accepts
an action that comes with one, and the request has no `image` block, the turn is
a plain `reply`: no prompt is composed, no `image_request` is sent, and the reply
is not told that a picture follows. Each `meta` frame of that reply carries
`image_withheld: true`, and so do its rows in both history routes, which is where
an async turn, a replay and a reload find it. The key is omitted everywhere else
and never appears with `image: true`.

| The client wants | It |
|---|---|
| the prompt, to draw now or to keep | sends `image` and reads `image_request` |
| no prompt, but to know there would have been a picture | omits `image` and reads `image_withheld` |
| neither | omits `image` and ignores the flag |

In a deployment with `[tasks.chat_image_prompt_compose]` and a judge prompt, the
judge is asked about a picture on every ordinary turn, with or without the block,
and the reply waits for that call.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "give me a smile",
        "client_msg_id": "01J3333333333333333333333A",
        "image": {
          "force": true,
          "style": "realistic",
          "aspect_ratio": "3:4"
        }
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

An `image` block signals the consumer handles image drawing this turn; the
engine composes the prompt and emits a single `image_request` frame (it never
draws on the chat stream). The composer is told what she is doing while an event
is live, so the picture agrees with it ([model-config.md](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)).

`ImageReplyParams` fields (all optional):

| Field | Type | Default | Notes |
|---|---|---|---|
| `force` | `bool` | `false` | Skip the decision for this turn: it is always `reply_image` (image only, no text reply), even while the persona is offline. Requires `[tasks.chat_image_prompt_compose]` to be configured (`422` otherwise), and `content` follows the ordinary non-empty rule. When `false` the judge decides whether an ordinary turn has a picture; without a judge it has none. A leftover `mode` key from the pre-1.0.1 contract deserializes and is silently ignored. |
| `style` | `"realistic"` \| `"semi_realistic"` \| `"anime"` | `"realistic"` | One of the three engine-owned style presets; `"realistic"` is the engine's built-in default. |
| `style_text` | `String` | none | The picture's style in the user's own words, up to 300 characters, in place of the preset `style` names (below). |
| `aspect_ratio` | `String` | none | Allowed: `1:1`, `3:4`, `4:3`, `9:16`, `16:9`; absent when omitted (the judge's answer → request → absent). Returns `422` if invalid. |
| `prompt_variant` | `String` | none | Selects a `[tasks.chat_image_prompt_compose].filter_prompt` variant: an index (`"0"`, `"1"`) or a key (`"a"`, `"b"`), depending on how that task is configured (see [model-config.md](model-config.md)). `"raw"` carries no special meaning: it selects a prompt only if the deployment configures a variant under that literal key, exactly like any other name. An index/key that doesn't match — `"raw"` included — falls back to the engine's built-in composer prompt, never a `422` or other error. Ignored when the task isn't configured, or configures a single plain prompt. |

**A style in the user's words (`style_text`).** Its whitespace, line breaks
included, is folded to single spaces and trimmed; an empty result reads as
absent, and more than 300 characters after folding is a `422`. The composer
reads the text as the style, writes it into the prompt it composes, and no
preset's sentence is added, so the text itself never reaches the picture model.
When the composer produces nothing and the engine falls back to a prompt of its
own, the text is ignored and the preset in `style` applies: send both. Absent,
the picture is composed as `style` says. The composer's side is in
[model-config.md](model-config.md#a-style-in-the-users-words).

**Reference selection (`image_ref`).** The judge's answer carries `image_ref`
(`"face"` | `"previous"`, default `"face"`) and rides on the `image_request`
frame (below) — the chat stream never resolves it to a URL itself. The
`previous`-with-no-image → `face` fallback, and the `face_ref_url` /
`prev_image_url` reference URLs, belong to the consumer's own image-vendor
call (the engine has no draw endpoint). The persisted `metadata.image` marker
records the composer's picture subject, the aspect ratio, and its `caption`
(the short line the composer returned alongside the prompt, or `None` when it
gave none — the chat history and the judge transcript read back only the
caption, never the long prompt; the composer's own `[最近场景]` shows an
earlier picture as `（发送了一张图片）`, without it), plus — only when the composer LLM call
succeeded — the audit trio `compose_variant` (the `filter_prompt` key/index
that was selected, absent for a plain or built-in prompt), `compose_model`,
and `compose_generation_id`. Absence of the trio means the turn had no
successful compose (fail-open degradation, or composer not configured). A
`compose_event_id` pointer is present whenever the audit write itself
succeeded — independent of whether the compose call did — and is the
reachable link to `engine.chat_images_events`, where the composed **wire**
prompt actually lives (the `metadata.image` marker never duplicates it); see
[LLM audit → Image-path event tables](llm-audit.md#image-path-event-tables).
The marker also records `image_ref` (`"face"` | `"previous"`), so the full
`image_request` payload stays recoverable after the fact (absent on rows
persisted before it was added).

Validation: `force`
while `[tasks.chat_image_prompt_compose]` is not configured → `422` (the
composer is the only prompt source; without it a forced image could only be a
generic portrait). An unsupported `aspect_ratio` returns `422 Unprocessable
Entity` (`code: "unprocessable"`) as a pre-stream error. All are pre-stream:
no user row is persisted.

**`image_request` SSE frame** — emitted once per image turn in place of any
in-engine draw. The engine composes the prompt; the consumer draws it via its
own image vendor (there is no engine draw endpoint). The chat stream itself
draws nothing, streams no image bytes, and persists no draw result.

```
data: {"type":"image_request","message_id":"01J...","composed_prompt":"5YaZ5a6e...","image_ref":"face","aspect_ratio":"3:4"}
```

| Field | Type | Notes |
|-------|------|-------|
| `type` | `"image_request"` | Frame type discriminator. |
| `message_id` | `String` | The real assistant `message_id`; key the draw and storage to it. |
| `composed_prompt` | `String` | base64(`STANDARD`, unwrapped) of the UTF-8 final wire prompt. Decode at the last hop and use verbatim as the provider text prompt — reconstruct no prompt logic. |
| `image_ref` | `"face"` \| `"previous"` | Which reference image the plan chose; the consumer resolves the actual URL. |
| `aspect_ratio` | `String` \| absent | The semantic aspect (`1:1`,`3:4`,`4:3`,`9:16`,`16:9`) or absent. The consumer owns aspect→resolution mapping; no width/height is sent. |
| `companion` | `{member_session_id, instance_id}` \| absent | On a [group](group-chat.md#the-director) image turn whose director seated a second person: fetch that persona's face reference too and draw both. Absent on every 1:1 turn, on a group turn with one person in the picture, and when the composer fell back to the speaker's solo portrait. |

**Full SSE frame sequences:**

- image-only: `meta(reply_image) → done → image_request → final`
- text + image: `meta(reply_text_image) → delta* → done → image_request → final`
- `ghost`: `meta(action_type=ghost) → done → final` — no `delta`, no `model` in `meta`, `usage` and `generation_id` are `null` in `done`. The companion stayed silent this turn; no chat model was called.
- reasoning: on a turn that asked the judge and got reasoning back, `reasoning*` precedes every shape in this list, ahead of `action_response` and `body_state`: `reasoning* → meta(reply) → delta* → done → final`
- action turn: the same shapes with `action_response` ahead of the first `meta` — `action_response → meta(reply) → delta* → done → final`; never `ghost`
- an accepted `photo`, `strip`, `ask_strip`, `ask_dancing`, `ask_wear`, `ask_wear_accessory` or together action with image capability: `action_response → meta(reply_text_image) → delta* → done → image_request → final`
- an accepted `date`: `action_response → meta(reply) → delta* → done → final`, with `activity` on `final`
- a turn with lingering effects, and every 1:1 turn past the offline and goodwill ghosts on a deployment with a judge prompt: `body_state` sits ahead of the first `meta`, after `action_response` when both are sent — e.g. `action_response → body_state → meta(reply) → delta* → done → final`
- `product_qa`: `meta(action_type=product_qa) → delta* → done → final` — only on the replay of a turn answered before v3.4.

The engine never draws and no draw-lifecycle frames exist: the consumer
receives `image_request` and calls its own image vendor.

The frame itself is wire-only. A consumer that was not connected when it
fired — an async turn, or a stream client that disconnected mid-turn — can
recover the same payload afterwards via
[`GET /comp/chat/{session_id}/messages/{message_id}/image-request`](#get-compchatsession_idmessagesmessage_idimage-request):
an image turn is recognizable in history by `metadata.image` on the
assistant row.

**Optional: bring your own key.** The body may include `byok` — an end
user's own OpenAI-compatible endpoints, model selection, fallback chain,
`retry_depth`, `output_regex` and `fallback_to_platform` — so this turn's
reply runs on the end user's account. The engine honours it only when the
request also carries `X-Byok-Caller-Secret` matching the deployment's
`BYOK_CALLER_SECRET`; otherwise `403 byok_forbidden`. An invalid block is
`400 invalid_payload`. Both are refused before any row is written. See
[byok.md](byok.md).

**Optional: bring your own character.** The body may include `character` — a
character card sealed under the instance's key. It is required when the
session's instance is a BYOC instance and refused (`400 invalid_payload`) on
any other. The engine honours it only when the request also carries
`X-Byoc-Caller-Secret` matching the deployment's `BYOC_CALLER_SECRET`;
otherwise `403 byoc_forbidden`. A card that does not open under the instance's
key is `403 byoc_card_rejected`; one that is malformed or not a valid card is
`400 invalid_payload`. All are refused before any row is written. It combines
with `byok`: the card supplies the character, the `byok` block the reply
model. See [byoc.md](byoc.md) and [BYOC](#bring-your-own-character-byoc).

### `POST /v2/comp/session/{session_id}/message/async`

Enqueue-only chat turn — the async alternative to the stream endpoint above,
for callers that cannot hold an SSE connection open (bot gateways, background
senders). Same body (`StreamSendRequest`) and the same validation and
auth/ownership/`wrong_channel` checks as `message/stream` (`client_msg_id` is
required on both), and no reply is ever returned here: a background worker
drives the same generation pipeline and the reply lands in
`engine.chat_messages`, picked up via the history route or Supabase
Realtime. The queue row (`chat_turn_queue.params`) keeps the request as sent,
the action included, so a queued or revived turn runs as asked; no route reads
it back, and it goes with its message.

The pre-rename path `POST /v2/comp/chat/{session_id}/message/async` was removed in 1.6.0 and now 404s (for an authenticated request; `require_auth` still 401s first) — see [`docs/migrating/v1-6-0-async-chat.md`](migrating/v1-6-0-async-chat.md).

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"content":"hi","client_msg_id":"01J3333333333333333333333A"}' \
  http://localhost:8080/v2/comp/session/<session_id>/message/async
```

| Case | Response |
|---|---|
| New message enqueued | `202 {"status":"queued","user_message_id":...}` |
| Redelivery of a still-pending/claimed `client_msg_id` | `202 {"status":"already_queued",...}` |
| Redelivery of an already-processed `client_msg_id` | `200 {"status":"already_completed",...}` |
| Redelivery of a terminally failed `client_msg_id` | `200 {"status":"failed",...}` — retry with a fresh `client_msg_id` |
| Per-session pending depth over `CHAT_QUEUE_PENDING_CAP` | `429 rate_limited` |
| Body carries `byok` | `400 invalid_payload` — BYOK is stream-only |
| Body carries `character` | `400 invalid_payload` — BYOC is stream-only |
| Session belongs to a BYOC instance | `400 byoc_unsupported` — its turn would run in a worker that never holds the card |
| Other pre-stream failures | same `StreamPreError` shape and codes as `message/stream` above |

One turn of a session runs at a time, and the newest pending message goes first.

**A burst is answered once.** The first message starts at once. Plain text
messages that arrive while it is being generated wait, and are then taken
together as one turn: one reply, attached to the newest of them, written with
all of them in view.

- A message is answered on its own, and never merged, when it carries an
  `action`, an `image_url`, a `reply_to_message_id` or an `outfit`, or asks for
  a picture with `image.force: true`. An `image` object that only states a
  style or an aspect ratio does not count. Such a message also ends the merge:
  what was sent before it is a turn of its own.
- The turn runs with the parameters of the newest message (`tier`, the scopes,
  `prompt_traits`, the locale).
- To the models the burst is one user message, its lines joined by newlines.
  Every line stays its own row: in the history, in memory, and in the exports.
- Affinity moves once, and her reaction, if any, goes on the newest message.
- A turn that fails for good leaves one `system_error` notice, on the newest
  message.
- Sending a merged message's `client_msg_id` again answers with the state of the
  turn it was merged into.
- Merged messages count toward `CHAT_QUEUE_PENDING_CAP` until their turn is over.

The [`turn`](#get-compchatsession_idhistorylimit20offset0) of each user row in
the history says whether she is still writing, and which message carries the
reply.

Worker config (`CHAT_QUEUE_*` env vars): see
[Deploying → Operational notes](deploying.md#operational-notes). Design:
[async chat endpoint](superpowers/specs/2026-08-20-async-chat-endpoint-design.md),
[burst merge](superpowers/specs/2026-12-27-async-burst-merge-design.md).

### `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`

Revise a picture the character already sent. `{message_id}` is an image turn —
a message whose history entry carries `"image": true`. The engine composes a new
image prompt from that picture's subject plus the instruction, persists a new
image-only assistant message, and returns its `image_request` payload; the
consumer draws it, exactly as for a chat image turn.

```json
{
  "instruction": "换套衣服",
  "style": "realistic",
  "aspect_ratio": "3:4",
  "prompt_variant": "a",
  "persist_instruction": true,
  "evaluate_affinity": true,
  "reply_with_text": 0.4,
  "tier": "gold",
  "prompt_traits": [{ "tag": "allow_nsfw", "text": "…" }]
}
```

- `instruction` — required, non-blank, ≤4096 chars. What to change, in the
  user's words. Without `persist_instruction` it is an input to a picture, not
  a chat message: recorded on the audit row and never persisted as
  conversation.
- `style` — `realistic` (default) | `semi_realistic` | `anime`. Pass the style
  the source was drawn with; the engine does not record it on the message.
- `style_text` — the style in the user's own words, in place of the preset, by
  the rules of the chat turn's
  [`style_text`](#post-compchatsession_idmessagestream). An edit has no fallback
  prompt: when the composer produces nothing, the edit fails as it does without
  the text.
- `aspect_ratio` — `1:1` | `3:4` | `4:3` | `9:16` | `16:9`. Defaults to the
  source turn's.
- `prompt_variant` — selects a `[tasks.chat_image_edit_compose].filter_prompt`
  variant, with the same rules as the chat path's `image.prompt_variant`.
- `persist_instruction` — default `false`. When set, the instruction is
  persisted as an ordinary `role='user'` message quoting the source turn
  (`metadata.reply_to_message_id`, the same key the chat path writes), and the
  new image row hangs off it instead of inheriting the source's turn. History
  then replays the exchange: user instruction → assistant picture. The row is
  a real user message — visible to companion context, memory extraction and
  later affinity evaluation like anything else the user said. It carries
  `metadata.image_edit = true`, and the [views reader](insights.md#what-is-read)
  passes it over.
- `evaluate_affinity` — default `false`. When set, the turn goes through the
  standard per-turn affinity judge: the instruction is what the user said, the
  new picture's caption is what the character answered. Detached — the response
  never waits on the judge. Orthogonal to `persist_instruction` (the judge
  reads the instruction either way); when an instruction row was persisted it
  anchors the affinity event's `user_message_id`, and the turn counts toward the
  lines' [windows](affinity-model.md#windows) as a typed message does. Without
  one the judge reads only the `warmth` and `patience` levels, and no line moves. Overridden by
  `reply_with_text` — the full pipeline it starts already includes the judge.
- `reply_with_text` — absent by default; `0.0`–`1.0`, else 422. Requires
  `persist_instruction` (silently inert without it). When present, the edit is
  a **full chat turn**: the whole post-turn pipeline runs afterward — affinity,
  memory, the views reader, exactly as after a chat turn — and the value is the
  probability that the character also says something with the picture. `0`
  never (`reply_image` every time), `1` always (`reply_text_image` every
  time), in between the engine rolls — the dice stand in for the PDE, which
  this endpoint never consults. The text half is a real companion-model reply
  driven by the persisted instruction row (history, memory recall and
  relationship context included) and lands in the same assistant row as the
  picture, chat-shaped, after the same `output_regex` strip as a chat reply
  (see [model-config.md](model-config.md)). A failed or blank text half degrades the turn to
  `reply_image` — the picture is the turn's substance — and the row's failure
  columns keep the evidence. The text half has no outfit line, and the edit
  neither asks the [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
  nor changes the outfit later replies carry, since an edited picture stores
  no outfit. Nor does the text half have a place line: the edit asks
  neither the [scene director](model-config.md#taskspde_scene--the-scene-director-opt-in)
  nor the scene secretary.
- `tier` / `prompt_traits` — the text half's, with the chat path's meaning
  exactly: `tier` selects the `[tasks.chat_companion.tiers.<tier>]` model and
  `allow_traits`, and `prompt_traits` are injected after that gating (see
  [prompt-traits.md](prompt-traits.md)). `prompt_traits` are validated on every
  call (400 when malformed); both are inert unless `reply_with_text` rolls a
  text half. The assistant row's `metadata.prompt_traits` / `metadata.tier`
  carry the same audit copy as a chat turn.
- `user_timezone`, `user_country`, `user_region` — the chat body's user locale
  (see the stream endpoint). Only a rolled text half reads them; they are
  recorded on that row's metadata.
- `character` — a sealed character card, for a session whose instance is a
  BYOC instance: required there, refused on any other. Needs
  `X-Byoc-Caller-Secret`. The picture is revised from the card's `appearance`.
  See [byoc.md](byoc.md).

```json
{
  "message_id": "…",
  "edit_of": "…",
  "composed_prompt": "<base64>",
  "image_ref": "previous",
  "aspect_ratio": "3:4",
  "caption": "换了条裙子",
  "instruction_message_id": "…",
  "action_type": "reply_text_image",
  "reply_text": "新造型来啦，你看看喜欢吗"
}
```

`instruction_message_id` is present only when `persist_instruction` was set:
the persisted instruction message, so a client can render the user bubble
without refetching history.

`action_type` says what the turn is: `reply_text_image` when the
`reply_with_text` dice rolled a text half and it landed, `reply_image`
otherwise — including every call without `reply_with_text`. `reply_text` is
present exactly on `reply_text_image` turns.

`composed_prompt` is base64(STANDARD) of the UTF-8 wire prompt — the same
encoding as the SSE `image_request` frame and the recovery endpoint, so an
existing draw path consumes it unchanged. `image_ref` is always `previous`, and
on an edit turn that means **the `edit_of` picture**, not whatever the consumer
drew last.

The new message is an ordinary image turn: it appears in history with
`"image": true` and its prompt is recoverable via
`GET /comp/chat/{session_id}/messages/{message_id}/image-request`. Its
`metadata.image` additionally carries `edit_of`. An edit can itself be edited.

Nothing else about a turn runs on this call by default: no PDE decision, no
affinity movement, no memory or views extraction. Two opt-ins widen that:
`evaluate_affinity` runs the affinity pass alone, nothing else; and
`reply_with_text` turns the whole call into a full chat turn (see above).
Without `persist_instruction` the
new row inherits the source's `user_message_id` — the edit belongs to the turn
the original picture answered; with it, the new row's `user_message_id` is the
persisted instruction message. A life event's picture (`POST …/events`) answers
no user message, so editing one needs `persist_instruction: true`; without it
the call is a `409`.

On a [date](activities.md)'s sub-session, while the date runs, the edit reads
and writes the relationship on the date's parent session, and the affinity
pass of `evaluate_affinity` or `reply_with_text` records the turn unjudged, as
every date turn is.

| Status | Meaning |
|---|---|
| 400 | malformed `prompt_traits`; `character` missing on a BYOC instance, present on any other, or not a valid sealed card (`invalid_payload`) |
| 401 | missing or invalid bearer |
| 403 | not your session; `byoc_forbidden` (the caller secret is missing or wrong); `byoc_card_rejected` (the card does not open under the instance's key) |
| 404 | unknown session, or no such message in it |
| **409** | the message exists but is not an image turn; or it answers no user message (a life event's picture) and `persist_instruction` is not set; or the session is a group session (`message` contains `wrong_channel`); or the session is a date's sub-session and the date is over (coded body, `code: "activity_ended"`) |
| 422 | blank `instruction`, unsupported `aspect_ratio`, or a `style_text` that is too long |
| 501 | neither `[tasks.chat_image_edit_compose]` nor `[tasks.chat_image_prompt_compose]` is configured |
| 429 | per-user in-flight cap reached (3, shared with chat/voice/compose) |
| 5XX | composer chain exhausted — the provider's own status and body, as on the compose endpoint. **No message is persisted**; retry is safe |

A body that fails to deserialize (missing `instruction`, wrong type for
`style`) or a malformed path UUID is rejected by axum's extractors before any
of the above, with a framework-shaped plain-text 400/422 — not the
`{"error", "message"}` shape this endpoint returns. The 422 cases in the table
above (blank `instruction`, unsupported `aspect_ratio`, a `style_text` that is too long) are ones the request
deserialized successfully into, gated after ownership and state as described.

Requires `[tasks.chat_image_edit_compose]` **or** `[tasks.chat_image_prompt_compose]`:
with only the latter, edits run on the chat composer's chain using the engine's
built-in edit prompt.

### `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose`

Start a job that writes an image-to-video prompt for a picture the character
sent. `{message_id}` is an image turn — a message whose history entry carries
`"image": true`. The consumer feeds the prompt and the picture to its own
image-to-video model: the engine draws no video and stores none. The job
writes no message and changes nothing about the session — no affinity, no
memory, no scene state, no unread count — and she does not know a video was
made.

```json
{ "image_url": "https://cdn.example/drawn.png", "content": "让她转过来笑一下" }
```

Both fields are optional; a request with neither sends `{}`.

- `image_url` — the picture as drawn: an absolute http(s) URL with a host,
  the rule of the chat body's `image_url`. It is passed to the model as an
  image and is not stored. Without it the model is told the picture's
  composed subject instead, which may differ from what the image model drew.
- `content` — what the user wants to see happen, in their words. Trimmed; at
  most 4096 chars; a blank one is none.

```json
{ "job_id": "…", "status": "pending" }
```

`202`. The job runs on after the response; read it with
[the route below](#get-v2compsessionsession_idmessagemessage_idvideocomposejob_id).
Each request is a new job: there is no idempotency key, and a repeat for the
same picture runs, and is billed, again.

The video model sees the picture, so the prompt says only what the picture
cannot show. The job reads:

| Read | From |
|---|---|
| the event she was in the middle of, and in an intimate scene which side led | the picture's own audit row: what its composer was given as `[此刻状态]` and `[亲密]` |
| what she said with the picture | the image row's own text, and the picture's caption |
| what the user asks to see | `content` |
| the picture | `image_url`; without it, the picture's composed subject |

It reads neither her persona nor the conversation before or after the
picture, and nothing of the session as it is now. Under the built-in prompt
the answer is one short line of plain English: the action that comes next,
how she moves, and the camera
([model-config.md](model-config.md#taskschat_video_prompt_compose--video-prompt-composer-opt-in)).

The job holds one of the user's three in-flight slots (shared with chat,
voice, compose and image edit) until it ends, so three running jobs answer
the user's next streamed chat turn with `429`.

A [date](activities.md)'s sub-session is accepted, ended or not. A BYOC
instance needs no card and no caller secret here: the persona is not loaded.

| Status | Meaning |
|---|---|
| 401 | missing or invalid bearer |
| 403 | not your session |
| 404 | unknown session, or no such message in it; or the session was archived, or its user erased |
| **409** | the message exists but is not an image turn; or the session is a group session (`message` contains `wrong_channel`) |
| 422 | `image_url` is not an absolute http(s) URL with a host, or `content` is over 4096 chars |
| 501 | `[tasks.chat_video_prompt_compose]` is not configured |
| 429 | per-user in-flight cap reached (3, shared with chat/voice/compose) |

The checks run in this order: the session and the message (`403`, `404`,
`409`), the body (`422`), the task (`501`), the slot (`429`). A body that
fails to deserialize is rejected by axum's extractors before any of them,
with a framework-shaped plain-text 400/422.

### `GET /v2/comp/session/{session_id}/message/{message_id}/video/compose/{job_id}`

Read a job the route above started.

```json
{ "job_id": "…", "status": "ok", "prompt": "<base64>",
  "created_at": "2026-12-05T12:00:00Z", "finished_at": "2026-12-05T12:00:41Z" }
```

- `status` — `pending`, `ok` or `failed`.
- `prompt` — on `ok` only: base64(STANDARD) of the UTF-8 prompt, the encoding
  of `composed_prompt` on the image routes. It is the model's own text: the
  engine adds no appearance or style to it, since the reference picture
  carries those.
- `error` — on `failed` only, one short tag: `upstream_error` or
  `gateway_error` (the last model failed in transport or ran past its limit),
  `empty` or `empty_prompt` (it answered with nothing), or `abandoned` (the
  engine stopped while the job ran). The caller's choice is only whether to
  ask again; the typed failures stay in the job's row
  ([llm-audit.md](llm-audit.md#enginechat_video_events)).
- `finished_at` — absent while the job runs, and on an abandoned one.

Nothing pushes the result; poll. A `pending` job older than every attempt's
limit plus a minute — `(1 + retry_depth) × timeout_secs + 60` seconds, 5
minutes with the defaults — reads `failed` / `abandoned`: a job is a task in
the engine's process, and a restart drops it. That reading is derived when
the job is read; the row stays `pending`.

| Status | Meaning |
|---|---|
| 401 | missing or invalid bearer |
| 403 | not your session |
| 404 | unknown session, no such message in it, or no such job on that message |
| **409** | the message is not an image turn; or the session is a group session (`message` contains `wrong_channel`) |
| 501 | `[tasks.chat_video_prompt_compose]` is not configured |

### Streaming `/open`, `/events` and `/life-choices`

The three routes below each generate one of her messages. By default they
answer with one JSON body once the message is stored. Each can instead answer
as a server-sent event stream, in the frames of
[the chat stream](#post-compchatsession_idmessagestream), so her words arrive
as they are generated and what is known before generation arrives first.

**Asking for it.** Either is enough:

- `"stream": true` in the request body, or
- an `Accept` header that lists `text/event-stream` (`*/*` and a range with
  `q=0` do not count).

Everything a route refuses before generating (`400`, `403`, `404`, `409`,
`422`, `429`) is still a plain HTTP status with its usual body. Past those
checks the response is `200 text/event-stream`, and any later failure is a
frame.

**Frames.**

| Route | Frames |
|---|---|
| `/open` | `meta` → `delta`… → `done` → `final`. When she does not speak first: `final` alone. |
| `/events` | `event` → `meta` → `delta`… → `done` → `image_request`? → `final`. When nothing is drawn, or the event is one she does not tell: `event` → `final`. |
| `/life-choices/{choice_id}` | `resolved` → `meta` → `delta`… → `done` → `image_request`? → `final`. When she says nothing: `resolved` → `final`. |

Any of these can end early in a terminal `error`. Before or between these frames come `reasoning` frames carrying the message's `message_id` when her model returns reasoning; they can precede `meta`, which waits for the first visible text.

```text
data: {"type":"event","event":{"kind":"temp_work","category":"mid","offline":false,"started_at":"2026-11-10T08:00:00Z","ends_at":"2026-11-10T12:00:00Z","message_id":"019a6c1e-7f3a-7c0e-9d51-2b8f4f0f6a11","text":null,"beats_left":0}}

data: {"type":"meta","message_id":"01KA...","action_type":"proactive"}

data: {"type":"delta","message_id":"01KA...","content":"外面突然"}

data: {"type":"delta","message_id":"01KA...","content":"下大雨了"}

data: {"type":"done","message_id":"01KA...","truncated":false,"usage":null,"generation_id":"gen-abc","sent_at":"2026-11-10T08:00:04.512Z","occasion":"event"}

data: {"type":"final","filtered":false,"prompt_injected":[],"tier":null,"retries_chat":0,"retries_filter":0}
```

- **`event`** (`/events`, always first): `event` is the response's `event`
  object, or `null` when nothing was drawn. With a `message_id` it is the
  event as drawn and **not stored yet**: it is stored together with her
  message, so keep it only once the `done` for that message arrives, and
  then move its start to `done.sent_at`, keeping its length. Without a
  `message_id` (an event she does not tell) it is already stored. A
  `sudden_desire` she [tells as an ask](#post-v2compsessionsession_idevents) is
  the exception: it is stored before the frame, starts at its own `started_at`,
  and stays if no `done` follows. The
  frame's `message_id` is the row's UUID; `meta.message_id` is the same id as
  a ULID string.
- **`resolved`** (`/life-choices`, always first): `status`, `affinity` and
  `event` as in the JSON response (`event` omitted when the answer started
  none), sent once the answer is committed. Nothing after it can undo it.
- **`meta`**: `action_type` is `proactive`. `message_id` is the id the row
  is stored under, so the streamed message can be matched against the same
  row from history or a change feed. It is sent when her first text is ready,
  so a blank reply has no `meta`.
- **`done`**: sent after the row is stored. Besides the chat stream's
  fields it carries `sent_at` (the row's) and `occasion` (as in the JSON
  `greeting` / `message` object). `truncated` is always `false`.
- **`image_request`**: on an event that carries her picture, and on her reply
  to an accepted `bathe_together`, `body_wash_together` or `hot_tub_together`
  that carries hers, after `done`, as on a chat turn.
- **`final`**: as on a chat turn; `retries_chat` is the index of the model
  that served. `llm_attempts` / `gateway_errors` hold her reply's failed
  attempts only: those of a picture's composer and wardrobe steward are
  on the picture's audit row
  ([LLM audit](llm-audit.md#enginechat_images_events)).
- **`error`**: the chat stream's frame, plus one code of its own,
  `superseded` (never retryable): she was speaking when something else
  landed first (a newer message, another event, a concurrent call that won
  the same key), and her message was not stored.

**What exists.** Whatever way the stream ends, in `final`, in `error` or by
the connection dropping:

- A message exists once its `done` has arrived. Drop a `meta` whose `done`
  never came.
- On `/events`, an `event` that named a `message_id` exists once that `done`
  has arrived; otherwise withdraw it. This covers a blank narration
  (`event` → `final`) as well as an `error`. A `sudden_desire` may have been
  stored all the same (above): the same key then returns it, with no message.
- On `/life-choices`, the answer in `resolved` stands whatever follows. An
  `error` after it is always `retryable: false`: a second answer is `409`.

To learn what did land after an `error` or a dropped connection, call
`/open` or `/events` again with the same key: a key that holds a stored
message replays it (below), and otherwise the call is a fresh one. For
`/life-choices`, read the session's history.

**Replays.** A key that already holds a message (`event_key`, `open_key`, or
the day of a birthday or holiday greeting) streams the stored row and
generates nothing: `meta`, one `delta` with the whole content, `done`,
`image_request` if the row has a picture, `final`; on `/events` the `event`
frame comes first and is the stored event.

**Differences from the chat stream.** The generation runs inside the
response: if the connection drops, generation stops and nothing is stored (on
`/life-choices` the answer is already in; only her reply is lost). Once her
text has started, no other model takes over: a failure mid-reply is an
`error`. A reply the model cut short (`length`, `content_filter`) is stored
as it is.

### `POST /v2/comp/session/{session_id}/open`

Tell the engine the user just entered a session. The persona can speak first
for one of three reasons:

- **The persona's birthday — the engine's call.** Without `occasion`: when the
  persona's `art_metadata.birthday` (`"MM-DD"`) is today on the persona clock
  and nobody has spoken in the session since that local midnight, the persona
  speaks first. The persona clock is `art_metadata.timezone`, then
  `user_timezone`, then `Asia/Singapore`. A birthday outranks a holiday on the
  same day.
- **A holiday — the engine's call.** Without `occasion`: when it is a holiday
  in the user's timezone (same sources as the chat body's holiday line, today
  only) and nobody has spoken in the session since the user's local midnight,
  the persona speaks first. An opener from an earlier `occasion` call today,
  or a life event's message, counts as having spoken.
- **An occasion — the caller's call.** With `occasion`, the persona speaks
  first when the occasion is true of the session.

Either way one assistant message is generated, persisted and returned.
Otherwise `greeting` is `null`. It is also `null`, without generating, while
an offline life event of the persona is under way (see
[the events route](#post-v2compsessionsession_idevents)), and while a
[date](activities.md) of the persona is under way. A date that has ended and is
not settled yet is settled first, before the call decides anything; while
another request settles it, `greeting` is `null`.

```json
{
  "user_timezone": "Asia/Taipei",
  "user_country": "TW",
  "tier": "gold",
  "memory_scope": "neutral_and_relationship",
  "occasion": "returning",
  "open_key": "visit-01J9ZK3"
}
```

Every field is optional. The three locale fields follow the chat body's rules.
`tier`, `prompt_traits`, `memory_scope`, `affinity_scope` and `audit` shape the
message as they shape a chat reply. The engine does not keep them between
calls (the message row records them as an audit copy), so send the same
values a chat turn would. A holiday needs a valid `user_timezone`; a birthday
does not. Without `occasion`, on a day that is neither, the call returns
`null`.

| `occasion` | The persona speaks first when | The engine tells the persona |
|---|---|---|
| `first_meet` | the session has no messages at all | you have not talked before |
| `returning` | the user has sent at least one message in the session | how many days since the user's last message |
| `just_opened` | always | the user just opened the chat |
| `check_in` | the user has sent at least one message in the session | you still have on your mind what the user last talked about and want to ask how it went |
| `event_beat` | an event of hers under way has a [script](life-events-needs.md#the-script-of-an-event) with a beat not yet spoken | the next beat |

**`event_beat`** has her go on with the event she is in, one beat per call. The incident's beats go
before the background's, and any of her 1:1 text sessions can speak them. It returns `null`, without
generating and without taking a concurrency slot, when there is no script (yet), no beat is left, or
the event has ended. A beat counts as spoken only once its message is stored, so a call that fails or
yields leaves it for the next one. The engine sets no gap between beats: read `beats_left` from
[`/effects`](#get-v2compsessionsession_ideffects) and pace them yourself.

`open_key` is required with `occasion` and rejected without it: 1–128
characters of `[A-Za-z0-9_.:-]`, scoped to the session. The same key returns
the same message, whatever `occasion` the repeat names; a new key can produce
a new one. How often and when to ask is the caller's policy — the engine sets
no cap, and it does not check whether a reply to the user's last message is
still on its way. Don't name an occasion while one is: the persona would
answer that message in the opener, and the real reply would follow. An
occasion that is not true of the session returns `null` without generating.

```json
{ "greeting": { "message_id": "01J…", "content": "好久不见，最近忙什么呢", "sent_at": "…", "occasion": "returning" } }
```

`occasion` in the response is `birthday`, `holiday`, `first_meet`,
`returning`, `just_opened`, `check_in` or `event_beat`. The same message shape carries `event` on a life
event's message (see the events route below) and `life_choice` on her ask of a
life choice and on her answer to the user's reply (see the life-choice route
below).

- **Synchronous:** one generation, a few seconds. Don't block UI on it. To
  receive her words as they are generated, ask for the stream: see
  [Streaming `/open`, `/events` and `/life-choices`](#streaming-open-events-and-life-choices).
- **Idempotent:** per session and local date for a birthday or holiday
  greeting (the persona's date for a birthday, the user's for a holiday), per
  session and `open_key` for an occasion. Once a message is written, a
  repeat call returns it and does not generate again. A call that returned
  `null` wrote nothing, so a repeat can still generate.
- **The user wins a race.** If a message other than a birthday or holiday
  greeting lands in the session while an occasion's message is generating,
  nothing is written and the call returns `null` — or, when that message is a
  concurrent call's opener under the same key, returns it.
- **Persisted like any reply.** The message is an ordinary assistant row
  (`assistant_action_type = 'proactive'`, no `user_message_id`), unread until
  `POST /comp/chat/{session_id}/read`. Change feeds and both history routes
  see it.
- **Errors:** `400` with `code: "invalid_payload"` for `occasion` without
  `open_key`, `open_key` without `occasion`, or a malformed `open_key`; `422`
  for an unknown `occasion`. Session checks as on the stream endpoint (`403`,
  `404`, `409` for a voice or group session or a date's sub-session), `429` at the per-user in-flight cap. A
  failed generation returns the upstream error the image endpoints return and
  persists nothing; the next open (with the same key) retries. A BYOC
  instance's session is `400 byoc_unsupported`: the route needs a character
  the request does not carry.

### `POST /v2/comp/session/{session_id}/events`

Ask for something to happen in the persona's day. The caller decides when to
ask; the engine decides whether and what. It draws one kind of event, or none,
and the persona tells the user in one proactive message — except the offline
kinds, which make her unreachable and are announced only in part (below). Nothing
is drawn while she waits for the user's answer to one of her life choices (see
[the life-choice route](#post-v2compsessionsession_idlife-choiceschoice_id)), nor
while a [date](activities.md) of hers is not settled yet, nor during the hours
of her night's sleep. While
an event lasts, the judge and the reply know she is in it (see
[model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge)).
How the draw works and how events and the persona's needs fit together is in
[life-events-needs.md](life-events-needs.md).

```json
{
  "event_key": "day-01J9ZK3",
  "kinds": ["temp_work", "animal_encounter", "business_trip"],
  "user_timezone": "Asia/Taipei",
  "tier": "gold"
}
```

| Field | Rules |
|---|---|
| `event_key` | required: 1–128 characters of `[A-Za-z0-9_.:-]`, scoped to the session. The same key returns the same event |
| `kinds` | optional. Absent or `null`: every kind. An array allows the listed kinds (`[]`: nothing is drawn). An object `{"allow": […], "disallow": […]}` allows what `allow` lists (absent or `null`: every kind; `[]`: none) minus what `disallow` lists; a kind in both is not drawn, and `{}` allows every kind. An unknown key in the object or an unknown kind is a `422`, and so is `taking_space`, `fell_out`, `traveling_together`, `bathing_together`, `on_a_date`, `showering_together`, `sauna_together`, `custom_together`, `formal_dinner_together`, `taken_away` or any of the fifty-eight kinds the other together actions place: the engine places those itself and never draws them |
| `user_timezone`, `user_country`, `user_region`, `tier`, `prompt_traits`, `memory_scope`, `affinity_scope`, `audit` | as on `/open`, for generating the message |
| `image` | optional: `{"style", "style_text", "aspect_ratio", "prompt_variant"}`, each as on a chat turn's `image` (no `force`; an unsupported `aspect_ratio` or a `style_text` that is too long is a `422`). The caller handles images: a `taking_selfie` or `strip` message then carries her picture, when `[tasks.chat_image_prompt_compose]` is configured (below). Absent, or no composer: words only. Every other kind ignores it |
| `outfit` | optional: what she wears, as on a chat turn — typically one of her wardrobe entries, not checked against it; 1–64 characters after trim, blank reads as absent, longer is a `422`. Her words follow it, and so does her picture. On a `strip` she has just taken it off: 刚把「{outfit}」脱了, or 刚把衣服脱了 without one. Absent: no outfit in her prompt, and the composer dresses her from the scene; with the [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) on, the steward dresses her picture, and her prompt carries her stored outfit, when it was stored in the last 45 minutes and the steward dressed it; with the steward on or off, her prompt carries her stored outfit when it is what she changed into for an accepted `ask_wear` |

Kinds fall into four categories. `short` and `mid` are incidents; `body` and
`trip` are backgrounds that last days, during which incidents still happen.
`period` and `period_scare` are neither while they last: they are her cycle,
which runs beside both ([her cycle](life-events-needs.md#her-cycle)).

| `category` | `kind` | Lasts | What happens to her |
|---|---|---|---|
| `short` | `police_encounter` | 30 min | the police stop her |
| `short` | `animal_encounter` | 1 h | she meets a stray animal |
| `short` | `hit_stranger` | 1 h | she hit a stranger |
| `short` | `hit_superior` | 1 h | she hit someone above her |
| `short` | `hit_client` | 1 h | she hit a client |
| `short` | `sudden_desire` | 1 h | she suddenly wants it |
| `short` | `showering` | 30 min | she is about to shower |
| `short` | `bathing` | 1 h | she is in the bath |
| `short` | `on_the_way` | 30 min | she is on her way somewhere (only on a trip, a business trip included) |
| `short` | `period_scare` | until 1–3 d after her period is due | her period is late — a false alarm; drawn only in the three days before it is due |
| `short` | `pregnancy_scare` | 1 h | a pregnancy test comes up positive — a false alarm |
| `short` | `got_bumped` | 30 min | someone or a vehicle brushes into her on foot |
| `short` | `want_quarrel` | 1 h | she is seething and wants to quarrel with the user |
| `short` | `want_quarrel_stranger` | 1 h | a stranger has set her off and she wants to quarrel with them |
| `short` | `want_quarrel_superior` | 1 h | she is seething at someone above her and wants to quarrel with them |
| `short` | `want_quarrel_client` | 1 h | she is seething at a client and wants to quarrel with them |
| `short` | `scolded_by_stranger` | 1 h | a stranger told her off in the street |
| `short` | `scolded_by_superior` | 1 h | someone above her told her off — a boss, a manager, a master, a sovereign, by her world |
| `short` | `scolded_by_client` | 1 h | a client told her off |
| `short` | `saw_bag` | 1 h | she has her eye on a bag (female persona) |
| `short` | `saw_clothes` | 1 h | she has her eye on a piece of clothing (female persona) |
| `short` | `admiring_scenery` | 1 h | she is taking in a view |
| `short` | `admiring_art` | 1 h | she is at an exhibition, in front of a piece |
| `short` | `taking_selfie` | 30 min | she has just taken a selfie and wants to show it; with `image` in the request, the message carries it |
| `short` | `strip` | 30 min | she has just undressed for the user (rung 3, a romance-compatible pair); with `image` in the request, the message carries her picture |
| `short` | `bird_encounter` | 30 min | a bird has landed near her |
| `short` | `ex_wants_back` | 1 h | her ex wants to get back together |
| `short` | `want_to_quit_job` | 1 h | she is thinking of quitting her job (a persona with a job) |
| `short` | `pondering_life` | 1 h | she is lost in thought about her life |
| `short` | `streaking` | 30 min | on a whim, she has just run a lap naked (rung 3, a romance-compatible pair) |
| `short` | `want_to_see_sea` | 1 h | she badly wants to see the sea (never in `undersea`) |
| `short` | `want_hot_spring` | 1 h | she badly wants a hot spring |
| `short` | `want_sauna` | 1 h | she badly wants a sauna |
| `short` | `got_lost` | 1 h | she has lost her way (only on a trip, her own or one with the user) |
| `short` | `drinking` | 30 min | she is drinking (a persona whose `alcoholic` is `true`) |
| `short` | `smoking` | 30 min | she is smoking (a persona whose `smoking` is `true`) |
| `short` | `smoking_weed` | 30 min | she is smoking weed (a persona whose `drug` is `true`) |
| `short` | `just_have_sex` | 30 min | she has just had sex, and tells the user (rung 3) |
| `short` | `masturbating` | 30 min | she is masturbating (a sex addict, rung 3) |
| `short` | `missed_ride` | 1 h | she has missed her ride (only on a trip, a business trip included) |
| `short` | `using_toilet` | 30 min | she is in the bathroom (never a machine persona, and never in `no_toilets`, a world without toilets) |
| `short` | `doing_makeup` | 30 min | she is doing her makeup (female persona) |
| `short` | `changing_clothes` | 30 min | she is changing clothes (female persona; never in `unclothed`) |
| `short` | `raining` | 1 h | it is raining outside (never in `undersea`) |
| `short` | `thundering` | 30 min | it is thundering outside (only right after rain) |
| `short` | `snowing` | 1 h | it is snowing outside (only in December, January and February on her clock; never in `always_raining` or `undersea`) |
| `short` | `flash_of_inspiration` | 30 min | an idea has just struck her |
| `short` | `creating` | 1 h | she is making something |
| `short` | `watching_tv` | 1 h | she is watching television (only in a world that has it) |
| `short` | `listening_to_radio` | 30 min | she is listening to the radio (only in a world that has it) |
| `short` | `reading_newspaper` | 30 min | she is reading a newspaper (only in a world that has it) |
| `short` | `want_to_play_water` | 1 h | she badly wants to play in the water |
| `short` | `want_to_swim` | 1 h | she badly wants to go for a swim |
| `mid` | `temp_work` | 4 h | she is called in to work |
| `mid` | `ex_message` | 3 h | her ex texts her |
| `mid` | `got_hit_by_stranger` | 4 h | a stranger hit her |
| `mid` | `got_hit_by_superior` | 4 h | someone above her hit her |
| `mid` | `got_hit_by_client` | 4 h | a client hit her |
| `mid` | `breakup` | 4 h | she just broke up |
| `mid` | `working_out` | 1–2 h | she is working out |
| `mid` | `reading` | 1–3 h | she is reading |
| `mid` | `gaming` | 2–4 h | she is gaming |
| `mid` | `away_from_phone` | 1–3 h | she is not looking at her phone (offline) |
| `mid` | `unwell` | 1–4 h | she feels unwell |
| `mid` | `busy` | 1–3 h | she is busy (offline) |
| `mid` | `in_battle` | 2–4 h | she is in the thick of a hard fight — a business dinner, a negotiation, or a real battle, by her world (offline) |
| `mid` | `napping` | 1–4 h | she is taking a nap (offline) |
| `mid` | `out_shopping` | 2–4 h | she is out shopping (offline for a female persona) |
| `mid` | `bros_gathering` | 2–4 h | she is at a gathering of brothers (offline) |
| `mid` | `sis_gathering` | 2–4 h | she is at a gathering of sisters (offline) |
| `mid` | `on_the_road` | 2–4 h | she is on a long stretch of travel (only on a trip, a business trip included; only in a world that has it) |
| `mid` | `watching_show` | 2–3 h | she is at a show |
| `mid` | `having_sex` | 1–2 h | she is having sex (a sex addict; offline, never announced) |
| `mid` | `want_to_go_out` | 1–3 h | she badly wants to get out |
| `mid` | `want_to_go_home` | 1–3 h | she badly wants to go home |
| `mid` | `on_a_boat` | 1–2 h | she is on a boat (only on a trip, a business trip included) |
| `mid` | `on_a_cruise` | 2–4 h | she is on a cruise ship (only on a trip that is not a business trip; only in a world that has it) |
| `mid` | `on_a_bus` | 2–4 h | she is on a coach (only on a trip, a business trip included; only in a world that has it) |
| `mid` | `on_a_train` | 2–4 h | she is on a train (only on a trip, a business trip included; only in a world that has it) |
| `mid` | `on_a_plane` | 2–4 h | she is on a plane (only on a trip, a business trip included; only in a world that has it) |
| `mid` | `driving` | 1–3 h | she is driving (only on a trip, a business trip included; only in a world that has it) |
| `mid` | `on_a_taxi` | 1 h | she is in a taxi (only on a trip, a business trip included; only in a world that has it) |
| `mid` | `on_a_carriage` | 1–3 h | she is in a carriage (only on a trip; only in a world that has it) |
| `body` | `sick` | 1–3 d | she is ill |
| `body` | `period` | 1, 3 or 5 d | her first period, drawn once; it lasts by `health` (`strong`, `normal`, `weak`), and her later periods come every 28 days without a draw |
| `body` | `hospitalized` | 2–5 d | she is in hospital |
| `body` | `post_surgery` | 3–7 d | she is recovering from surgery |
| `trip` | `business_trip` | 24 h | a business trip |
| `trip` | `short_trip` | 48 h | a short trip |
| `trip` | `long_trip` | 3–7 d | a long trip |
| `trip` | `hometown_visit` | 72 h | a visit home |

A range is drawn when the event starts. That is 91 drawable kinds. Both genders
draw both gatherings, at the same weight; that is deliberate.

The conflict kinds name who the other side is: the user (`want_quarrel`), a stranger,
someone above her or a client. Wanting to quarrel has not happened yet: she is holding
it in. Being told off, hitting and being hit have. The rules are in
[life-events-needs.md](life-events-needs.md#conflict-by-target).

Sixty-eight more kinds are never drawn: `taking_space` (a separation of the retired
ask for space, 12–24 h, offline) and `fell_out` (its falling-out, 1 h), which the
engine no longer writes and which remain only in stored data,
`traveling_together` (a trip she
suggested and the user agreed to, 48–72 h, a `trip` background, not offline),
`on_a_date` (a date the user asked her on and she accepted, 1 or 4 h, a `short`
incident, not offline), the sixty-one kinds of the
[together actions](#post-compchatsession_idmessagestream) (table there; each one she accepted,
none offline; `having_sex_together`, 30 min, and `asleep_together`, 1–4 h, are incidents, and
every other one is a 30-minute [cooldown](life-events-needs.md#the-cooldown-of-a-together-action); a row a user's together
action placed has the user's message that asked as its `message_id`),
`formal_dinner_together` (a formal dinner she suggested and the user agreed to, a 30-minute
cooldown, not offline),
`custom_together` (a `custom_together` she accepted, a 30-minute cooldown, not offline; its
`message_id` is the user's message that asked and its `text` the user's words), and
`taken_away` (she was arrested and the user declined to bail her out, 12 h, a `mid` incident,
offline). The engine
writes `traveling_together`, `bathing_together`, `formal_dinner_together` and `taken_away` for the
[life-choice flow](#post-v2compsessionsession_idlife-choiceschoice_id)
(`bathing_together` also for the action), `on_a_date` for a [date](activities.md), and the
rest for the [together actions](#post-compchatsession_idmessagestream);
`showering_together`, `body_washing_together`, `hot_tub_together`, `having_sex_together`,
`asleep_together` and `eating_together` are written for the life-choice flow too. The incidents among them show up as the `event` of `…/effects`, a cooldown
never does; those the life-choice flow writes are the `event` of the life-choice response,
and none can be listed in `kinds`.

`sudden_desire`, `strip`, `streaking`, `having_sex`, `just_have_sex`, `masturbating` and `pregnancy_scare`, which implies sex, carry adult themes;
a caller that serves them only to some users leaves them out with
`{"disallow": ["sudden_desire", "strip", "streaking", "having_sex", "just_have_sex", "masturbating", "pregnancy_scare"]}`.
`having_sex_together`, `streaking_together`, `free_diving_together`,
`naked_horse_riding_together`, `naked_yoga_together`, `naked_hiking_together`,
`naked_hot_spring_together`, `naked_dancing_together`, `naked_massaging_together`,
`naked_catching_fish_together`, `body_washing_together` and `hot_tub_together` carry them
too, but only the accepted action that places each does, or, for `having_sex_together`,
`body_washing_together` and `hot_tub_together`, the user's yes to an ask of hers,
so such a caller sends neither those actions nor that yes. `want_quarrel_superior`,
`scolded_by_superior`, `hit_superior` and `got_hit_by_superior` assume someone
above her, and `want_quarrel_client`, `scolded_by_client`, `hit_client` and
`got_hit_by_client` that she has clients; for a persona with no one above her or
no clients, the caller disallows them. A `disallow` list leaves every other kind in,
including kinds the engine adds later. An array or an `allow` list draws only
the kinds it names: a caller that allow-lists adds `want_to_go_out` and
`want_to_go_home` to draw them, and `raining`, `thundering`, `snowing`, `on_a_taxi`,
`on_a_carriage`, `doing_makeup`, `changing_clothes`, `flash_of_inspiration`, `creating`,
`watching_tv`, `listening_to_radio`, `reading_newspaper`, `want_to_play_water` and `want_to_swim` likewise. Naming `snowing` does not lift its
season, nor naming `thundering` its gate.

The draw:

- **Two stages.** The engine picks a category, then a kind within it, each by
  weight. Adding kinds to one category leaves the others' share alone.
- **One incident at a time, one background at a time.** Nothing is drawn while
  any session of the persona has an incident under way or the [cooldown](life-events-needs.md#the-cooldown-of-a-together-action) of a
  together action running; a `period_scare` under
  way is no incident and stops nothing. Thirteen kinds are
  [middle ground](life-events-needs.md#the-middle-ground) (`temp_work`, the eight vehicles,
  `watching_show`, `want_to_go_out`, `want_to_go_home`, `breakup`): with no background under
  way, a middle-ground event other than a vehicle does not stop the draw, a drawn incident
  takes the front, and it goes on behind, read as the background; no other middle-ground kind
  is drawn over it, nor a background that would have ruled it out. While a background is
  under way, only incidents are drawn; in hospital or after surgery, not the
  ones that need her out and about (`temp_work`, `police_encounter`,
  `animal_encounter`, `want_quarrel_stranger`, `scolded_by_stranger`,
  `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`,
  `got_hit_by_superior`, `got_hit_by_client`, `working_out`,
  `on_the_way`, `in_battle`, `got_bumped`, `saw_bag`, `saw_clothes`,
  `out_shopping`, `bros_gathering`, `sis_gathering`, `admiring_scenery`,
  `admiring_art`, `watching_show`, `on_the_road`, `having_sex`,
  `bird_encounter`, `streaking`, `got_lost`, `drinking`, `smoking`,
  `smoking_weed`, `just_have_sex`); during `traveling_together`,
  no kind that can take her offline and not `just_have_sex`, since she is with
  the user. During her period no background is drawn, nor `period_scare` or
  `pregnancy_scare`. `got_lost` and `on_a_cruise` are drawn only while a `short_trip`,
  `long_trip`, `hometown_visit` or `traveling_together` is under way;
  `missed_ride`, `on_the_way`, `on_the_road`, `on_a_boat`, `on_a_bus`,
  `on_a_train`, `on_a_plane`, `driving`, `on_a_taxi` and `on_a_carriage` only
  while one of those or a `business_trip` is. Thirty-three kinds, among them
  `on_the_road` and every vehicle but `on_a_boat`, are bound to the worlds that
  have them: twenty-five are drawn only there, and the eight a together action
  places are never drawn. `strip`, `streaking` and `changing_clothes` are drawn in every world but `unclothed`
  ([her world](life-events-needs.md#her-world)).
- **Snow has a season.** `snowing` is drawn only when the month on her clock
  (`art_metadata.timezone`, else the request's `user_timezone`, else
  `Asia/Singapore`) is December, January or February. The engine does not know
  her hemisphere: a persona in the south or the tropics gets snow in those
  months too. `raining` has no season. In `always_raining` it never snows, and
  `raining` comes up three times as often within `short`. In `undersea` there is
  no weather: `raining`, `snowing` and `thundering` are never drawn, nor
  `want_to_see_sea`.
- **Thunder follows rain.** `thundering` is drawn only while her newest event,
  of any kind, is `raining` and it ended no more than an hour before; inside that
  hour the rain makes thunder three times as likely within `short`
  ([rain and snow](life-events-needs.md#rain-and-snow)).
- **An idea leads to the work.** `flash_of_inspiration` and `creating` have no
  gate and fit every world. For 48 hours after an idea, `creating` is three
  times as likely within `short`, and in `artists` both are three times as
  likely ([an idea, and creating](life-events-needs.md#an-idea-and-creating)).
- **Television, radio and the paper.** `watching_tv`, `listening_to_radio` and
  `reading_newspaper` are drawn only in the worlds that have them, and are three
  times as likely within `short` in hospital or after surgery
  ([television, radio and the paper](life-events-needs.md#television-radio-and-the-paper)).
  `want_to_play_water` and `want_to_swim` have no gate and fit every world.
- **While she waits for an answer, nothing is drawn.** From her ask (of any
  life choice) until it is answered or lapses (24 h), the draw returns `{"event": null,
  "message": null}` for every session of the persona. A repeat of an
  `event_key` that already drew still returns its event.
- **While a date is not settled, nothing is drawn.** From the moment she accepts
  a date until it is settled, past its end, the draw returns the same nulls for
  every session of the persona ([activities.md](activities.md#settlement)). A
  repeat of an `event_key` still returns its event.
- **During the hours of her sleep, nothing is drawn.** A persona whose card
  sets a valid IANA `art_metadata.timezone` sleeps six hours of every day on
  that clock: 01:00 to 07:00, or 04:00 to 10:00 with
  `art_metadata.chronotype` `"nightowl"`. Inside those hours the draw returns
  the same nulls, by the clock alone: also while a conversation is keeping
  her up. A repeat of an `event_key` still returns its event. The request's
  `user_timezone` does not stand in for the card's: a persona whose card sets
  no valid `timezone` does not sleep, and the hour never stops her draw.
- **Cooldowns.** Each kind has a cooldown from when it started. A trip starts
  at most once a week, and a `body` state at most once a fortnight, whichever
  kind. Any offline kind starts at most once every 12 hours, whichever kind.
- **Her needs weight the pick** within a category, when the deployment runs the
  LLM judge and her state is known (from her first turn on): a high `outing` favours
  `want_to_go_out` and `want_to_see_sea`, a low one `want_to_go_home`, and a high `indulgence`
  favours `want_to_go_out`, and `drinking`, `smoking` and
  `smoking_weed` more strongly (the full table is in
  [life-events-needs.md](life-events-needs.md#1-needs-weight-the-kind-pick)).
- **Closeness gates.** `ex_message`, `breakup` and `ex_wants_back` are not drawn for someone she
  barely knows (intimacy rung 2 and up), and never for a persona whose `art_metadata.is_virgin`
  is `true`, who has no ex; `sudden_desire` and `just_have_sex` only at the closest
  rung (3), and `strip` and `streaking` at rung 3 only when the session's newest recorded
  `affinity_scope` is romance-compatible (none recorded: not drawn). `having_sex` is drawn only
  for a persona whose `art_metadata.sex_addict` is `true`, and `masturbating` only for such a
  persona at rung 3. `drinking`, `smoking` and `smoking_weed` are drawn only for a persona whose
  `alcoholic`, `smoking` or `drug` key, in that order, is `true`; in `drinkers` an absent `alcoholic` reads as `true`, and in `eros_first` an absent `sex_addict`. `pregnancy_scare` (rung 3), `saw_bag`,
  `saw_clothes`, `doing_makeup` and `changing_clothes` are drawn only for a persona whose `art_metadata.gender` is `"female"`;
  from rung 2 she says she wants what she found (`saw_bag`, `saw_clothes`), in her `tip_personality`'s
  register when she has one. `pregnancy_scare` and `using_toilet` are never drawn for a machine
  (`art_metadata.species` `"robot"` or `"android"`), nor `using_toilet` in `no_toilets`. The offline kinds follow the two ghost
  gates (below).
- **Her cycle.** `period` and `period_scare` are drawn only for a persona who
  has a period: a female human unless `art_metadata.period` is `false`, a
  female of another species only when it is `true`, never a machine or a
  persona that is not female. `period` is drawn once, while the instance has
  none, and its start anchors a 28-day cycle: her later periods start every 28
  days after it, last 1, 3 or 5 days by `health`, and are derived when read,
  never written or told. `period_scare` (rung 2 and up) is a late period: drawn
  only in the three days before her next period is due, three times as likely
  after sex in those days, it lasts until one to three days after the due
  moment and that period starts when it ends. Each cycle also has an ovulation
  day, the 24 hours that begin 14 days into it: `sudden_desire` is three times as likely on
  it, and after sex on it both false alarms are, until the cycle ends. No route
  returns the day. The rules are in
  [life-events-needs.md](life-events-needs.md#her-cycle).
- **Persona settings** in the genome's `art_metadata` shape the draw:

  | Key | Value | Effect |
  |---|---|---|
  | `prefer_events` | array of `mid` kinds | the listed kinds come up three times as often within `mid` |
  | `health` | `"weak"`, `"normal"` (default), `"strong"` | `body` states come up twice / once / half as often; her period lasts 5 / 3 / 1 days. `unwell` follows it: a `weak` persona draws it day to day; a `normal` one only while her period, a blow (`got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`) or a `got_bumped` is under way or ended within 48 hours; a `strong` one never. With `weak`, `unwell` comes up three times as often within its category after smoking, drinking, weed or something done together with `fkk` ([follow-on factors](life-events-needs.md#follow-on-factors)) |
  | `period` | `true` / `false` / absent | whether she has a period (above): absent, a female human has one and a female of another species none; a machine or a persona that is not female never has one |
  | `prefer_trip` | `true` / `false` (default) | trips come up three times as often; still once a week at most |
  | `homesick` | `true` / `false` / absent | where a trip goes: `true` favours `hometown_visit` and thins the leisure trips, `false` thins `hometown_visit`; `business_trip` untouched |
  | `is_virgin` | `true` / `false` (default) | `having_sex` and `just_have_sex` are a fifth as likely until her first `having_sex`, `just_have_sex` or `having_sex_together` event, after which the key no longer applies to them. With `true` she never draws `ex_message`, `breakup` or `ex_wants_back`: she has never been in a relationship and has no ex. `true` also keeps her out of the `erotic` tone below chemistry tier 4, and makes her turn down a `sex_together` asked without protection two times in three before the judge unless `risky` is `love` ([the passion group](#post-compchatsession_idmessagestream)); none of the three lapses, all read the card alone |
  | `avoidant` | `true` / `false` / absent | `true`: `bros_gathering` and `sis_gathering` each come up three times as often within `mid`; `false` and absent leave them alone. What it does to her asks and the `focused` tone is in [her attachment](life-events-needs.md#her-attachment) |
  | `sex_addict` | `true` / `false` / absent | `sudden_desire`, `strip`, `streaking` and `just_have_sex` come up three times / a third as often within `short`; their gates hold. Only `true` draws `having_sex` and `masturbating`. With `tones.erotic` on, `true` also gives her everyday turns a 1 in 8 chance of the `erotic` tone from chemistry tier 3. In `"eros_first"` an absent key reads as `true` |
  | `hygienic` | `true` / `false` / absent | `showering`, `bathing`, `want_hot_spring` and `want_sauna` come up three times / a third as often within `short`; `false` also keeps her from asking for a bath together ([below](#post-v2compsessionsession_idlife-choiceschoice_id)). In `"outbreak"` an absent key reads as `true` |
  | `employed` | `"free"`, `"part_time"` (default), `"full_time"` | how much of her day is work: `temp_work`, `business_trip` and the eight kinds that name someone above her or a client (`want_quarrel_superior`, `want_quarrel_client`, `scolded_by_superior`, `scolded_by_client`, `hit_superior`, `hit_client`, `got_hit_by_superior`, `got_hit_by_client`) come up a third as often / as they are / three times as often within their categories, and a `free` persona never draws `want_to_quit_job`; any other value reads as `part_time`. `full_time` is also career-minded: with [`tones.focused`](model-config.md#tones--chat-tones-chat-task-only) above 0, a turn that may draw a tone, off work and with no incident under way, is answered in the `focused` tone 1 time in 8, or 1 in 4 when `avoidant` is `true` too ([at work](life-events-needs.md#at-work)) |
  | `outdoorsy` | `"outdoor"`, `"neutral"` (default), `"indoor"` | `outdoor`: the outdoor kinds come up three times as often and the indoor kinds a third as often within their categories; `indoor` the reverse. Kinds that can take her offline are neutral and untouched; the place of each kind is listed in [life-events-needs.md](life-events-needs.md#outdoors-or-in). It is also how she takes a together action of the outdoor group, rolled as the taste keys are, `outdoor` as `love` and `indoor` as `dislike`, after the action's own key ([what she loves and dislikes](life-events-needs.md#what-she-loves-and-dislikes)); any other value reads as `neutral` |
  | `moody` | `true` / `false` / absent | the thirteen conflict kinds (`want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`, `scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client`, `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`) come up three times / a third as often within their categories; `got_bumped`, an accident, is untouched; a value that is not a boolean reads as absent. With `tones.emotional` on, `moody` also scales, together with `sentimental`, how often an everyday reply is `emotional` ([`tones`](model-config.md#tones--chat-tones-chat-task-only)) |
  | `setting` | `"modern"` (default) and eighty-three more, listed in [the character card](eros-character/eros-character-v2.0.md#the-worlds), or an array of them, up to five places and eight premises | the world she lives in, or the worlds she lives in at once (below). It says which setting she lives in and nothing finer: no value is a country or a city of today, and a place, a school or a work of fiction is written in the card's `backstory`. Fifty-seven values are places, each in one of five classes (`modern`, `fantasy`, `scifi`, `cyber`, `nature`), which carries the part of the list its worlds share, and each has a list of the thirty-three world-bound kinds it has ([her world](life-events-needs.md#her-world)); twenty-seven are premises, which alone read `modern`'s list, but for `ancient` (the `fantasy` class's base and `watching_show`), `nature` (the `nature` class's base), and `uncanny_powers`, `crime_city` and `jianghu` (`modern`'s and `fighting_together`). A kind her world lacks is never drawn, whatever `kinds` or `prefer_events` say; she refuses the user's `fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`, `high_speed_rail_together`, `internet_cafe_together` and `buy_car_together` when her world lacks its event ([above](#post-compchatsession_idmessagestream)). The class follows from `setting` alone and is not on the wire. `"unclothed"` never draws `strip`, `streaking`, `changing_clothes` or `saw_clothes`, dresses her in 什么都没穿 in every picture and reply, and refuses the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of clothing before the judge at no cost ([a world without clothes](life-events-needs.md#a-world-without-clothes)). `"battle_maidens"` reads a `neutral` or absent `naturism` as `love`, and while `fighting_together` or `sparring_together` is under way her clothing line in the picture and the reply reads `{line}，在战斗中被撕破了大半` (`衣服在战斗中被撕破了大半` with none) ([the battle maidens' world](life-events-needs.md#the-battle-maidens-world)). Other worlds carry one rule each ([world rules](life-events-needs.md#world-rules)): `"no_toilets"` has no toilets, so `using_toilet` is never drawn and the user's `toilet_together` is refused before the judge at no cost; `"undersea"` has no weather and no sea to go and see, so `raining`, `snowing`, `thundering` and `want_to_see_sea` are never drawn; `"no_firearms"` refuses a `give` of `gun` the same way, and `"atlantis"` a `give` of `knife` or `gun` and the user's `fight_together`; `"outbreak"` reads an absent `hygienic` as `true`, `"boom_years"` reads `loves_money` as `true` unless the card writes `false`, `"body_cult"` reads a `neutral` or absent `naturism` as `love`, `"drinkers"` reads an absent `alcoholic` as `true` and `"eros_first"` an absent `sex_addict`, `"crime_city"` reads a `neutral` or absent `risky` as `love` and `loves_stealing` as `true` unless the card writes `false`, and `"jianghu"` reads `loyal` as `true` unless the card writes `false`; `"uncanny_powers"`, `"crime_city"` and `"jianghu"` give `fighting_together` over any place, unless `"atlantis"` is among her worlds; `"no_underwear"`, `"no_outerwear"` and `"leaf_clothes"` each give the wardrobe steward a line and refuse an `ask_wear` of a style the rule leaves out; `"always_raining"` weighs `raining` three times and never draws `snowing`, `"artists"` weighs `flash_of_inspiration` and `creating` three times, and `"no_contraception"` weighs `pregnancy_scare` three times and takes every `sex_together` in as one with protection. A place of the `nature` class (`"steppe"`, `"seaside"`, `"remote_island"`, `"wild_west"`, `"drowned_world"`, `"frozen"`), or the `"nature"` premise over any place, gives the wardrobe steward a line and adds one sentence to her reply prompt. Any other value reads as `modern`. An array names the worlds she lives in at once: the engine drops an unknown word, a value that is not a string and a repeat, and keeps the first five places and the first eight premises, counted apart, in the card's order; one left reads as that string, none left as `modern`. She has a world-bound kind when any place among them has it; a premise adds no kind but the fight of `uncanny_powers`, `crime_city` and `jianghu`, and worlds that are all premises have `ancient`'s list when `ancient` is among them, else `nature`'s when `nature` is, else `modern`'s. A prohibition among them (no clothes, no toilets, no weather, no firearms, no weapons, a clothing rule) holds for them all, and each of the key readings, weights and nature effects above, and what `"no_contraception"` does to a `sex_together`, holds with its world among them ([several worlds](life-events-needs.md#several-worlds)) |
  | `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking` | each `true` / `false` / absent | whether she smokes, drinks, uses weed, drinks coffee, loves good food, has a sweet tooth, a taste for salt, a taste for spice, loves hot pot, loves something cold, loves milk tea, loves to cook: the more are `true`, the sooner her `indulgence` comes back to `high` and weighs the pick; a `false` key can make her refuse a `give` of that thing (`sugar`: `dessert`; `ice`: `ice_treat`; `milk_tea`: `milk_tea`; `salty`, `spicy` and `cooking` are the key of no item), or the together action that takes it (`smoking`: `smoke_together`, `drug`: `smoke_weed_together`, `alcoholic`: `drink_together`, `hotpot`: `hotpot_together`, `gluttony`: `treat_meal`, `ask_treat_meal`, `bbq_together` and `seafood_together`, `milk_tea`: `treat_milk_tea` and `ask_treat_milk_tea`, `cooking`: `cook_together`) ([above](#post-compchatsession_idmessagestream)); `smoking`, `alcoholic` and `drug` set to `true` let her draw `smoking`, `drinking` and `smoking_weed`. In `"drinkers"` an absent `alcoholic` reads as `true` |
  | `diet` | `true` / `false` / absent | `true`: she is on a diet, and can refuse a `give` of `food`, `cuisine`, `dessert` or `ice_treat`, and a `hotpot_together`, `treat_meal`, `ask_treat_meal`, `cook_together`, `bbq_together` or `seafood_together` ([above](#post-compchatsession_idmessagestream)); a drink, `milk_tea` included, passes; it is not a habit and does not move `indulgence` |
  | `dance`, `naturism`, `risky` | each `"love"` / `"neutral"` (default) / `"dislike"` | how she takes a dance (`ask_dancing`, `dance_together`), a naturism together action or an `ask_wear` of `underwear` (while `underwear` is `neutral`), `towel`, `leaves`, `leaf`, `foam` or `naked_apron`, and a thrill together action, a surf, a windsurf or a scuba dive (while `sea_activities` and `outdoorsy` are both `neutral`), an `ask_wear` of `topless` or a `bet`: `love` accepts two times in three before the judge, `dislike` refuses two times in three ([above](#post-compchatsession_idmessagestream)); `risky` is read the same way on a `sex_together` asked without protection, together with `is_virgin`; in `"crime_city"` a `neutral` or absent `risky` reads as `love`; no life event reads them |
  | `bet` | `"love"` / `"neutral"` (default) / `"dislike"` | how she takes a `bet`, a `play_mahjong` or a `play_poker`, rolled as above; `neutral` leaves the bet to `risky` and rolls nothing on the two games. No life event reads it |
  | `underwear` | `"love"` / `"neutral"` (default) / `"dislike"` | how she takes an `ask_wear` of `underwear` or `lingerie`, rolled as above; `neutral` leaves `underwear` to `naturism` and `lingerie` to the judge. In `"no_underwear"` the world refuses both asks before the roll. No life event reads it |
  | `fighting`, `camping` | each `"love"` / `"neutral"` (default) / `"dislike"` | how she takes a `fight_together` or `spar_together` (`fighting`) and a `camp_together` (`camping`), rolled as above; a `neutral` `fighting` leaves the fight and the spar to `risky`, a `neutral` `camping` the camp to `outdoorsy`. A world without `fighting_together` refuses a `fight_together` first. No life event reads them |
  | `decorum` | `"love"` / `"neutral"` (default) / `"dislike"` | no kind's weight reads it: `love` keeps her dressed while `doing_makeup` is under way, where any other value half undoes her clothing line ([doing her makeup, changing clothes](life-events-needs.md#doing-her-makeup-changing-clothes)) |
  | `reading` | `"love"` / `"neutral"` (default) / `"dislike"` | `love`: `reading` comes up three times as often within `mid`; `dislike` a third as often |
  | `narcissistic` | `true` / `false` / absent | `true`: `taking_selfie` comes up three times as often within `short` |
  | `fear_heat` | `true` / `false` / absent | `true`: `want_hot_spring` and `want_sauna` come up a third as often within `short`; she also turns down a sauna, a hot spring, sunbathing or hot pot with the user two times in three ([above](#post-compchatsession_idmessagestream)) |
  | `gaming` | `"nintendo"`, `"microsoft"`, `"sony"`, `"arcade"`, `"retro"`, `"none"` / absent | one of the five platforms: `gaming` comes up three times as often within `mid`; `none`: `gaming` is never drawn, whatever `kinds` or `prefer_events` say. It is also how she takes an `internet_cafe_together`, rolled as above: a platform as `love`, `none` as `dislike`; any other value reads as absent |
  | `love_animal` | `"dog"`, `"cat"`, `"cow"`, `"sheep"`, `"chicken"`, `"bird"`, `"penguin"`, `"monkey"`, `"human"`, `"none"`, `"scare"` / absent | one of the first eight: `animal_encounter` comes up three times as often within `short`, and with `bird` `bird_encounter` too; `human`, `none` and `scare` move nothing, and no value rules either kind out; any other value reads as absent |
  | `carsick` | `true` / `false` / absent | no kind's weight reads it: `true` adds 你晕车了，有点难受。 to the cue of `on_a_bus`, `on_a_taxi` and `on_a_carriage` ([on the move](life-events-needs.md#on-the-move)) |
  | `fear_cold`, `loves_money` | `true` / `false` / absent | no life event reads them: `fear_cold` makes her turn down a ski with the user two times in three and keeps a coat on her when she is naked on dry land, `loves_money` makes her take a `tip` or a valuable two times in three before the judge, and turn down an `ask_treat_meal` or `ask_treat_milk_tea` two times in three ([above](#post-compchatsession_idmessagestream)). In `"boom_years"` `loves_money` reads as `true` unless the card writes `false` |
  | `lucky` | `true` / `false` / absent | `true`: the three mishaps `got_bumped`, `got_lost` and `missed_ride` come up a third as often within `short`; `false`: three times as often; a value that is not a boolean reads as absent |
  | `loves_stealing` | `true` / `false` / absent | `true`: `police_encounter` comes up three times as often within `short`, and one such event in three is an arrest she can ask to be bailed out of, when the other conditions hold ([`bail_out`](#post-v2compsessionsession_idlife-choiceschoice_id)); it also makes her take a `commit_crime_together` two times in three before the judge, whatever `risky` says ([above](#post-compchatsession_idmessagestream)). In `"crime_city"` it reads as `true` unless the card writes `false` |
  | `sea_activities` | `"love"` / `"neutral"` (default) / `"dislike"` | `love`: `want_to_see_sea`, `on_a_boat` and `on_a_cruise` come up three times as often within their categories; `dislike` a third as often. It is also how she takes a `surf_together`, `windsurf_together` or `scuba_dive_together`, rolled as above; `neutral` leaves them to `outdoorsy`, then to `risky` |
  | `water` | `"love"` / `"neutral"` (default) / `"dislike"` | `love`: `want_to_play_water` and `want_to_swim` come up three times as often within `short`; `dislike` a third as often. It is also how she takes a `swim_together`, rolled as above; `neutral` leaves it to `outdoorsy` |
  | `tv`, `radio` | each `"love"` / `"neutral"` (default) / `"dislike"` | `love`: `watching_tv` (`tv`) or `listening_to_radio` (`radio`) comes up three times as often within `short`; `dislike` a third as often |
  | `jewelry` | `"love"` / `"neutral"` (default) / `"dislike"` | how she takes a `give` of `jewelry`, `necklace` or `gem`, ahead of `loves_money`, and an `ask_wear_accessory` of `necklace` or `earrings`, rolled as above; `neutral` leaves the give to `loves_money` and rolls nothing on the accessory. No life event reads it |
  | `sentimental` | `true` / `false` / absent | `true`: `pondering_life` comes up three times as often within `mid`, and with `tones.emotional` on an everyday reply is three times as likely to be `emotional`, once also with `moody: true` ([`tones`](model-config.md#tones--chat-tones-chat-task-only)); any other value does nothing |
  | `loyal` | `true` / `false` / absent | no event's weight reads it; `true` makes her take a `fight_together` two times in three before the judge while `fighting` is `neutral`, whatever `risky` says ([above](#post-compchatsession_idmessagestream)). In `"jianghu"` it reads as `true` unless the card writes `false` |

  A value of the wrong shape, an unknown kind or a kind outside `mid` is
  ignored. A preference never lifts a gate.
- **A draw yields an event whenever a kind is eligible.** How eventful her day
  is follows from when the caller asks.

When nothing is drawn, the response is `{"event": null, "message": null}` and
no message is generated. Otherwise, one non-streaming generation, a few
seconds:

```json
{"event": {"kind": "business_trip", "category": "trip", "offline": false, "started_at": "2026-10-15T12:00:00Z", "ends_at": "2026-10-16T12:00:00Z", "message_id": "…", "text": null, "beats_left": 0},
 "message": {"message_id": "…", "content": "要去外地出差一天，晚上再找你", "sent_at": "2026-10-15T12:00:00Z", "occasion": "event"}}
```

`message` has the `/open` greeting's shape, with `occasion: "event"`.
`started_at` is the message's `sent_at`; `ends_at` is that moment plus the
drawn length. An incident drawn during a background is told from inside it
(「出差途中遇到一只小猫」). `offline` is `true` for the offline kinds (below)
and `false` for every other kind. Every event object, here and on `…/effects`, also
carries `text`: the user's words of a `custom_together`, or the words of the style a
`dancing_together` or `naked_dancing_together` names, while the asking message still
exists; `null` for every other kind, for a dance without a style and once that message is
gone. On any together kind a user's action placed, `message_id` is the user's message that asked, where on a
told kind it is hers; a draw asked under such an event's `event_key` returns it with `message: null`.

**Her picture.** A `taking_selfie` or `strip` drawn with `image` in the request, on a
deployment that configures `[tasks.chat_image_prompt_compose]`, is told in
words plus one delegated picture, like a chat turn's `reply_text_image`. Her
message is written first; the composer then reads it as the end of the recent
scene, so the picture shows what she says. No user message asked for it, so
the composer's latest-message slot is empty. It is told the event as her state
(`[此刻状态]`), the one being drawn included, beside what else is live. A failed
composer degrades to a plain portrait prompt, as on a chat turn. The response gains `image_request`,
the payload of [`GET …/image-request`](#get-compchatsession_idmessagesmessage_idimage-request)
(base64 `composed_prompt`, `image_ref: "face"`, `aspect_ratio`); render it as
a turn's `image_request` frame. The same `event_key` returns it again. It is
absent when the message carries no picture, or when its composed prompt was
never recorded (the audit write is fail-open). The stored message is an image
row like any other: history flags it with `image: true`. Engine-side this is
one more serial model call on the route.

```json
{"event": {"kind": "taking_selfie", "category": "short", "offline": false, "started_at": "2026-10-26T09:00:00Z", "ends_at": "2026-10-26T09:30:00Z", "message_id": "…", "text": null, "beats_left": 0},
 "message": {"message_id": "…", "content": "刚在海边拍的，好看吗", "sent_at": "2026-10-26T09:00:00Z", "occasion": "event"},
 "image_request": {"message_id": "…", "composed_prompt": "<base64>", "image_ref": "face", "aspect_ratio": "3:4"}}
```

**A sudden desire told as an ask.** While her period is under way, or on
[her ovulation day](life-events-needs.md#her-ovulation-day), a drawn
`sudden_desire` can have her ask the user for sex: her message is then a
`sleep_together` [life choice](#post-v2compsessionsession_idlife-choiceschoice_id)
asked [out of temper](life-events-needs.md#out-of-temper), which has the
conditions. `event` is the `sudden_desire`, `message.occasion` is `"life_choice"`,
and the message's history row carries the `life_choice` receipt of any ask, so a
client draws it as one. The ask is generated under the scopes the pair's replies
recorded, not the request's, and takes no `outfit`.

The event is stored before she speaks, at the moment of the call, and names no
message in its row. The first response gives the ask's id as `message_id`; a repeat
call with the same `event_key` returns the event with `message_id` and `message`
`null`. When the generation fails or comes back blank, or when another ask of hers
or a change of their status lands first, the event stays and nothing is said. A
failure returns the upstream error; the other cases return the event with
`message: null`.

**Offline kinds.** `away_from_phone`, `busy`, `in_battle`, `napping`,
`bros_gathering`, `sis_gathering`, `having_sex` and, for a female persona, `out_shopping` make
her unreachable while they last; for any other persona `out_shopping` is an
ordinary incident (`"offline": false`, told at every rung) and she keeps
replying. The gatherings exist so that she has a life of her own and does not
orbit the user. `busy`, `in_battle` and a female persona's `out_shopping` are
announced in one message at intimacy rung 2 and up. Otherwise, and always for
`away_from_phone`, `napping` and the gatherings, nothing is generated: the
response carries the event with `"message": null` and `"message_id": null`, and
`started_at` is the moment of the call. `taken_away`, which this route never draws, is
offline for every persona too: it starts when the user declines her
[`bail_out`](#post-v2compsessionsession_idlife-choiceschoice_id).

```json
{"event": {"kind": "napping", "category": "mid", "offline": true, "started_at": "2026-10-15T15:00:00Z", "ends_at": "2026-10-15T18:00:00Z", "message_id": null, "text": null, "beats_left": 0},
 "message": null}
```

While one lasts, every text turn in any session of the persona ghosts, without
the judge and without counting towards the ghost streak, and `/open` returns
`null`. An announced `busy`, `in_battle` or `out_shopping` still ghosts. A turn that carries a
user `action` (any `type`: `give`, `gift`, `tip`, `kiss`, `hug`, `touch`,
`lick`, `french_kiss`, `hug_from_behind`, `tease`, `pat`, `wink`, `blink`, `ask_massage`, `ask_dancing`, `photo`, `strip`, `ask_strip`, `ask_wear`, `ask_wear_accessory`, `shower_together`, `bath_together`, `body_wash_together`, `hot_tub_together`, `sauna_together`, `toilet_together`, `smoke_together`, `fall_asleep_together`, `sex_together`, `walk_together`, `smoke_weed_together`, `jog_together`, `yoga_together`, `stargaze_together`, `ride_horse_together`, `streak_together`, `drink_together`, `hot_spring_together`, `fight_together`, `workout_together`, `swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `cycle_together`, `hike_together`, `ski_together`, `dance_together`, `adventure_together`, `play_with_fire_together`, `sing_together`, `free_dive_together`, `commit_crime_together`, `fish_together`, `ride_horse_naked_together`, `yoga_naked_together`, `hike_naked_together`, `hot_spring_naked_together`, `dance_naked_together`, `massage_together`, `massage_naked_together`, `disco_together`, `rock_climb_together`, `mushroom_together`, `sunbathe_together`, `view_house_together`, `hotpot_together`, `high_speed_rail_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`, `cook_together`, `spar_together`, `buy_car_together`, `camp_together`, `bbq_together`, `hunt_together`, `farm_together`, `catch_fish_together`, `catch_fish_naked_together`, `seafood_together`, `internet_cafe_together`, `custom_together`, `propose`, `break_up`, `bluff`, `threaten`, `trick`, `challenge`, `bet`, `play_mahjong`, `play_poker`, `challenge_cooking`, `date`, `custom`) or `image.force = true` is the exception: it takes the normal
path and is answered, because an action is interaction in person, which needs
no phone, and a forced image turn is always `reply_image`. A text turn may be
answered anyway while the relationship's [goodwill](affinity-model.md#goodwill) is
above 0: a roll lets it through with a chance of `0.5 × goodwill`, and it takes
the normal path. The persona goes
silent this way only where the ghost protection allows it, so with the
deployment's ghosting switch off (`ghosting = false`) no offline kind is drawn
and one already under way no longer silences turns, and none is drawn in a
session with fewer than 10 user messages; a caller that does not want them
leaves them out of `kinds`. A message ghosted this way carries no read receipt
(she has not seen it), and it still carries none after the persona explains. Once
the event is over, in a session where the user's messages were ghosted, the
persona's next message — a reply, an `/open` greeting or an event message —
explains it in the kind's words: she had a nap, or she was busy, in the thick of a hard
fight, shopping, at a gathering of her brothers or sisters, having sex, taken away, or not
looking at her phone, and only now sees what was sent. The
announcement of `busy`, `in_battle` or `out_shopping` does not count as the explanation: it was
written before the event ended. After she has written a message with text there,
that is done; an image-only reply does not count. The mechanics are in
[ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes).

**False alarms.** `period_scare` and `pregnancy_scare` are told as the scare
itself, in the persona's own words. While one lasts, nothing in the judge's or
the reply's context says it is false. The events and effects routes report its
`kind` (`period_scare`, `pregnancy_scare`) all the same, and the client decides
how to show it: showing the kind name tells the user it will turn out to be
nothing. `period_scare` lasts days and is no incident: other incidents are
drawn while it lasts, and `…/effects` reports it as `cycle_event`, not as
`event`. Once it is over, her next message in the session that told it — a
reply, an `/open` greeting or an event message — says it was a false alarm.
After she has written a message with text there, that is done; an image-only
reply does not count. Her other sessions never carry it.

- **Idempotent per session and `event_key`.** A repeat call returns the same
  event and message, with no draw and no generation. A repeat that arrives
  while the first is still generating may generate once more, but only one
  event is written and both calls return it. A call that returned nulls wrote
  nothing, so a repeat can still draw.
- **Persisted like any reply.** The message is an ordinary assistant row
  (`assistant_action_type = 'proactive'`, no `user_message_id`), unread until
  `POST /comp/chat/{session_id}/read`. Change feeds and both history routes
  see it. The event itself is a row of `engine.persona_events`.
- **The user does not win a race.** An event does not yield to a user message
  that lands while it is generated: it happened whether or not the user
  spoke.
- **Next to the greetings.** An event message counts as a message for the
  `/open` birthday and holiday check, so neither greeting follows it on the
  same local day. An opener that is generating when an event message lands
  yields and returns `null`.
- **While it lasts.** The judge's context carries a `[近期事件]` line and the
  reply's `[now]` block a `- 正在经历：…` line, each listing the
  background, her period or a late period, and the incident under way;
  `/open` greetings carry the `- 正在经历：…` line too. `GET …/effects` shows
  them. After an offline kind
  has ended, in a session where it ghosted her messages, or a false alarm has
  ended, in the session that told it, the `[近期事件]` line adds an item for it
  and the reply a `- 刚才：…` line until she has written there once (a message
  with text; see
  [model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge)).
- **Errors:** `400` with `code: "invalid_payload"` for a malformed
  `event_key`; `422` for an unknown `kind`, or for `taking_space`, `fell_out`, `traveling_together`, `bathing_together`, `on_a_date`, `showering_together`, `sauna_together`, `formal_dinner_together`, `taken_away` or a kind of the other together actions. Session checks as on `/open`
  (`403`, `404`, `409` for a voice or group session or a date's sub-session), `429` at the per-user
  in-flight cap. A BYOC instance's session is `400 byoc_unsupported`. A failed
  generation returns the upstream error the image endpoints return and
  persists nothing. A blank reply persists nothing and returns nulls. A
  `sudden_desire` she was telling as an ask stays in both cases (above).
- **Streaming:** the event first, then her message as it is generated: see
  [Streaming `/open`, `/events` and `/life-choices`](#streaming-open-events-and-life-choices).

### `GET /v2/comp/session/{session_id}/effects`

The persona's lingering state from accepted gives, her needs and feelings, her sleep and the events under way, as a text turn sent now would carry them: for a page that opens on a conversation, and for async callers, which receive no frames. Right after the turn that accepted a consumable, this route already lists it at step 1, while that turn's `body_state` frame does not list it: the frame describes the reply just written, the route the persona as she is now. `needs` is her needs and feelings as they read now (the same ten keys as on the `body_state` frame), or `null` before her first turn or without the LLM judge. `sleep` is her night's sleep, `{"asleep", "until"}`, or `null` for a persona who does not sleep (below). `event` is the incident under way now and `background_event` the background under way now, a trip or an illness, or a [middle-ground](life-events-needs.md#the-middle-ground) event that has stepped back: a `temp_work`, `watching_show`, `want_to_go_out`, `want_to_go_home` or `breakup` that gave the front to what came after it and is still under way, its `category` still `mid` (the same shape as on the events route), each `null` when there is none. `beats_left` on an event is how many beats of its [script](life-events-needs.md#the-script-of-an-event) she has not spoken, `0` without one. The script is written after the event starts, so it is `0` on the events route's response; read this route again a little later. `changes_at` does not count a script being written. An offline kind under way is reported as `event`, like any other incident, with `"offline": true`. During the [cooldown](life-events-needs.md#the-cooldown-of-a-together-action) of a together action `event` is `null`: the pair is doing something the conversation tells of, not something this route shows. `cycle_event` is her period, or a late period (`period_scare`), under way now, in the same shape with `"offline": false`, or `null`; a period her cycle derived has `"message_id": null`. Her period is never `background_event` ([her cycle](life-events-needs.md#her-cycle)).

`changes_at` is the earliest time at which this response changes with no new turn and no new event: the next change of a level in `needs`, `sleep.until`, the `ends_at` of `event`, `background_event` or `cycle_event`, or the start of her next period, whichever comes first. The next change of a level is looked for in quarter-hour steps from `as_of`, up to 72 hours ahead. It is `null` when nothing changes on its own. Lingering effects move only with turns and do not count, and neither does the end of a cooldown, though no event is drawn before it. `as_of` is the server time the response was computed for: the instant the carried needs and `changes_at` derive from. A client that keeps a copy of the response re-reads it after a turn, after an event draw, and when `changes_at - as_of` has elapsed since it received the response: the duration, not the absolute time, so the device clock does not matter.

**Sleep.** A persona whose card sets a valid IANA `art_metadata.timezone` sleeps six hours of every day on that clock: 01:00 to 07:00, or 04:00 to 10:00 with `art_metadata.chronotype` `"nightowl"`. Inside those hours she is asleep once no user message has reached her for 30 minutes, in any of her sessions, and no incident or cooldown is under way; a background (a trip, an illness) does not keep her up. `asleep` says whether she is asleep now. `until` is when that changes with nothing new happening: when she wakes, if she is asleep; if she is awake, when she falls asleep, which is the end of the quiet half hour or of the incident inside those hours, else the start of her next night. Sleep is not an offline kind and never shows as `event`: a 1:1 text message sent while she is asleep wakes her and is answered. `sleep` does not depend on the LLM judge. It is `null` for a persona whose card sets no valid `timezone` (the request's `user_timezone` does not stand in for it), who does not sleep, and on a BYOC session, whose card this route does not see.

```json
{"effects": [{"item": "alcohol", "name": "威士忌", "quantity": 3, "level": 2, "phase": "rising", "step": 2, "steps": 3}],
 "needs": {"social": "high", "emotional": "mid", "outing": "high", "indulgence": "mid",
           "anxiety": "low", "dejection": "low", "irritability": "mid", "fear": "low", "elation": "low", "play": "low"},
 "sleep": {"asleep": false, "until": "2026-10-16T17:00:00Z"},
 "event": null,
 "background_event": {"kind": "short_trip", "category": "trip", "offline": false, "started_at": "2026-10-15T08:00:00Z", "ends_at": "2026-10-17T08:00:00Z", "message_id": "…", "text": null, "beats_left": 0},
 "cycle_event": {"kind": "period", "category": "body", "offline": false, "started_at": "2026-10-16T09:00:00Z", "ends_at": "2026-10-19T09:00:00Z", "message_id": null, "text": null, "beats_left": 0},
 "as_of": "2026-10-16T13:00:00Z",
 "changes_at": "2026-10-16T14:00:00Z"}
```

`activity` is the persona's [date](activities.md) while one is `ongoing`, or `ended` and not yet settled, on any of her 1:1 text sessions: the shape of the stream's `final.activity`, with `status` as of the response; its turns go to `sub_session_id`. It is omitted otherwise. While the date runs, `event` is its `on_a_date` incident.

`effects` is `[]` when nothing is at work. Errors as `/open`: `404 session_not_found`, `403 session_forbidden`, `409 wrong_channel` for a voice or group session or a date's sub-session.

### `POST /v2/comp/session/{session_id}/life-choices/{choice_id}`

Answer one of her life choices. She puts a choice to the user in a proactive
message (`metadata.proactive = "life_choice"`) and the session carries a
pending choice for 24 hours; she has one such choice pending at a time across
all her sessions with the user. The user answers here, answers in words, or
says nothing. There are thirteen kinds:

| `kind` | She asks | When |
|---|---|---|
| `confess` | the user to be with her | the pair is romantically compatible (below), the status is `none`, `ex`, `partner` or `peer`, chemistry leads and is at tier 3 or more, and the 3 newest judged turns all have warmth above 0.7 (5 for a persona whose `art_metadata.avoidant` is `true`, 2 when it is `false`) |
| `partner_up` | the user to become her partner | the status is `none`, `ex` or `peer`, bond leads and is at tier 3 or more, and the 3 newest judged turns all have patience above 0.7 (5 or 2 by `avoidant`, as for `confess`). It does not read the pair's scopes |
| `propose` | the user to marry her | the pair is romantically compatible, the status is `dating`, `fwb` or `situationship`, chemistry and bond are both at tier 4 or more, and at least 5 of the newest 8 judged turns have warmth and patience above 0.7 (7 or 3 by `avoidant`, as for `confess`) |
| `break_up` | the user to break up | a cold war is on, the status is breakable (`dating`, `partner`, `fwb`, `situationship`, `engaged`), and the 3 newest judged turns all carry the judge's lowest patience level. It does not read the pair's scopes |
| `sleep_together` | the user to sleep with her | the pair is romantically compatible, the status is `dating`, `engaged`, `fwb` or `situationship`, or `partner` at chemistry tier 4 or more, chemistry is at tier 3 or more, the 3 newest judged turns all have warmth and patience above 0.7, her period is not under way, no cooldown of a kind in water runs and no `having_sex_together` is under way ([bed and a proposal](#post-compchatsession_idmessagestream)), and `play` or `elation` reads `high`. She may also ask it when something has upset her, on conditions of its own that read no status and no warmth, and in place of a `sudden_desire` the [events route](#post-v2compsessionsession_idevents) draws on her period or her ovulation day ([out of temper](life-events-needs.md#out-of-temper)) |
| `fall_asleep_together` | the user to fall asleep side by side with her | as `sleep_together`, from the status `none`, `peer` or `ex`, or `partner` at chemistry tier 3, and during her period too, and while the pair is in the water or in bed too; and only from an hour before the start of her sleep window to an hour after it, on her card's clock: 00:00 to 02:00, or 03:00 to 05:00 when `art_metadata.chronotype` is `nightowl`. Never for a card without a valid `art_metadata.timezone` |
| `travel_together` | the user to go away with her | bond is at tier 3 or more, the 3 newest judged turns all have warmth and patience above 0.7, no background event is under way (her period is none), and `outing` reads `high`. It does not read the pair's scopes |
| `bathe_together` | the user to take a bath with her | after sex together: the pair is romantically compatible, `art_metadata.hygienic` is not `false`, the persona's newest `having_sex_together` was placed in this session, started at least 20 minutes before and ended (its stored `ends_at`) no more than 2 hours before, no `showering`, `bathing` or kind in water has started since it started, what is under way is that event or nothing, no cooldown included, she has not asked `bathe_together` since it started, in any session of the persona, her period is not under way, and `elation` reads `mid` or `high` while no negative feeling does. It reads no tier and no count of judged turns |
| `body_wash_together`, `hot_tub_together` | the user to step up the shower or the bath they are in: to wash each other with their own bodies, or to move to a hot tub | the cooldown running is of a `showering_together` (`body_wash_together`) or a `bathing_together` (`hot_tub_together`) that the user's yes to her `bathe_together` placed in this session, the pair is romantically compatible, her world has the kind (every world the body wash, a world with a disco the hot tub), a draw fixed by that event's id is under the relationship's [goodwill](affinity-model.md#goodwill), so the goodwill is the chance that the draw allows the offer, none at `0` or below, a judged turn ends while that cooldown still runs, and she has not asked it since that event started, in any session of the persona. It reads no tier, no count of judged turns and nothing of her state |
| `formal_dinner` | the user to a formal dinner with her | the pair is romantically compatible, chemistry is at tier 3 or more, the 3 newest judged turns all have warmth and patience above 0.7, it is 17:00 to 21:00 on her card's clock (never for a card without a valid `art_metadata.timezone`), no together event is under way, no cooldown runs and no background but `traveling_together` is under way (her period is neither), and `elation` reads `high` |
| `eat_together` | the user to eat with her | bond is at tier 2 or more, at least 3 of the newest 7 judged turns have warmth 0.45 or more, it is 11:00 to 14:00 or 17:00 to 21:00 on her card's clock (as for `formal_dinner`), the same events hold her back as for `formal_dinner`, the two of them have not started a meal together in the last 4 hours (`eating_together`, `formal_dinner_together`, `eating_hotpot_together`, `barbecuing_together`, `eating_seafood_together` or `cooking_together`, in any session of the persona, whoever's ask placed it), and she wants it: `social` reads `high`, or `art_metadata.gluttony` or `cooking` is `true` and `indulgence` reads `high`. It does not read the pair's scopes |
| `bail_out` | the user to bail her out | her `art_metadata.loves_stealing` reads `true` (in `crime_city`, any value but `false`), the persona's newest `police_encounter` started no more than an hour before, that event is one of the one in three that end in an arrest (fixed by the event's id), she has not asked since it started, in any session of the persona, no together event is under way, no cooldown runs and no `traveling_together` as the background, and the deployment has ghosting on (`[tasks.pde_decision].ghosting`): a decline is twelve hours of silence. It needs no tier, no scope and no count of judged turns, and is asked in a cold war too |

`confess`, `partner_up`, `propose` and `break_up` move the pair's
[relationship status](affinity-model.md#relationship-status), reported as
`relationship_status` in every affinity snapshot. The leading line is the one at
the higher tier; on equal tiers, the higher score. During a cold war she asks
nothing but `break_up`, `bail_out` and a `sleep_together`
[out of temper](life-events-needs.md#out-of-temper).

**What she wants.** Six kinds also read her needs and feelings, the levels of
`needs` on the `body_state` frame: `eat_together`, `formal_dinner`,
`travel_together`, `sleep_together`, `fall_asleep_together` and
`bathe_together`, as in the table. None of the first five is asked while
`anxiety`, `dejection`, `irritability` or `fear` reads `high`. `social` is read
as the first message of the run found her (the user's messages to her, each
less than 30 minutes after the one before), every other level as the turn left
it. Without the LLM judge there is no state, and every such condition counts as
met; the clock, her bedtime and sex together still apply. With it, a turn with
no stored state to read asks none of the six, so none comes in a persona's
first run of messages. Her card's clock is `art_metadata.timezone` alone: the
request's `user_timezone` does not stand in for it. The rules are in
[what she wants](life-events-needs.md#when-she-asks).

The kinds that count judged turns count only those after the session's streak
anchor: her newest ask, its answer, and the newest change of status or cold war.
`bail_out`, `bathe_together`, `body_wash_together` and `hot_tub_together` count
none, nor does a `sleep_together` asked out of temper. Every kind is checked after a judged turn; that last one can also come from the events route. While a background is under way and a `temp_work` is her foreground, the asks whose acceptance places an event with the user wait: `sleep_together`, `fall_asleep_together`, `bathe_together`, `body_wash_together`, `hot_tub_together`, `eat_together` and `formal_dinner` ([the middle ground](life-events-needs.md#the-middle-ground)). She asks nothing while a
[date](activities.md) of hers is under way or while she is `taken_away`, nor on a turn that reaches her
woken from her night's sleep (the message that wakes her, and those that follow it inside her sleeping
hours, each within 30 minutes of the one before), a `sleep_together` out of temper excepted, and a date's own turns are never
judged turns. She has one ask pending at a time, so on a turn where several
qualify the order is `bail_out`, `break_up`, a `sleep_together` out of temper, `confess`, `partner_up`, then `propose` or her
sleep ask (`propose` first), then `bathe_together`, then `body_wash_together`
or `hot_tub_together`, then `formal_dinner`, then `travel_together`, then `eat_together`.

- `confess` and `partner_up` wait 14 days after the session's latest status
  change and after that kind's last answer (accepted, declined or ignored).
- `propose` waits 14 days after an accepted or ignored `propose`; one that was
  declined or lapsed is asked again after a fresh streak.
- `break_up` is asked again after a fresh streak.
- A `fall_asleep_together` the user accepted or ignored in a session is never
  asked again there, nor once she accepted the user's own there or in a date of
  it. A `sleep_together` is settled the same way, by the user's own
  `sex_together` too, but a pair that has come closer since can be asked once
  more ([which answer settles which ask](life-events-needs.md#the-romantic-choices)).
  One that was declined or lapsed is asked again after a fresh streak. One out of
  temper is asked after a turn at most once in 3 days; one the events route asks is
  not held back by that and counts towards it.
- `travel_together` is not asked again for 14 days after an accept or an ignore;
  one that was declined or lapsed is asked again after a fresh streak.
- `bathe_together` is not asked again in a session for 7 days after an accept
  or an ignore in that session, and never twice for one `having_sex_together`,
  whichever of the persona's sessions asked it and whatever became of the ask.
- `body_wash_together` and `hot_tub_together` are asked once per shower or bath,
  whatever became of the ask, and have no wait of their own.
- `formal_dinner` is not asked again for 14 days after any answer (accepted,
  declined or ignored), and `eat_together` for 3; one that lapsed is asked
  again after a fresh streak.
- `bail_out` is not asked again for a `police_encounter` it was already asked for, in any of her sessions, whatever became of the ask.

How and when she asks, and what each path costs, is in
[life choices](life-events-needs.md#life-choices),
[the cold war](life-events-needs.md#the-cold-war),
[the romantic choices](life-events-needs.md#the-romantic-choices),
[going away together](life-events-needs.md#going-away-together),
[a bath together](life-events-needs.md#a-bath-together),
[her offer to step the bath up](life-events-needs.md#her-offer-to-step-the-bath-up),
[a meal or a formal dinner](life-events-needs.md#a-meal-or-a-formal-dinner) and
[the arrest](life-events-needs.md#the-arrest).

**Romantic compatibility.** She asks `confess`, `propose`, `sleep_together`,
`fall_asleep_together`, `bathe_together`, `body_wash_together`,
`hot_tub_together` or `formal_dinner` only of a
pair the caller's scope marks as romantically compatible: at least one of
trust, intrigue or patience is in `affinity_scope` (`"chemistry"`, `"full"`,
`"bond_and_chemistry"`, or an axis array naming one of the three), whatever
`memory_scope` says. `"bond"`, the default, never qualifies. The engine reads
the scope recorded on the session's newest assistant reply that carries both
`memory_scope` and `affinity_scope`, skipping her own life-choice messages;
with no such reply, or a value that does not parse, the pair is not
compatible. A caller makes a pair eligible by sending a scope that meets this
criterion on its turns. A status already reached stays when the scopes change.
The engine neither takes nor stores the user's gender or orientation.

A client learns of the choice from the `life_choice` field of
[`GET /bff/v1/comp/affinity/{session_id}/event`](#get-bffv1compaffinitysession_idevent),
which carries the choice's `id`, its `kind` and the answers it accepts. The ask
lands seconds after the turn that triggered it, so the delta that turn
releases usually misses it: **re-fetch the delta when a history row carries
`occasion: "life_choice"`** (both history routes expose the row's
`metadata.proactive` as `occasion`). Her ask row in both history routes also
carries a [`life_choice` receipt](#get-compchatsession_idhistorylimit20offset0)
that says how the choice stands, and how it ended. A client that never adapts
loses nothing. It shows the ask as an ordinary message, the user replies in
words, and that is the ignore path (below).

```json
{
  "response": "accept",
  "user_timezone": "Asia/Taipei",
  "tier": "gold"
}
```

| Field | Rules |
|---|---|
| `response` | required: `"accept"` or `"decline"`; anything else is a `422` |
| `user_timezone`, `user_country`, `user_region`, `tier`, `prompt_traits`, `memory_scope`, `affinity_scope`, `audit` | as on `/open`, for generating her reply. Her ask itself was generated under the scopes the pair's replies had recorded (romance-compatible when none was recorded). The engine keeps nothing between calls |
| `image` | optional: the events route's `{"style", "style_text", "aspect_ratio", "prompt_variant"}` ([events](#post-v2compsessionsession_idevents)). The caller handles images: her reply to an accepted `bathe_together`, `body_wash_together` or `hot_tub_together` then carries her picture, when `[tasks.chat_image_prompt_compose]` is configured (below). It is validated for every kind and answer before anything is written: an unsupported `aspect_ratio` or a `style_text` that is too long is a `422`. Absent, or no composer: words only. Every other kind and a decline ignore it |

1:1 text sessions only. One transaction answers the choice and pays for it: an
accept makes it `accepted`, a decline `declined`. What an answer does depends on
`kind`:

| `kind` | `accept` | `decline` |
|---|---|---|
| `confess` | the status moves: `none` or `ex` to `dating`, `partner` to `fwb`, `peer` to `situationship`; an incident under way ends | the status stays; chemistry drops one tier |
| `partner_up` | the status becomes `partner`; an incident under way ends | the status becomes `peer`; nothing drops |
| `propose` | the status becomes `engaged`; an incident under way ends | the status stays; bond and chemistry each drop one tier |
| `break_up` | the status becomes `ex`, the cold war ends, and the chemistry line lands in tier −1: with a chemistry score at `0` or above, `intimacy` and `tension` are both set to `−0.075`; a score already below `0` stays, and bond is not touched. An intimate incident under way ends when the chemistry tier fell | the status stays and the cold war goes on, starting again if it had ended; nothing drops |
| `sleep_together` | a `having_sex_together` incident starts now and lasts 30 minutes, as for the user's accepted `sex_together`; an incident under way ends | chemistry drops one tier; nothing drops when she asked [out of temper](life-events-needs.md#out-of-temper) |
| `fall_asleep_together` | an `asleep_together` incident starts now and lasts 1 to 4 hours, as for the user's accepted `fall_asleep_together`; she keeps replying, and an incident under way ends | chemistry drops one tier |
| `travel_together` | a `traveling_together` background starts now and lasts 48 to 72 hours; she keeps replying, and an incident under way ends | nothing changes |
| `bathe_together` | a `showering_together` or `bathing_together` cooldown, one or the other at even odds, starts now and lasts 30 minutes; she keeps replying, and an incident under way ends | nothing changes |
| `body_wash_together`, `hot_tub_together` | a `body_washing_together` or `hot_tub_together` cooldown, as the kind says, starts now and lasts 30 minutes, whether or not the shower or the bath still runs; she keeps replying, and an incident or a cooldown under way, that shower or bath included, ends | nothing changes: what is under way stays as it is |
| `formal_dinner` | a `formal_dinner_together` cooldown starts now and lasts 30 minutes; she keeps replying, and an incident under way ends | nothing changes |
| `eat_together` | an `eating_together` cooldown starts now and lasts 30 minutes; she keeps replying, and an incident under way ends | nothing changes |
| `bail_out` | she is bailed out: an incident under way ends, and no event starts | a `taken_away` incident starts now and lasts 12 hours, ending an incident under way; she is offline while it lasts and puts no other choice to the user. Nothing drops |

An accept costs nothing, `break_up`'s aside
([what a break-up costs](affinity-model.md#what-a-break-up-costs)), and leaves a
background running. "An incident under way ends" in the table leaves out a
[middle-ground](life-events-needs.md#the-middle-ground) event with room behind it: with no
background under way, a `temp_work`, `watching_show`, `want_to_go_out`, `want_to_go_home` or
`breakup` is not ended: it goes on behind an incident or a cooldown the answer places, and in
front of a `traveling_together`; and an accepted `confess`, `partner_up`, `propose`
or `bail_out` never ends a `temp_work`. Answered by the user
typing instead (ignore) or left for 24 hours (expiry), every kind costs nothing
and changes nothing: an unanswered `bail_out` does not take her away.

Then she answers in one proactive message, persisted like any reply and
returned: her answer to the user's yes or no. It is generated with the scopes of
this request.

```json
{"status": "accepted",
 "message": {"message_id": "…", "content": "真的吗？那我们以后就是男女朋友了。", "sent_at": "2026-11-24T12:00:00Z", "occasion": "life_choice"},
 "affinity": {"bond_tier": 3, "chem_tier": 4, "bond_label": "close_friend", "chemistry_label": "lover", "relationship_status": "dating", "cold_war": false, "composed_relation": "fond_close_sweetheart", "…": "…"},
 "event": null}
```

`status` is `accepted` or `declined`. `affinity` is the relationship after the
answer, in the shape of
[`GET /bff/v1/comp/affinity/{session_id}`](#get-bffv1compaffinitysession_id)'s
`affinity`: dropped after a decline that costs a tier and after an accepted
`break_up`, and carrying in
`relationship_status` and `cold_war` what a `confess`, `partner_up`, `propose`
or `break_up` answer moved. After an accepted `break_up` its `composed_relation`
is one of the ex relations (below). `event` is the trip a `travel_together` accept
started, the shower or bath a `bathe_together` accept started, the
`body_washing_together` or `hot_tub_together` an accept of her offer to step it up started, the
`having_sex_together` a `sleep_together` accept started, the `asleep_together`
a `fall_asleep_together` accept started, the meal an `eat_together` or
`formal_dinner` accept started or the `taken_away` a `bail_out` decline started
(`"offline": true`), and `null` after any other decline, for a `bail_out` accept and for
every `confess`, `partner_up`, `propose` or `break_up` answer. `message` is `null`
when her generation failed, came back blank, or a newer message of the user's
landed first: the answer and everything it did stand either way.

**Her picture on an accepted bath, or on a yes to stepping it up.** With `image` in the request and
`[tasks.chat_image_prompt_compose]` configured, her reply to an accepted
`bathe_together`, `body_wash_together` or `hot_tub_together` carries one delegated picture, as an event message does
([events](#post-v2compsessionsession_idevents)): the composer reads what she
just said as the end of the recent scene, with the event the accept started (the
shower or bath, the body wash or the hot tub) as her state. The response gains `image_request`, the payload of
[`GET …/image-request`](#get-compchatsession_idmessagesmessage_idimage-request)
(base64 `composed_prompt`, `image_ref: "face"`, `aspect_ratio`); render it as a
turn's `image_request` frame. It is absent when there is no picture: a decline,
any other kind, no `image`, no composer, a composition that failed (her words
then go without a picture, and the answer stands), or a composed prompt that was
never recorded. The picture's audit row has `source = "event"`
([LLM audit](llm-audit.md#enginechat_images_events)).

```json
{"status": "accepted",
 "message": {"message_id": "…", "content": "那快过来，水我放好了", "sent_at": "2026-12-22T23:40:00Z", "occasion": "life_choice"},
 "affinity": {"…": "…"},
 "event": {"kind": "bathing_together", "category": "short", "offline": false, "started_at": "2026-12-22T23:40:00Z", "ends_at": "2026-12-23T00:10:00Z", "message_id": null, "text": null, "beats_left": 0},
 "image_request": {"message_id": "…", "composed_prompt": "<base64>", "image_ref": "face", "aspect_ratio": "3:4"}}
```

If the user does not call this route, two other things resolve the choice:

- **Ignore.** The first ordinary user text message that arrives while it is
  pending (a turn without an `action`) converts it: status `ignored`, at no
  cost and with no event, whatever the kind, and the turn runs as any other.
  No tier changes. Only a message sent after her ask converts it. An action
  turn does not resolve it, and neither does `/open` or a reaction.
- **Lapse.** 24 hours after her ask the choice reads as expired everywhere:
  `life_choice` is no longer attached to the delta, this route answers `409`,
  a later message converts nothing, and it costs nothing.

A resolution and an incoming message race transactionally; the first writer
wins and this route answers the loser `409`.

**A status that moved.** An action turn leaves her pending ask open, so the
status can move while it waits (the user's own `break_up` is accepted while her
`propose` is pending). An answer to `confess`, `partner_up`, `propose` or
`break_up` that arrives when the status is no longer one the kind is asked from
is refused with `409` and writes nothing; the ask lapses on its own. Only the
status is read: a `break_up` asked in a cold war that has since ended can still
be answered.

Errors. These refusals carry the pre-stream body `{code, message, user_message}`:

| Status | Code | When |
|---|---|---|
| 400 | `invalid_payload` | malformed `tier`, `prompt_traits` or `audit` |
| 400 | `byoc_unsupported` | the session belongs to a BYOC instance |
| 403 | `session_forbidden` | the session is not the caller's |
| 404 | `session_not_found` | unknown session |
| 404 | `life_choice_not_found` | the choice is not a choice of this session |
| 409 | `wrong_channel` | a voice or group session, or a date's sub-session |
| 409 | `life_choice_closed` | the choice is already resolved (by this route, or by the user's message), or lapsed; the status has moved to one the kind is not asked from, with nothing written; or the choice is a stored `ask_for_space`, a retired kind that is never answered |

`422` for a `response` that is not `accept` or `decline`, an unsupported
`image.aspect_ratio` (the pre-stream body, code `unprocessable`, with nothing
written, whatever the kind and the answer), or another malformed field; `429` at the per-user in-flight cap, taken before anything is written, so
the choice stays open.

Streaming: the committed answer first, then her reply as it is generated. See
[Streaming `/open`, `/events` and `/life-choices`](#streaming-open-events-and-life-choices).

### `POST /v2/comp/session/{session_id}/activities/{activity_id}/end`

End a [date](activities.md) and settle it. `session_id` is the session the
invitation was sent in, not the date's sub-session, and `activity_id` is the
`id` of the `activity` the client received. No body.

A date still under way ends now: its `on_a_date` event ends at the request. One
whose clock ran out keeps the end it had. Either way the date is then settled
in this call: the activity judge reads it once, its verdict moves the
relationship (each line by at most one tier), and the date goes into the
relationship's memory ([activities.md → Settlement](activities.md#settlement)).
A date already settled, by this route, a send or `/open`, answers with the
result it stored, so a repeat call changes nothing and a client can call it
whenever its own timer fires.

```json
{"activity": {"id": "…", "sub_session_id": "…", "duration": "short", "place": "海边的餐厅", "content": "吃一顿大餐", "status": "settled", "started_at": "2026-11-12T12:00:00Z", "ends_at": "2026-11-12T12:40:00Z",
              "effective_deltas_computed": {"bond": 0.03, "chemistry": 0.02},
              "label_changes": {"bond": {"from": "friend", "to": "close_friend"}}},
 "affinity": {"bond_tier": 3, "chem_tier": 2, "bond_label": "close_friend", "chemistry_label": "flirtation", "…": "…"},
 "effective_deltas": {"warmth": 0.02, "trust": 0.05, "intrigue": 0.01, "intimacy": 0.03, "patience": 0.0, "tension": 0.01},
 "effective_deltas_computed": {"bond": 0.03, "chemistry": 0.02},
 "label_changes": {"bond": {"from": "friend", "to": "close_friend"}}}
```

`activity` is the date, `status: "settled"`, with `ends_at` the moment it
ended. `affinity` is the relationship after it, in the shape of
[`GET /bff/v1/comp/affinity/{session_id}`](#get-bffv1compaffinitysession_id)'s
`affinity`. `effective_deltas` is what the date moved, as its affinity event
committed it, and `null` when no event was written: no turn of the date was
answered, or the relationship was archived meanwhile.

`effective_deltas_computed` and `label_changes` are what the same event
recorded per line, in the shape the
[per-turn delta route](#get-bffv1compaffinitysession_idevent) uses: each line's
movement, and the labels it moved between. Both keys are always present here:
`effective_deltas_computed` is `null` when no event was written, and
`label_changes` is `null` then and also when no label moved. Inside `activity`
the two keys appear once the date is settled with an event (`label_changes`
only when a label moved) and are omitted otherwise, so the `activity` of a
settled date is the same object here and on the invitation's
[history receipt](#get-compchatsession_idhistorylimit20offset0).

On a date nobody has settled yet, the call waits for the judge (at most 45
seconds). The settlement runs in a task of its own: a client that disconnects
does not stop it, and reads the result by calling again.

Errors carry the pre-stream body `{code, message, user_message}`:

| Status | Code | When |
|---|---|---|
| 403 | `session_forbidden` | the session is not the caller's |
| 404 | `session_not_found` | unknown session |
| 404 | `activity_not_found` | the activity is not a date of this session |
| 409 | `wrong_channel` | a voice or group session, or a date's sub-session: send the parent's id |
| 409 | `activity_settling` | another request is settling the date; call again shortly |

### `PUT /v2/comp/session/{session_id}/message/{message_id}/reaction`

React to one of the persona's messages with one emoji. The session is a 1:1
session or a group; in a group the message is a member's line. Body `{"emoji": "👍🏽"}`;
the emoji must be exactly one standard emoji (skin-tone variants and ZWJ
sequences included) and inside the deployment's allowed range
(`GET /v2/comp/reactions`). One reaction per message: sending another emoji
replaces it; re-sending the current one changes nothing.

```json
{"message_id": "…", "emoji": "👍🏽", "reacted_at": "2026-10-05T12:00:00Z"}
```

`emoji` comes back fully qualified (`❤` is stored as `❤️`). The persona sees
reactions set since the user's previous message on the next text reply turn;
a reaction never triggers a reply and never moves affinity. In a group every
member who answers the next turn in text reads it, the member whose line it is as her
own ([group-chat.md](group-chat.md#the-users-reaction-on-a-members-line)).

She reacts too, where the deployment configures
[`[tasks.chat_reaction]`](model-config.md#taskschat_reaction--she-reacts-to-the-users-message-opt-in):
after a 1:1 chat turn she answered, she may tap one emoji from the same range
onto the user's message. Hers is stored on the user's row and read through
[history](#get-compchatsession_idhistorylimit20offset0); no frame announces
it, it moves no affinity, and this route neither sets nor clears it (`409` on
a user row). In a group the seated members may do the same, each for
herself, and the user's row carries them as `reactions`
([group-chat.md](group-chat.md#reactions)).

Errors: `400` (not exactly one standard emoji, or not allowed), `403` (not your
session), `404` (session or message not found), `409` (not an assistant message).

### `DELETE /v2/comp/session/{session_id}/message/{message_id}/reaction`

Clears the reaction. `204`, also when there was none. Same `403` / `404` / `409`.

### `GET /v2/comp/reactions`

The allowed range: `{"allowed": null}` when every standard emoji is allowed,
otherwise `{"allowed": ["👍", "❤️", …]}` — base emoji in the deployment's
order; every skin tone of a listed emoji is allowed.

### `GET /comp/chat/{session_id}/history?limit=20&offset=0`

Paginated message history: the newest `limit` rows (`offset` pages further back), returned oldest first. `limit` defaults to 20 (capped at 50).

```json
{
  "session_id": "…",
  "messages": [
    { "id": "…", "role": "assistant", "content": "",  "sent_at": "…", "image": true },
    { "id": "…", "role": "assistant", "content": "…", "sent_at": "…", "channel": "product_qa" },
    { "id": "…", "role": "user",      "content": "hi…",     "sent_at": "…", "read_at": "…" },
    { "id": "…", "role": "assistant", "content": "Bishop.", "sent_at": "…", "read_at": "…" }
  ],
  "total": 4
}
```

`id` is the stable message id (the `engine.chat_messages` row key) — it is
what the `image-request` route below takes. `role` ∈
`user | assistant | system_error`. Each entry also
carries an optional `channel` field — `"product_qa"` marks an
out-of-character product answer from before v3.4 (excluded from companion
context/memory); the field is omitted for normal
turns. `read_at` is a read receipt and is **omitted entirely while unread** —
see the route below.

`image: true` is present only on assistant rows whose turn delegated an image
to the consumer; every other row omits the key (never `false`). It is the
discovery half of the `image-request` route: feed the flagged entry's `id` to
that route instead of probing every assistant message. A `404` from that
route **on a flagged row** means the composed prompt was never recorded —
genuinely unrecoverable; surface it as such rather than silently dropping
the image. The flag also tells a rehydrating client that a turn promised an
image (the `image_request` SSE frame is the turn's last frame and wire-only —
a disconnect before it fires would otherwise be undetectable from history).

`image_withheld: true` is present only on assistant rows whose turn was ruled to
have a picture while the request had no `image` block
([a withheld picture](#a-withheld-picture)); every other row omits the key. Such
a row has no prompt: the `image-request` route answers `404`.

`sources` (assistant rows only, omitted otherwise) lists the pages the reply's
[web search](#web-search) found, each `{title, url}`.

`reply_to_message_id` echoes the quote a `user` row was sent with (see
**Optional: quote** above): the id of the row it quoted, always in this same
session.

`action` (user rows only, omitted otherwise) is the action the row was sent
with, plus `response` (`"accept"` | `"refuse"`) once the turn took effect. A
`sex_together`'s act is returned as `name_base64` and custom clothing as
`custom_base64`, never in plain text, however the request sent them.

`turn` (user rows only) is how the row's turn stands:

```json
{ "id": "…", "role": "user", "content": "and one more thing", "sent_at": "…",
  "turn": { "status": "pending", "merged_into": "…" } }
```

| `status` | Meaning |
|---|---|
| `pending` | Waiting, or being generated |
| `answered` | The turn is over and she took it up |
| `ghosted` | The turn is over and she left it unanswered on purpose |
| `failed` | The turn is over with a `system_error` notice |

`merged_into` is present only when the message was
[answered together with a later one](#post-v2compsessionsession_idmessageasync):
it is that message's id, the one the reply or the notice names in
`user_message_id`, and `status` is that turn's. A client that shows her typing
stops when no user row is `pending`; a ghosted turn leaves no other sign. `turn`
is present for streamed, async and group turns, and omitted on a row that never
had a queued turn, such as a voice line or an image edit's instruction.

`activity` (the user row of an accepted `date` invitation only, omitted on every
other row, a refused invitation included) is the date that invitation opened, in
the shape of the stream's `final.activity`, with `status` (`ongoing`, `ended` or
`settled`) as of the response. Its `sub_session_id` is a session this route
serves too: the date's own rows are read under that id. Once the date is
settled with an event, the receipt also carries `effective_deltas_computed` and
`label_changes` (the latter only when a label moved), the same object the
[end route](#post-v2compsessionsession_idactivitiesactivity_idend) returns as
`activity`.

`reaction` (omitted on a row without one) is `{emoji, reacted_at}`, the other
side's reaction to the row: the user's on an assistant row, of a 1:1 session
or of a group, and on a user row of a 1:1 session
hers, written after the turn by the
[`chat_reaction`](model-config.md#taskschat_reaction--she-reacts-to-the-users-message-opt-in)
task. Hers lands after the turn's `final` frame, so a page read right after a
turn may not carry it yet.

`reactions` (a user row of a group session only, omitted on a row without any)
is the group members' reactions to that message, oldest first: an array of
`{member_session_id, emoji, reacted_at}`. `member_session_id` is the member's
1:1 session, the id a group line carries as `speaker_session_id`; it is
omitted once that session is gone, and the reaction stays. A user row of a
group never carries `reaction`, and a 1:1 row never carries `reactions`. They land after
the turn's `final` frame too ([group-chat.md](group-chat.md#reactions)).

`speaker_session_id` (assistant rows of a group session only, omitted otherwise) is the member session that spoke the line; resolve a departed speaker's name through session, then instance.

`joined` (the user row of a [join turn](group-chat.md#a-join-turn) in a group session only, omitted on every other row) is the array of member session ids the user added with that send. The row's `content` may be blank.

`occasion` (assistant rows the persona wrote on her own only, omitted otherwise) says why she spoke: the row's `metadata.proactive`, one of `birthday`, `holiday`, `first_meet`, `returning`, `just_opened`, `check_in`, `event_beat` (the next beat of an event's [script](life-events-needs.md#the-script-of-an-event)), `event`, `life_choice` (her ask of a life choice, of any kind, and what she says about the answer) or `cold_war` (she says a [cold war](life-events-needs.md#the-cold-war) just started; no choice goes with it). A client adapted to the [life choice](#post-v2compsessionsession_idlife-choiceschoice_id) re-fetches the affinity delta when it reads `life_choice`.

`life_choice` (the assistant row of her ask only, omitted on every other row) is the choice that row put to the user and how it stands, so any client, on a reload or a second device, can draw the user's answer between her ask and her reply:

```json
{ "id": "…", "role": "assistant", "content": "…", "sent_at": "…", "occasion": "life_choice",
  "life_choice": { "id": "…", "kind": "propose", "status": "accepted", "resolved_at": "2026-10-30T12:00:00Z" } }
```

`kind` is `confess`, `partner_up`, `propose`, `break_up`, `sleep_together`, `fall_asleep_together`, `travel_together`, `bathe_together`, `body_wash_together`, `hot_tub_together`, `formal_dinner`, `eat_together` or `bail_out`, and on older rows the retired `ask_for_space`. `status` is `pending`, `accepted`, `declined`, `ignored` or `expired`; `expired` is a `pending` choice past its 24 hours, derived when the page is served and never stored. `resolved_at` is `null` while the status is `pending` or `expired`; for `accepted` and `declined` it is when the answer landed, and for `ignored` it is the `sent_at` of the user message that answered her in words. The reply rows that follow carry `occasion: "life_choice"` as usual. The affinity delta's `life_choice` field is a different object and stays pending-only.

`user_message_id` names the `role='user'` row whose turn produced this row. It
is present on assistant rows and on `system_error` notices, and omitted on the
user rows themselves. The notices matter most: the queue worker and the
stale-claim reaper write them after the client has already disconnected, so
history is the only place a client can find them — and a notice is useless
without knowing which turn failed. Do not assume the newest user row is the one. Same key-presence contract — omitted on ordinary turns,
and omitted when the anchor failed to resolve, since there is no bubble to
point at. That failure is recorded as `metadata.reply_to_error` on the row and
stays audit-only; a client that needs to know its quote was dropped should read
the SSE turn it sent, not history.

### `GET /comp/chat/{session_id}/messages/{message_id}/image-request`

The delegated `image_request` payload for one persisted image turn — the
recovery path for consumers that never received the SSE frame (async turns;
stream clients that disconnected before the frame fired). Auth and session
ownership checks are the same as `history`.

```json
{ "message_id": "01J…", "composed_prompt": "5YaZ5a6e…", "image_ref": "face", "aspect_ratio": "3:4",
  "companion": {"member_session_id": "…", "instance_id": "…"} }
```

Fields mirror the SSE frame: `composed_prompt` is base64(`STANDARD`) of the
UTF-8 wire prompt; `companion` is present only on a group picture of two;
`image_ref` may be absent on rows persisted before the
marker carried it. **Absent `image_ref` means unknown, not `face`** — a
consumer that defaults it to `face` will redraw a `previous`-ref turn against
the wrong reference image. `404` when the message is not an image turn — or when the
turn's compose event was never recorded (the audit write is fail-open); in
that case the prompt is genuinely unrecoverable and the consumer should
treat the turn as text-only.

### `POST /comp/chat/{session_id}/read`

Mark every message in the session the user did not author as read. Same auth,
ownership check and 404-on-archived behaviour as the history route above.

```json
{
  "session_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c",
  "marked": 7
}
```

Write-only: the engine records a timestamp and stops there. It does not notify
and does not decide what "read" looks like. A group's DTO carries
[`unread_count`](group-chat.md#management), the rows this call would stamp that a
client shows; for a 1:1 session a client reads `read_at` off the history entries
and renders whatever it wants.

`marked` counts the rows *this* call stamped, so a repeat call returns `200`
with `0` and an existing stamp is never pushed forward. Call it on every mount
without inventing an event.

One role is out of reach here: the one the user writes. A `user` row carries
the engine's own stamp, set when she has the message in hand; it says nothing
about whether she answers. A 1:1
text row is stamped once the turn gets past the offline ghost, with or without a
judge prompt. A turn she then leaves unanswered, on
[goodwill](affinity-model.md#goodwill) or on the
[score roll](ghost-mechanics.md#the-roll), is stamped too: she saw it and let it
go.

Voice sessions are accepted, and their `assistant` rows are stamped like any
other — only the engine's own writer is text-only, so it is voice **`user`**
rows that stay unstamped.

**Read `read_at: absent` as "no receipt", never as "not yet read."** These
`user` rows stay unstamped permanently: those of a voice or a group session,
an image-edit instruction, and those ghosted [while she is offline](ghost-mechanics.md#ghosting-the-engine-imposes).

See [2026-08-19-chat-message-read-at-design.md](superpowers/specs/2026-08-19-chat-message-read-at-design.md).

## Group chat

A group is a chat session with `channel = 'group'`, no persona instance, and up to
64 members, each an existing 1:1 text session of the caller. Every route below
requires the JWT user to own the group; any other group id is
`404 group_not_found`. The turn, the director and the frames are described in
[group-chat.md](group-chat.md).

| Method | Path | Body / effect |
|---|---|---|
| `POST` | `/v2/comp/group` | `{title?, member_session_ids: [1..=7]}` → group DTO |
| `GET` | `/v2/comp/groups` | `{groups: [...]}`: the caller's non-archived groups, newest `last_active_at` first |
| `GET` | `/v2/comp/group/{group_id}` | group DTO |
| `PATCH` | `/v2/comp/group/{group_id}` | `{title}`; `null` clears. `200` group DTO |
| `POST` | `/v2/comp/group/{group_id}/members` | `{member_session_id}` → `200` group DTO |
| `PATCH` | `/v2/comp/group/{group_id}/members/{member_session_id}` | `{admin}`, a boolean: make the member an [admin](group-chat.md#admins), or not. `200` group DTO |
| `DELETE` | `/v2/comp/group/{group_id}/members/{member_session_id}` | kick; `204` |
| `DELETE` | `/v2/comp/group/{group_id}` | dissolve (`archived = true`); `204` |
| `POST` | `/v2/comp/group/{group_id}/message/stream` | SSE turn, see [group-chat.md](group-chat.md#send) |

Group DTO: `group_id`, `title` (nullable), `members[]` (`member_session_id`,
`instance_id`, `joined_at`, `admin`), `created_at`, `last_active_at`, `last_message`
(`null` until the group has a visible message: `message_id`, `role`,
`speaker_session_id`, `preview` cut to 120 characters, `is_image`, `sent_at`),
and `unread_count` (the visible assistant rows with no `read_at`, the ones
[`POST /comp/chat/{session_id}/read`](#post-compchatsession_idread) would stamp
that `last_message` treats as visible; `0` when none).

A title is trimmed and must be 1 to 64 characters with no control character;
otherwise `422 invalid_title`.

Every refusal below carries the pre-stream body `{code, message, user_message}`
(plus `original_user_message_id` on the two `duplicate_*` codes).

| Status | Code | When |
|---|---|---|
| 400 | `invalid_payload` | send: malformed `client_msg_id`, `tier`, `prompt_traits` or `audit`; a `byok` block; `image.force = true` |
| 400 | `byoc_unsupported` | create / add member: a member session belongs to a BYOC instance |
| 404 | `group_not_found` | the group is unknown, dissolved or not the caller's |
| 404 | `session_not_found` | create / add member: a member session is unknown or not the caller's |
| 404 | `member_not_found` | kick / set `admin`: the session is not a member of the group |
| 409 | `group_full` | the group already has 64 members |
| 409 | `wrong_channel` | member session is not a text session; on send, the session is not a group |
| 409 | `session_archived` | member session is archived |
| 409 | `instance_already_member` | another member has the same persona instance |
| 409 | `group_empty` | send to a group with no member |
| 409 | `duplicate_in_progress` | send: the same `client_msg_id` is still running |
| 409 | `duplicate_failed` | send: that `client_msg_id`'s turn failed terminally; send a fresh one |
| 409 | `members_changed` | send: `expected_members` is not the group's set of active members |
| 422 | `invalid_title` | blank, over-long or control-character title |
| 422 | `unprocessable` | create with an empty member list; send with blank `content` and no `joined`, over-long `content`, an unsupported `image.aspect_ratio`, an `image.style_text` that is too long, or a mention or a `joined` id that is not a member |
| 429 | `rate_limited` | send: the per-user in-flight stream cap is reached |

`joined` in the send body (`[member_session_id]`) names the members the user has
just added and lets `content` be blank; the group then reacts to them
([a join turn](group-chat.md#a-join-turn)).

The send body takes the 1:1 `audit` block, which rides each speaker's reply
call. A failed speaker emits `meta → done{truncated:true}` for each attempt and
then `speaker_error` when its chat chain is exhausted, or a bare
`speaker_error` when its reply request could not be built or its image row
could not be persisted. A turn that hits the generation timeout runs no
post-process. A resend of a running turn's `client_msg_id` is
`409 duplicate_in_progress`; after it settles, the resend replays the persisted
rows (see [group-chat.md](group-chat.md#send)).

Reused unchanged on a group session id: `GET /comp/chat/{session_id}/history`,
`GET /bff/v1/comp/chat/{session_id}/history` (including its cursors),
`POST /comp/chat/{session_id}/read` and
`GET /comp/chat/{session_id}/messages/{message_id}/image-request`.

## Voice

### `POST /comp/voice/{session_id}/turn/stream`

Lean voice-channel turn: one transcribed user utterance in, one streamed
text reply out. STT and TTS are entirely the caller's job — the engine
never touches audio (see the
[voice-call parts design spec](superpowers/specs/2026-07-07-voice-call-parts-design.md)).

Returns `text/event-stream` with a reduced frame set: `delta`* then a
terminal `done`, or a single `error` — the same frame shapes as the chat
message stream above, but with **no** `meta` frame and no `action_type`.
On every turn of a call that carries lingering effects or needs, a `body_state` frame
of the same shape as in the chat message stream precedes the first `delta`.

The session must be a **voice-channel** session (`409 wrong_channel`
otherwise) — obtain one via `POST /comp/chat/start` with
`"channel": "voice"`. Voice is opt-in per deployment: without a
`[tasks.chat_voice]` block in the model config the endpoint returns
`501 voice_disabled`. A session whose instance is a BYOC instance is
`400 byoc_unsupported`.

The prompt is lean but not memoryless: persona + voice directive + a
first-turn **bootstrap snapshot** (frozen once per session, then sent on
every turn, its views filtered again each time) + one relationship line derived from the session's
affinity (bond/chemistry tiers) + this turn's **recall block**. History is
the 8 messages (4 exchanges) ending at this turn's own user row — shorter
than the chat path's window,
since the bootstrap and recall carry the longer-range memory instead. A
voice **turn** writes no memories and starts no extraction, but its lines are
read later. It counts toward its relationship's scan, which reads the call
with the text rows of the same relationship and writes memories, an
episode and journal moments from it, so later calls and text chats can recall
it; operators opt out with `DREAMING_VOICE_DISABLED=1` — see
[memory-layers.md](memory-layers.md#voice-turns). The
[views reader](insights.md#when-it-runs) takes what the user said in the call
with the user's other unread lines, after a later text or group turn or once
they have gone idle.

**Bootstrap snapshot** (first turn only, then frozen into
`chat_sessions.metadata.voice_bootstrap` and read again on every later turn —
the provider is stateless, so there is no "inject once" on the wire). It has
seven parts:

| Part | Block |
|---|---|
| The user's [views](insights.md#voice), those the first turn's `memory_scope` admits | `[关于他]` |
| What the user told this persona about their situation | `[他告诉过你的事]` |
| The relationship's opening and arc, once it has an arc | `[你们的故事]` |
| The previous voice call's last 8 messages, as a transcript | `[上次通话]` |
| The lingering effects of the text session the call reads its relationship line from | `[身体状态]` |
| The persona's needs at the call's start (her feelings are on the `body_state` frame and not in the prompt) | `[身体状态]` |
| The [limits](memory-layers.md#limits) the user stated | `[limits]` |

The call keeps her effects and needs as they were and does not advance them. The
parts degrade independently and silently — a failed assembly leaves the marker unwritten
so the next turn retries. The views are filtered again on every turn, by that
turn's `memory_scope` and the
[affinity gate](memory-layers.md#affinity-gate) with that turn's tiers. Where a
deployment injects views [by source and by chance](insights.md#voice), the
views are rolled once, on the turn that freezes the snapshot, and it holds only
the lines that won. The
others, `[limits]` included, are sent as frozen whatever a turn's scope. The
copy outlives the call ([memory-layers.md](memory-layers.md#voice-turns)).

**Per-turn recall** (every turn, read-only): a small vector-search pass over
the same `companion_memories` layers the chat path uses, gated by
`memory_scope` and the [affinity gate](memory-layers.md#affinity-gate), and
budgeted at 300 ms — a timeout or search failure just
drops the block for that turn, never an error. Where a deployment sets
`recall_chance`, each shared row recalled is [rolled](memory-layers.md#recall) on
that turn and may be left out. An utterance under 4
alphanumeric characters after stripping whitespace/punctuation (嗯 / 好啊 /
哈哈-style backchannels) skips recall entirely, with no embedding call.
Deployments can force recall off regardless of the request via
`[tasks.chat_voice] recall = false` (default `true` — see
[model-config.md](model-config.md)).

Body fields:

- `content` — the user utterance. Max 4096 chars.
- `client_msg_id` — 26..36 ASCII-printable chars (any UUID or ULID).
  Replaying the same `(session_id, client_msg_id)` is a conflict **only when
  the turn already produced something**: an assistant reply already exists
  (retrying would double-bill), or the turn was deliberately interrupted (see
  [`turn/interrupt`](#post-compvoicesession_idturninterrupt) below) — either
  way returns `409 duplicate`. With neither — an abnormal disconnect, or an
  upstream failure that exhausted every candidate model — the replay
  **regenerates**: it reuses the persisted user row and issues a fresh call
  rather than erroring. On that repair path the request body's `content` is
  **ignored**; the previously persisted utterance is authoritative (a
  mismatch is only logged as a warning, never rejected), because the
  per-turn recall embeds that text as its query and must not drift between
  attempts. This also means a retry after an `Error { retryable: true }`
  frame now actually succeeds, instead of being turned away by the very
  duplicate check the client was told it could pass.
- `affinity_scope` (optional) — same field name, value space, and default
  (`"bond"`) as the
  [chat message stream](#post-compchatsession_idmessagestream): a named
  value `"full" | "bond_and_chemistry" | "bond" | "chemistry" | "none"`,
  or an array of axis names such as `["warmth", "trust"]`. Voice injects
  at half granularity, so the resolved axes flatten to the two halves of
  the relationship line: any bond axis (warmth / intimacy / tension) ⇒
  the bond half, any chemistry axis (trust / intrigue / patience) ⇒ the
  chemistry half. The audit trail: the **user** row records the raw value
  under `metadata.affinity_scope_raw` (and `metadata.memory_scope_raw`),
  each only when the request carried the field; the **assistant** row
  keeps the resolved **`metadata.affinity_scope`** — the same 6-bool
  object (`warmth` / `trust` / `intrigue` / `intimacy` / `patience` /
  `tension`), byte-identical in shape to what the
  [chat message stream](#post-compchatsession_idmessagestream) writes —
  plus the resolved `metadata.memory_scope`.
- `memory_scope` (optional) — same field name, enum, and default
  (`"neutral_and_relationship"`) as the
  [chat message stream](#post-compchatsession_idmessagestream). On the
  session's **first successfully-assembling** turn it decides what the
  snapshot holds: which categories of views, and whether the situation lines and
  the arc. The limits are in it whatever the scope. On every turn it gates the
  frozen views and that turn's recall block. A later turn can narrow the views;
  it cannot add what the first turn left out.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"content":"你今天在干嘛？","client_msg_id":"01JABCDEFGHJKMNPQRSTVWXYZ0","affinity_scope":"bond","memory_scope":"neutral_and_relationship"}' \
  http://localhost:8080/comp/voice/{session_id}/turn/stream
```

### `POST /comp/voice/{session_id}/turn/interrupt`

Reports a deliberate barge-in: the user started talking while the client was
still playing the companion's reply.

**This endpoint does not stop generation.** Aborting the client's SSE
connection to `turn/stream` already does that — the stream generator is
dropped at its current await point, which drops the upstream connection with
it. This endpoint's only job is to record **what was actually heard**, which
the aborted generator can no longer do itself: its persist step sits after
the streaming loop and never runs on a drop. Plain JSON in, plain JSON out —
this is not an SSE route.

**No `501 voice_disabled` gate**, unlike `turn/stream`. This endpoint makes
no LLM call, so gating it on `[tasks.chat_voice]` would make an in-flight
call's interrupt fail if the deployment's config changed mid-call.

Body:

```json
{ "client_msg_id": "01JABCDEFGHJKMNPQRSTVWXYZ0", "spoken_text": "你今天过得" }
```

- `client_msg_id` — the turn being interrupted, same 26..36 ASCII-printable
  format as `turn/stream`. It **must be the session's latest user turn** —
  see the guard below.
- `spoken_text` — what TTS actually played, verbatim. MAY be empty (the user
  cut in before any audible word); an empty string writes no assistant
  content at all — only the marker on the user row records that an interrupt
  happened. Max 4096 chars.

Response `200`:

```json
{ "message_id": "01JABCDEFGHJKMNPQRSTVWXYZ0" }
```

`message_id` is the assistant row that now holds the spoken text, or `null`
when nothing was played and no reply row exists to point at.

**Latest-turn guard.** A `client_msg_id` naming anything other than the
session's most recent user row is rejected with `409 not_latest_turn`.
Without this guard, the upsert below would let a client overwrite the
`content` of **any** past assistant reply — you can only barge in on what is
currently being spoken. This puts an ordering requirement on the client:
**send the interrupt before starting the next turn.** A late interrupt is
rejected and the turn simply degrades to the abnormal-disconnect state
(recoverable via `turn/stream`'s regeneration, described above) rather than
rewriting history.

**Upsert semantics (completion race).** The abort and the interrupt POST are
two separate round trips, so the server may not have processed the SSE
disconnect yet — `turn/stream`'s own post-stream persist can still land
concurrently. Both writers target the same assistant row (keyed on the user
row's id, `ON CONFLICT (user_message_id) WHERE role='assistant' AND
channel='voice'`), so exactly one row survives regardless of arrival order,
and its `content` always ends up as the interrupt's report:

| Assistant row | `spoken_text` | Result |
|---|---|---|
| absent | non-empty | inserted, `truncated = true` |
| absent | empty | no assistant row written |
| already exists (race) | non-empty | `content` overwritten, `truncated = true`; `generation_id` (the join key into `llm_generations`) and `affinity_scope` / `memory_scope` metadata preserved |
| already exists (race) | empty | `content` left untouched |

Repeated interrupt calls for the same turn are idempotent — the marker and
the upsert both key off the user row's id, so a retry cannot multiply rows.

**A race outside this table: two `turn/stream` generators for the same
turn**, e.g. an orphaned generator from a dead connection still alive
(TCP retransmission) when the client's retry starts its own. No interrupt is
involved, so none of the four rows above apply — there is no marker to make
one writer authoritative. That case is last-writer-wins on `content`,
`truncated`, and the audit columns together (never a mix of one generation's
text with a different generation's `generation_id`); see
`insert_voice_assistant_message` in `crates/eros-engine-store/src/chat.rs`.

Status ladder:

| Status | Code | When |
|---|---|---|
| 200 | — | interrupt recorded (see body above) |
| 400 | `invalid_payload` | `client_msg_id` outside 26..36 ASCII-printable chars |
| 401 | — | missing / malformed / expired / wrong-secret JWT (empty body) |
| 403 | `session_forbidden` | session not owned by the JWT user |
| 404 | `session_not_found` | unknown `session_id` |
| 404 | `turn_not_found` | `client_msg_id` names no user row in this session |
| 409 | `wrong_channel` | session is not a voice-channel session |
| 409 | `not_latest_turn` | the named turn is not the session's latest user row |
| 422 | `unprocessable` | `spoken_text` longer than 4096 chars |

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"client_msg_id":"01JABCDEFGHJKMNPQRSTVWXYZ0","spoken_text":"你今天过得"}' \
  http://localhost:8080/comp/voice/{session_id}/turn/interrupt
```

### `POST /comp/chat/{session_id}/messages/speech`

Turns up to eight of her stored chat messages into the same text with inline
audio tags (`[whispers]`, `[sighs]`, …), for the caller's text-to-speech model.
Off unless the deployment has [`[tasks.chat_speech]`](model-config.md#taskschat_speech--speech-markup-for-chat-messages-opt-in).
The engine speaks nothing itself, and stores no result: synthesise once and keep
the audio.

Each message is judged from what the engine knows about it: the persona's
authored prompt, the tone the message was written in (`metadata.tone`; each of
`emotional`, `erotic`, `focused`, `mean` and `drowsy` has its own sentence), where
the pair stands (the voice channel's relationship line, read from the session's
affinity under the scope the message recorded; a date reads its parent
session's), and the four rows before it. One model call per message; the calls
run at once.

Body:

```json
{ "message_ids": ["…", "…"], "rewrite": false, "stream": false }
```

| field | value |
|---|---|
| `message_ids` | 1 to 8 distinct message ids of this session, as the history route returns them |
| `rewrite` | optional, default `false`: her words are kept and only tags are added; emoji and bracketed narration are dropped or turned into tags. `true` lets the model rephrase the line for the ear |
| `stream` | optional, default `false`. `true`, or an `Accept: text/event-stream` header, answers as a stream |

**JSON response** — `200` whenever the body is well formed, one item per id in
request order:

```json
{ "items": [
  { "message_id": "…", "text": "[whispers] 你怎么才来 [sighs] 我等好久了",
    "truncated": false, "model": "…", "usage": { … }, "generation_id": "…" },
  { "message_id": "…", "error": { "code": "not_speakable", "message": "…" } }
] }
```

| item error | when |
|---|---|
| `not_found` | no such message in this session |
| `not_speakable` | the message is not hers, or has no text |
| `generation_failed` | every model hop failed, or the output was blank |

`truncated: true` means the model stopped early (its length limit or its
content filter, or the connection died after text arrived): the text is
incomplete, and speaking it is the caller's call.

**Stream** — frames as the chat stream's (`data: <json>`, a 15 s `ping`). Items
run at once and their frames interleave; each names its item by `message_id`,
the source message's id:

- `delta` — text of one item as it is generated;
- `done` — the end of one item: `message_id`, `text` (the whole line, trimmed),
  `truncated`, `usage`, `generation_id`;
- `item_error` — `{ "type": "item_error", "message_id", "code", "message" }` with
  the codes above; the stream goes on;
- `final` — `{ "type": "final" }`, after every item has ended.

No `meta` frame. An item never sends `delta` and then `item_error`. A client
feeding deltas to its TTS model waits for a tag's closing bracket before sending
it on. A terminal `error` frame means the whole request died.

| Status | Code | When |
|---|---|---|
| 200 | — | the body was well formed (items carry their own errors) |
| 400 | `byoc_unsupported` | the session's persona is a bring-your-own character |
| 401 | — | missing or invalid JWT |
| 403 | `session_forbidden` | session not owned by the JWT user |
| 404 | `session_not_found` | unknown `session_id` |
| 409 | `wrong_channel` | a group or a voice session |
| 422 | `unprocessable` | an empty list, more than eight ids, a repeated id, an id that does not parse |
| 429 | `rate_limited` | the user's concurrent-stream cap (3) is reached |
| 501 | `speech_disabled` | no `[tasks.chat_speech]` |

Each model call is recorded in `engine.llm_generations` (task `chat_speech`);
nothing else is written.

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"message_ids":["<message-id>"]}' \
  http://localhost:8080/comp/chat/{session_id}/messages/speech
```

## Bring your own character (BYOC)

A BYOC instance is a persona instance whose character the engine never stores.
Two routes create one; the stream, compose and image-edit routes then take the
character as a sealed card in their `character` field (see the stream
endpoint's "bring your own character" paragraph above). Both routes need the
bearer token and `X-Byoc-Caller-Secret`, which must match the deployment's
`BYOC_CALLER_SECRET`. Their refusals use the pre-stream body
`{code, message, user_message}`. The flow, the sealing format and what is
stored are in [byoc.md](byoc.md); the card format is in
[eros-character-v2.0.md](eros-character/eros-character-v2.0.md).

### `POST /v2/comp/byoc/init`

Empty body. Draws the key for a new instance and writes nothing.

```bash
curl -X POST -H "Authorization: Bearer $JWT" \
  -H "X-Byoc-Caller-Secret: $BYOC_CALLER_SECRET" \
  http://localhost:8080/v2/comp/byoc/init
```

```json
{ "key": "<base64url, 32 bytes>", "ticket": "<base64url, 32 bytes>" }
```

`key` opens every card sent for the instance; the engine never shows it again,
so store it before calling create. `ticket` proves to create that the engine
issued `key` to this user.

| Status | Meaning |
|---|---|
| 200 | `{key, ticket}` |
| 401 | missing or invalid bearer |
| 403 | `byoc_forbidden`: BYOC is off, or the caller secret is missing or wrong |

### `POST /v2/comp/byoc/create`

Body `{"key": "…", "ticket": "…"}`, both from init (base64url, padding
optional). Creates the instance and returns its id.

```json
{ "instance_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c" }
```

Create is idempotent per key: a repeat with the same `key` and `ticket`
returns the same `instance_id`, and re-creating an archived instance
reactivates it. Open sessions on it with `POST /comp/chat/start` and the
`instance_id`.

| Status | Meaning |
|---|---|
| 200 | `{instance_id}` |
| 400 | `invalid_payload`: `key` or `ticket` is not base64url of 32 bytes |
| 401 | missing or invalid bearer |
| 403 | `byoc_forbidden`: BYOC is off, the caller secret is missing or wrong, or the engine did not issue this `key` to this user |
| 422 | the body is not `{key, ticket}` |

### BYOC error codes

| Status | Code | When |
|---|---|---|
| 403 | `byoc_forbidden` | the two routes above, or any card route request carrying `character`: BYOC is off, or the caller secret is missing or wrong |
| 403 | `byoc_card_rejected` | `character` does not open under the instance's key |
| 400 | `invalid_payload` | a card route: `character` missing on a BYOC instance, present on any other, malformed, over its size limit, or not a valid card, with a message saying which rule failed; the async route: any `character` |
| 400 | `byoc_unsupported` | the route cannot serve a BYOC instance: async send, `/open`, voice turns, life events, group chat |

A stream turn on a BYOC instance that a deploy interrupts is settled `failed`
with `chat_turn_queue.last_error = 'byoc_unavailable'`, plus the usual
`system_error` row; the card died with the process, and the deployment has no
character to fall back to.

## Persona

### `POST /persona/{instance_id}/image/compose`

Standalone image-prompt composition for a persona instance — a consumer that
wants a prompt for arbitrary text, not a chat turn. **No chat state is
touched — no session, no messages, no affinity runs, no memory is written.**
Every call is audited, though, with one caveat for streaming mode on client
disconnect (see below). The instance must belong to the JWT user (`403`
otherwise; `404` when it does not exist). Requires
`[tasks.chat_image_prompt_compose]` (`501 compose_disabled` without it).

The endpoint doubles as a composer test surface: the response carries `model`
and `generation_id`, and streaming passes the composer's raw output through
verbatim — the most common failure when tuning a `filter_prompt` is the model
not emitting valid JSON, and the operator needs to see what it actually
returned.

Body fields:

| Field | Type | Required | Notes |
|---|---|---|---|
| `content` | `String` | yes | Non-empty after trim, max 4096 chars. Lands in the `[对方最新消息]` composer slot. |
| `scene` | `String` | no | Lands in `[最近场景]`; omitted or blank ⇒ `（无）`. Max 8192 chars (`422` over). A composer *input*, not the prompt — the engine never copies it into `composed_prompt`; only the composer's own output is assembled. |
| `style` | `String` | no | Same three presets as the chat path; default `realistic`. This endpoint takes no `style_text`. |
| `aspect_ratio` | `String` | no | Same allow-list as the chat path; `422` on anything else. |
| `prompt_variant` | `String` | no | Same variant selection as the chat path, including the unknown-key-falls-back-to-built-in rule. |
| `stream` | `bool` | no | Default `true`. |
| `character` | `String` | BYOC only | A sealed character card. Required when the instance is a BYOC instance, refused (`400 invalid_payload`) on any other. Needs `X-Byoc-Caller-Secret`. The composer reads the card's `appearance`. See [byoc.md](byoc.md). |

The composer payload is the chat path's seven slots, without the `[此刻状态]`
section a chat-path picture carries while an event is live (this endpoint has no
events to read), so one `filter_prompt` contract serves both callers (see
[model-config.md](model-config.md)).

Every call — success or failure — is recorded in `engine.chat_images_events`
(`source = "compose_endpoint"` or `"compose_endpoint_stream"`): the non-stream
mode writes synchronously before its HTTP response returns, with no gap. The
streaming mode's writes live inside the SSE generator itself, so a client
that disconnects before the generator reaches one loses that row too, even
though the call was billed. See [LLM audit → Image-path event
tables](llm-audit.md#image-path-event-tables).

Both modes return the same five fields:

| Field | Meaning |
|---|---|
| `composed_prompt` | Style preset + persona appearance + subject — the string to hand an image vendor |
| `subject` | The composer's own prompt field, before assembly |
| `caption` | The composer's short caption, `null` when it produced none |
| `model` | The model that actually answered |
| `generation_id` | For reconciling against provider logs |

`stream: false` returns them as one JSON body. `stream: true` returns
`text/event-stream`:

```
data: {"type":"delta","content":"{\"prompt\":\"…"}
data: {"type":"done","composed_prompt":"…","subject":"…","caption":"…","model":"…","generation_id":"…"}
```

- `delta` frames carry the composer's raw output as it arrives, verbatim and
  unparsed.
- one terminal `done` frame carries the five fields — its payload minus the
  `type` discriminator is byte-identical to the `stream: false` body.
- a single `{"type":"error",…}` frame on failure after streaming has begun,
  matching the chat stream's in-band error shape (`code`, `retryable`,
  `message`, `user_message`).

There is no `meta` frame. A consumer that only wants the result ignores the
deltas and reads the terminal frame.

A successful-but-non-JSON composer reply keeps the chat path's behaviour:
`subject` is the whole raw reply, `caption` is `null`, and `composed_prompt`
is assembled from it as usual.

**Treat the output as model-generated, not sanitized.** "The engine never
copies `content` / `scene` into `composed_prompt`" is a routing property, not
a safety boundary: the composer is a language model reading caller-supplied
text, so those slots can steer it, and it can echo them back through the
`delta` frames and `subject`. The length caps bound cost, not influence. A
caller that forwards `composed_prompt` to an image vendor owns whatever policy
that vendor requires.

Failure modes:

| Condition | Response |
|---|---|
| `[tasks.chat_image_prompt_compose]` absent | `501 compose_disabled` |
| Instance not owned by the JWT user | `403` |
| Instance not found | `404` |
| `character` missing on a BYOC instance, present on any other, or not a valid sealed card | `400 invalid_payload` |
| `character` sent without the caller secret, or a card that does not open under the instance's key | `403 byoc_forbidden` / `403 byoc_card_rejected` |
| Blank `content`, over-cap `scene`, bad `aspect_ratio` | `422` |
| Over the per-user in-flight cap (shared with chat/voice, ≤3) | `429` |
| Composer chain exhausted | **The provider's own status, verbatim** (see below) — or an in-band `error` frame if streaming has begun. **No portrait fallback here**: the fallback exists to keep a chat turn moving, and this endpoint has no turn to protect. |

**Status passthrough (v1.4.0).** This endpoint used to render `502` whatever the
upstream said. It now returns the provider's own status — `529`, `503`, `429`,
or anything else it sent, including a code the engine has never seen. A failure
with no status of its own (the gateway cases) is synthesised: **`504` for the
three timeout kinds, `502` for everything else.** Detect a provider failure by
the body's `"error": "upstream"` key, not by the status.

Passthrough has one bound, and it is a range rather than an allow-list: a status
**below `400` is never forwarded**. A provider that answers `200` with an error
envelope in the body has spoken, but not in the status line, and forwarding that
`200` would tell you the call succeeded. Those answer `502`. The real value is
still on `upstream_status`, which is why you branch on the body.

```jsonc
// the provider answered, with a status
{"error":"upstream","message":"upstream failure: code=529: Overloaded",
 "upstream_status":529,"provider_code":"529","error_type":"overloaded","retryable":true}

// our path to the provider broke; no upstream status exists
{"error":"upstream","message":"upstream failure: compose stream open timeout after 15s",
 "gateway_kind":"open_timeout","retryable":true}
```

`error` and `message` are unchanged. `upstream_status` / `provider_code` /
`error_type` appear on the upstream arm (the latter two only when the provider's
body carried them); `gateway_kind` appears on the gateway arm — one of
`open_timeout` | `total_timeout` | `idle_timeout` | `transport` | `decode` |
`config` | `chain_exhausted`. `retryable` is always present and derived from the
status by HTTP convention (every `5xx`, plus `408` and `429`). **`Retry-After` is
forwarded verbatim** as a response header when the provider sent one — the engine
records and passes it on, never acts on it.

The streaming mode's in-band `error` frame keeps its four fields and does **not**
gain `upstream_status` / `provider_code`: the composer chain is walked while
opening the stream, so a total failure happens before the SSE response exists and
comes back as the HTTP error above.

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"content":"在海边，黄昏","style":"realistic","aspect_ratio":"3:4","stream":false}' \
  http://localhost:8080/persona/{instance_id}/image/compose
```

## The user's data

### `GET /comp/chat/{user_id}/sessions`

All chat sessions for `user_id`. The path's `user_id` MUST match the JWT's user_id; otherwise 403. Returns `{ "sessions": [...] }`, each entry carrying `session_id`, `instance_id`, `is_converted`, `last_active_at`, and `channel`. Group sessions are not listed; they come from `GET /v2/comp/groups`. A date's sub-session is not listed either: it is reached through its parent's history and effects ([activities.md](activities.md)).

### `POST /v2/comp/user/{user_id}/messages/search`

Searches the user's messages with every persona, newest first. Covers what both sides said in every conversation the user has not deleted. Same `user_id` equality check as above. It is a POST so that the words a user searches for stay out of URL logs.

| Field | Default | Meaning |
|---|---|---|
| `q` | required | 1 to 100 characters, split into words on whitespace |
| `session_id` | none | only this conversation |
| `channels` | every kind | only conversations of these kinds: one or more of `text`, `voice`, `group` and `activity` (a date) |
| `limit` | 20 | clamped to 1..=50 |
| `before` | none | RFC 3339; messages strictly before `(before, before_id)` |
| `before_id` | none | comes with `before` — pass `next.id` |

A message matches when it contains every word, in any order, ignoring case. Chinese is matched the same way, without cutting it into words: `电影` finds `我们周末去看电影吧`. Traditional and simplified characters do not match each other.

```json
{
  "messages": [
    {
      "id": "7d10…",
      "session_id": "a41b…",
      "channel": "text",
      "instance_id": "b2a1c9de-…",
      "speaker_session_id": null,
      "role": "assistant",
      "content": "我们周末去看电影吧",
      "sent_at": "2026-12-20T12:00:00.123456Z"
    }
  ],
  "next": null
}
```

- `channel` is the conversation's kind.
- `instance_id` is the persona of the conversation. In a group it is the persona who spoke, and `null` on the user's own message.
- `speaker_session_id` is set only on a persona's message in a group.
- `content` is the whole message; cutting and highlighting it is the client's.

To open a result, ask for [the history](#get-bffv1compchatsession_idhistorylimit50offset0) of its `session_id` with `around` set to its `id`.

Messages are ordered by `(sent_at, id)` descending. `next` (`{sent_at, id}`) is present iff the page is full; pass both fields back verbatim as `before` and `before_id` until `next` is `null`.

| Status | When |
|---|---|
| `400` | `q` has no word or is over 100 characters; `channels` is an empty list; only one of `before` and `before_id` |
| `403` | `user_id` is not the caller, or `session_id` belongs to someone else |
| `404` | `session_id` does not exist or was deleted |
| `422` | a malformed body, or an unknown value in `channels` |

### `GET /v2/comp/user/{user_id}/views`

The user's [views](insights.md): how the engine reads the user's regard for people and things, one sentence each, so that the user can see them and delete one. The path's `user_id` MUST match the JWT's user_id; otherwise 403. Every level is listed, the newest created first, in one response without paging.

```json
{
  "views": [
    {
      "id": "7d0f3c52-3c1e-4a7e-9a53-0f6f5a1c2b10",
      "category": "values",
      "statement": "用户看重说到做到",
      "level": "mid",
      "net": 2,
      "created_at": "2026-12-18T09:12:44.120331Z",
      "updated_at": "2026-12-21T21:40:03.518204Z",
      "scenes": [
        { "instance_id": "b2a1c9de-…", "session_id": null, "day": "2026-12-21", "strength": "strong", "stance": "support" },
        { "instance_id": null, "session_id": "4c8e7f10-…", "day": "2026-12-17", "strength": "weak", "stance": "support" }
      ]
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `category` | `values`, `love`, `life`, `friendship`, `world`, `kink` or `taste` |
| `level` | `high`, `mid`, `low` or `past`, computed from the scenes as the list is read ([how](insights.md#how-far-a-view-is-trusted)). Only `high` and `mid` views enter a prompt. |
| `net` | Supporting scenes minus opposing scenes, after the cap per persona |
| `scenes` | Every scene behind the view, the newest day first, without that cap: one persona on one UTC day. `instance_id` is the persona; a scene in a group carries the group's `session_id` in its place. `strength` is `weak`, `strong` or `stated`, `stance` is `support` or `oppose`. |

`level` and `net` are both `null` when the deployment has no [`[tasks.view_extraction]`](model-config.md#tasksview_extraction--views-opt-in) section. The stored views are listed all the same.

### `DELETE /v2/comp/user/{user_id}/views/{view_id}`

Delete one view. `204` when it went; `404 not_found` when no such view belongs to the user (an unknown id, another user's view, or one already deleted, so a repeat is `404`). Same `user_id` equality check as above.

The delete writes a `view` tombstone to [`GET /svc/v1/rows/deletions`](#get-svcv1rowsdeletions). The chat lines behind the view stay. Lines the reader has already read are not read again, and button presses made before the delete are not counted again; what the user does afterwards, and lines typed before the delete that had not been read yet, can bring the view back, as a new row with a new id. A voice call in progress keeps the views it froze. The user's [bio](insights.md#the-bio) is cleared in the same transaction and written again within minutes. See [Insights → Deleting a view, a message, a relationship](insights.md#deleting-a-view-a-message-a-relationship).

### `GET /v2/comp/user/{user_id}/memories`

The user's extracted memories of both [layers](memory-layers.md#shared-and-private), newest first. Raw lines are not listed. Same `user_id` equality check as above.

| Query | Default | Meaning |
|---|---|---|
| `limit` | 100 | clamped to 1..=500 |
| `before` | none | RFC 3339; rows strictly before `(before, before_id)` |
| `before_id` | none | comes with `before` — pass `next.id` |

```json
{
  "memories": [
    {
      "id": "3c2a…",
      "instance_id": "b2a1c9de-…",
      "content": "用户目前正在找工作",
      "category": "fact",
      "domain": "circumstance",
      "metadata": { "domain": "circumstance", "confidence": "high" },
      "created_at": "2026-12-20T12:00:00.123456Z"
    },
    {
      "id": "91fe…",
      "instance_id": null,
      "content": "用户每天早上跑步",
      "category": "fact",
      "domain": "everyday",
      "metadata": { "domain": "everyday", "confidence": "high" },
      "created_at": "2026-12-18T09:30:00.654321Z"
    }
  ],
  "next": null
}
```

- `instance_id` names the persona a private memory belongs to. `null` is a shared memory, which every persona of the user reads.
- `domain` is `romance`, `everyday`, `limit`, `circumstance`, `health` or `other`, as the engine reads the stored label ([the table](memory-layers.md#dreaming)). A stored label the engine does not write (`kink`, `politics` and the like) comes back as itself, trimmed and lower-cased.
- `metadata` holds the labels the extraction gave the memory, or `null` when none are stored. They are kept as the model wrote them, except that `domain` is stored under the engine's own name for it and `basis`, the lines the memory was drawn from, is not stored. A row keeps the `domain` it was stored with.

Rows are ordered by `(created_at, id)` descending. `created_at` never changes, so a walk neither repeats nor skips a row that exists throughout it. `next` (`{created_at, id}`) is present iff the page is full; pass both fields back verbatim as `before` and `before_id`, at full microsecond precision, until `next` is `null`. Sending one of `before` and `before_id` without the other is `400 bad_request`.

### `DELETE /v2/comp/user/{user_id}/memories/{memory_id}`

Delete one extracted memory of either layer, a row the memories list returns. `204`, or `404 not_found` when no such memory belongs to the user, one already deleted included; a raw line is also `404`. Same `user_id` equality check as above. The delete writes a `memory` tombstone to [`GET /svc/v1/rows/deletions`](#get-svcv1rowsdeletions), except for a memory migration `0105` had moved, where the migration's tombstone stands with its own `deleted_at`. The memory is not recalled again; a voice call in progress keeps the copy it froze. Deleting a shared one also clears the user's [bio](insights.md#the-bio), which is written again within minutes. The lines it came from, the arc, the episodes and the journal can still hold the same thing ([Memory layers](memory-layers.md#archive-and-erasure)).

### `GET /v2/comp/instance/{instance_id}/items`

The persona's items and wardrobe for this instance. `404` for an unknown or
archived instance, `403` for another user's.

```json
{"items": [
  {"id": null, "kind": "clothing", "name": "白色开衫", "source": "preset",
   "user_message_id": null, "created_at": null},
  {"id": "…", "kind": "item", "name": "摩托车", "source": "gift",
   "user_message_id": "…", "created_at": "…"}
]}
```

Genome presets (`art_metadata.possessions` / `art_metadata.wardrobe`) come
first with `source: "preset"` and no `id`; then every instance row, newest
first, neither deduplicated nor capped. A BYOC instance has no presets here:
they live in its card, which the caller already holds, so the list is the
instance's own rows only. `source: "gift"` is an accepted gift
action; `user_message_id` is its turn, `null` once that message is deleted.
The prompt shows each list deduplicated, at most 20 instance names per list.

### `POST /v2/comp/instance/{instance_id}/items`

Body `{"kind": "item" | "clothing", "name": "…"}`, name 1–64 chars after
trim. `201` with the new entry (`source: "caller"`); `422` for a bad name
(out of bounds, or with line-break or control characters). Same `404` / `403`
gate as `GET`.

### `DELETE /v2/comp/instance/{instance_id}/items/{item_id}`

`204`; `404` when the id is not a row of this instance, with the same `404` /
`403` instance gate as `GET`. Gift and caller rows alike; presets are edited on the genome.

The engine trusts the caller on these routes. A caller that sells items keeps
its clients from reaching `POST` and `DELETE` directly.

### Persona relations

What two of the user's personas are to each other
([Relations between personas](world-system.md#relations-between-personas)). The
path is symmetric: either persona can come first. An unknown or archived
instance on either side is `404`, another user's `403`.

#### `GET /v2/comp/instance/{instance_id}/relations`

Her relations with active personas, the newest update first.

```json
{"relations": [
  {"instance_id": "…", "name": "Bo",
   "frith": {"content": "Ada is Bo's boss", "kin": false, "updated_at": "…"},
   "philia": {
     "status": "partner", "cold_war": false,
     "last_event": {"content": "…", "at": "…"},
     "to_other": {"bond_label": "close_friend", "chemistry_label": "spark",
                  "composed_relation": "best_buddy"},
     "from_other": {"bond_label": "friend", "chemistry_label": "crush",
                    "composed_relation": "cherished_crush"}}}
]}
```

- `instance_id` and `name` are the other persona's.
- `frith` is the fixed text, or `null`.
- `philia` is what grew between them in the World system, or `null`: when they
  never met there, and for a user who is not enrolled. `to_other` is what this
  persona feels for the other, `from_other` the reverse. The keys are those of
  the [affinity](affinity-model.md) endpoints; there are no scores.
  `composed_relation` is `null` when the two tiers add up to no name, and
  `chemistry_label` between family (`kin`).

#### `PUT /v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith`

Body `{"content": "…", "kin": false}`: creates the pair's Frith or replaces it,
and returns it. `content` is 1–200 chars after trim, without line-break or
control characters, and describes both of them, by name where the direction
matters. `kin` marks family and defaults to `false`. `422` for a bad `content`,
the same instance twice, or a [BYOC](byoc.md) instance.

#### `DELETE /v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith`

`204`; `404` when the pair has none. No route writes or deletes Philia.

### `DELETE /comp/instance/{instance_id}/sessions`

Soft-delete every session this user holds with one persona instance. The instance's `owner_uid` MUST match the JWT's user_id; otherwise 403. An unknown instance is 404 — unlike the items routes above, a dormant (`status <> 'active'`) instance is accepted, because a client may clear the conversations of a relationship it has already marked over.

```json
{
  "instance_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c",
  "archived_sessions": 2
}
```

`archived_sessions` counts the sessions flipped by *this* call, so a repeat call returns `200` with `0`. Every channel is archived, voice and a date's sub-sessions included — the unit is the relationship, not one client's view of it. A date under way ends with it, and a date not settled yet is never settled.

**What is deleted:** `companion_affinity` (and its events, by cascade), this persona's private rows of `companion_memories` (what the user told her about their situation and health, and the raw lines), the [evidence](insights.md#deleting-a-view-a-message-a-relationship) the sessions' lines gave to the user's views (`user_view_evidence`), the relationship scan's state, episodes, arc and journal (`relationship_scan_state`, `relationship_episodes`, `relationship_arcs`, `relationship_journal`), her stored place and outfit (`chat_scene_state`), and the persona's seat in every [group](group-chat.md); the persona's story digest (`persona_story_insights.digest`) is cleared — the state that would otherwise carry into the next conversation. A turn still running when the archive request arrives writes none of it back: its affinity and memory writes find the session archived and write nothing, and a relationship scan in flight finds its scan state gone and writes nothing further; neither does a [scene secretary](model-config.md#tasksscene_extraction--the-scene-secretary-opt-in) whose chain is still running. **What is not:** `chat_messages`. The transcript stays, so the audit tables that reference a session by id (`companion_decision_events`, `chat_vision_events`, `chat_images_events`, `chat_scene_events`) still point at something readable. The scene secretary's rows stay as audit, and nothing reads them back: a new conversation on the same instance starts with no stored place and no stored outfit, so neither task has a `[上次所在]`, no prompt carries `刚才所在` or `[刚才所在]`, and the steward has no `[上次穿着]`. A picture from the archived session still counts as her last picture ([the wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)) in a new conversation on the same instance for the rest of its 45 minutes, since its `chat_images_events` row is kept: it still dresses the lower half of an accepted `topless`'s line and a wet together event that keeps what she changed into. `relationship_scan_events` stays too (counts and ids only). The shared layer of `companion_memories` (`instance_id IS NULL`) also stays, what the user said in this relationship included: every persona reads it. So do the user's views: a view that rested on this relationship alone keeps its sentence, is listed as `past` (with `level` `null` without `[tasks.view_extraction]`) and enters no prompt assembled from then on; a voice call in progress keeps what it froze. Lines of the archived sessions that the views reader had not read yet are never read. A conversation started on the same instance later begins a new scan state and a new first meeting, dated by its first non-archived row.

Afterwards the sessions are invisible everywhere: history, affinity, the session list, the chat and voice turn routes all return 404 or omit them, and `POST /comp/chat/start` creates a new session rather than resuming an archived one.

There is no restore endpoint by design. Reviving one session is an operator action:

```sql
UPDATE engine.chat_sessions SET archived = false WHERE id = '<session-uuid>';
```

The transcript comes back; the relationship state does not. See [2026-08-18-session-soft-delete-design.md](superpowers/specs/2026-08-18-session-soft-delete-design.md).

> **Tips replaced gift events.** The standalone gift routes
> (`POST /comp/chat/{session_id}/event/gift`, `GET /comp/chat/{session_id}/gifts`)
> were removed. A tip is now a `tip` action on a normal send turn (see above).

## World roster

### `GET /world/{user_id}/roster`

The personas in the user's world, the most recently chatted-with first. The
path `user_id` must equal the JWT `sub`, otherwise `403`. A user who is not
enrolled gets an **empty list, not an error**.

```json
{
  "world_advancing": true,
  "personas": [
    { "instance_id": "…", "advancing": true },
    { "instance_id": "…", "advancing": false }
  ]
}
```

- `world_advancing` — the world between the personas moves on now: the user is
  enrolled, the [world director](world-system.md) runs, and the user was active
  inside its `active_window_hours`, when the deployment sets one. `false` is a
  pause; the next chat or town comment ends it. Always `false` for a user who is
  not enrolled and where the deployment runs no world.
- `advancing` — her life moves on now: the [World Stories](world-system.md)
  layer runs for this user, and they chatted with her inside its activity
  window (`active_window_hours`, default 72). `false` is a pause; the next chat
  ends it. Always `false` where the deployment runs no stories.

Every active persona with a genome is listed, a [BYOC](byoc.md) instance never.

## World reads

What the [World system](world-system.md) wrote about the user's personas: how
their own lives go, and what happened between them. Both routes only read. The
path `user_id` must equal the JWT `sub`, otherwise `403`. A user who is not
enrolled, or a deployment with `WORLD_DISABLED`, gets an **empty answer, not an
error**. Archived personas are left out.

`limit` defaults to 20 and is clamped to 50; it and `cursor` page the events and
the meetings. The `personas` and `pairs` lists come whole on every page.
`next_cursor` is `null` when there is no other page; feed it back verbatim as
`cursor`, and treat it as opaque. A cursor that does not parse is a
`400 bad_request`.

### `GET /world/{user_id}/stories?instance_id=&limit=20&cursor=`

Each persona's digests, and the events of her story, newest first.
`instance_id` keeps the events of one persona.

```json
{
  "personas": [
    { "instance_id": "…", "story_digest": "…", "world_digest": "…" },
    { "instance_id": "…", "story_digest": null, "world_digest": null }
  ],
  "events": [
    { "id": "…", "instance_id": "…", "category": "工作", "content": "…",
      "story_date": "2026-12-28", "created_at": "2026-12-28T09:12:00Z" }
  ],
  "next_cursor": null
}
```

- `personas` — every persona of the user's world, in the
  [roster](#world-roster)'s order. `story_digest` is how her own life is going,
  `world_digest` how the world between the personas looks from where she stands;
  each is `null` when there is none.
- `category` — the story director's own word, not a fixed list.
- `story_date` — the day the event belongs to in her life.

Where [World Stories](world-system.md#world-stories) are off, for the deployment
(`WORLD_STORIES_DISABLED`) or for the user, `story_digest` is `null` and
`events` is empty. Events older than the stories layer's `retention_days` are
gone.

### `GET /world/{user_id}/meetings?limit=20&cursor=`

Where each pair of personas that has met stands, and their meetings, newest
first.

```json
{
  "pairs": [
    { "a": "…", "b": "…", "status": "partner", "cold_war": false,
      "a_to_b": { "bond_label": "close_friend", "chemistry_label": "spark",
                  "composed_relation": "best_buddy" },
      "b_to_a": { "bond_label": "friend", "chemistry_label": "crush",
                  "composed_relation": "cherished_crush" } }
  ],
  "meetings": [
    { "id": "…", "a": "…", "b": "…", "content": "…",
      "at": "2026-12-28T10:00:00Z", "status_changed": false }
  ],
  "next_cursor": null
}
```

- `pairs` — the newest update first. `a` and `b` are in a fixed order that says
  nothing about them; `a_to_b` is what `a` feels for `b`. The keys are those of
  [persona relations](#persona-relations).
- `status_changed` — their relationship status changed in this meeting.

Meetings are kept without a limit.

## World Town

The user's world publishes a town feed: posts written by their persona
instances, each with a comment thread. The four routes carry the same JWT contract
as `/comp/*` — the path `user_id` must equal the JWT `sub`, otherwise `403`.
Rendering is entirely downstream's job; these endpoints only move data. What
decides that a post gets written at all — enrolment, tick intervals, cooldowns,
the daily cap — is in [World system](world-system.md).

### `GET /world/town/{user_id}/feed?limit=20&cursor=`

Published posts, newest first, each with its 20 newest comments.
`limit` defaults to 20 and is clamped to 50. A user who is not enrolled, or
whose town is switched off, gets an **empty feed, not an error**.

```json
{
  "user_id": "…",
  "posts": [
    {
      "post_id": "…",
      "instance_id": "…",
      "author_name": "Ada",
      "content": "…",
      "published_at": "…",
      "image": false,
      "comments": [
        {
          "comment_id": "…",
          "author_instance_id": "…",
          "author_name": "Bishop",
          "content": "…",
          "created_at": "…",
          "mention_instance_id": null,
          "mention_name": null,
          "source": "round",
          "reply_to": null
        }
      ],
      "comment_count": 1
    }
  ],
  "next_cursor": "2026-08-17T04:12:00+00:00|<post uuid>"
}
```

- `next_cursor` — present only when another page may exist; feed it back
  verbatim as `cursor`. Treat it as opaque. A cursor that does not parse is a
  `400 bad_request`, not an empty page.
- `comments` — the 20 newest, oldest first. `comment_count` is how many the post
  has; when it is higher, the rest is read from the thread route below.
- `comments[].author_instance_id` — `null` when the comment is the user's own;
  otherwise the persona instance that wrote it.
- `image` — whether the post wants a picture ([World system](world-system.md#pictures)).
  It does not say whether one was drawn. The prompt comes from
  [the picture route](#post-worldtownuser_idpostspost_idimage-request).
- `comments[].mention_instance_id` and `comments[].mention_name` — the character a
  user's comment mentions, `null` when it mentions nobody and on a character's comment.
- `comments[].source` — on a character's comment, `"round"` for one written in a
  comment round and `"reply"` for an answer to the user; `null` on the user's own.
- `comments[].reply_to` — the comment a character's comment answers, under the same
  post: `{"comment_id", "instance_id", "name"}`. `instance_id` and `name` are who
  wrote that one, both `null` when it is the user. The answered comment can be older
  than the ones you were sent. `null` on a comment that answers none, on the user's
  own, and on every comment written before migration `0117`. A `"reply"` names the user's newest comment she was asked to answer.

### `GET /world/town/{user_id}/posts/{post_id}/comments?limit=20&cursor=`

One post's thread, **newest first**. `limit` and `cursor` work as on the feed.

```json
{ "comments": [ { "comment_id": "…", "author_instance_id": "…", "author_name": "Bishop", "content": "…", "created_at": "…", "mention_instance_id": null, "mention_name": null, "source": "reply", "reply_to": { "comment_id": "…", "instance_id": null, "name": null } } ], "next_cursor": null }
```

`comments[]` has the feed's shape. A post that is not visible to this user is
`404`, including one that exists in someone else's town.

### `POST /world/town/{user_id}/posts/{post_id}/comments`

Adds a user comment to a post in that user's own town.

```json
{ "content": "…", "mention": "<instance_id>" }
```

`content` is trimmed, then must be non-empty and at most 1000 characters —
`400` otherwise. Returns the created comment in the same shape as a
`comments[]` entry above. A post that is not visible to this user is `404`,
including one that exists in someone else's town.

`mention` (optional) is the instance id of one character. She answers the comment
in place of the post's author
([who answers](world-system.md#the-town-sweeper)). She has to be active, and to have
written the post or a comment under it; otherwise the answer is
`422 mention_not_in_thread`, with the body `{code, message, user_message}`, and nothing
is written. The engine does not read the text for a name: a client that shows
`@name` writes it into `content`.

### `POST /world/town/{user_id}/posts/{post_id}/image-request`

The prompt of the picture a post wants, for a post whose `image` is `true`. The
engine draws nothing. Requires `[tasks.world_post_image]`
([model-config.md](model-config.md#tasksworld_post_image--a-town-posts-picture-opt-in)).

```json
{ "image": { "style": "realistic", "aspect_ratio": "3:4" } }
```

The body is a JSON object, `{}` when it carries no field. `image` is the chat
send's [`image` block](#post-compchatsession_idmessagestream): `style`, `style_text`,
`aspect_ratio` and `prompt_variant`, each optional. `force` is ignored.

```json
{ "post_id": "…", "composed_prompt": "5YaZ5a6e…", "image_ref": "face", "aspect_ratio": "3:4" }
```

- `composed_prompt` — base64(`STANDARD`) of the UTF-8 prompt, to be used verbatim.
- `image_ref` — always `"face"`: draw from the portrait of the post's author.
- `aspect_ratio` — the ratio the prompt was composed for; absent when none was asked
  for.

The first call that succeeds composes the prompt and keeps it on the post. Every
later call returns what is kept and uses nothing of its `image`, so the style and the
ratio are those of the first. The body still has to parse: see the first row below. Two first calls that arrive together both compose; the
prompt stored first is kept, and both return it.

Failure modes, in the order they are checked:

| Condition | Response |
|---|---|
| The body does not parse: no JSON, a value of the wrong type, or a `style` that is not one of the presets | `400`, `415` or `422`, with the framework's plain-text body, whether or not a prompt is kept |
| `user_id` is not the JWT user | `403` |
| The post is not visible to this user, or its `image` is `false` | `404` |
| Nothing is kept, and `style_text` is too long or `aspect_ratio` is not supported | `422 unprocessable` |
| Nothing is kept, and `[tasks.world_post_image]` is absent or the author's card cannot be loaded | `409 image_unavailable` |
| Over the per-user in-flight cap (shared with chat/voice) | `429 rate_limited` |
| Composer chain exhausted | The status and the body of [the compose endpoint](#post-personainstance_idimagecompose) in the same case: the provider's own status, or a synthesised `504` or `502` when the last failure had none. Nothing is kept, so a later call tries again. There is no portrait fallback. |

The route's own `409`, `422` and `429` carry `{code, message, user_message}`. Every
answer of an exhausted chain has `"error": "upstream"` instead. An author who is no
longer active is still composed for. Every composition, failed ones included, is a
row of `engine.chat_images_events` with `source = "world_post"`
([LLM audit → Image-path event tables](llm-audit.md#image-path-event-tables)).

## BFF (`/bff/v1/*`)

A frontend-shaped mirror of selected `/comp/*` routes for first-party
clients. Same Supabase JWT auth and the same per-user ownership checks as
the canonical routes — only the **response shape** differs (slimmer DTOs,
bundled payloads). Canonical `/comp/*` routes are never reshaped to fit a
frontend; a BFF route is added alongside instead. Five routes exist today.

### `POST /bff/v1/comp/chat/start`

Cold-mount bundle: resolves (or creates) the session **and** returns its
recent history in one round-trip, collapsing the frontend's separate
`start` + `history` calls. For the same user + input it resolves to the
exact same session as the canonical `POST /comp/chat/start`.

The body is the canonical start body plus one BFF-only field:

- `genome_id` / `instance_id` — identify the persona (same as canonical).
- `is_demo` — optional, same as canonical.
- `history_limit` — optional bundled-history page size; default 50, capped at 50.
- `channel` — optional, same as canonical (`"text"` by default, or `"voice"`).
- `force_new` — optional, same as canonical. Passed through to
  `StartChatRequest::force_new` — skip resume and always create a fresh
  session (`is_new: true`); recommended for voice calls (see the
  [voice section](#post-compvoicesession_idturnstream) above).

```json
{
  "session_id": "5f7e…",
  "instance_id": "…",
  "persona_name": "Aria",
  "is_new": false,
  "history": [
    { "id": "3cc06c53-…", "client_msg_id": "c_abc", "role": "user",      "content": "hello",   "sent_at": "…" },
    { "id": "9f2e7a10-…", "client_msg_id": null,    "role": "assistant", "content": "hi back", "sent_at": "…" }
  ]
}
```

`persona_name` is always present and is `null` for a BYOC instance, whose
name only its card holds. `history` entries are the shape of the
[BFF history route](#get-bffv1compchatsession_idhistorylimit50offset0)'s, so
her ask row carries its `life_choice` receipt here too, and an accepted date
invitation its `activity` receipt.

Affinity is intentionally **not** bundled here — the frontend reads it
separately via the two affinity routes below, so a cold mount that does not
need a relationship pays nothing for one.

### `GET /bff/v1/comp/chat/{session_id}/history?limit=50&offset=0`

Slim history projection for the chat screen: `id` / `client_msg_id` /
`role` / `content` / `sent_at` (no `extracted_facts`), an
optional `channel` field — `"product_qa"` marks an out-of-character product
answer from before v3.4 (excluded from companion context/memory); omitted for normal turns —
and `read_at`, the read receipt described under `POST /comp/chat/{session_id}/read`
(omitted while unread). `id` is the
`chat_messages` row primary key (UUID); `client_msg_id` is the id the FE
sent during streaming (`null` for rows that never carried one, e.g.
assistant turns). `image: true` marks an assistant row whose turn delegated
an image (omitted on every other row, never `false`) — the same key-presence
contract and `image-request` discovery semantics as the canonical history
route above, including the "404 on a flagged row = unrecoverable" reading.
`image_withheld: true` is the canonical route's as well.
The `POST /bff/v1/comp/chat/start` bundle serializes history through this
same entry shape and therefore carries the flag too. `user_message_id` names the
`role='user'` row whose turn produced this row — present on assistant rows and
on `system_error` notices, omitted on user rows. `speaker_session_id` marks the
speaker of a group-session assistant row and is omitted everywhere else. `reply_to_message_id`
echoes the quote a `user` row was sent with (see the stream route's
**Optional: quote** section) — the id of the row it quoted, always in this same
session; omitted on ordinary turns and on turns whose anchor failed to resolve,
so a cold mount can re-render the quote without keeping local state.
`action` (user rows only, omitted otherwise) is the action the row was sent
with, plus `response` (`"accept"` | `"refuse"`) once the turn took effect, a `sex_together`'s act and custom clothing as base64 as on the canonical route. `turn` (user rows only) is the canonical route's `{status, merged_into}`, with the same four statuses; the start bundle carries it too. `reaction` (omitted on a row without one) is `{emoji, reacted_at}`, the user's on an assistant row and hers on a user row, as on the canonical route; the start bundle carries it too. `reactions` (a user row of a group session only, omitted on a row without any) is the canonical route's array of the group members' reactions, `{member_session_id, emoji, reacted_at}` each; the start bundle resolves 1:1 sessions only and never carries it. `joined` (the user row of a group's [join turn](group-chat.md#a-join-turn) only, omitted otherwise) is the canonical route's array of member session ids; the start bundle never carries it, for the same reason. `occasion` (assistant rows the persona wrote on her own only, omitted otherwise) is the canonical route's field of the same name, `life_choice` and `cold_war` included; the start bundle carries it too. `life_choice` (the assistant row of her ask only, omitted otherwise) is the canonical route's receipt of the same name, `{id, kind, status, resolved_at}`, with the same five statuses and the same `resolved_at` rule; the start bundle carries it too. `activity` (the user row of an accepted date invitation only, omitted otherwise) is the canonical route's receipt of the same name, and a date's sub-session id is served here too; the start bundle carries the receipt as well. `sources` (assistant rows only, omitted otherwise) is the canonical route's list of the pages a [web search](#web-search) found; the start bundle carries it too. Same auth, ownership check, and
`limit ∈ [1, 50]` clamp as the canonical history route. **Intentional
divergence:** the default `limit` is 50 (the canonical route defaults to 20),
because the BFF exists for a cold mount that wants a full backscroll in one
round-trip.

```json
{
  "session_id": "…",
  "messages": [
    { "id": "3cc06c53-…", "client_msg_id": "c_abc", "role": "user",      "content": "alpha", "sent_at": "…", "read_at": "…" },
    { "id": "9f2e7a10-…", "client_msg_id": null,    "role": "assistant", "content": "beta",  "sent_at": "…", "read_at": "…" },
    { "id": "a1b2c3d4-…", "client_msg_id": null,    "role": "assistant", "content": "gamma", "sent_at": "…", "channel": "product_qa" },
    { "id": "b5c6d7e8-…", "client_msg_id": null,    "role": "assistant", "content": "",      "sent_at": "…", "image": true },
    { "id": "c9d0e1f2-…", "client_msg_id": "c_def", "role": "user",      "content": "wait, about that", "sent_at": "…", "reply_to_message_id": "3cc06c53-…" }
  ],
  "total": 5
}
```

`total` is the count of `messages` in **this** response (`== messages.len()`),
not the grand total of rows in the session.

Instead of an offset, a request can carry one keyset cursor, a message id;
rows are ordered by `(sent_at, id)` and returned oldest-first as above, and
`offset` is not used:

- `before=<id>` — up to `limit` rows strictly older than that row. Pass the
  oldest row the client holds to scroll up; an empty `messages` means there is
  nothing older.
- `after=<id>` — up to `limit` rows strictly newer than that row. Pass the
  newest row the client holds to scroll down; an empty `messages` means the
  client has caught up.
- `around=<id>` — that row plus up to `(limit - 1) / 2` rows older than it and
  up to the rest newer (24 + 1 + 25 at the default `limit`), to jump straight
  to a message however deep it is. A short side is not made up from the other.
  Continue with `before` / `after` from the window's ends.

An id that is not a message of this session answers `404`; more than one
cursor answers `400`.

### `GET /bff/v1/comp/affinity/{session_id}/event`

Latest user-turn affinity delta (the applied per-axis change) **plus the
post-turn absolute state**, for per-turn frontend observation. JWT + ownership
checked.

`warmth` and `patience` can move on every judged turn. The four line axes and
the two line figures are `0` on most turns: a line moves on the turn its
[window](affinity-model.md#windows) closes, by default every third counting turn
for chemistry and every fifth for bond, and at once on a refused action. The
example is a turn that closed both.

Query parameters (both optional):

- `after` — long-poll baseline: the `event_id` the caller already has. While
  the session's latest turn event still matches it (or none exists yet), the
  request is held open until a newer event lands or `wait` elapses — a
  timed-out response returns the unchanged state, same shape as the immediate
  path. Absent ⇒ the latest event is returned immediately.
- `wait` — how long to hold the request open, in milliseconds. Only
  meaningful with `after`. Default 10000, server-capped at 25000.

```json
{
  "session_id": "…",
  "event": {
    "event_id": "…",
    "event_type": "message",
    "effective_deltas": {
      "warmth": 0.005, "trust": 0.110, "intrigue": 0.055,
      "intimacy": 0.0, "patience": 0.021, "tension": 0.037
    },
    "effective_deltas_computed": {
      "bond": 0.083,
      "chemistry": 0.019
    },
    "label_changes": {
      "bond": { "from": "friend", "to": "close_friend" }
    },
    "state_after": {
      "warmth": 0.29, "trust": 0.44, "intrigue": 0.40,
      "intimacy": 0.19, "patience": 0.35, "tension": 0.17,
      "bond": 0.42, "chemistry": 0.18,
      "bond_tier": 3, "chem_tier": 2,
      "warmth_grade": 2, "patience_grade": 2, "goodwill": 0.12,
      "ghost_streak": 0, "total_ghosts": 2,
      "updated_at": "2026-08-17T14:02:11.412Z"
    },
    "user_message_id": "…",
    "life_choice": {
      "id": "…",
      "kind": "confess",
      "options": ["accept", "decline"],
      "asked_at": "…",
      "expires_at": "…",
      "message_id": "…"
    },
    "created_at": "…"
  }
}
```

`event` is `null` when there is no user-turn event yet (brand-new session,
or only time-decay), or when the latest event predates affinity migration
`0014`. `event_type` ∈ `message | gift | proactive | ghost`; a ghost turn
reports all-zero `effective_deltas`. The tier drop of a life choice is an
affinity event of its own type, `life_choice`, and a change of the relationship
status or cold war one of type `relationship`, which for an accepted break-up
also carries the chemistry line's move: its deltas and the state before and
after ([Event rows](affinity-model.md#event-rows)); this route returns neither, like
`time_decay`: the new state comes back in the resolution response, and from the
absolute route below on any other device. A settled date's `activity`
event is never returned either: its result comes back from
[the end route](#post-v2compsessionsession_idactivitiesactivity_idend).

A date's sub-session id is accepted here and answers with the relationship's
latest turn, which lives on the date's parent session. During a date, that is
the date's last turn, which moves nothing (a refused action aside): a date is
judged once, when it is settled.

- `effective_deltas_computed` — exact floored per-turn line delta computed at
  persist time from the floored before/after bond/chemistry scores; read from
  the stored event column. Composite-score units — the same scale as the
  snapshot's `bond`/`chemistry`. Good for a "+X bond / +Y chemistry" pulse on
  the turns a line moved; `0` for a line that did not. May be absent on pre-migration rows.
- `label_changes` — engine-authoritative tier transition (left out when
  no label moved this turn). Frontend stops computing this itself. It records
  label moves, so a move between tier 1 and tier −1, which share a label,
  leaves it out; the signed tiers in `state_after` show that move.
- `state_after` — the post-turn absolute state, read from the stored event
  column (absent on rows written before migration `0049`). This replaces
  client-side accumulation: adopt it as the new absolute value each turn
  instead of adding deltas to a running total. It is a **write-time**
  snapshot — after an absence only `GET /bff/v1/comp/affinity/{session_id}`
  is correct, because that route refreshes the derived endpoints at read.
- `user_message_id` — the user message (`chat_messages.id`) that drove this
  turn; attach the delta to that message or to its replies
  (`chat_messages.user_message_id`). Absent on `proactive` / `time_decay`
  events and on rows written before migration `0056`.
- `life_choice` — the session's pending choice, composed at serve time and
  attached to `event` whenever one is unanswered and not past its 24 hours;
  absent otherwise. `kind` is `confess`, `partner_up`, `propose`, `break_up`, `sleep_together`, `fall_asleep_together`, `travel_together`, `bathe_together`, `body_wash_together`, `hot_tub_together`, `formal_dinner`, `eat_together` or `bail_out`.
  `options` lists the answers the
  [life-choice route](#post-v2compsessionsession_idlife-choiceschoice_id)
  takes; `message_id` is the chat message that asked it (absent once that row
  is gone). The ask lands seconds after the turn that triggered it, so re-fetch
  the delta when a history row carries `occasion: "life_choice"`. A client
  that ignores the field
  degrades to the ignore path described there.

### `GET /bff/v1/comp/affinity/{session_id}`

Absolute affinity for the session, **refreshed at read time** — the supported
way for a client to render a relationship. JWT + ownership checked, same
status codes as the event route above (404 unknown session, 403 someone
else's).

```json
{
  "session_id": "…",
  "affinity": {
    "warmth": 0.3106, "trust": 0.4402, "intrigue": 0.4024,
    "intimacy": 0.1901, "patience": 0.2740, "tension": 0.1703,
    "bond": 0.4213, "chemistry": 0.1802,
    "bond_tier": 3, "chem_tier": 2,
    "bond_label": "close_friend", "chemistry_label": "flirtation",
    "relationship_status": "partner", "cold_war": false,
    "composed_relation": "more_than_friends",
    "goodwill": 0.12,
    "ghost_streak": 0, "total_ghosts": 2,
    "updated_at": "2026-08-17T14:02:11Z"
  },
  "fame": 0.04
}
```

`affinity` is `null` when the session has no affinity row yet — the row is
created on the first turn, so a just-started session legitimately has none. A
date's sub-session never has one: its relationship is read at the parent's id.

- `bond` / `chemistry` — the real stored composite scores (`bond` −0.62 to 1,
  `chemistry` −0.35 to 1); no display
  curve (the pacing nonlinearity lives in the write-side tier decay — see
  [affinity-model.md](affinity-model.md)). `trust` and `intrigue` go as low as
  −0.62, `intimacy` and `tension` as low as −0.35; `warmth` and `patience`
  stay 0 to 1.
- `bond_tier` / `chem_tier` — signed, never 0: `bond_tier` is one of
  −3, −2, −1, 1..=5 and `chem_tier` one of −2, −1, 1..=5. Returned alongside the keys so a client
  needs neither the thresholds nor an ordered tier array. **Do not re-derive
  the tier from the score**; the thresholds are engine-owned and a local copy
  will drift.
- `bond_label` ∈ `hatred | dislike | acquaintance | friend | close_friend | confidant | soulmate`;
  tier −1 has no label of its own and reports `acquaintance`
- `chemistry_label` ∈ `resentment | spark | flirtation | crush | lover | beloved`;
  tier −1 reports `spark` ([tiers and labels](affinity-model.md#tiers-and-labels))
- `relationship_status` ∈ `none | dating | partner | peer | fwb | situationship | engaged | ex`:
  what the pair has agreed to be, moved only by `confess`, `partner_up`,
  `propose` and `break_up` ([affinity-model.md](affinity-model.md#relationship-status)).
  Always `none` on a BYOC relationship.
- `cold_war` — whether a cold war is on
  ([the cold war](life-events-needs.md#the-cold-war)).
- `composed_relation` — the key of what the two tiers add up to (`best_buddy`,
  `more_than_friends`, `arch_enemies`, … , one per bond tier × chemistry tier,
  tier −1 reading as tier 1), or `null` when both lines are at tier 1 or −1.
  While `relationship_status` is `ex` it is one of the twelve ex relations
  instead, and never `null`: `severed_ex`, `estranged_ex`, `ill_fated_ex`,
  `love_hate_ex`, `bitter_ex`, `parted_ex`, `lingering_ex`, `rekindled_ex`,
  `entangled_ex`, `amicable_ex`, `tender_ex` or `mending_ex`, by the bond tier
  in three bands and the chemistry tier in four
  ([the ex relations](affinity-model.md#the-ex-relations)).
  It is the cell of the real tiers: the pair's
  compatibility is not applied, though her prompt reads an incompatible pair's
  name from the chemistry-1 column
  ([the composed relation](affinity-model.md#the-composed-relation)).
- `goodwill` — what she makes of the user as a person, −1 to 1, starting at 0.
  Read-only: it moves only on judged turns and settled dates, and changes the
  odds of a few outcomes before the judge and of her offer to step a bath up; no
  prompt reads it
  ([goodwill](affinity-model.md#goodwill)). A client decides whether to show it.
- `fame` — top level, beside `session_id`, not inside `affinity`: how the user's
  actions are received, one value per user shared by every relationship of
  theirs, −1 to 1, `0` until an answer that moves it has been stored. Read-only:
  it moves only when an action's answer is stored, and changes the odds of the
  roll before the judge on an action and, where a deployment sets it, the chance a
  [shared memory is shown](memory-layers.md#recall); no prompt reads it
  ([fame](affinity-model.md#fame)). Present when `affinity` is `null`.

`apply_time_decay()` + `refresh_endpoints()` run before the response is
serialised, and that is the reason to call this rather than read
`engine.companion_affinity` directly: `warmth` and `patience` are derived from
the judge level, the counterpart line and the elapsed gap, with the stored
columns holding only a write-time cache. A direct `SELECT` returns a
relationship that reads warmer the longer the user has been away.

### `GET /bff/v1/comp/affinities/{user_id}`

Every companion's current affinity for one user, in one round trip — the list
form of the route above, for a client rendering one row per companion. The
`{user_id}` path parameter MUST match the JWT's user_id; mismatch returns 403.

| Query param | Default | Notes |
|-------------|---------|-------|
| `limit` | 50 | Clamped to 1..=200, never rejected. |
| `cursor` | — | Opaque, taken verbatim from the previous page's `next_cursor`. Malformed ⇒ 400. |

```json
{
  "user_id": "…",
  "items": [
    {
      "session_id": "…",
      "genome_id": "…",
      "instance_id": "…",
      "affinity": { "…": "identical to the single-session shape above" }
    }
  ],
  "next_cursor": null,
  "fame": 0.04
}
```

- **Every row gets the same read-time refresh** as the single-session route. A
  row that skipped it would be no better than the stored columns.
- `genome_id` is the companion the relationship is with — a list keyed by
  companion joins on it without a second round trip. It is always present and
  is `null` for a BYOC relationship, which has no genome.
- `instance_id` is the persona instance the relationship is with, always set.
  Key a relationship of either kind on it.
- Ordered `updated_at DESC, session_id DESC`, so page one holds the rows a list
  actually shows first. The cursor is a keyset on that pair; `session_id`
  breaks timestamp ties, which is what keeps a page boundary landing on a tie
  from skipping a row or serving it twice.
- `next_cursor` is `null` on the last page — walk until it is.
- **A session with no affinity row is absent**, not present with
  `affinity: null`. The list is driven by the relationships themselves, so
  "missing from the response" means "no relationship yet" — the state the
  single-session route reports as `affinity: null`.
- No per-session 403/404: the response only ever contains rows the caller owns,
  so a foreign or unknown session is simply absent.
- `fame` is the user's [fame](affinity-model.md#fame), as on the single-session
  route: top level, the same value on every page, `0` for a user with none.

## Service endpoints

Service-to-service routes under `/svc/v1/*`. They are admitted by a shared secret header, not a user JWT. The routes form four sub-trees, each behind its own secret so a consumer holds only the credential for the routes it calls, and each **not mounted** unless the deployment configured its secret or a master secret that covers it — an unconfigured sub-tree answers exactly as it does for any unknown path: `404`, never `403`, never `200`. On a mounted one a missing or wrong secret is `403`. A secret is trimmed, blank counts as unset, and fewer than 32 bytes refuses to boot.

| Secret | Header | Routes |
|---|---|---|
| `INSIGHTS_EXPORT_SECRET` | `x-insights-export-secret` | [`memories/changes`](#get-svcv1memorieschanges), [`insights/deletions`](#get-svcv1insightsdeletions) |
| `VIEWS_EXPORT_SECRET` | `x-views-export-secret` | [`views/changes`](#get-svcv1viewschanges), [`views/deletions`](#get-svcv1viewsdeletions), [`bios/changes`](#get-svcv1bioschanges) |
| either of the two above | its own header | [`rows/deletions`](#get-svcv1rowsdeletions) |
| `USER_ERASE_SECRET` | `x-user-erase-secret` | [`POST users/{user_id}/erase`](#post-svcv1usersuser_iderase) |
| `GENOME_WRITE_SECRET` | `x-genome-write-secret` | [`POST genomes`](#post-svcv1genomes), [`PUT genomes/{id}`](#put-svcv1genomesid) |

`SUPER_SECRET` is accepted in place of any of these secrets, in the same header, and mounts every sub-tree by itself. `ADMIN_SECRET` does the same for every sub-tree except user erase ([Deploying](deploying.md#operational-notes)). Both cover the views sub-tree: a deployment that has either of them set serves `views/changes`, `views/deletions` and `bios/changes` without `VIEWS_EXPORT_SECRET`. Views have a secret of their own because `world` views hold political and religious positions.

All the streams are keyset-paged the same way. What stands behind them is in [Insights](insights.md#exports-and-deletions).

### `GET /svc/v1/memories/changes`

The extracted [shared memories](memory-layers.md#shared-and-private) created since a keyset cursor, for a downstream service that builds on them. These are the `companion_memories` rows with no persona instance and a `category`. Private memories (what the user told one persona about their situation or health) are in no export, and neither are raw lines, embeddings, or the relationship scan's episodes, arcs and journal. Requires `x-insights-export-secret: <INSIGHTS_EXPORT_SECRET>` (403 when missing or wrong).

| Query | Default | Meaning |
|---|---|---|
| `since` | Unix epoch | RFC 3339 timestamp; rows strictly after `(since, after_id)` |
| `after_id` | nil UUID | tie-break within `since` — pass `next.id` |
| `limit` | 500 | clamped to 1..=1000 |

```bash
curl -H "x-insights-export-secret: $INSIGHTS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/memories/changes?limit=1"
```

```json
{
  "memories": [
    {
      "id": "3c2a…",
      "user_id": "8d1f…",
      "content": "用户每天早上跑步",
      "category": "fact",
      "metadata": { "domain": "everyday", "confidence": "high" },
      "created_at": "2026-10-13T12:00:00.123456Z"
    }
  ],
  "next": { "created_at": "2026-10-13T12:00:00.123456Z", "id": "3c2a…" }
}
```

`metadata` holds the labels the extraction gave the memory, or `null` when none are stored. They are kept as the model wrote them, except that `domain` is stored under the engine's own name for it and `basis`, the lines the memory was drawn from, is not stored. A row keeps the `domain` it was stored with.

Rows are ordered by `(created_at, id)`. `next` is present iff the page is full; within one walk, pass both of its fields back verbatim as `since` and `after_id` — at full microsecond precision, URL-encoded — and stop when `next` is `null`. A client that truncates the timestamp (JavaScript `Date` keeps milliseconds) can re-fetch the same full page forever once 1000 rows share one `now()`.

**Resuming the next poll.** Keep the last row's `(created_at, id)`; start each new poll a few seconds before it, `since = last.created_at − 5s` with no `after_id`. `created_at` is the inserting transaction's start time and the row is visible only at its commit; the engine's insert transactions are short, so the overlap picks up a row whose transaction was open at the last poll and began up to five seconds before the last row you kept. One that was open for longer can be missed; a walk from the start finds it. Re-returned rows are harmless: a row never changes, so deduplicate by `id`.

**Rows can leave.** The owner can delete a row ([`DELETE …/memories/{memory_id}`](#delete-v2compuseruser_idmemoriesmemory_id)), and the row then appears on [`rows/deletions`](#get-svcv1rowsdeletions) with `kind: memory`. So does a row that migration `0105` moved to the private layer or deleted. An erase removes all of a user's rows and appears on [`insights/deletions`](#get-svcv1insightsdeletions). A row that goes away with its session (a hard delete cascades) is reported on neither.

### `GET /svc/v1/insights/deletions`

The users whose data the engine erased since a keyset cursor, for a mirror of memories to drop in turn. Requires `x-insights-export-secret` (403 when missing or wrong). It is the same stream as [`views/deletions`](#get-svcv1viewsdeletions), readable with the insights secret so that mirror needs no second credential. The stream is user-level; single rows the owner deletes are on [`rows/deletions`](#get-svcv1rowsdeletions).

| Query | Default | Meaning |
|---|---|---|
| `since` | Unix epoch | RFC 3339 timestamp; rows strictly after `(since, after_user)` |
| `after_user` | nil UUID | tie-break within `since` — pass `next.user_id` |
| `limit` | 500 | clamped to 1..=1000 |

```json
{
  "erasures": [
    { "user_id": "8d1f…", "erased_at": "2026-10-13T12:00:00.123456Z" }
  ],
  "next": { "erased_at": "2026-10-13T12:00:00.123456Z", "user_id": "8d1f…" }
}
```

Rows are ordered by `(erased_at, user_id)`; `next` is present iff the page is full, and is passed back verbatim as `since` and `after_user` until it is `null`. **A mirror must drop everything it holds for each `user_id` it reads here**: an erase deletes the user's memories and views, which no changes stream can report. A repeat erase of the same user moves `erased_at` forward, so a user can reappear in the stream; dropping an already-dropped user is a no-op. Resume as on the other feeds: keep the last `(erased_at, user_id)` and start the next poll a few seconds before it.

### `GET /svc/v1/views/changes`

[Views](insights.md) changed since a keyset cursor, for a downstream service that mirrors how each user regards people and things. Requires `x-views-export-secret` (403 when missing or wrong).

| Query | Default | Meaning |
|---|---|---|
| `since` | Unix epoch | RFC 3339 timestamp; rows strictly after `(since, after_id)` |
| `after_id` | nil UUID | tie-break within `since` — pass `next.id` |
| `limit` | 500 | clamped to 1..=1000 |

```bash
curl -H "x-views-export-secret: $VIEWS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/views/changes?limit=1"
```

```json
{
  "views": [
    {
      "id": "7d0f…",
      "user_id": "8d1f…",
      "category": "values",
      "statement": "用户看重说到做到",
      "level": "mid",
      "updated_at": "2026-12-21T21:40:03.518204Z"
    }
  ],
  "next": { "updated_at": "2026-12-21T21:40:03.518204Z", "id": "7d0f…" }
}
```

All seven categories and all four levels are exported, `low` and `past` included. The scenes and `net` stay inside the engine. `level` is `null` when the deployment has no `[tasks.view_extraction]` section. Rows are ordered by `(updated_at, id)`, and paging works as on [`memories/changes`](#get-svcv1memorieschanges). A view reappears each time its `updated_at` moves, which a change of its level alone does not do (below); deduplicate by `id`, last one wins.

**A mirrored `level` can lag.** `updated_at` moves when the statement changes or evidence is added. It does not move when evidence goes, with a deleted message or an archived relationship, so the mirrored level stays as it was until the view is next touched. It does not move either when the thresholds change or the task section is added or removed: after that, walk the stream again from the start.

**A mirror reads two more streams.** This stream cannot report a row that is gone. Drop the user on [`views/deletions`](#get-svcv1viewsdeletions), and the single view on [`rows/deletions`](#get-svcv1rowsdeletions) with `kind: view`. An erase writes no row tombstones, so neither stream replaces the other ([Insights → Exports and deletions](insights.md#exports-and-deletions)).

**Resuming the next poll.** Keep the last row's `(updated_at, id)`; start each new poll a few seconds before it, `since = last.updated_at − 5s` with no `after_id`. `updated_at` is the writing transaction's start and the row is visible only at its commit, so the overlap picks up a row whose transaction was open at the last poll and began up to five seconds before the last row you kept. One that was open for longer can be missed, until the view changes again or you walk the stream from the start.

### `GET /svc/v1/views/deletions`

The same erasure stream as [`insights/deletions`](#get-svcv1insightsdeletions) — same query, same response, same meaning — admitted with `x-views-export-secret`, for the mirror of views. A mirror that holds views must drop every `user_id` it reads here.

### `GET /svc/v1/bios/changes`

The [bios](insights.md#the-bio) written or cleared since a keyset cursor: one short paragraph per user, for a downstream service that has to know what kind of person someone is. Requires `x-views-export-secret` (403 when missing or wrong), because a bio is drawn from views.

| Query | Default | Meaning |
|---|---|---|
| `since` | Unix epoch | RFC 3339 timestamp; rows strictly after `(since, after_user)` |
| `after_user` | nil UUID | tie-break within `since` — pass `next.user_id` |
| `limit` | 500 | clamped to 1..=1000 |

```bash
curl -H "x-views-export-secret: $VIEWS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/bios/changes?limit=1"
```

```json
{
  "bios": [
    { "user_id": "8d1f…", "bio": "这位用户喜欢安静……", "changed_at": "2026-12-27T21:40:03.518204Z" }
  ],
  "next": { "changed_at": "2026-12-27T21:40:03.518204Z", "user_id": "8d1f…" }
}
```

- **`bio: null` is a cleared bio.** Drop the copy. It is cleared when the user deletes a shared memory or a view, and when too little is left to write one from.
- **A user has one row**, which moves to the end each time the bio changes. Keep the last one read for each `user_id`; a bio cleared and written again between two polls shows up only as the new one.
- **An erased user has no row here.** Drop every `user_id` that [`views/deletions`](#get-svcv1viewsdeletions) names.
- **Resuming the next poll** works as on [`views/changes`](#get-svcv1viewschanges): start a few seconds before the last `changed_at`.

### `GET /svc/v1/rows/deletions`

Single memories and views that are gone, since a keyset cursor, ids only. Admitted by either read secret: `x-insights-export-secret` matching `INSIGHTS_EXPORT_SECRET`, or `x-views-export-secret` matching `VIEWS_EXPORT_SECRET` (403 when neither header matches its own secret). Mounted when at least one of the two sub-trees is.

| Query | Default | Meaning |
|---|---|---|
| `since` | Unix epoch | RFC 3339 timestamp; rows strictly after `(since, after_id)` |
| `after_id` | nil UUID | tie-break within `since` — pass `next.id` |
| `limit` | 500 | clamped to 1..=1000 |

```bash
curl -H "x-views-export-secret: $VIEWS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/rows/deletions?limit=1"
```

```json
{
  "deletions": [
    { "kind": "view", "id": "7d0f…", "deleted_at": "2026-12-22T12:00:00.123456Z" }
  ],
  "next": { "deleted_at": "2026-12-22T12:00:00.123456Z", "id": "7d0f…" }
}
```

| `kind` | The row went because |
|---|---|
| `memory` | Its owner deleted it, or migration `0105` moved it to the private layer or deleted it. An owner's delete of a private memory is here too, usually with an id no export carried; for a row `0105` had moved, the migration's entry stands and no second one is written. |
| `view` | Its owner deleted it, or the reader evicted it or merged it into another |

The stream is the same under both secrets: a mirror skips a `kind` it does not hold. An [erase](#post-svcv1usersuser_iderase) and the [archiving of a relationship](#delete-compinstanceinstance_idsessions) write nothing here. `id` is the deleted row's id. Rows are ordered by `(deleted_at, id)`; paging works as on the other streams.

**For a `kind` it does hold, a mirror drops the row with that id and keeps every `id` as deleted, also one it has no row for.** A changes page fetched just before a delete can arrive after its tombstone; a mirror that remembers tombstoned ids does not re-insert the row. A deleted id never comes back: the same statement extracted again is a new row with a new id.

**Resuming the next poll.** Keep the last row's `(deleted_at, id)`; start each new poll a few seconds before it, `since = last.deleted_at − 5s` with no `after_id`. `deleted_at` is the deleting transaction's start and the row is visible only at its commit, so the overlap picks up a row whose transaction was open at the last poll and began up to five seconds before the last row you kept. One that was open for longer can be missed; a walk from the start finds it. Re-returned rows are harmless: dropping a dropped row is a no-op.

### `POST /svc/v1/users/{user_id}/erase`

Erase everything the engine derived about a user, and list the user on the deletion streams. For a deployment to call when the user deletes their account. Requires `x-user-erase-secret: <USER_ERASE_SECRET>` (403 when missing or wrong; 400 for a `user_id` that is not a UUID). The sub-tree is mounted under its own secret, so erasure works on a deployment that enables no export.

```bash
curl -X POST -H "x-user-erase-secret: $USER_ERASE_SECRET" \
  "http://localhost:8080/svc/v1/users/8d1f…/erase"
```

```json
{
  "user_id": "8d1f…",
  "erased_at": "2026-10-13T12:00:00.123456Z",
  "deleted": {
    "chat_scene_state": 2, "companion_memories": 63,
    "persona_friths": 0, "persona_philia_events": 0, "persona_philias": 0,
    "persona_story_events": 0, "persona_story_insights": 0, "persona_story_memories": 0,
    "relationship_arcs": 2, "relationship_episodes": 12, "relationship_journal": 9,
    "relationship_scan_state": 2, "user_metadata": 1, "user_views": 37,
    "world_enrollments": 0, "world_memories": 0, "world_posts": 0,
    "world_states": 0
  },
  "blanked": {
    "chat_images_events": 18, "chat_scene_events": 0, "chat_sessions": 3,
    "chat_video_events": 0, "chat_vision_events": 0, "companion_affinity": 2,
    "companion_affinity_events": 240, "companion_decision_events": 412
  }
}
```

`deleted` counts rows removed and `blanked` counts rows kept with their content cleared (ids and timestamps stay), each by table name. Every covered table is listed, with `0` when it had nothing to do; `blanked` counts only rows that still carried content. What each entry covers is in [Insights → Erasure](insights.md#erasure). Chat sessions and messages belong to the caller: a session loses only the voice bootstrap frozen on it, which `blanked.chat_sessions` counts, and a message is not touched. [What an erase leaves](insights.md#what-an-erase-leaves) lists the tables it does not touch and when each goes.

- **Idempotent.** A repeat reports what it still found, `0` everywhere when nothing is left, and moves `erased_at` forward.
- **Call it before deleting the user's sessions or persona instances.** Her stored place and outfit, the relations between personas and the relationship scan's tables key on the instance alone and are reachable only while the instance row exists.
- **Permanent, and it holds.** From the first call on, no view, memory, relationship scan, fame, stored place, stored outfit or voice bootstrap is written for the user, and both backfills skip the chat history the caller kept. A turn the user still sends is answered, a voice turn from a bootstrap it builds in memory and does not store; its audit rows carry content until a repeat call blanks them. What the turn writes on its own message row, such as the description of a picture the user sends when `[tasks.chat_vision]` is configured, is chat history: an erase does not touch `chat_messages`, and it goes when you delete the message or the session. A write already in flight at the instant of the erase can still land, and a repeat call removes it. No route undoes an erasure ([Insights → Erasure](insights.md#erasure)).

### `POST /svc/v1/genomes`

Create a persona genome from an [eros-character](eros-character/eros-character-v2.0.md) card, for a downstream server that authors personas, so that it need not write `engine.persona_genomes` itself. Requires `x-genome-write-secret: <GENOME_WRITE_SECRET>` (403 when missing or wrong). No user is on the request and the engine checks no ownership: the caller does its own.

```bash
curl -X POST -H "x-genome-write-secret: $GENOME_WRITE_SECRET" -H "Content-Type: application/json" \
  -d '{
        "id": "5b7e0c1a-3d2f-4a6b-9c8d-1e2f3a4b5c6d",
        "card": {
          "spec": "eros-character",
          "spec_version": "2.0",
          "data": { "name": "Aria", "system_prompt": "You are Aria …", "tip_personality": null, "art_metadata": {} }
        }
      }' \
  "http://localhost:8080/svc/v1/genomes"
```

`id` is optional. Without it the engine mints one; with it the genome is created under that id. `card` is the whole document, validated by the same function that opens a BYOC card, so `spec` is `"eros-character"`, `spec_version` is `"1"`, `"1.1"`, `"1.2"`, `"1.3"`, `"1.4"`, `"1.5"`, `"1.6"`, `"1.6.1"`, `"1.6.2"`, `"1.7"`, `"1.7.1"`, `"1.7.2"`, `"1.7.3"`, `"1.7.4"`, `"1.7.5"`, `"1.7.6"` or `"2.0"`, and `data` holds only `name`, `system_prompt`, `tip_personality`, `art_metadata` and `phases`. A card's [phases](eros-character/eros-character-v2.0.md#phases) are checked here, and one the validator refuses is a `400` that names the place. Serialised, it is at most 64 KiB. Any other field in the body is a `400`.

| Status | Body | When |
|---|---|---|
| `201` | `{"id": "…"}` | the genome was created |
| `200` | `{"id": "…"}` | a genome with the supplied `id` already exists. Nothing is written, and the stored genome keeps its columns even if the card differs |
| `400` | `bad_request` | a malformed body, a `card` over the limit or one the validator refuses, or a card with a NUL character in it. The message is fixed and names the rule broken; card text is never quoted back |
| `403` | `forbidden` | the header is missing or wrong |

**A retried create is safe** when the caller supplies the `id`: the second call answers `200` with the same id and the table holds one row.

### `PUT /svc/v1/genomes/{id}`

Overwrite a persona genome from a card. Requires `x-genome-write-secret: <GENOME_WRITE_SECRET>`. The body is `{"card": {…}}`, the card as above. `name`, `system_prompt`, `tip_personality`, `art_metadata` and `phases` are replaced in place, so a card without `phases` clears the ones the genome had; the id and `created_at` stay.

```bash
curl -X PUT -H "x-genome-write-secret: $GENOME_WRITE_SECRET" -H "Content-Type: application/json" \
  -d '{ "card": { "spec": "eros-character", "spec_version": "2.0", "data": { "name": "Aria", "system_prompt": "You are Aria …" } } }' \
  "http://localhost:8080/svc/v1/genomes/5b7e0c1a-3d2f-4a6b-9c8d-1e2f3a4b5c6d"
```

| Status | When |
|---|---|
| `204` | the genome was overwritten |
| `400` | the `id` in the path is not a UUID, or the body or card is refused, as for create |
| `403` | the header is missing or wrong; it is checked before anything else |
| `404` | no genome has this `id` |

Neither route reads, lists or deletes a genome.

## Error responses

Most errors are JSON with `{"error": "<code>", "message": "<human-readable>"}`.
The streaming routes (`POST /comp/chat/{session_id}/message/stream`, `POST
/comp/voice/{session_id}/turn/stream`, and `POST
/persona/{instance_id}/image/compose`) are the exception: most of the
failure modes on all three routes use the `code` / `message` /
`user_message` shape described under "Pre-stream errors" above, with no
`"error"` key. `POST /comp/voice/{session_id}/turn/interrupt` shares that
same error body shape even though it is not itself a stream (its success
response is plain JSON) — it reuses the voice turn's precondition checks and
error type. The group routes (`/v2/comp/group*`) use the coded shape for their
refusals too, and so does every BYOC refusal (`byoc_forbidden`,
`byoc_card_rejected`, `byoc_unsupported` and the `invalid_payload` of a card),
on whichever route it comes from, as does the caller-secret refusal
(`caller_forbidden`). Of the World Town routes, `mention_not_in_thread` and the
picture route's own `409`, `422` and `429` use it. The table below covers the plain shape:

| Status | Code | When |
|--------|------|------|
| 400 | `bad_request` | A value the handler checks and rejects (a bad cursor, bad `prompt_traits`, …). A body or path that fails to parse gets the framework's plain-text rejection instead |
| 401 | — | Missing / malformed / expired / wrong-secret JWT. The body is empty: the auth layer answers before any handler |
| 403 | `forbidden` | Path-user vs JWT-user mismatch, or trying to read a session you don't own; or a `/svc/v1/*` secret header (`x-insights-export-secret`, `x-views-export-secret`, `x-user-erase-secret`, `x-genome-write-secret`) missing or wrong |
| 404 | `not_found` | Unknown session / persona / message id |
| 409 | `conflict` | The resource's state does not permit the action. Image edit and the video prompt routes return it for a group session, with a `message` containing `wrong_channel`. The 1:1 stream and async send routes, `/open`, `/events`, `/effects` and the life-choice route refuse a group session with the coded body instead (`code: wrong_channel`), as the group routes refuse a non-group session. A [date](activities.md)'s refusals use the coded body too, on whichever route they come from: `activity_in_progress`, `activity_ended`, `activity_settling`, `choice_pending`, and `activity_not_found` (a `404`) |
| 422 | `unprocessable` | A well-formed request whose values are not acceptable |
| 429 | `too_many_requests` | A per-user concurrency cap was reached |
| 500 | `internal` | Anything else (DB error, LLM API error, etc.) |
| 501 | `not_implemented` | A capability the deployment did not configure |
| *the provider's own status* | `upstream` | The upstream provider failed the call (the persona compose endpoint, image edit and the World Town picture route when their composer chain is exhausted; `/open`, `/events` and the life-choice route when their companion chain is). Since v1.4.0 this is **not always 502**: the provider's status passes through verbatim (`529`, `503`, `429`, …), and a gateway-layer failure with no upstream status maps to `504` for a timeout and `502` otherwise. The body carries `upstream_status` / `provider_code` / `error_type` or `gateway_kind`, plus `retryable` — see [the compose endpoint](#post-personainstance_idimagecompose). Branch on the `"error": "upstream"` key, not on the status. |

## Source

- `crates/eros-engine-server/src/routes/companion.rs` — chat-lifecycle handlers, the session list and the archive
- `crates/eros-engine-server/src/routes/companion_stream.rs` — streaming chat turn (`message/stream`), incl. actions + `image_url` handling
- `crates/eros-engine-server/src/routes/companion_async.rs` — enqueue-only chat turn (`v2/comp/session/{session_id}/message/async`)
- `crates/eros-engine-server/src/routes/session_open.rs` — the persona speaking first: birthday and holiday greetings and caller-named occasions (`v2/comp/session/{session_id}/open`)
- `crates/eros-engine-server/src/routes/session_events.rs` — life events the persona tells: the draw, and the proactive message that tells it (none for an offline kind she does not announce) (`v2/comp/session/{session_id}/events`)
- `crates/eros-engine-server/src/routes/session_effects.rs` — the persona's lingering state from accepted gives, her needs and feelings, her sleep and the events under way (`v2/comp/session/{session_id}/effects`)
- `crates/eros-engine-server/src/routes/life_choices.rs` — the user's answer to one of her life choices: accept or decline (`v2/comp/session/{session_id}/life-choices/{choice_id}`)
- `crates/eros-engine-server/src/routes/activities.rs` — ending and settling a date (`v2/comp/session/{session_id}/activities/{activity_id}/end`); `crates/eros-engine-server/src/pipeline/activity.rs` holds who may send during a date and the settlement
- `crates/eros-engine-server/src/routes/group.rs` — group management and the group send route (`v2/comp/group*`)
- `crates/eros-engine-server/src/routes/reaction.rs` — message reactions: set, clear and the allowlist (`v2/comp/session/{session_id}/message/{message_id}/reaction`, `v2/comp/reactions`); `crates/eros-engine-server/src/pipeline/reaction.rs` holds her own reaction, the `chat_reaction` task
- `crates/eros-engine-server/src/routes/video_compose.rs` — the video prompt job: start and read (`v2/comp/session/{session_id}/message/{message_id}/video/compose`); `crates/eros-engine-server/src/pipeline/video.rs` holds what the job reads and its model chain
- `crates/eros-engine-server/src/pipeline/chat_queue.rs` — async chat-turn queue worker
- `crates/eros-engine-server/src/routes/voice.rs` — voice-channel turn (`voice/{session_id}/turn/stream`)
- `crates/eros-engine-server/src/routes/persona.rs` — standalone image-prompt composition (`/persona/{instance_id}/image/compose`)
- `crates/eros-engine-server/src/routes/byoc.rs` — BYOC key lifecycle (`v2/comp/byoc/init`, `v2/comp/byoc/create`); `crates/eros-engine-server/src/byoc.rs` holds admission, the ticket and card opening
- `crates/eros-engine-server/src/routes/relations.rs` — what two of the user's personas are to each other (`v2/comp/instance/{instance_id}/relations*`)
- `crates/eros-engine-server/src/routes/world_roster.rs` — who is in the user's world (`/world/{user_id}/roster`)
- `crates/eros-engine-server/src/routes/world_reads.rs` — her story and the pairs' meetings (`/world/{user_id}/stories`, `/world/{user_id}/meetings`)
- `crates/eros-engine-server/src/routes/world_town.rs` — World Town feed, threads, comments and picture prompts (`/world/town/*`)
- `crates/eros-engine-server/src/routes/paging.rs` — the `limit` and `cursor` of the world routes
- `crates/eros-engine-server/src/routes/bff/companion.rs` — BFF `/bff/v1/comp/chat/*`
- `crates/eros-engine-server/src/routes/bff/affinity.rs` — BFF `/bff/v1/comp/affinity/*`
- `crates/eros-engine-server/src/routes/svc.rs` — service-to-service export (`/svc/v1/*`)
- `crates/eros-engine-server/src/routes/genomes.rs` — genome create and update (`/svc/v1/genomes`)
- `crates/eros-engine-server/src/routes/user_rows.rs` — the owner's memory and view lists and deletes
- `crates/eros-engine-server/src/routes/health.rs` — `/healthz`
- `crates/eros-engine-server/src/openapi.rs` — Scalar UI spec metadata
