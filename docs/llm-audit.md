# LLM audit passthrough

eros-engine exposes an opaque OpenRouter passthrough on the streaming
chat endpoint. Three caller-supplied fields ride to
`openrouter.ai/api/v1/chat/completions` unchanged, two OpenRouter wire
echoes come back on the SSE `done` frame, and a deployer-declared
`headers` table adds app-attribution headers to every outbound call.

The engine never inspects content. PII scrubbing, hashing, and
metadata semantics are the caller's responsibility.

## Inbound: the `audit` request field

`POST /comp/chat/{session_id}/message/stream` and
`POST /v2/comp/session/{session_id}/message/async` both accept an optional
`audit` object alongside the required `content` / `client_msg_id` — on the
async endpoint the field rides the queue and is re-validated in the worker:

```jsonc
{
  "content": "...",
  "client_msg_id": "01J3333333333333333333333A",
  "audit": {
    "user": "u_<hash-of-internal-id>",     // optional
    "session_id": "conv_xyz",               // optional, ≠ URL session UUID
    "metadata": {                           // optional
      "feature": "chat",
      "plan": "pro"
    }
  }
}
```

Caps enforced at the engine before forwarding:

| Field                  | Cap                                              |
|------------------------|--------------------------------------------------|
| `audit.user`           | `chars ≤ 256`                                    |
| `audit.session_id`     | `chars ≤ 256`                                    |
| `audit.metadata` keys  | `≤ 16`                                           |
| `audit.metadata` key   | regex `^[A-Za-z0-9_.-]{1,64}$`                   |
| `audit.metadata` value | JSON string, `chars ≤ 512`                       |

Violations return `400 BadRequest` as a pre-stream error, and no user
message row is persisted.

The group send route, `POST /v2/comp/group/{group_id}/message/stream`, takes
the same object with the same caps (a violation is `400 invalid_payload`). On a
group turn it rides each speaker's `chat_companion` call.

**Privacy:** do not put raw email / wallet address / real name in
`user` — send a hash. OpenRouter retains request metadata (token
counts, latency) but not prompts / responses by default.

## Outbound: the `usage` echo on the SSE `done` frame

The streaming endpoint's `done` frame carries two optional fields:

| Field           | Type      | Meaning                                                                                       |
|-----------------|-----------|-----------------------------------------------------------------------------------------------|
| `usage`         | `object?` | The parsed OpenRouter `usage` block: `prompt_tokens`, `completion_tokens`, `total_tokens`, and, when the provider sent them, `cost`, `prompt_tokens_details` and `completion_tokens_details`. |
| `generation_id` | `string?` | OpenRouter `response.id`. Query `/api/v1/generation` with it for full request metadata later. |

These fields appear on the `done` frame (the per-turn terminal frame
before `final`). The answering hop's model rides the earlier `meta` frame as `model`
([API reference](api-reference.md#post-compchatsession_idmessagestream)): it is derived from the
configured id, and the model the provider's response named is recorded as
[`served_model`](#model-and-served_model). Background paths (dreaming / post_process) do **not**
surface them to clients.

### Hiding fields from the response

Deployers can strip specific top-level keys from the `usage` echo by
setting `OPENROUTER_USAGE_HIDDEN_KEYS` (comma-separated) on the server.
Typical use: hide wholesale `cost` / `cost_details` from downstream
customers without losing visibility for the operator.

```bash
OPENROUTER_USAGE_HIDDEN_KEYS=cost,cost_details
```

Behaviour:

- Applies to the SSE streaming `done` frame on both
  `/comp/chat/{id}/message/stream` and
  `/comp/voice/{session_id}/turn/stream`.
- The full unfiltered `usage` is still persisted to the DB; only the
  client-facing payload is filtered.
- Does **not** affect `tracing::info!` output — operator observability
  stays intact regardless of this setting.
- Background paths (dreaming / post_process) already don't return
  `usage` to clients, so the env var has no effect on them.
- Only top-level keys are stripped; to suppress a whole subtree, list
  its parent key (`cost_details` removes the entire object, not just
  its members).
- Unset or empty → today's pass-through behaviour.

Background paths (`pipeline::dreaming`, `pipeline::post_process`,
`pipeline::world`, `pipeline::story`) never surface these three fields on a
client frame — there is no client connected to them. What they do produce,
via `pipeline::record_generation`, is the same `tracing::info!` line every
other call site emits, plus — since migration `0059` — one row in
`engine.llm_generations`; see [LLM generations
ledger](#llm-generations-ledger) below.

```
openrouter: call completed session=… generation_id=… model=… served_model=…
prompt_tokens=… completion_tokens=… total_tokens=… cost=…
```

- `world_director` — World Memories director sweeper (background). One call
  per enrolled owner per `interval_hours`. `user` =
  `11111111-1111-1111-1111-111111111112` (world subsystem sentinel, distinct
  from dreaming's `11111111-1111-1111-1111-111111111111`). Recorded as
  `task = "world_director"`; nothing on any client frame.
- `world_post` — World Town posts (background). One call per town-enabled
  owner after each stored `world_director` round, a second on the next fallback
  model when the first times out or does not parse. Same sentinel user;
  recorded as `task = "world_post"`; nothing on any client frame.
- `world_comment` — World Town hourly comment round (background). One
  batched call per owner with new feed activity. `user` =
  `11111111-1111-1111-1111-111111111112` (shared world-subsystem sentinel).
  Recorded as `task = "world_comment"`; nothing on any client frame.
- `world_reply` — World Town reply responder (background). One call per
  character who answers under a post, at most three a pass, capped per owner per
  UTC day. Same sentinel user;
  recorded as `task = "world_reply"`; nothing on any client frame.
- `world_stories_director` — World Stories director (background), module
  `pipeline::story`. A sweeper of its own on the tick of `world_director`'s;
  one call per claimed persona instance per its own `interval_hours`. `user` = `11111111-1111-1111-1111-111111111113` (story
  subsystem sentinel, continuing the dreaming/world sequence). Recorded as
  `task = "world_stories_director"`; nothing on any client frame.

## LLM generations ledger

Migration `0059` adds `engine.llm_generations`, one row per **billable LLM
generation** — a provider response that carried a `generation_id`, which is
the unit the provider bills and the unit its own log exposes:

```sql
CREATE TABLE engine.llm_generations (
    generation_id TEXT PRIMARY KEY,
    session_id    UUID REFERENCES engine.chat_sessions(id) ON DELETE SET NULL,
    task          TEXT NOT NULL,
    model         TEXT,
    usage         JSONB,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    served_model  TEXT,
    first_token_ms INTEGER,
    duration_ms    INTEGER
);
```

Migration `0098` adds `served_model`, nullable, with no index and no foreign key: it points at no
table. Migration `0104` adds `first_token_ms` and `duration_ms` ([below](#first_token_ms-and-duration_ms)).

`pipeline::record_generation` writes this row from every LLM call site in the
engine, replacing the old `log_openrouter_usage`. It still emits the
identical `openrouter: call completed` tracing line shown above — the row is
in addition to that line, not instead of it.

A BYOK hop's row records `model = '<id>@byok'` and a `generation_id` the
engine mints as `byok-<32 hex digits>`, which joins to nothing on the
provider's side; its `usage` carries no `cost` unless that provider sent one.
That cost is the end user's spend, not the deployment's, so spend queries
exclude `model LIKE '%@byok'` (see [byok.md](byok.md#what-is-recorded)).

### `model` and `served_model`

A provider can serve one model id with another model. `served_model` is the model of the response,
as the provider named it: the `model` field of the response body, or of the stream's frames.
`model` holds what each path writes there:

| Path | `model` | `served_model` |
|---|---|---|
| The streamed chat reply, the streamed proactive message, the streamed output filter | the configured chain entry | the last model a frame of that hop named; `NULL` when none did |
| Every other call | the response's model | the same word |

- **Every call site writes it**, a BYOK hop included. A generation that has a row has it
  whether or not a model was named.
- **The suffix.** From a provider declared in the model config both columns carry the
  `@provider` suffix.
- **A provider that names no model.** On a non-streamed call from a declared provider, both
  hold the configured id.
- **Per hop.** A streamed call keeps the last model its own frames named: a second hop does not
  inherit the first hop's. The standalone compose stream falls back to the configured id when
  no frame named one, in both columns.
- **Rows written before `0098`** have `NULL`. Nothing is backfilled.

A query that asks which model answered reads `served_model`:

```sql
SELECT model, served_model, count(*)
FROM engine.llm_generations
WHERE task = 'chat_companion' AND created_at > now() - interval '7 days'
GROUP BY 1, 2
ORDER BY 3 DESC;
```

On a streamed chat reply, a row whose two columns differ shows what the provider calls the model that answered the configured id: another model, or the same one under a dated or longer name. On a row written by an image that writes the column, a `NULL` says only that no frame named a model.

### `first_token_ms` and `duration_ms`

Both are whole milliseconds counted from the moment the attempt's request was sent, and both
belong to the attempt that produced the row: an earlier hop that failed is not in them.

| Column | Meaning | `NULL` |
|---|---|---|
| `first_token_ms` | To the first frame that carried body text. Reasoning frames do not count. | On a call that is not streamed, and on a streamed one that sent no body text |
| `duration_ms` | To the end of the attempt | |

Both are `NULL` on rows written before `0104`.

The duration of a streamed call includes the time the engine spent handing frames to the client,
so a slow reader makes it longer. `first_token_ms` does not cover what the turn did before the
request: a judge that was asked, a wardrobe steward that was waited for, and earlier hops come on top
of it for the user.

Time to the first word of a reply, by model:

```sql
SELECT model,
       count(*)                                                      AS calls,
       percentile_cont(0.5)  WITHIN GROUP (ORDER BY first_token_ms) AS first_token_p50_ms,
       percentile_cont(0.95) WITHIN GROUP (ORDER BY first_token_ms) AS first_token_p95_ms,
       percentile_cont(0.5)  WITHIN GROUP (ORDER BY duration_ms)    AS duration_p50_ms
FROM engine.llm_generations
WHERE task = 'chat_companion'
  AND first_token_ms IS NOT NULL
  AND created_at >= now() - interval '7 days'
GROUP BY model ORDER BY calls DESC;
```

**Full task vocabulary.** Every `[tasks.*]` key that makes a chat-completion
call now writes here: `chat_companion`, `chat_voice`, `chat_speech`,
`chat_input_filter`, `chat_output_filter`, `chat_vision`,
`chat_image_prompt_compose`, `chat_image_edit_compose`, `chat_video_prompt_compose`, `pde_decision`,
`pde_wardrobe`, `pde_scene`, `group_director`, `affinity_evaluation`, `affinity_summary`, `activity_judge`, `scene_extraction`, `chat_reaction`, `turn_signal`,
`dreaming_scan`, `arc_rewrite`, `view_extraction`, `world_director`,
`world_stories_director`, `world_post`, `world_post_image`, `world_comment`, `world_reply`. Older rows can carry the
name of a task the engine does not have.

**Five of those write nothing else to the database** — `world_director`,
`world_stories_director`, `world_post`, `world_comment`, `world_reply`.
`engine.llm_generations` is their only record. `dreaming_scan` and
`arc_rewrite` also leave a counts-only row in
`engine.relationship_scan_events` ([below](#relationship-scanner)), and
`view_extraction` one in `engine.view_extraction_events`
([below](#views-reader)).

### Reading it

`usage` is stored **unfiltered** — for a non-streamed call, whatever the
provider sent, `cost` included when the provider sent one, in `usage` or
beside it (below). A streamed task
(the chat reply, the group director, `pde_decision`) stores the parsed usage
block only: prompt, completion and total tokens, cost, and the provider's two
token breakdowns, `prompt_tokens_details` and `completion_tokens_details`, as
sent.
`OPENROUTER_USAGE_HIDDEN_KEYS` strips keys only on the way out to clients (see
above); it does not touch what the database keeps.

Cost per task for a window. **Never sum `cost` without also counting how many
rows carried one:**

```sql
SELECT task,
       count(*)                                                       AS calls,
       count(*) FILTER (WHERE jsonb_typeof(usage->'cost') = 'number') AS priced,
       sum((usage->>'cost')::numeric)
         FILTER (WHERE jsonb_typeof(usage->'cost') = 'number')        AS cost_of_priced
FROM engine.llm_generations
WHERE created_at >= now() - interval '7 days'
  AND coalesce(model, '') NOT LIKE '%@byok'
GROUP BY task ORDER BY cost_of_priced DESC NULLS LAST;
```

The `model` filter drops BYOK hops, whose cost the end user paid; the
`coalesce` keeps rows whose `model` is `NULL`.

**Both halves filter on the value's type, not on the key's presence.**
`usage ? 'cost'` is the obvious spelling and is wrong twice: a `"cost": null`
counts as priced while adding nothing to the sum, and a non-numeric value —
`"cost": "unknown"`, or an object — makes `::numeric` **raise** and abort the
query instead of yielding `NULL`. `usage` is stored as the provider's response gave it (a streamed task
stores its parsed usage block) and the engine does not validate its shape, so
the query has to. `jsonb_typeof(usage->'cost') = 'number'` is false for a JSON null, a
non-number, a missing key, and a `NULL` `usage` alike.

**`cost` is a provider-dependent key.** OpenRouter returns it inside `usage`. Venice
direct sends the amount beside `usage`, as `"cost": {"usd": …, "diem": …}`, and the engine
stores the sum of the two portions as `usage.cost`: bundled credits are counted in `usd`,
and a DIEM counts as a dollar. Both are what the call was charged. Rows that an engine
before v3.4 wrote for Venice have none, nor has a row of a provider that sends no amount
in either place.

`priced` is what makes the sum readable: it counts the rows carrying a
**numeric** cost, which is exactly the set the sum is taken over. A task
served entirely by an unpriced provider sums to `NULL`, which is honest and
obvious. The trap is a
**mixed** task: one `[tasks.*]` whose primary is priced and whose fallback is
not returns a plausible-looking total that silently covers a fraction of its
calls. Read `priced / calls` before believing `cost_of_priced`.

The engine does not derive the missing cost from tokens and a price table.
That would make it a second authority on what a call cost, drifting against
the provider's real pricing with nothing to signal the drift. For unpriced
rows the provider's dashboard is the authority, and `generation_id` is the
join key to it — which is what this table exists to give you.

Reasoning tokens are inside `completion_tokens_details`, under the key
`reasoning_tokens` where the provider reports them, so what a task spends on
thinking is on its rows, streamed or not:

```sql
SELECT task, model,
       count(*) AS calls,
       sum((usage->'completion_tokens_details'->>'reasoning_tokens')::numeric)
         FILTER (WHERE jsonb_typeof(usage->'completion_tokens_details'->'reasoning_tokens') = 'number')
                AS reasoning_tokens,
       sum((usage->>'completion_tokens')::numeric)
         FILTER (WHERE jsonb_typeof(usage->'completion_tokens') = 'number')
                AS completion_tokens
FROM engine.llm_generations
WHERE created_at >= now() - interval '7 days'
GROUP BY task, model ORDER BY reasoning_tokens DESC NULLS LAST;
```

A `NULL` sum means that no row of the group reported the key, not that the model
did not reason.

### Failure semantics: fail-open

The only structural cause the schema itself can produce for a parent write
failing is `session_id` failing its foreign key: `task`, `model`, `served_model`,
`usage` and the two timings carry no constraint that can fail, and a `generation_id` collision is
absorbed by `ON CONFLICT DO NOTHING`. Anything else is a transient database
error. Either way, the helper logs a `warn!` and returns `None` rather than
failing the turn; the caller stores that `None` as `NULL` in its own child
`generation_id` column, and the reply is served exactly as it would have
been.

**The client sees the same degradation.** Every streaming arm's wire `done`
frame sources its `generation_id` from what `record_generation` returned, not
from the provider response directly — so a degraded parent write blanks that
field on the frame the client receives for that turn too, not only the row
in the database. The frame then matches the DB (both `NULL`), which is the
point, but it means an internal audit-write failure is visible on the wire.

**A degraded write now loses the whole record, for every task.** It used to
lose only the join key: each child row set its own `model` and `usage`
straight from the provider response, so those survived. **The child tables no
longer carry those columns at all** — `engine.llm_generations` is the one
place a generation's model and spend live, reached by joining on
`generation_id`. So when the parent write degrades, the child row stores
`NULL` and there is nothing to join to; the tracing line above and the
provider's own log are what is left. That was already true of the
world tasks (`world_director`, `world_stories_director`, `world_post`, `world_comment`,
`world_reply`), which write no child row at all. It is now true of
everything.

**The same applies to a response that carries no `generation_id`.**
`record_generation` logs the line and then short-circuits, because the id is
the primary key — so a provider that answers without one produces a billable
call with no row anywhere, and its model survives only in the tracing output.
Rare in practice (OpenRouter always returns an id) but real for the
salvaged-garble fallback and for direct providers that omit it.

### The foreign keys

**The child tables' `generation_id` columns — `chat_messages`,
`companion_affinity_events`, `companion_decision_events`,
`chat_images_events`, `chat_vision_events` — each reference this
table**, `ON DELETE SET NULL`, and each is indexed. Migration `0060` added
them, together with a backfill of every pre-existing row and an index on each
column. `chat_scene_events.generation_id`
([below](#scene-director-and-secretary)) references it the same way, indexed,
from the table's creation in migration `0092`, and so do
`chat_video_events.generation_id` ([below](#enginechat_video_events)), from
migration `0095`, and `view_extraction_events.generation_id`
([below](#views-reader)), from migration `0106`.

They could not ship with the write path itself: `fly.toml` runs the migration
before traffic moves to the new machines, so a foreign key added in the same
release as the code that populates the parent would have rejected inserts
from the previous build still serving live traffic. Hence two releases.

The constraints are **validated**, not `NOT VALID` — the retrospective
guarantee holds, so a row pointing at a generation that was never recorded
cannot exist.

**`chat_messages.f_generation_id` is the exception: it has no foreign key,
and will not get one.** It is another `generation_id`-bearing
column — the filter generation, distinct from `chat_messages.generation_id`
above — written by a separate `mark_filtered` `UPDATE` path that would need
its own degrade branch, and production carries exactly one non-null value in
it. This is a permanent decision (design spec §7.2), not an oversight.

The relationship scanner's `generation_id` columns
(`relationship_scan_events`, `relationship_episodes`, `relationship_arcs`)
carry no foreign key either: they are correlation ids, holding whatever
`record_generation` returned.

### One row per billed response, not one per turn

**A chain that walks several fallback models writes several rows for one
turn.** Every candidate response that carried a `generation_id` gets its own
row, whether or not its content is the one ultimately served — each was
separately billed, so each is the intended unit. A row nothing points at is
normal and is often the most useful row in the table: it is spend that
appears nowhere else.

That holds on every arm. The voice arm and the standalone
compose endpoint's streaming mode each keep a working `generation_id` that
only ever holds one candidate's metadata, so they record an abandoned
candidate at the point the next one would overwrite it, and record the last
candidate before any early return that would otherwise skip it.

## App-attribution headers

Declare a `headers` table on `[providers.openrouter]` in the model config
(`docs/model-config.md` → "Built-in endpoint overrides via
`[providers].openrouter`") to add headers to every outbound OpenRouter
call:

```toml
[providers.openrouter]
headers = {
  "HTTP-Referer" = "https://eros.example",
  "X-OpenRouter-Title" = "Eros",
  "X-OpenRouter-Categories" = "companion,roleplay",
}
```

| Purpose-built header      | Meaning                                          |
|----------------------------|--------------------------------------------------|
| `HTTP-Referer`             | App identifier on OpenRouter dashboards          |
| `X-OpenRouter-Title`       | Display name in OpenRouter app analytics         |
| `X-OpenRouter-Categories`  | Comma-separated marketplace categories           |

No `[providers.openrouter]` entry, or one without `headers` → today's
behaviour (no attribution headers). They are set per deployment, not per
request — App-Attribution is intended for app-level aggregation. Per-user
attribution belongs in `audit.user`.

`X-OpenRouter-Categories` is passed through verbatim; OpenRouter silently
ignores unrecognised values and only honours it when `HTTP-Referer` is
also set.

Header names/values are validated at boot — engine-owned names
(`Authorization`, `Content-Type`, case-insensitive) or anything that isn't
valid HTTP header material refuses the load, rather than the older
construction-time warn-and-drop.

**Migration note:** the `OPENROUTER_APP_REFERER` / `OPENROUTER_APP_TITLE` /
`OPENROUTER_APP_CATEGORIES` env vars are soft-deprecated — a still-set
value is silently ignored, never a boot error, but it no longer does
anything. Re-declare the same headers under `[providers.openrouter].headers`
as shown above.

## What the engine does NOT do

- **Persist the `audit` object.** No DB column stores the caller-supplied
  `audit` (`user` / `session_id` / `metadata`) or the attribution headers —
  those are surface fields only, forwarded upstream and then dropped. The
  OpenRouter `model` / `usage` / `generation_id` triple **is** persisted —
  `model`, `served_model` and `usage` in `engine.llm_generations`, and `generation_id` on the
  row that call produced: `chat_messages.generation_id` for the chat completion
  (mirrored on `companion_affinity_events` for the affinity eval and the
  activity judge, on `view_extraction_events` for each `view_extraction` call
  ([below](#views-reader)), on
  `companion_decision_events` for each `pde_decision` judge run, on
  `chat_images_events` for every image-composer call (the wardrobe steward's
  in that row's `inputs.wardrobe.generation_id`), on `chat_scene_events` for
  each `pde_scene` and `scene_extraction` call that writes a row
  ([below](#scene-director-and-secretary)), on `chat_video_events` for each
  video prompt job ([below](#enginechat_video_events)), and on
  `chat_vision_events` for every `chat_vision` describe — see
  [Image-path event tables](#image-path-event-tables) below;
  `chat_messages.metadata.image` keeps its existing `compose_*` keys plus a
  `compose_event_id` pointer into `chat_images_events`) — see the `usage`
  filtering note above. Since migration `0059`, every one of the calls
  above — plus `chat_voice`, `chat_input_filter`,
  `chat_output_filter`, `chat_reaction`, `turn_signal`, and the background tasks that wrote none of the above
  (`world_director`, `world_stories_director`, `world_post`, `world_comment`, `world_reply`,
  `dreaming_scan`, `arc_rewrite`) — also lands one row in `engine.llm_generations`; see [LLM
  generations ledger](#llm-generations-ledger) above.
- **Hash.** The engine does not transform `user` — callers are
  responsible for sending a hash.
- **Sanitise.** `metadata` keys and values are size / shape-checked,
  not content-checked.
- **Interpret.** The engine does not group, aggregate, or alert on
  any audit field. Callers wire that themselves.

## Failed attempts: `llm_attempts` / `gateway_errors`

Seven tables carry the same two nullable `JSONB` columns — five since
**v1.4.0** (store migration `0050`), `chat_scene_events` since its creation in
`0092`, `chat_video_events` since its creation in `0095` — recording every LLM attempt that **failed**, including attempts a
fallback recovered from, which leave no other trace:

| Table | Call sites it hosts |
|---|---|
| `engine.chat_messages` | the chat model chain, the output filter, the input filter |
| `engine.chat_vision_events` | `chat_vision` describe |
| `engine.chat_images_events` | image-prompt composer, wardrobe steward |
| `engine.companion_decision_events` | PDE judge, group director |
| `engine.companion_affinity_events` | affinity eval, the activity judge |
| `engine.chat_scene_events` | scene director, scene secretary |
| `engine.chat_video_events` | video prompt composer |
| `engine.persona_event_scripts` | event scriptwriter |

Identical shape on all eight, so a fleet-wide error view is one `UNION ALL`.
Additive, nullable, no backfill, no index. **`NULL` means "nothing to
record"** — an empty array is never written, so there is exactly one way to
say "no failure". Design:
[LLM error audit spec](superpowers/specs/2026-08-18-llm-error-audit-design.md);
consumer-facing changes:
[migrating/v1-4-0-llm-error-audit.md](migrating/v1-4-0-llm-error-audit.md).

### Three homes, split by who authored the fact

Not by which code path produced it. Each fact has exactly one home, so the
three never overlap.

| Home | Holds | Boundary |
|---|---|---|
| `llm_attempts` | What the **upstream** said | The provider spoke: a non-2xx status, or a `200` body carrying an error envelope |
| `gateway_errors` | Where the engine's **path to the provider** broke | The provider said nothing usable: timeout, connection reset, TLS error, unparseable body |
| The table's own coarse marker (`last_failure`, `status`, `fallback_reason`, `filter_attempts[].reason`) | That row's **business verdict** | The call *succeeded* and was billed: empty completion, byte-BPE garble, refusal, length cut |

A `200 OK` stream carrying `{"error": {...}}` mid-stream, or terminating with
`finish_reason: "error"`, is an `llm_attempts` entry at `http_status: 200` —
the provider spoke, just not in the status line.

Every coarse vocabulary gained the same two **pointer values** —
`upstream_error` / `gateway_error` — which say only "an attempt failed; the
detail is in that column". The transport-shaped labels they replace are
retired; the full before/after table is in the migration guide.

**Which of the two a marker reads is decided by the whole operation, not by
its last hop.** Where the marker is operation-scoped — `last_failure` on both
event tables, `companion_decision_events.status` — it reads `upstream_error`
if the operation produced *any* `llm_attempts` entry, and `gateway_error`
otherwise. Upstream wins: "did a provider misbehave during this turn" is the
question the coarse value exists to answer at a glance, and a chain that took
a `529` and then timed out is still a turn where a provider misbehaved. The
per-hop truth is one column away. `filter_attempts[].reason` is the exception
and describes exactly one attempt each, because that array already has a row
per hop.

A **byte-BPE garble is not a `decode` gateway error**, tempting though the
name is. The call succeeded and was billed, so it is a content verdict: the
coarse marker owns it (`garbled`, or `fallback_reason = "garble_repaired"`)
and neither column carries an entry for it.

### `llm_attempts` element

```jsonc
{
  "task": "chat_companion",
  "model": "x-ai/grok-4.20",
  "http_status": 529,
  "provider_code": "529",
  "error_type": "overloaded",
  "upstream_provider_code": "anthropic:overloaded_error",
  "retry_after_s": 30,
  "message": "code=529: Overloaded"
}
```

`task` / `model` / `http_status` / `message` are always present; the other
four are omitted when absent, never nulled. `model` keeps the full config
slug including any `@provider` suffix. On a BYOK hop it reads `<id>@byok`
instead; see [byok.md](byok.md#what-is-recorded).

`http_status` is a raw number, **never an enum**: OpenRouter reports overload
as `529` while Venice uses `429 MODEL_OVERLOADED` and `503 MODEL_AT_CAPACITY`,
and the next provider will disagree differently. Classification is by HTTP
convention (4xx client, 5xx upstream, 408/429/5xx retryable), so an
unrecognised `570` behaves sensibly. There is deliberately **no `retryable`
field** — with the status present the consumer applies the convention itself,
and the engine does not editorialise inside a column whose contract is "what
the upstream said".

`message` reuses the existing scrubbing guarantees: flattened to one bounded
line, and `metadata.flagged_input` dropped — a moderation rejection must never
echo the user's prompt back into an audit row.

### `gateway_errors` element

```jsonc
{
  "task": "chat_companion",
  "model": "x-ai/grok-4.20",
  "kind": "open_timeout",
  "message": "stream open timeout after 20s"
}
```

`task` / `kind` / `message` are always present; `model` is omitted when the
failure precedes model selection (a config error) and on the chain-scoped
`chain_exhausted`.

| `kind` | Scope | Meaning |
|---|---|---|
| `open_timeout` | attempt | Connect / queue / response-headers timeout |
| `total_timeout` | attempt | One attempt's whole generation exceeded its cap |
| `idle_timeout` | attempt | Byte-level idle watchdog fired mid-stream |
| `transport` | attempt | Connection reset, TLS failure, SSE body interrupted |
| `decode` | attempt | A response arrived but could not be parsed |
| `config` | attempt | Local misconfiguration (empty model slug, unresolvable provider) |
| `chain_exhausted` | chain | Every candidate failed. Carries no `model` |

The three timeouts stay distinct: folding them together once made idle
timeouts invisible. Here the distinction is SQL-queryable, not log-only.

`message` never carries a provider payload. `decode` is the one kind that could:
a `data:` frame that fails to parse is raw provider output and may hold reply
text, so the frame stays in the log line and the recorded message names only
what broke. Read the log when you need the bytes.

### `filter_attempts` element

Written to `chat_messages.metadata.filter_attempts[]` whenever any LLM
`output_filter` attempt failed validity, transport, or timeout — not only on
fail-open — so a chain that ultimately recovered still shows why an earlier
model was walked past.

```jsonc
{
  "model": "google/gemini-3.1-flash-lite",
  "reason": "content_filter",
  "emitted": true
}
```

`model` and `reason` are always present; `emitted` is serialized only when
`true`. `reason` is one of the four content verdicts shared with the output
validity gate (`content_filter`, `refusal_pattern`, `too_short`, `empty`) or
one of the two pointer values (`upstream_error`, `gateway_error`) naming
which of `llm_attempts` / `gateway_errors` holds the transport detail.

`emitted: true` marks an attempt that handed at least one non-empty delta to
the turn's frame channel before it failed — the channel is detached and
unbounded, so this shows an emission was attempted, not that the client
received or rendered it. In practice it means the user saw a rewritten bubble
that was then superseded by the next attempt (or by the fail-open original).
Its absence means the attempt failed before emitting anything client-visible.
Two attempts sharing the same `reason` differ materially on this key.

### `metadata.inline_filter`

Written on an assistant row a hop served, or left empty after failing, with the
inline softening instruction in its system prompt
([`output_filter = "inline"`](model-config.md#inline--softening-by-the-reply-model)):
the predicates of the trigger that fired for that hop, in the shape of
`filter_triggers`, and `{}` for a trigger with no predicate. No model call
stands behind it, so there is no generation id, and the row's `filter_model`,
`pre_filter_content` and `filter_triggers` stay as the rewriting filter and the
regex strip left them.

### The `task` discriminator

`engine.chat_messages` hosts three call sites in one pair of columns; each
element's `task` tells them apart. It is the existing `[tasks.*]` config key —
the same vocabulary already carried as `ChatRequest.task` (which scopes
`[[providers.<name>.body]]` rules and is never sent to the provider) and
already keying per-task model resolution — not a new discriminator, and
strictly finer than one would have been: it separates `chat_companion` from
`chat_voice`.

| `task` | Table | Row |
|---|---|---|
| `chat_companion` / `chat_voice` | `chat_messages` | assistant |
| `chat_output_filter` | `chat_messages` | assistant |
| `chat_input_filter` | `chat_messages` | **user** |
| `chat_vision` | `chat_vision_events` | — |
| `chat_image_prompt_compose` / `chat_image_edit_compose` / `world_post_image` | `chat_images_events` | — |
| `chat_video_prompt_compose` | `chat_video_events` | the job's row |
| `pde_decision` | `companion_decision_events` | — |
| `pde_wardrobe` | `chat_images_events` | the row of the picture it was asked about |
| `pde_scene` | `chat_scene_events` | the turn's `director` row |
| `group_director` | `companion_decision_events` | — |
| `affinity_evaluation` | `companion_affinity_events` | — |
| `activity_judge` | `companion_affinity_events` | the date's `activity` row |
| `scene_extraction` | `chat_scene_events` | the turn's `secretary` row |
| `event_script` | `persona_event_scripts` | the event's row |
| `chat_reaction` | — | none: a failed hop is logged, and its generation, when it has one, is in `llm_generations` |
| `turn_signal` | — | none: a failed hop is logged, and its generation, when it has one, is in `llm_generations` |
| `chat_speech` | — | none: a failed hop is logged, and its generation, when it has one, is in `llm_generations` |
| `view_extraction` | — | none: the run's row in `view_extraction_events` has a `status` and no failure columns, and a failed hop is logged |

The input filter is the one call site that had **no failure record of any
kind** before v1.4.0. Its failures land on the `role='user'` row, beside the
`pre_filter_content` / `filter_model` / `filter_triggers` / `f_generation_id`
audit its *successes* already wrote there — so query the user row for them,
not the assistant row.

### Two counting traps

**`chain_exhausted` does not mean the turn was served nothing.** It is written
both on a pseudo-ghost turn and on a garble-repaired one. In the latter every
candidate genuinely did fail — the entry is correct — and the turn was then
served from a salvaged garbled hop. Read
`chat_messages.metadata.fallback_reason` alongside it to tell `stream_failure`
(canned phrase) from `garble_repaired` (salvaged text).

**One turn contributes exactly one list.** The accumulated failures are written
only on the row that **concludes** a turn — served, ghost, pseudo-ghost, or
garble-repaired. A superseded truncated bubble carries `NULL` in both columns
even though its own attempt sits in the concluding row's list. Do not sum
across a turn's rows.

### On the wire

`ProtocolFrame::Final` carries the identical structures from the identical
Rust types — one serializer, not two. `llm_attempts` / `gateway_errors` on the
`final` frame are **non-fatal**: see
[api-reference.md](api-reference.md#post-compchatsession_idmessagestream).
Affinity-eval and `chat_vision` failures are written to their tables but never
surface on the wire, by design, and neither do the scene secretary's, which
runs after the turn. The scene director's reach the `final` frame of a turn
that joined it, after the judge's.

## Views reader

`engine.view_extraction_events` holds one row per call of the
[views reader](insights.md#extraction) (task `view_extraction`), a live run or a
batch of the backfill. A run that found nothing to read makes no call and leaves
no row.

- **Counts only.** The row has the number of lines read, the operations that
  passed by `op` (`applied`), those dropped by reason (`rejected`) and the views
  evicted. It holds no line, no statement and no text of the reply: a reply that
  could not be used is kept nowhere.
- **No user column.** A row leads to its user through its first and last message
  (`first_message_id`, `last_message_id`), or through the session of its
  generation in `llm_generations`. An erase leaves the table as it is.
- **`status`** is `ok` (at least one operation passed), `empty` (none did),
  `parse_error` (no usable `ops`, or a reply cut for length) or `failed` (the
  call or the writes failed). The third `parse_error` or `failed` run of one user
  in a row skips that batch of lines.

```sql
SELECT status, count(*) AS runs, sum(lines) AS lines, sum(evicted) AS evicted
FROM engine.view_extraction_events
WHERE created_at >= now() - interval '7 days'
GROUP BY status ORDER BY runs DESC;
```

Many `rejected` operations under one reason point at the prompt or at a limit of
the section. The columns, the reasons and a query by user are in
[insights.md](insights.md#audit).

## Relationship scanner

`engine.relationship_scan_events` is the readout of the relationship scan
([Memory layers → Relationship memory](memory-layers.md#relationship-memory)):
one row per scan or arc rewrite that reached the model, counts and ids only.
A scan that needed no call (nothing readable in its stretch) leaves none.

| Column | Meaning |
|--------|---------|
| `instance_id` | The relationship. `ON DELETE SET NULL`: the row outlives its instance. |
| `kind` | `scan` (a live scan), `arc` (an arc rewrite) or `backfill` (a `backfill-dreaming` segment). |
| `status` | See below. |
| `model` | The configured chain entry that served the call; `NULL` when no response came back. |
| `served_fallback` | `true` when a fallback hop, not the primary, served it. |
| `rows_covered` | Chat rows the scan read (0 on `arc` rows). |
| `memories_written`, `episode_written`, `journal_written` | What the scan wrote: memories of both layers, shared and private, whether an episode, journal rows. |
| `reject` | Why the engine refused the first reply of an arc rewrite: `too_long`, `shrunk`, `opening_missing` or `opening_too_long`. `NULL` when it refused none, and on `scan` and `backfill` rows. |
| `generation_id` | Correlation id into `engine.llm_generations` (task `dreaming_scan` or `arc_rewrite`); no foreign key. On an arc row, the id of its last call, `NULL` when that call brought no reply. |
| `created_at` | When the attempt finished. |

| `status` | `scan` / `backfill` | `arc` |
|----------|---------------------|-------|
| `ok` | Something was written. | The new arc was stored and the episodes folded. |
| `empty` | The call succeeded but nothing was written, or an archive or erasure took the relationship mid-scan and the scan's writes were dropped. | The relationship was archived or erased during the call. |
| `parse_error` | The reply held no JSON object. | The reply held no object with a non-blank `arc`. |
| `rejected` | — | The engine refused the last reply it got: the second one, or the first when no second was asked for because the claim on the relationship was gone or could not be checked. |
| `failed` | The call failed, or the embedding call, the owner read, the episode write, the claim check or the cursor write failed after it. | The call or the arc write failed. |

A failed or `parse_error` live scan keeps its cursor and retries after one
idle period; the third in a row skips the stretch. An arc row that is not
`ok` or `empty` counts toward the relationship's three-strike limit.

**An arc rewrite can take two calls.** A reply the engine refuses is asked for
once more in the same run ([memory-layers.md](memory-layers.md#the-arc)). `reject`
keeps the first refusal even when the second reply passes, so an `ok` row with a
`reject` is a rewrite the retry saved. Each answered call has its own row in
`llm_generations`, and `generation_id` belongs to the last, so the first is found
only by task and time. When the second call fails, the row is `failed`, with a
`reject` and no `generation_id`.

```sql
SELECT status, reject, count(*) AS runs
FROM engine.relationship_scan_events
WHERE kind = 'arc' AND created_at >= now() - interval '30 days'
GROUP BY status, reject ORDER BY runs DESC;
```

**Fallback silence.** One candidate model produced no journal entries at all
when measured on a production deployment, so watch the journal yield of
fallback-served scans. A scan a fallback hop served also logs at warn with its
journal count, whatever its status.

```sql
SELECT model, served_fallback,
       count(*)             AS scans,
       sum(journal_written) AS journal_rows,
       sum(memories_written) AS memories
FROM engine.relationship_scan_events
WHERE kind IN ('scan', 'backfill') AND status IN ('ok', 'empty')
  AND created_at >= now() - interval '7 days'
GROUP BY model, served_fallback
ORDER BY scans DESC;
```

`fallback = []` on `[tasks.dreaming_scan]` keeps the journal on the primary
at the cost of failing the scan during a primary outage.

The table holds no text, so archiving a relationship and erasing a user leave
it as it is. Its writes are fail-open: a lost row is logged at warn and never
undoes the scan it describes.

## Image-path event tables

Two append-only tables record every image-composer and `chat_vision`
describe call. Both are **best-effort telemetry, not a guaranteed ledger**:
the INSERT is awaited, bounded by a short `AUDIT_WRITE_TIMEOUT`, and its
error OR timeout is `warn!`ed and dropped — a failed or stalled audit
write costs the event row, never the turn (same discipline as
`companion_decision_events`). Since migration 0058 both tables — and
`companion_decision_events` with them — carry
real foreign keys on their `instance_id` / `session_id` / `message_id`
pointers, all `ON DELETE SET NULL` and all `NOT VALID` — binding on every row
written from here on, with the handful of pre-existing dangling ids left as
they are. A row can still outlive what it refers to; it can no longer precede
it. `user_id` deliberately carries none: an FK on the
column a row is attributed by would either delete the evidence or blank the only
handle it can be found under.

Unlike `chat_messages`, which cascades from `chat_sessions`, deleting a
session does not reach either table — it blanks the `session_id` pointer and
leaves the row, since the point of an audit table is that the trail outlives
what it points at. Both persist verbatim user text
(`chat_images_events.inputs.latest_user_msg` / `.recent_scene`;
`chat_vision_events.image_url`, often a signed, token-bearing URL). Deleting the
account does not reach them either: the erase route
(`POST /svc/v1/users/{user_id}/erase`, mounted under `USER_ERASE_SECRET` or `SUPER_SECRET`)
blanks that text and keeps the rows
([Insights → Erasure](insights.md#erasure)), so a deployer's erasure routine
calls it. Neither table ships with a pruning policy
either: both grow without bound for as long as the deployment runs, so plan a
partition scheme or a pruning cron yourselves if that matters for your
deployment.

### `engine.chat_images_events`

One row per image-composer LLM call, from **any** caller — a chat turn's
delegated image prompt, the standalone `POST
/persona/{instance_id}/image/compose` endpoint in either streaming mode,
`POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`, or
`POST /world/town/{user_id}/posts/{post_id}/image-request`.

| Column | Type | Meaning |
|---|---|---|
| `id` | `UUID` | Row id — see linkage below. |
| `source` | `TEXT` | `chat_reply_text_image` \| `chat_reply_image` \| `compose_endpoint` \| `compose_endpoint_stream` \| `image_edit` (see below) \| `event` (a life event's picture, `POST …/events`, and her picture on an accepted `bathe_together`, `body_wash_together` or `hot_tub_together`, `POST …/life-choices/{choice_id}`) \| `world_post` (see below). |
| `user_id` | `UUID` | |
| `instance_id` | `UUID?` | Persona instance; NULL when the caller has none in scope. |
| `session_id` | `UUID?` | Chat session; NULL on the standalone endpoint and on a `world_post` row (no session). |
| `status` | `TEXT` | `ok` \| `exhausted` \| `not_configured`. |
| `inputs` | `JSONB` | The composer slots, structured: `{appearance, clothing, body_state, current_state, place, last_place, partner_gender, intimacy, recent_scene, latest_user_msg, style, aspect_ratio}`, and on every picture of the chat pipeline `day_part`, what the `[此刻时段]` section said (`清晨`, `白天`, `傍晚`, `晚上` or `深夜`; no key on the standalone and image-edit endpoints, nor on a row written before v3.4). `current_state` is what the `[此刻状态]` section said (the labels of what she was doing, [see the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)), and `""` when the section was absent, as it always is on the standalone endpoint. `place` is what the `[此刻所在]` section said, the turn's scene from the [scene director](model-config.md#taskspde_scene--the-scene-director-opt-in), and `""` when it was absent, as it always is with the director off, on the standalone endpoint, a group turn and an event message. `last_place` is what the `[刚才所在]` section said, the place carried from before on a picture whose turn has no scene from the director, and `""` when it was absent, as it always is with the director off, on the standalone endpoint and a group turn. Both are `""` on a turn that starts a together event and gets no `after` from the director. `partner_gender` is what the `[对方]` section said (`男性` or `女性`), and `""` when it was absent, as it always is on the standalone endpoint. `intimacy` is the `[亲密]` section as sent, its header line included (who leads and what the partner wears in a passion act on a 1:1 chat picture), and `""` when it was absent, as it always is on the standalone endpoint, a group turn and an event message. `clothing` is what `[此刻穿着]` said: on the turn that starts a naturism kind, a swim, a scuba dive, a surf, a windsurf, sunbathing, a hot spring or a sauna together, and for as long as sex together lasts, the engine's own (`什么都没穿`, or `身上只披着一件外套，里面什么都没穿` for a persona who fears the cold, naked on dry land ([the coat](life-events-needs.md#the-coat)), the swimsuit of the ladder, a towel, the sauna's line, her side of a passion act, or what she kept on into the water, [see the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)); on the picture of an accepted `ask_wear`, what the ask put on her; on the picture of an accepted `ask_wear_accessory`, its base followed by the accessory's words, `女仆装，戴着项链` ([asking her to put something on](life-events-needs.md#asking-her-to-put-something-on)); for a persona whose `setting` is `unclothed`, `什么都没穿` on every picture ([a world without clothes](life-events-needs.md#a-world-without-clothes)). On the turn that starts a fight or a spar in `battle_maidens`, `[此刻穿着]` shows the line torn and `clothing` records it untorn ([the battle maidens' world](life-events-needs.md#the-battle-maidens-world)). On the turn that starts a together action of a kind with a naturism counterpart in which the user's `fkk` leaves her half undressed, `[此刻穿着]` shows the base half undone, `clothing` records the base and `current_state` the plain label, so the row itself does not say she was half undressed: that is read from the `fkk` on the action of the user message the event points at. Her stored outfit takes both lines as shown, so the pictures after that turn can record a torn or half-undone line in `clothing`; for a `sex_together` with `remain_clothing: true`, the line is the engine's own clothing for her, half undone when the action also carries `fkk`, so `clothing` records it as shown ([the fkk rules](api-reference.md#post-compchatsession_idmessagestream)). `clothing_source` says who dressed her, in the order the picture entrance takes them ([the wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)): `engine` (the engine's own clothing: `unclothed`'s `什么都没穿`, the water, naturism and sex, an outfit kept into the water, an accepted `ask_wear`'s swimsuit, towel, style's words or `topless` line, and the line it stored for a together action, on a later picture nothing else dressed), `plan` (the turn's own: a named outfit, an accepted `strip` or `ask_strip`, a `strip` event, or, with the steward off, the judge's or the group director's `clothing`) or `steward`, and over her stored outfit on an accepted `ask_wear_accessory`, that outfit's own source; it is written with the steward on or off, and absent when the slot was `（无）`. `wear` is the style she changed into: the `ask_wear`'s wire name (`none` for an ask without a style) on the picture of an accepted `ask_wear`, the kept style on a picture that kept her outfit into the water, and the stored outfit's `wear` on an accepted `ask_wear_accessory` over that outfit; absent on every other picture ([when she changed first](life-events-needs.md#when-she-changed-first)). `accessory` is the accepted `ask_wear_accessory`'s wire name (`mask`, `necklace`, `earrings`, `lipstick`, `shoes`, `socks`, `stockings`, `hat` or `tattoo_sticker`), absent on every other picture. `wardrobe` is present only when the steward was asked: `{status, generation_id, brief, items, last_worn, now}`, plus `reply` (`true`) when the steward's conclusion was on the facts that turn's reply was built from (a 1:1 turn that answers with text and a picture asks it ahead of the reply and waits up to 2 seconds; absent when the wait ran out and on every other picture), `asked`, the `[对方想让她换上]` section as sent, on the picture of an accepted `ask_wear`, `lucky_color`, the `[幸运色]` section as sent, when the card has `lucky_color`, and from the `[穿衣倾向]` section `fear_cold: true`, `fear_heat: true`, `decorum` and `underwear` (each `"love"` or `"dislike"`), each only when its line was sent, and `world_rules`, the `[世界规则]` section as sent, only when the payload has it ([world rules](life-events-needs.md#world-rules)). `status` is `ok`, or `exhausted` when the chain gave no answer; `generation_id` is the answering attempt's, or the last attempt that answered, and absent when no attempt answered or the answer carried no generation id; `brief` (`[穿搭设定]`), `items` (`[衣柜]`), `last_worn` (`[上次穿着]`) and `now` (`[此刻时间]`) are those sections of its payload as sent, `""` for `（无）`. With `appearance`, `current_state`, `place`, `recent_scene` and `latest_user_msg`, which the steward reads as the composer does, the row holds the steward's whole request, so a call can be replayed against another prompt after the card or the wardrobe has changed; its answer is `clothing`. A group turn with a second person in the picture adds `companion`: `{name, appearance, personality}`. Empty slots are `""`, not the `（无）` placeholder the prompt renders — that substitution is a rendering detail, not an input. `latest_user_msg` differs by `source`: `chat_reply_image` passes the raw `user_msg.content`, while `chat_reply_text_image` passes `effective_user_msg` — the post-input-filter rewrite. Both faithfully record what the composer actually saw on that turn; an operator diffing rows across the two sources should expect the difference, not read it as an inconsistency. On a group [join turn](group-chat.md#a-join-turn) the slot is the join line, whichever the `source`. On a turn that carries a user action, the slot is the action marker followed by the text, then a sentence stating the decided response. On a `chat_reply_text_image` turn whose user sent a picture, the slot leads with the preamble the reply reads for that picture: `[用户发送了一张图片]` and its description, or `[用户发送了一张图片，但内容无法识别]` when it was not described. `recent_scene` shows an earlier picture of hers without its caption: `（发送了一张图片）` on a 1:1 chat turn's row and an `event` row, `（发了一张照片）` on a group turn's. A 1:1 or `event` row written before v2.10.5 holds the caption there, as the judge's transcript does. On `event` rows `latest_user_msg` is empty (no user message asked for the picture) and `recent_scene` ends with her message as `AI: …`. On the picture of an accepted `ask_wear`, `recent_scene` is `""`, since neither the composer nor the steward is shown the rows from before the change, and `current_state` ends with the engine's sentence `刚换上对方想看的这一身，正在给对方看`. On the picture of an accepted `ask_wear_accessory`, `recent_scene` is kept and `current_state` ends with `刚戴上对方想看的项链，正在给对方看`, in the accessory's own verb and word (`刚涂上对方想看的口红` for lipstick, `刚穿上对方想看的丝袜` for stockings), and `wardrobe` has no `asked`. |
| `subject` | `TEXT?` | The composer's own `prompt` field. NULL unless `status = "ok"`. |
| `caption` | `TEXT?` | NULL when the composer produced none, including the non-JSON fallback reply, where the whole reply becomes `subject` instead. |
| `composed_prompt` | `TEXT?` | The assembled wire string — style preset (none where the user's own [`style_text`](api-reference.md#post-compchatsession_idmessagestream) applied) + persona appearance + subject, i.e. exactly what the downstream consumer is handed. Stored on **every** row that produced one, including `exhausted` and `not_configured` on the chat path (the portrait fallback still assembles a wire prompt, and this column is then the only record anywhere of what was drawn). NULL only on the `exhausted` rows of the standalone endpoint, the `image_edit` endpoint and `world_post` — all three fail without assembling anything (the last two have no portrait fallback either). |
| `variant` | `TEXT?` | The resolved `prompt_variant` key; `"raw"` is an ordinary key, not a skip. |
| `generation_id` | `TEXT?` | The join key into `engine.llm_generations` — the model that answered and its usage live there, reached through this column. It is also the whole audit trail this row keeps of its own call. Populated on success, and on `exhausted` whenever the LAST attempt got a response back at all: `empty`/`empty_prompt` on the chat path and the non-stream endpoint (both walk `run_image_prompt_compose`'s shared chain), and on the standalone endpoint's streaming mode also a candidate that streamed metadata and then broke — that evidence is retained because the provider answered and may have been billed. NULL when no response ever came back on any path: a break or timeout that captured nothing at all, or `not_configured` (no call was made). **Since v1.4.0 the "did the provider answer?" test lives here** and `last_failure` no longer doubles as a coarser copy of it, which is why the two labels that used to encode it (`stream_open_failed` / `stream_died_midway`) are gone. One caveat since the `model` column went away: a provider that answers *without* an `id` now reads the same as one that never answered, because `model` used to fall back to the attempted model id and no longer exists to catch it. `attempts` and `last_failure` still separate the two. |
| `attempts` | `SMALLINT` | Models actually called off `[primary, ...fallback]`; `0` for `not_configured`. |
| `last_failure` | `TEXT?` | Why the last attempt failed; NULL when `status = "ok"` or `"not_configured"` (no attempt was made, so there is nothing to have failed). Values: `empty` \| `empty_prompt` \| `upstream_error` \| `gateway_error`. A free column, not a CHECK — the vocabulary grows as new failure modes get labeled. The first two are **content verdicts**: the call succeeded and was billed, its output was just unusable. The last two are **pointer values** naming which of the two columns below holds the per-hop detail; since v1.4.0 they replace `model_error` / `timeout` and the streaming mode's `stream_open_failed` / `stream_died_midway` — each of those covered a provider status AND a local timeout under one label, so all four are retired and the column now reads the same whichever endpoint wrote the row (see [Failed attempts](#failed-attempts-llm_attempts--gateway_errors)). **`empty` is also reachable in streaming mode**, not just the chain-walk paths — a candidate that never opens (no content chunk) but whose stream ends normally reports `empty`, same label as the chain-walk's content-level blank-reply arm, because both mean the same thing: the provider answered and may have been billed. |
| `llm_attempts` | `JSONB?` | Every hop where the provider answered with a failure. The composer's carry `task = "chat_image_prompt_compose"` on every row except `source = "world_post"`, where it is `"world_post_image"`, and `source = "image_edit"`, where it is `"chat_image_edit_compose"` — even when the edit ran on the compose task's fallback chain, see [Model config → image-EDIT composer](model-config.md#taskschat_image_edit_compose--image-edit-composer-optional). The wardrobe steward's carry `task = "pde_wardrobe"` and come before the composer's. NULL when there were none — see [Failed attempts](#failed-attempts-llm_attempts--gateway_errors). |
| `gateway_errors` | `JSONB?` | Every hop where our path to the provider broke, the steward's first, as above. NULL when there were none. |
| `created_at` | `TIMESTAMPTZ` | |

- `image_edit` — `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`.
  Its `inputs` carries its own seven keys instead of the chat composer's:
  `appearance`, `source_message_id`, `source_subject`, `source_caption`,
  `instruction`, `style`, `aspect_ratio`. `source` says which shape to expect.
- In both shapes `style` is what the `[风格]` section said: a preset, or the
  user's own words when the request carried
  [`style_text`](model-config.md#a-style-in-the-users-words). The words stay
  there when the composer gave nothing and the picture was drawn in the preset.
  `engine.chat_images_events WHERE source = 'image_edit'` grouped by `status`
  is the reading for how often edits are asked for and how often the composer
  refuses.
- `world_post` — the [picture of a World Town post](world-system.md#pictures), one row
  each time its prompt is composed. `instance_id` is the post's author. Its `inputs`
  carries the chat composer's keys plus `post`, the text of the post. `clothing` is
  `什么都没穿` for an author whose world is `unclothed` and `""` otherwise, `style` and
  `aspect_ratio` are the request's, and every other slot but `appearance` is `""`.
  `day_part` and `clothing_source` are absent.

**The wardrobe steward's call** is recorded on the row of the picture it was
asked about, in `inputs.wardrobe`, and its failed attempts join the row's
`llm_attempts` / `gateway_errors`. `inputs.wardrobe.reply` is the reading for
how often a 1:1 turn's reply read the answer its picture was dressed in: the
share of `chat_reply_text_image` rows with `inputs.wardrobe` that have it. Where else they go depends on the picture:
on a 1:1 or group turn's picture they also reach the turn's `final` frame,
beside the composer's; on an event message's picture they reach this row
only, as the composer's do there — the message's `final` frame, when the
message is streamed, carries her reply's failures alone.

**Read back.** The engine reads this table back to drive a request: four
things of a persona instance's newest row whose `inputs.clothing` is not empty
or which has `inputs.wear`, inside the 45 minutes before a moment —
`inputs.clothing`, `inputs.clothing_source`, `inputs.wear` and `created_at`.
It reads them for two things only, with the steward on or off: the `topless`
line of an accepted `ask_wear`, and, at the user message that placed a wet
together event outside the naturism and passion groups, sunbathing or a sauna, what that event keeps on her. The wardrobe steward's
`[上次穿着]` and the outfit later reply prompts carry read her stored outfit in
`engine.chat_scene_state`, which a picture writes beside its row, by the table
in [Model config → the wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in).
The rows of the standalone endpoint and the image-edit endpoint hold no
clothing and are never read, and a `world_post` row holds it only for an author whose
world is `unclothed`.

`status` is deliberately three values: `exhausted` means "no usable compose
result from this call" for every reason including a mid-stream death on the
streaming endpoint, and `last_failure` carries the distinction.

**`not_configured` is unreachable on this table under current gating.**
`build_delegated_image_prompt` only runs for `ReplyImage`/`ReplyTextImage`,
which the action-plan guard only produces when
`[tasks.chat_image_prompt_compose]` is configured (`model_config` is a
boot-fixed `Arc`, no hot reload); a forced image without the task 422s at the
route before any composer call. The non-stream endpoint likewise 501s on a
missing task before doing any work. The value stays in the CHECK — narrowing
it later costs a migration, and this repo's standing bias is to keep
capability rather than remove it — and exists for a future caller that could
reach the composer without this gate, not as a state you will observe on a
live deployment today. Contrast `chat_vision_events` below, where
`not_configured` is both reachable and the single most valuable status.

**No `message_id` column.** The composer runs *before* the assistant row
exists — on the chat path the composition is `tokio::spawn`ed ahead of the
chat call so its latency hides underneath, and the assistant message id only
materialises afterward at the join point. Rather than defer the audit write
to that join point, the composer writes its event row first and returns the
row id, which is then stamped onto the assistant row as
`chat_messages.metadata.image.compose_event_id`. Reverse lookup goes
**assistant row → `compose_event_id` → this table**, never the other
direction; `chat_messages.metadata.image` otherwise keeps its existing
`compose_variant` / `compose_model` / `compose_generation_id` keys unchanged.
This direction also keeps the table reachable from callers with no message to
attach to at all (the standalone endpoint's `session_id` is NULL for exactly
that reason), and it widens coverage **on the chat path**: because
`build_delegated_image_prompt` writes its row before returning to its caller —
independent of the chat SSE stream — a chat turn whose image is never shipped
(client disconnect, a ghost fallback firing after the compose call returned)
still leaves its row behind — "model call paid for, no picture shipped"
becomes visible. **This guarantee does not extend to the standalone
endpoint's own streaming mode** (`compose_endpoint_stream`): its
`record_compose_event` calls live inside the SSE generator itself
(`routes/persona.rs::compose_stream`), so a client that disconnects before the
generator reaches one of those calls loses that row too, even though the call
was billed. The endpoint's non-stream mode (`compose_endpoint`) writes
synchronously before its HTTP response returns and is not exposed to this
gap.

### `engine.chat_vision_events`

One row per image-carrying chat turn **that reaches the
text-reply path**, recording the `chat_vision` describe call. A turn with no
image writes nothing — "carries an image" is the denominator, and a text turn
is not a missed describe. Neither does a turn that never reaches the
text-reply path at all: a ghosted turn or an
image-only reply skips this write, because the describe never runs on
those paths either (running one on a ghost turn would waste a paid call).
Computing a describe success rate off this table means treating
"image-carrying turns that reached the text-reply path" as the denominator,
not every image-carrying turn — a query that doesn't exclude ghosted and
image-only turns will overstate coverage.

The row is written where the describe runs: before the reply, or in post-process
after the reply when the reply model was handed the picture itself
([`vision_models`](model-config.md#a-reply-model-that-reads-the-picture-itself)).
Such a turn's user row carries `metadata.image_seen: true`. A turn of that kind
that ended in `error` before post-process started (the reply chain ran out with
no fallback phrase to serve, or the request could not be built) has the key and
no row here.

| Column | Type | Meaning |
|---|---|---|
| `id` | `UUID` | |
| `user_id` | `UUID` | |
| `session_id` | `UUID?` | Always written; NULL only after 0058's `ON DELETE SET NULL` fires on a deleted session. |
| `message_id` | `UUID?` | The `role='user'` row carrying the image. Same: always written, blanked if that row is deleted. |
| `status` | `TEXT` | `ok` \| `exhausted` \| `not_configured`. |
| `image_url` | `TEXT` | |
| `vision` | `JSONB?` | The parsed describe (`description` / `ocr_text` / `people` / `scene`). Duplicates `chat_messages.metadata.vision` on success — the accepted price of this table answering "how many describes ran, on what, at what success rate" without joining `chat_messages` to establish a denominator. |
| `generation_id` | `TEXT?` | The join key into `engine.llm_generations` — the model that answered and its usage live there — and this row's whole record of its own call. Populated on success, and on `exhausted` when the last attempt answered but its content was unusable (`empty` / `unparseable` / `content_filter` / `blank_description` / `refusal_pattern`); NULL only when nothing ever answered — a provider status, a transport break or a timeout (`upstream_error` / `gateway_error`) — or `not_configured` (no call was made at all). |
| `attempts` | `SMALLINT` | Models actually called off `[primary, ...fallback]`; `0` when `[tasks.chat_vision]` is not configured. |
| `last_failure` | `TEXT?` | NULL when `status = "ok"` or `"not_configured"`. Values: `upstream_error` \| `gateway_error` \| `empty` \| `unparseable` \| `content_filter` \| `blank_description` \| `refusal_pattern` — the last three are `image_vision_invalidity`'s existing reason strings, reused verbatim. The first two are the v1.4.0 **pointer values** that replaced `model_error` / `timeout`; they name which of the two columns below holds the per-hop detail (see [Failed attempts](#failed-attempts-llm_attempts--gateway_errors)). |
| `llm_attempts` | `JSONB?` | Every hop where the provider answered with a failure, `task = "chat_vision"`. NULL when there were none. |
| `gateway_errors` | `JSONB?` | Every hop where our path to the provider broke. NULL when there were none. Vision failures are audited here only — they never ride the chat stream's `final` frame: the describe is a fail-open pre-stage, and an exhausted chain simply keeps the turn text-only. |
| `created_at` | `TIMESTAMPTZ` | |

**Keeps `message_id`, deliberately breaking symmetry with
`chat_images_events`.** The two tables are not structurally alike: vision
runs *after* the `role='user'` row exists, so `message_id` is already in
hand, and there is exactly one call site with no prospect of a standalone
vision entry point. The user's accompanying text is **not** duplicated here —
`message_id` points at `chat_messages.content` for that.

Written even when the describe never ran — `not_configured`, `attempts = 0`
— because that is one of three reasons `chat_messages.metadata.vision` can be
absent on a turn, and this is the only way to tell it apart from "the
describe ran and failed on every chain model" (`exhausted`).

### `engine.chat_video_events`

Migration `0095`. One row per job of the
[video prompt composer](model-config.md#taskschat_video_prompt_compose--video-prompt-composer-opt-in),
started by `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose`.
Unlike the two tables above it is not best-effort telemetry: the row is the
job, inserted before the route answers, and the read route serves it.

| Column | Type | Meaning |
|---|---|---|
| `id` | `UUID` | The job id the routes use. |
| `message_id` | `UUID` | The image turn the job was started on. `NOT NULL`, `ON DELETE CASCADE`: a job has no meaning without its picture. |
| `status` | `TEXT` | `pending` \| `ok` \| `exhausted` (a CHECK). The read route serves `exhausted` as `failed`, and an old `pending` as `failed` / `abandoned` without rewriting it. |
| `inputs` | `JSONB` | What the model was given: `{current_state, intimacy, said, caption, wanted, picture, image_attached}`, one key per payload section (`[此刻状态]`, `[亲密]`, `[她随图说的话]`, `[配文]`, `[对方想看到的]`, `[画面]`), `""` for a section that was left out. `picture` is `""` when an image was attached, since `[画面]` is then not sent. The image's URL is not stored. |
| `prompt` | `TEXT?` | The model's prompt, as returned to the caller before encoding. NULL unless `status = "ok"`. |
| `generation_id` | `TEXT?` | The join key into `engine.llm_generations`: the answering call on `ok`; on `exhausted`, the last attempt when it answered with nothing usable, NULL when it failed in transport or timed out. |
| `attempts` | `SMALLINT` | Models actually called off `[primary, ...fallback]`; `0` while `pending`. |
| `last_failure` | `TEXT?` | Why the last attempt failed, NULL unless `status = "exhausted"`: `empty` \| `empty_prompt` \| `upstream_error` \| `gateway_error`, the vocabulary of `chat_images_events.last_failure`. The read route returns it as the job's `error`. |
| `llm_attempts` | `JSONB?` | Every hop where the provider answered with a failure, `task = "chat_video_prompt_compose"`. NULL when there were none. |
| `gateway_errors` | `JSONB?` | Every hop where the path to the provider broke, an attempt that ran past `timeout_secs` included. NULL when there were none. |
| `created_at` | `TIMESTAMPTZ` | When the job was accepted. |
| `finished_at` | `TIMESTAMPTZ?` | When the chain ended and the row was closed; NULL while `pending`. |

**No user, session or instance column.** All three follow from `message_id`,
so the row stores none of them; a query by user joins through
`chat_messages` and `chat_sessions`. Deleting the message, or the session
above it, deletes the job.

**A `pending` row that never closes** is a job the engine stopped under: a
restart drops the task, and nothing rewrites the row. A session archived, or
a user erased, while the chain ran also leaves it `pending`, since the closing
write lands only on a live session. Both read as `abandoned` once the row is
older than the chain could have taken.

**Erasure** keeps the rows and blanks `inputs`, `prompt` and `last_failure`
([Insights → Erasure](insights.md#erasure)). `inputs.said`, `.wanted` and
`.picture` hold her words, the user's words and the picture's subject
verbatim. The table ships with no pruning policy.

Both `message_id` and `generation_id` are indexed. The table is revoked from
`anon` and `authenticated` and has row-level security enabled with no policy,
as the tables of `0092` are.

### PDE judge payload

`engine.companion_decision_events` records how a 1:1 turn was decided. Every 1:1 turn
that gets past the offline ghost and the
[goodwill ghost](ghost-mechanics.md#ghosting-on-goodwill) writes one row, with or without a
[judge prompt](model-config.md#taskspde_decision--opt-in-llm-pde-judge). The table has no
pruning policy.

| Turn | `status` | `payload` |
|---|---|---|
| The judge answered | `ok` | `{"action_response": "accept"\|"refuse"\|null, "picture": {"alone", "image_ref", "aspect_ratio"}\|null, "nudges": {…}\|null, "reasoning": "…"\|null}` |
| The judge was asked and gave nothing usable | `empty`, `parse_error`, `upstream_error` or `gateway_error` | What came back, in one of the shapes below |
| Nothing was asked, or there is no judge | `not_asked`, with `generation_id` `NULL` | `{"nudges": {…}\|null}` |

`nudges` is the turn's own roll for `[this_turn]`, `null` when no dice were rolled.
`action` is what she did. `proposed_action` is `NULL`: the judge answers a question
and proposes no action. A turn the [score roll](ghost-mechanics.md#the-roll) left
unanswered is a `not_asked` row with `action = 'ghost'`.

Rows of versions before v3.4 can hold the judge's proposal in `proposed_action`, and in
`payload` a verdict object with other keys, `signal` among them.

A run that gave no answer:

| Outcome | `payload` |
|---|---|
| Unparseable content, no reasoning | The raw content string |
| Unparseable content, with reasoning | `{"raw": "…", "reasoning": "…"}` |
| No content (failures only), with reasoning | `{"reasoning": "…"}` |
| No content, no reasoning | NULL |

**`inputs`** is the state the engine computed for the turn and the rolls it made.
Of the keys below, the judge's prompt carries `needs` alone.

| Key | Present | Meaning |
|---|---|---|
| `needs` | Always | The ten levels of her needs and feelings at the start of the turn, which the `[需求]` line is written from. `null` when no state is stored yet, and on a deployment without a judge prompt. |
| `goodwill` | Always | The relationship's [goodwill](affinity-model.md#goodwill) at the start of the turn. |
| `goodwill_roll` | When a goodwill roll acted on the turn | `accept` or `refuse` when it settled the action, `offline_reply` when it let a text turn through while she is offline. |
| `fame` | On a turn that carries an action | The user's [fame](affinity-model.md#fame) at the start of the turn. On an action that is neither lifted nor a `sex_together`, `goodwill_roll` reports the one roll goodwill and fame share. A `sex_together` asked without protection on her period adds fame above 0 to its `accept_chance`. |
| `accept_chance` | On an action whose goodwill roll ran lifted (an `fkk` that undresses the pair, or unprotected sex from a compatible pair), on a `sex_together` without protection during her period, and on every `sex_together` on [her ovulation day](life-events-needs.md#her-ovulation-day), when the roll ran. Absent when a rule or the taste roll settled the action | The chance that roll accepted with, her cycle's part included. During her period it can be above 1, which always accepts. |
| `refuse_chance` | On an action whose taste roll ran softened | The chance that roll refused with. |
| `ghost_chance`, `ghost_roll` | On a turn rolled for silence | The configured chance, and the outcome: `ghost` or `reply`. |

The affinity tiers, bond, chemistry, the raw axes, `relationship_status` and
`cold_war` are on every row beside them.

**Who settled an action** is on the user's row in `chat_messages`, not in this
table: `metadata.action.decided_by`, beside `response`. The first
that holds, in this order:

| `decided_by` | The answer came from |
|---|---|
| `rule` | A rule of the engine that refuses the action |
| `period_roll` | The roll on an action during her period; never on a `sex_together` without protection |
| `habit_roll` | The roll on a give, or on an action that counts as one, of something she does not use |
| `taste_roll` | The roll on what her card says she likes or dislikes |
| `goodwill_roll` | The roll on goodwill, or on goodwill and fame |
| `judge` | The judge |
| `default` | Nobody: the judge was off, failed, timed out or answered `null`, and the action was accepted |

The value is stored only; no response of the API carries it. The share each source
settles:

```sql
SELECT metadata->'action'->>'decided_by'                                        AS decided_by,
       count(*)                                                                 AS actions,
       count(*) FILTER (WHERE metadata->'action'->>'response' = 'accept')       AS accepted,
       round(100.0 * count(*) / sum(count(*)) OVER (), 1)                       AS share_pct
FROM engine.chat_messages
WHERE role = 'user'
  AND (metadata->'action') ? 'decided_by'
  AND sent_at >= now() - interval '7 days'
GROUP BY 1 ORDER BY actions DESC;
```

When the call falls back to another model, the reasoning of every attempt is kept, concatenated. A judge that streams reasoning but no content gave no answer; its row has status `empty` and `{"reasoning": "…"}`. The reasoning is the replay corpus for tuning the judge's `filter_prompt`.

## Scene director and secretary

Migration `0092` adds `engine.chat_scene_events`, one row per call of the
[scene director](model-config.md#taskspde_scene--the-scene-director-opt-in)
(`pde_scene`) or the
[scene secretary](model-config.md#tasksscene_extraction--the-scene-secretary-opt-in)
(`scene_extraction`). It is best-effort telemetry, written as the image-path
tables are: bounded by `AUDIT_WRITE_TIMEOUT`, a failed or stalled write is
`warn!`ed and dropped, never the turn. Where she is is kept in
`engine.chat_scene_state`, not here
([the stored place](model-config.md#taskspde_scene--the-scene-director-opt-in)),
and the engine reads nothing of this table back. With both tasks off the
table stays empty.

| Column | Type | Meaning |
|---|---|---|
| `id` | `UUID` | |
| `instance_id` | `UUID` | The persona instance. No foreign key: it is what the row is attributed by. |
| `session_id` | `UUID?` | The chat session; `ON DELETE SET NULL`. |
| `message_id` | `UUID?` | The user message the turn answers, for either role; `ON DELETE SET NULL`. |
| `role` | `TEXT` | `director` \| `secretary`. |
| `status` | `TEXT` | `ok`, or `exhausted` when the chain, or the director's deadline, gave no answer. |
| `scene` | `TEXT?` | A director row's scene for the turn, the one the turn used, or `''` when the answer left the turn without one (`used` is `"before"`); a secretary row's place after the turn, or `''` when it answered that there is nothing to note (`（无）`). NULL without an answer. |
| `payload` | `JSONB?` | The request's sections as sent, each under its own key, `""` where the prompt shows `（无）` or drops the section. A director row: `{role, last_scene, current_state, just_now, time, action, transcript, latest}`, plus `now`, `after` (`""` when the answer had none) and `used` when the director answered: `"now"`, `"after"`, or `"before"` on a turn that starts a together event and gets no `after`, where `now` is read as where she was before the action ([the turn's scene](model-config.md#taskspde_scene--the-scene-director-opt-in)). A secretary row: `{role, last_scene, scene, current_state, time, user, reply}`. |
| `generation_id` | `TEXT?` | The answering attempt's, or the last attempt that answered; references `engine.llm_generations`, `ON DELETE SET NULL`. NULL when no attempt answered. |
| `llm_attempts` | `JSONB?` | The call's failed attempts where the provider answered, `task = "pde_scene"` or `"scene_extraction"`. NULL when there were none — see [Failed attempts](#failed-attempts-llm_attempts--gateway_errors). |
| `gateway_errors` | `JSONB?` | Where the path to the provider broke, a timeout included. NULL when there were none. |
| `created_at` | `TIMESTAMPTZ` | |

Indexes: `(instance_id, created_at DESC)`, and one on each of `session_id`,
`message_id` and `generation_id`. Row-level security is on with
no policy, so on Supabase only the owner and `service_role` reach it.

- **A director row** is written for each call a turn joins: a 1:1 chat turn
  that went on to a reply or a picture. Its `payload` together with the
  `filter_prompt` is the whole request, so a call can be replayed against
  another prompt. A turn that ended without a reply or a picture (a ghost,
  an error) cancels the call and writes no row, so a
  `pde_scene` row in `engine.llm_generations` can have no scene row beside it.
  The director's failed attempts also reach the turn's `final` frame, after
  the judge's.
- **A secretary row** is written when its chain ends, and only while the
  session is live: a session archived, or a user erased, while the chain ran
  gets no row. An answer with a place is stored as her place in the same
  transaction, so a failed write of either loses both. A row with no answer,
  and an `ok` row whose `scene` is empty (the secretary answered `（无）`),
  leave the stored place as it is. Its failed attempts are on this row only.
- **The picture** of a turn the director placed records the scene in its
  `chat_images_events` row, as `inputs.place`; the picture of a turn it gave
  no answer records the place carried from before, when there is one, as
  `inputs.last_place`. The picture of a turn that starts a together event
  and gets no `after` records neither.

**Not read back.** No row of this table drives a request. Both tasks'
`[上次所在]`, the reply prompt's `刚才所在` line and the picture's
`[刚才所在]` read the stored place, which the turn writes before its `final`
frame and the secretary's answer replaces. The one `刚才所在` that is not
the stored place is the director's own `now` on a turn that starts a together
event, taken from the answer in hand and not from its row.

**Deleting and erasing.** Deleting a session or a message blanks the pointer
and keeps the row. The erase route blanks `scene` and `payload` of every row
of the user's persona instances and keeps the row with its failure columns
([Insights → Erasure](insights.md#erasure)). The table has no pruning policy.

## Event scripts

Migration `0113` adds `engine.persona_event_scripts`, one row per call of the
[event scriptwriter](model-config.md#tasksevent_script--the-event-scriptwriter-opt-in)
(`event_script`). Unlike the tables above it is not telemetry: replies and
`/open` read the script from it.

| Column | Type | Meaning |
|---|---|---|
| `event_id` | `UUID` | Primary key. The `engine.persona_events` row; `ON DELETE CASCADE`. |
| `status` | `TEXT` | `ok`, or `exhausted` when no model gave a script. |
| `group_name` | `TEXT` | The config group that wrote it. |
| `premise`, `beats` | `TEXT?`, `JSONB?` | The script; `beats` is an array of strings. Both set on an `ok` row, both NULL on an `exhausted` one. |
| `generation_id` | `TEXT?` | The answering attempt's, or the last attempt that answered. |
| `llm_attempts`, `gateway_errors` | `JSONB?` | The call's failed attempts — see [Failed attempts](#failed-attempts-llm_attempts--gateway_errors). |
| `created_at` | `TIMESTAMPTZ` | |

**An answer that is no script is an entry in `llm_attempts` with
`http_status: 200`** and the message `the answer is no script`. The provider
did answer, so do not count these as provider errors by status alone.

A call whose session was archived, or whose user was erased, before it ended
writes no row; its generation is still in `engine.llm_generations`. An archive
and an erase delete rows already written.

`engine.persona_event_beats` (`event_id`, `beat`, `message_id`) records which
beats were spoken and by which message. Row-level security is on for both with
no policy.

## Group director

A group turn replaces the `pde_decision` judge with one `group_director` call.

- **`companion_decision_events`** rows whose `session_id` is a group session are
  director verdicts, one per turn. `status` takes the PDE set (`ok` / `empty` /
  `parse_error` / `upstream_error` / `gateway_error`), so the rows give the
  director's success and fallback rates. `action` and `proposed_action` are NULL.
- **`payload`** is the parsed verdict plus a `reasoning` key holding the full
  reasoning text (NULL when the model returned none). It is the replay corpus
  for tuning the director's `filter_prompt`.
- **`inputs`** records the roster as the director saw it (handles, member
  session ids, Bond and Chemistry keys, rungs), the turn's image availability
  and the mentions.
- **`llm_generations.task = 'group_director'`** carries the director call;
  `chat_companion` rows on a group session are the speakers. `generation_id` on
  the decision row points at the director call.
- No decision row is written when `[tasks.group_director]` is absent: the rule
  fallback ran.

## Observability

`record_generation` — called from every LLM call site in the engine — logs
an `info`-level `openrouter: call completed` event carrying `generation_id`,
`model`, `served_model`, and best-effort parsed token/cost fields from `usage`, and persists
the same facts as a row (see [LLM generations
ledger](#llm-generations-ledger) above). `chat_companion` additionally logs a
`stream_metrics` event per attempt (`model` / `attempt` / `ttft_ms` /
`total_ms` / `outcome`) that no other task — including `chat_voice` — emits;
that log is about per-attempt stream timing, not generation identity, and
predates this table. The `audit` object itself is not logged — it is
forwarded upstream and never echoed into engine logs.

## Why not persist?

The engine's persona / chat / affinity tables are the long-lived
contract. Audit context is intentionally ephemeral so callers can
experiment with `user` hashing, metadata schemas, and per-deployment
analytics without engine-side migrations or business logic.
