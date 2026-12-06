# Migrating to v2.10.3: groups of seven, and `chat_reaction` in a group

**Applies to:**
- deployments (one migration, a new table);
- clients that cap a group at three members, or that read a group's history;
- deployments with their own `group_director` or `chat_reaction` `filter_prompt`;
- crate users who read `MAX_GROUP_MEMBERS` or call `GroupRepo` directly.

A group holds up to seven personas; it held three. Where `[tasks.chat_reaction]` is on, every member seated for a group turn may tap an emoji onto the user's message, each rolling for herself, and the user's row carries them in a new history field, `reactions`. Migration `0096` creates the table they live in. No route, frame, request field or config key is added, and a deployment without `[tasks.chat_reaction]` gets the larger cap and nothing else.

**Design:** [`2026-12-07-group-seven-members-and-group-chat-reaction-design.md`](../superpowers/specs/2026-12-07-group-seven-members-and-group-chat-reaction-design.md)

The other note for this release is [`sex_together` without protection](v2-10-3-sex-together-protection.md).

The rules are in:
- [group chat](../group-chat.md), and its [reactions](../group-chat.md#reactions);
- [`[tasks.chat_reaction]`](../model-config.md#taskschat_reaction--she-reacts-to-the-users-message-opt-in), under "In a group";
- [the group routes](../api-reference.md#group-chat) and [history](../api-reference.md#get-compchatsession_idhistorylimit20offset0).

## What users will notice

- **A group takes seven personas.** The eighth is refused, as the fourth was.
- **With the director off, a full group is seven replies.** The rule fallback has not changed: with no director, or one that gave nothing usable, every seated member speaks, in join order.
- **With `[tasks.chat_reaction]` on, the members react to the user's message.** Each rolls for herself, whether or not she spoke, so one message can carry several emoji. Nothing in a group changes until the task is on.
- **They know what was tapped.** Every speaker of the next turn is told which message she and the others reacted to, and with what.

## Deployments

### Migration `0096` and deploy order

`0096` creates `engine.chat_message_reactions`: one row per member's reaction on a group message, with a foreign key to the message (`ON DELETE CASCADE`) and one to the member's session (`ON DELETE SET NULL`), a unique index on the pair and a partial index on the member. It scans nothing; adding the two foreign keys takes a brief lock on `engine.chat_messages` and `engine.chat_sessions`.

1. **Run `migrate`.** The previous image does not read the table, so it keeps working against the new schema.
2. **Start the new image.** Until `0096` runs, a new image answers `500` on the history routes of a group session, with the task on or off, because they read the table for every group page. A group turn still runs: it logs a warning and leaves `[reactions]` out, and each member's reaction fails with a warning. 1:1 sessions are unaffected.

### The cap

Nothing to configure: the cap is a constant. What grows with it:

- **One generation budget covers the turn.** The director and every speaker share `CHAT_QUEUE_GEN_TIMEOUT_SECS` (default 300), and speakers run one after another. Seven replies fit less easily than three; a deployment that runs large groups without a director should check the budget.
- **Post-processing scales with the seats.** A turn writes one relationship-memory row per seated member and makes 1 + 2N extraction calls for N speakers, as before.
- **The director's `[同框]` line lists the handles seated this turn**, joined by `/`: `m1/m2` for two seats, `m1/m2/m3/m4/m5` for five. It read `m1/m2/m3` whatever the group's size.

The shipped example director prompt (in `examples/model_config.toml` and `examples/model_config.d/group.toml`) changes two lines, which named three handles:

```
你是一个群聊的"导演"。群里有一位用户和几位 AI 角色（[成员] 里的 m1、m2…）。
```

```
- 发图的人可以用 with 带上一位同框成员（[成员] 里的 m1、m2…）；独自一人或不发图时写 null。
```

A deployment with its own director `filter_prompt` that names `m1/m2/m3` should make the same change: the engine's `[成员]` list carries every seat, but such a prompt still tells the director there are three.

### Reactions in a group

There is no group configuration. A deployment that already has `[tasks.chat_reaction]` gets it in groups on upgrade, on the same block, prompt and `probability`.

- **The rate.** Every seated member draws once against `probability`, so the count grows with the group: at `0.25` a group of seven averages 1.75 reactions a message, and most messages get at least one. Lowering `probability` thins it, for 1:1 and groups alike; there is no group key.
- **Cost.** One call per member that hit, off the reply path, after a turn at least one member answered.
- **The payload.** A group call reads the group's rows as `[最近对话]`, and gains `[群友的回复]`, the other members' lines of the turn. A member who did not speak has `（无）` as `[她的回复]`. The shipped example prompt gains two lines, after the line that names the sections:

  ```
  #群聊里还会有 [群友的回复]:别的角色这一轮说的话。
  #[她的回复] 是（无）,说明她这一轮没开口,表情就是她唯一的反应。
  ```

  A deployment with its own `chat_reaction` `filter_prompt` should add them; without them the model still receives the section and the `（无）`, but is told nothing about either.
- **Audit.** Each answered call is an `engine.llm_generations` row under the task name `chat_reaction`, with the group session's id.

## Clients

1. **Raise the cap.** `POST /v2/comp/group` takes one to seven `member_session_ids`, and `POST …/members` adds up to the seventh. `409 group_full` now means the group has seven.
2. **Read `reactions` on a group's user rows.** Both history routes (`GET /comp/chat/{session_id}/history` and the BFF's) return, on a user row of a group session that has any, `reactions`: an array of `{member_session_id, emoji, reacted_at}`, oldest first. The key is absent on a row without any, on every assistant row and on every 1:1 row.
   - `member_session_id` is the member's 1:1 session, the id a group line carries as `speaker_session_id`. It is omitted once that session is gone; the reaction stays, and a client can draw it without a name.
   - `reaction`, the 1:1 field, is unchanged, and a group row never carries it.
   - **No frame announces a reaction.** The task ends after the turn's `final` frame. A client reads history after the turn to draw them.
   - A group's `last_message` and `unread_count` do not count reactions.
3. **The user still cannot react in a group.** `PUT` and `DELETE …/reaction` answer `409` on a group session, as before.
4. Nothing else changes: the group routes, the frames and the other fields are as they were. `GET /v2/comp/reactions` is unchanged; it is the range a member picks from.

## Reading the database

`engine.chat_message_reactions` holds group reactions only: `message_id` (a `role = 'user'` row of a group session), `member_session_id` (the member's 1:1 session, null once that session is deleted), `emoji` and `reacted_at`. A 1:1 reaction stays in `engine.chat_messages.reaction` and `reacted_at`, and a group row never uses those two columns. A member reacts to a message at most once. Deleting a message deletes its reactions; an erasure, which keeps `chat_messages`, keeps them.

## Crate users

- **`eros-engine-core`**: `group::MAX_GROUP_MEMBERS` is `7`.
- **`eros-engine-store`**: new on `GroupRepo`: `add_reaction_if_live(group_session_id, message_id, member_session_id, emoji)`, the guarded write, `false` when nothing was written; `reactions_for(&message_ids)`, the reactions of a page of messages as `GroupReaction` rows; and `reactions_since_previous_user_row(group_session_id, user_message_id)`, the window a group turn reads, as `GroupReactedMessage` rows. Both structs are new.

## Rolling back

Take the `[tasks.chat_reaction]` block out, or blank its `filter_prompt`, and the members stop reacting, as in 1:1; the reactions already stored stay and keep reading back.

To go back to the previous image, redeploy it. On the previous image:

- **A group with more than three members keeps them.** The previous image seats every member a group has, so a group of seven still runs as seven. It refuses to add a member to a group that already has three or more, and its `[同框]` line names `m1/m2/m3` whatever the group's size.
- **Stored group reactions are not read.** History returns no `reactions`, and no speaker is told of them. The rows stay.
- Do not run the previous image's `migrate` step once `0096` is applied: it refuses a database with a migration it does not know. The table can be left in place.
