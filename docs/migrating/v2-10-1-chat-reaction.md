# Migrating to v2.10.1: `chat_reaction`, she reacts to the user's message

**Applies to:**
- deployments (one migration, a dropped constraint; one opt-in task, `[tasks.chat_reaction]`);
- clients that read chat history;
- deployments that read `engine.chat_messages.reaction`;
- crate users who call `ChatRepo` or `ModelConfig` directly.

Migration `0094` drops one check constraint of `engine.chat_messages`. No route, frame or request field is added. With `[tasks.chat_reaction]` configured, the history routes' `reaction` field, which a client already reads on her rows, also appears on a user row she reacted to. Until the task is configured nothing changes.
**Design:** [`2026-12-05-chat-reaction-design.md`](../superpowers/specs/2026-12-05-chat-reaction-design.md)

The other notes for this release are [the picture of an accepted `ask_wear`](v2-10-1-ask-wear-picture.md), [the video prompt composer](v2-10-1-video-prompt-compose.md) and [the half undress of an fkk event](v2-10-1-fkk-half-undress.md).

The rules are in:
- [`[tasks.chat_reaction]`](../model-config.md#taskschat_reaction--she-reacts-to-the-users-message-opt-in);
- [the reaction routes](../api-reference.md#put-v2compsessionsession_idmessagemessage_idreaction) and [history](../api-reference.md#get-compchatsession_idhistorylimit20offset0).

## What users will notice

- **Nothing, until the deployment turns the task on.**
- **With it on, she sometimes taps an emoji onto the message the user just sent**, after she has answered it. The deployment sets how often; a model picks the emoji, or none.
- **She knows she did.** Her next reply is told which message she reacted to and with what.

## Deployments

### Migration `0094` and deploy order

`0094` drops `chat_messages_reaction_assistant_only`, the check that a reaction sits on an assistant row. Nothing replaces it: a row's reaction is the other side's, the user's on her rows and hers on the user's, and each of the two writers names the role it writes. `chat_messages_reaction_pair` (the emoji and its time are both set or both null) stays. Dropping the constraint takes an `ACCESS EXCLUSIVE` lock on `engine.chat_messages` for the moment of the change and scans nothing.

1. **Run `migrate`.** The previous image writes reactions on assistant rows only, so it keeps working against the new schema.
2. **Start the new image.** Until `0094` runs, a new image with the task on fails each of her reactions on the constraint, with a warning and without failing the turn; everything else works.

### Turning it on

Configure `[tasks.chat_reaction]` with a `filter_prompt` of your own; there is no built-in prompt. The shipped example block is commented out in `examples/model_config.d/affinity.toml` and `examples/model_config.toml`.

- **`probability`** is the chance that a turn asks the model, `0.25` when absent. The engine rolls first and a miss costs nothing, so this number, not the model, sets the rate. A value outside `[0.0, 1.0]` refuses boot, with or without a `filter_prompt`.
- **The range she picks from** is `CHAT_REACTION_EMOJI`, the range users pick from. When it is set the payload lists it as `[可用表情]`, and an answer outside it is no reaction.
- **Reasoning.** The answer is one small JSON object. The example's provider body rule that turns reasoning off names no task, so it covers this one.
- **Cost.** At most one call per 1:1 chat turn she answered, on a hit only, off the reply path.

## Clients

A user row of the history routes (`GET /comp/chat/{session_id}/history` and the BFF's) carries `reaction: {emoji, reacted_at}` when she reacted, the object her rows carry for the user's reaction and under the same contract: the key is absent on a row without one.

- **No frame announces it.** The task ends after the turn's `final` frame. A client reads history after the turn to draw it.
- **The user cannot change it.** `PUT` and `DELETE …/reaction` still answer `409` on a user row.
- A client that draws `reaction` on every row it finds draws hers with no change; one that reads the key on assistant rows only shows nothing new until it reads user rows too.

## Reading the database

`engine.chat_messages.reaction` and `reacted_at` on a `role = 'user'` row are hers. A query that counted the users' reactions as every row with a `reaction` now needs `role = 'assistant'`. There is no audit table for the task: her reactions are the user rows that carry one, and its calls are the `engine.llm_generations` rows under the task name `chat_reaction`.

## The crates

- **`eros-engine-store`**: new `ChatRepo::set_character_reaction_if_live(session_id, message_id, emoji)`, the guarded write of her reaction; `false` when nothing was written. `ReactedMessage`, the row `ChatRepo::reactions_since_previous_user_row` returns, gains `role`, `is_action` and `has_image_url`; the rows now include hers, and the `content` of a user row is its effective text, the input filter's rewrite when it has one.
- **`eros-engine-llm`**: new `REACTION_TASK`, `DEFAULT_REACTION_PROBABILITY`, `ResolvedReaction`, `ModelConfig::reaction_enabled`, `resolve_reaction` and `validate_reaction`; the task block gains the key `probability`.

## Rolling back

Take the `[tasks.chat_reaction]` block out, or blank its `filter_prompt`, and she stops reacting; the reactions already stored stay and keep reading back.

The previous image reads every reaction in its window as the user's. Started while a reaction of hers is still unread by a turn, it tells her on that one turn, in `[reactions]`, that the user reacted to a message, quoting the user's own row. Turning the task off before the swap keeps that to the reactions written just before it. The previous image's history routes return her stored reactions as they are. Do not run the previous image's `migrate` step once `0094` is applied: it refuses a database with a migration it does not know. The constraint cannot be put back while a user row carries a reaction.
