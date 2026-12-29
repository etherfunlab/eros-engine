# Bring your own character (BYOC)

[English](byoc.md) · [中文](byoc.zh.md)

A downstream can let its end users bring a character the engine never stores.
The downstream keeps the card, wherever it keeps its cards. The engine keeps
the instance, everything the conversation produces, and one key per instance.
Each request that needs the character carries the whole card sealed under that
key; the engine opens it for that request and keeps none of it.

An imported card always starts a new character: a new instance with no history
from any other instance. The engine does not know where a card came from.

Design: [BYOC design](superpowers/specs/2026-10-16-byoc-design.md). Card
format: [Eros character card v2.0](eros-character/eros-character-v2.0.md).

## Turning it on

| Env var | Meaning |
|---|---|
| `BYOC_CALLER_SECRET` | Turns BYOC on. At least 32 bytes; a shorter value refuses boot. Unset or blank ⇒ BYOC is off: the two key routes and every card route request carrying `character` get `403 byoc_forbidden`, unless a [master secret](deploying.md#operational-notes) is set. |

The engine authenticates end users by their own bearer token, so an end user
can call the engine directly. The key routes and any request that carries
`character` are honoured only with `X-Byoc-Caller-Secret: <BYOC_CALLER_SECRET>`,
compared in constant time. Keep the secret on the downstream's server and add
the header there; never send it to a client. On the key routes and on a card
route request that carries `character`, admission runs before any check of the
request's fields, so a missing or wrong secret is `403 byoc_forbidden`
whatever else is wrong with the body's fields. A missing bearer token or a
body that fails to deserialize is rejected before admission.

## What BYOC covers

Routes that take a card, on a BYOC instance:

- `POST /comp/chat/{session_id}/message/stream` — the whole turn: the reply
  prompt, the PDE judge, the turn's `image_request` (the card's `appearance`),
  tips (`tip_personality`), preset items and the post-turn affinity evaluation.
  BYOK combines with it: the card supplies the character, the `byok` block the
  reply model (see [byok.md](byok.md)). Keep the card's `appearance` to face,
  hair, body and build: an outfit written there is sent to the image model on
  every picture, and clothes belong in `clothing` and `wardrobe`, which the
  [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
  reads.
- `POST /persona/{instance_id}/image/compose` — the composer's persona input.
- `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit` — the
  edit's persona input.

Routes that work on a BYOC instance with no card and no caller secret, because
they read only rows the engine owns: `POST /comp/chat/start` with an
`instance_id`, history, session lists, read receipts, reactions, session
effects, `GET …/image-request`, the video prompt routes, items, archive, and the
user's [memories](memory-layers.md) and [views](insights.md), which are keyed by the user.
They keep working if the secret is later unset.
`GET /v2/comp/instance/{instance_id}/items` lists the instance's own rows only;
the preset `possessions` and `wardrobe` live in the card, which the downstream
already holds. `POST` and `DELETE` on items are unchanged.

Routes that refuse a BYOC instance with `400 byoc_unsupported` before writing
anything; the message names the route:

- `POST /v2/comp/session/{session_id}/message/async` — its turn is generated
  later by a worker, which never holds the card. The route answers
  `400 invalid_payload` to any request carrying `character`.
- `POST /v2/comp/session/{session_id}/open`
- `POST /comp/voice/{session_id}/turn/stream`
- `POST /v2/comp/session/{session_id}/events` (life events)
- `POST /v2/comp/session/{session_id}/life-choices/{choice_id}` (the answer to one of her life choices; a BYOC session never triggers one)
- A `date` action on the stream route ([a date](activities.md)): the rest of the stream turn works, but a BYOC instance is never asked out.
- Group chat: creating a group with a BYOC member, or adding one.

World Memories, World Town and World Stories never include a BYOC instance.

### What a client sees

A BYOC instance has no genome, so two response fields have nothing to say:

- `persona_name` on `POST /comp/chat/start` and `POST /bff/v1/comp/chat/start`
  is `null`. The name lives in the card.
- `genome_id` on each item of `GET /bff/v1/comp/affinities/{user_id}` is
  `null`. Every item carries `instance_id`, so a client can key a relationship
  of either kind on it.

## Creating an instance

Two calls, both with the user's bearer token and the caller secret. The first
returns a key; the second turns it into an instance once the downstream has
stored the key.

```bash
curl -X POST -H "Authorization: Bearer $JWT" \
  -H "X-Byoc-Caller-Secret: $BYOC_CALLER_SECRET" \
  http://localhost:8080/v2/comp/byoc/init
```

```json
{ "key": "<base64url, 32 bytes>", "ticket": "<base64url, 32 bytes>" }
```

Init writes nothing. Store `key`, then create:

```bash
curl -X POST -H "Authorization: Bearer $JWT" \
  -H "X-Byoc-Caller-Secret: $BYOC_CALLER_SECRET" \
  -H "Content-Type: application/json" \
  -d '{"key":"<key>","ticket":"<ticket>"}' \
  http://localhost:8080/v2/comp/byoc/create
```

```json
{ "instance_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c" }
```

- The ticket is `HMAC-SHA256(BYOC_CALLER_SECRET, "eros-byoc-init-v1" ‖ user_id ‖ key)`
  for the bearer's user, where `user_id` enters the HMAC as its 16 raw bytes.
  Create recomputes it, so a key the engine did not issue to this user cannot
  make an instance: `403 byoc_forbidden`.
- `key` and `ticket` are base64url without padding; padding is accepted on
  input. Anything that is not 32 bytes after decoding is `400 invalid_payload`.
- Create is idempotent per key. Resending the same `key` and `ticket` returns
  the same `instance_id`, so a downstream that lost the response resends
  safely. Re-creating an archived BYOC instance reactivates it and returns the
  same id, so a stored key keeps working after an archive.
- One user may hold any number of BYOC instances.
- The engine never shows the key again, and v1 has no rotation or recovery. A
  downstream that loses a key can no longer use that instance's card routes;
  it creates a new instance, which is a new character with no history.

After create, open sessions with `POST /comp/chat/start` and the new
`instance_id`, as for any explicit instance.

## Sealing a card

The plaintext is the UTF-8 JSON of an
[Eros character card v2.0](eros-character/eros-character-v2.0.md), at most 64 KiB. Third-party
formats are converted by the downstream before sealing. A card's
[phases](eros-character/eros-character-v2.0.md#phases) travel in it and are read on
every turn, as the rest of the card is.

```
character = base64url( nonce[12] ‖ AES-256-GCM(key, nonce, plaintext) ‖ tag[16] )
```

- `key` is the 32 bytes from init.
- No associated data. A fresh random nonce for every seal.
- Encode without padding; the engine accepts padding on input.
- The sealed string is at most 96 KiB and at least 28 bytes once decoded.

WebCrypto's AES-GCM returns the ciphertext with the 16-byte tag appended, which
is the layout above:

```js
const key = await crypto.subtle.importKey("raw", fromB64url(keyB64), "AES-GCM", false, ["encrypt"]);
const nonce = crypto.getRandomValues(new Uint8Array(12));
const ct = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv: nonce }, key,
  new TextEncoder().encode(JSON.stringify(card))));          // ciphertext ‖ 16-byte tag
const character = toB64url(new Uint8Array([...nonce, ...ct]));
```

`fromB64url` and `toB64url` are base64url codecs; any implementation works.

Send the result as `character` on a card route, with the caller secret:

```bash
curl -N -X POST \
  -H "Authorization: Bearer $JWT" \
  -H "X-Byoc-Caller-Secret: $BYOC_CALLER_SECRET" \
  -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{"content":"hi","client_msg_id":"01J3333333333333333333333A","character":"<sealed card>"}' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

Every request that needs the character carries it. The key is the card's only
identity: whatever opens under the instance's key is that instance's character
for that request, and the engine never compares a card with an earlier one.
Changing the card between requests is the downstream's business; the memories,
views and affinity built under the earlier card carry over unchanged.

A card is checked after the session and its instance are resolved and
ownership is confirmed, and before any row is written:

| Case | Result |
|---|---|
| BYOC instance, `character` absent | `400 invalid_payload` |
| genome instance, `character` present | `400 invalid_payload` |
| `character` not base64url, shorter than 28 bytes decoded, or longer than 96 KiB | `400 invalid_payload` |
| plaintext longer than 64 KiB | `400 invalid_payload` |
| authentication tag fails (wrong key, altered bytes) | `403 byoc_card_rejected` |
| plaintext not a valid card | `400 invalid_payload`, saying which rule failed |

## Errors

Every BYOC refusal carries the coded body `{code, message, user_message}`, on
any route. No error response quotes the sealed string, the key or any part of
the card.

| Status | Code | When |
|---|---|---|
| 403 | `byoc_forbidden` | BYOC is off; the caller secret header is missing or wrong (the key routes, or a request carrying `character`); create with a key and ticket the engine did not issue to this user |
| 403 | `byoc_card_rejected` | the card does not open under the instance's key |
| 400 | `invalid_payload` | create: `key` or `ticket` is not 32 bytes of base64url; a card route: `character` missing, unexpected, malformed or not a valid card (table above); the async route: any `character` |
| 400 | `byoc_unsupported` | a route listed above as refusing a BYOC instance |

A stream turn on a BYOC instance that a deploy interrupts cannot be driven
again: the card died with the process, and the deployment has no character to
fall back to. Its queue row goes `failed` with `last_error = 'byoc_unavailable'`
and the usual `system_error` row is written. Resend with a fresh
`client_msg_id` and the card.

## What is stored

No row the engine reads back to drive a request holds any part of the card:
not `chat_messages`, `chat_turn_queue` (`params` and `last_error` included),
`persona_instances`, `persona_instance_items` or `chat_scene_state` (below).
The engine also reads back the image audit rows, for fields that are not the
card's (below), with the
[wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
on or off. The card exists only in the
memory of the request that carries it, including the work that runs after the
reply in the same process. Per instance the engine stores the 32-byte key and
nothing else of the character.

- What the conversation produces is stored as on any turn, even where it quotes
  the card: reply text, memories, views, PDE verdicts, affinity.
- Audit tables and logs record a BYOC request as they record any other. Apart
  from the image audit fields below, they are backups the engine never reads
  back to drive generation.
  - The prompt log (`PROMPT_LOG_DIR`, off unless set) writes a BYOC turn's full
    entry, the card included.
  - `engine.chat_images_events` keeps the final image prompt in
    `composed_prompt` — the style preset, the card's `appearance` verbatim and
    the composer's subject — and `appearance` again in its `inputs` snapshot,
    for the stream, compose and image-edit routes. When the wardrobe steward
    was called for a picture, the row also keeps the card's `clothing` brief,
    the wardrobe list, the `lucky_color`, the `fear_cold`, `fear_heat`,
    `decorum` and `underwear` keys it sent, and the clothing lines of the
    worlds her `setting` names, as `inputs.wardrobe.brief`,
    `inputs.wardrobe.items`, `inputs.wardrobe.lucky_color`,
    `inputs.wardrobe.fear_cold`, `inputs.wardrobe.fear_heat`,
    `inputs.wardrobe.decorum`, `inputs.wardrobe.underwear` and
    `inputs.wardrobe.world_rules`.
  - `engine.chat_scene_events` keeps, in each row's `payload.role`, the card's
    name, gender, age and world setting, as the
    [scene director](model-config.md#taskspde_scene--the-scene-director-opt-in)
    and the scene secretary were shown them.
- The engine reads back from `engine.chat_images_events` a picture's clothing
  slot, its source, the outfit style an `ask_wear` named and its time, for the
  `topless` line of an accepted `ask_wear` (its lower half comes from her last
  picture) and what a wet together event or sunbathing keeps on her; these are the engine's own output or the
  caller's input, and no field of the card is read back. The
  [video prompt job](model-config.md#taskschat_video_prompt_compose--video-prompt-composer-opt-in)
  reads back two more, the picture's `inputs.current_state` and
  `inputs.intimacy`, which are the engine's own text as well; its own table,
  `engine.chat_video_events`, keeps those two, her words with the picture, the
  caption, the user's request and the composer's subject, and no field of the
  card. No other audit field feeds generation.
  `GET …/image-request` reads `chat_images_events` only to hand a stored prompt
  back to its caller verbatim. A feature that wants a character's `appearance`
  to drive generation takes it from the request's card, never from this table.
- `engine.chat_scene_events` is never read back. Her place and her last
  outfit are kept in `engine.chat_scene_state`, one row per instance, for a
  BYOC instance as for any other: the place is the scene director's or the
  scene secretary's answer, the outfit a picture's clothing slot, its source
  and the style an `ask_wear` named, each with its time. They are the engine's
  own output or the caller's input, and no field of the card is stored there.
  They feed both scene tasks' `[上次所在]`, the reply prompt's `刚才所在`
  line, the composer's `[刚才所在]`, the wardrobe steward's `[上次穿着]` and
  the outfit later replies carry.

## Security

- Init relies on TLS alone. The key travels in its response; the card's
  encryption protects the cards sent after create, not the key's delivery.
- The caller secret never leaves the downstream's server. It is the only thing
  that lets a request carry a card, so an end user who calls the engine
  directly cannot.
- The key is stored as is. A reader of the database finds keys, and of the
  cards only what the image audit keeps: the `appearance`, and, for a picture
  the wardrobe steward was called for, the `clothing` brief, the wardrobe
  list, the `lucky_color`, `fear_cold`, `fear_heat`, `decorum` and `underwear`, and the clothing lines of her worlds; and what the scene rows keep: the name, gender, age and world setting.
- A BYOC turn sends the whole reply prompt, the card included, to the model
  provider, as it does for any persona.
- Where cards come from, who may bring one and what content is acceptable are
  the downstream's decisions.
