# Per-tone body rules and reply reasoning — Design

- **Date:** 2026-12-14
- **Type:** Engine change, v3.1.1. No migration.
  - **Config:** `[[providers.<name>.body]]` gains an optional `tones` list.
  - **HTTP:** the `reasoning` frame gains an optional `message_id`; chat
    replies stream their own reasoning.

## 1. Intent

Reasoning is controlled only by body rules, and a body rule is scoped by
task. Every `chat_companion` turn therefore runs with one reasoning setting,
whatever its tone. A deployment wants a different effort per tone (say,
reasoning on for `default` and off for `emotional`), and wants the reply's
reasoning shown to the client the way the judge's already is.

Non-goals: voice (`chat_voice`), the output filter's rewrite, product QA and
the other tasks keep their behaviour. No reasoning text is stored.

## 2. Approaches

| | Approach | Trade-off |
|---|---|---|
| **Picked** | A `tones` filter on body rules | Follows the provider, so each endpoint gets its own parameter shape; reuses the merge order already documented |
| Rejected | A per-tone params table under `[tasks.chat_companion]` | One shape for every hop on a cross-provider chain; needs a second precedence rule against body rules |

| | Frame | Trade-off |
|---|---|---|
| **Picked** | `reasoning` with an optional `message_id` | Existing clients keep working; a `message_id` identifies the reply's reasoning |
| Rejected | A new `reply_reasoning` frame | Clients need a new case for it |

Both picks are the user's.

## 3. Per-tone body rules

```toml
[[providers.openrouter.body]]
tasks  = ["chat_companion"]
params = { reasoning = { effort = "medium" } }

[[providers.openrouter.body]]
tones  = ["emotional", "erotic", "drowsy"]
params = { reasoning = { enabled = false } }
```

- `tones` names tones (`default`, `emotional`, `focused`, `erotic`, `mean`,
  `drowsy`). An unknown name or an empty list refuses boot.
- A rule matches when its `tasks` filter matches **and** its `tones` filter
  matches. Order and merge are unchanged: declaration order, later wins.
- `ChatRequest` gains `tone: Option<String>`, routing only and never
  serialized, like `task`. A rule with `tones` matches only a call that
  carries a tone.
- The calls that carry a tone are `chat_companion` text replies: the 1:1
  turn and the group speaker (`drive_chat_burst_for`), and the proactive
  messages (`proactive.rs`: events, `/open`, life-choice replies). A reply
  with no tone drawn carries `default`, so the group speaker (which draws
  none) always carries `default`.
- Rules reach a call through the existing path (`apply_body_rules`), on both
  the stream and the one-shot path. A BYOK hop uses the rules it already
  uses.

## 4. Reply reasoning on the stream

```json
{"type":"reasoning","message_id":"01J…","content":"…"}
```

- Wherever a reply's stream loop reads `DeltaChunk.content`, it also reads
  `DeltaChunk.reasoning` and yields a `reasoning` frame carrying the
  `message_id` of the reply it belongs to. The frame comes before that
  reply's first `delta`. On the 1:1 and group stream it comes after the
  reply's `meta`, except on a turn whose output filter buffers the reply:
  there `meta` is sent once generation ends, so the reasoning comes first.
  On a proactive stream it may also come first, because `meta` waits for
  visible text there.
- Without `message_id`, the frame is the judge's or the director's, as it is
  today.
- Reasoning bypasses the output regex scrubber and the output filter's
  buffering. A filtered turn streams its reasoning live and buffers only the
  reply text.
- On a fallback, the new attempt's frames carry the new attempt's
  `message_id`, as its deltas do. No reset frame.
- Display only. Nothing is stored. The generation id already on the row
  leads to the provider's log.

## 5. Builder's calls

- `default` for an untoned reply, and the list of tone-carrying calls in §3.
- Storing no reply reasoning.
- The test set: rule matching (tone match, mismatch, no tone, AND with
  `tasks`), boot refusal for an unknown or empty `tones`, a wiremock 1:1
  turn whose wire body carries the tone rule's params, `reasoning` frames
  with `message_id` before the first `delta`, a proactive stream that yields
  them, and the committed example still loading.

## 6. Documentation

`model-config` (en/zh): the `tones` key and an example. `api-reference`
(en/zh): `message_id` on the `reasoning` frame and where the frame comes.
`examples/model_config.toml` and `examples/model_config.d/providers.toml`:
one commented per-tone rule. No migrating guide:
both changes are additive.
