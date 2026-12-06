# Groups of seven, and `chat_reaction` in a group

## 1. Intent

Two changes to group chat.

- A group holds up to seven personas, eight people with the user. It held
  three.
- The members of a group may tap an emoji onto the user's message, as she
  does in a 1:1 chat (spec 2026-12-05-chat-reaction-design.md). Each member
  decides for herself, so one message can carry several reactions.

## 2. Goals, non-goals, anti-goals

Goals
- A deployment that has `[tasks.chat_reaction]` on gets it in groups with no
  new configuration.
- A client reads who reacted with what from the history routes.
- Every speaker knows on the next turn what she and the others tapped.

Non-goals
- The user's reaction on a member's line in a group. `PUT` and `DELETE
  …/reaction` still answer `409 wrong_channel` on a group session.
- A frame on the group stream. The task finishes after `final`.
- A cap on how many members speak in a turn, with or without the director.
- A group-only rate. One `probability` serves 1:1 and groups.
- The director does not read reactions. Nor do affinity, memory or insight
  extraction.

Anti-goals
- Moving her 1:1 reaction out of the two columns on the user's row.

## 3. Owner's rulings

- The cap is seven personas. Three was a conservative estimate of what the
  director model of the time could reason about in one turn. Director
  models have improved since, so the cap can be raised.
- The rule fallback stays as it is: with no director, or one that gave
  nothing usable, every seated member speaks, in join order.
- Each member rolls her own dice; a message can carry several reactions.
- Every seated member may react, whether or not she spoke in the turn.
- Each member that hits is one model call of her own, on the existing task
  block and prompt.
- The user's direction is not part of this.

Decided in the design, open to the owner:

- One `probability` for 1:1 and groups; no group key.
- Only a turn at least one member answered rolls.
- History carries a new `reactions` array on a group user row; the 1:1
  `reaction` field is untouched.
- Every speaker of the next turn reads the reactions in `[reactions]`.
- A reactor whose session is gone reads as 「某位群友」.
- A reaction lives and goes with its message, as the 1:1 columns do. An
  erasure keeps `chat_messages` and so keeps the reactions on them.
- A member's picture with no text reads 「（发了一张照片）」, the director
  transcript's wording.

## 4. The cap

`MAX_GROUP_MEMBERS` is `7`. Adding an eighth answers `409 group_full`, as a
fourth did. There is no migration: the cap lives in the constant and the add
path's count.

What named three handles names the seated ones:

- The director's `[同框]` line lists the handles seated this turn, joined by
  `/`: `m1/m2` for two seats, `m1/m2/m3/m4/m5` for five.
- The example director prompt (both example files) says `[成员]` 里的
  m1、m2…, in the two places it wrote `m1/m2/m3`.

Nothing else changes. Seats load as they do, the turn runs inside the one
`generation_timeout`, speakers run one after another, and a user line is
written to every seated member's relationship layer.

## 5. Reactions in a group: when

In `post_process::run_group`, joined with its other futures. `run_group`
runs only on a turn at least one member answered, so a turn nobody answered
gets no reaction.

- `[tasks.chat_reaction]` resolves (the block exists with a non-blank
  `filter_prompt`); otherwise nothing rolls.
- Every member seated for the turn rolls once: a uniform draw below the
  block's `probability`. The seats are the turn's snapshot, so a member
  kicked mid-turn may still react to it.
- Each hit is one call (§6). The calls run concurrently; one that fails
  takes nothing from the others.

A miss writes nothing and calls nothing.

At `probability = 0.25` a group of seven averages 1.75 reactions a message,
and most messages get at least one. That follows from each member rolling
for herself; a deployment lowers `probability` to thin it.

## 6. The call

One call per member that hit, as in 1:1: system message `filter_prompt`,
user message built by the engine, answer `{"emoji": "…"}`.

| Section | Body |
|---|---|
| `[角色人格]` | her block, as in 1:1 |
| `[最近对话]` | the group's rows before the user's, the eight newest, as the director's transcript words them: each line under its speaker's name, the user's under 「用户」 |
| `[对方这条消息]` | the user's text |
| `[她的回复]` | her messages of this turn joined by a newline, a picture with no text read as 「（发了一张照片）」 and any other message with no text left out; `（无）` when nothing is left |
| `[群友的回复]` | the other members' messages of this turn, in the order spoken, one `{name}：{text}` line each, read as `[她的回复]` reads hers; absent when nothing is left |
| `[可用表情]` | as in 1:1 |

The answer is handled as in 1:1: the same validation, an answer that came
back is definitive, the fallback chain is walked only on a transport failure
or a timeout, and every answered call is recorded under the task name
`chat_reaction` with the group session's id.

The example prompt gains two lines, after the line that names the sections:

```
群聊里还会有 [群友的回复]:别的角色这一轮说的话。
[她的回复] 是（无）,说明她这一轮没开口,表情就是她唯一的反应。
```

## 7. Storage

Migration `0096`:

```sql
CREATE TABLE engine.chat_message_reactions (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    message_id        uuid NOT NULL
                      REFERENCES engine.chat_messages(id) ON DELETE CASCADE,
    member_session_id uuid
                      REFERENCES engine.chat_sessions(id) ON DELETE SET NULL,
    emoji             text NOT NULL,
    reacted_at        timestamptz NOT NULL
);
CREATE UNIQUE INDEX chat_message_reactions_message_member_key
    ON engine.chat_message_reactions (message_id, member_session_id);
CREATE INDEX chat_message_reactions_member_idx
    ON engine.chat_message_reactions (member_session_id)
    WHERE member_session_id IS NOT NULL;
```

- A row is one member's reaction on one group message. It belongs to the
  message and goes with it.
- `member_session_id` is the member's 1:1 session, the id a group line
  carries as `speaker_session_id`. A reaction outlives that session as a
  line does: the column goes null and the reactor reads as 「某位群友」.
- The table holds group reactions only. A 1:1 row's reaction stays in
  `chat_messages.reaction` and `reacted_at`; a group row never uses those
  two columns.

The write is one insert per reaction:

- only onto a `role = 'user'` row of the group session;
- under the session-live guard on the group session, so an archived group or
  an erased user gets none;
- only while the member's own session is unarchived;
- `reacted_at = clock_timestamp()`, the time of the write, for the reason
  the 1:1 write has (spec 2026-12-05-chat-reaction-design.md §7);
- a second reaction by the same member on the same message is not written.

## 8. API

- History: a user row of a group session carries `reactions`, an array of
  `{ member_session_id, emoji, reacted_at }`, oldest first. The key is
  absent when the row has none, and on every row that is not a group user
  row. `member_session_id` follows the presence rule `speaker_session_id`
  has on a line whose session is gone.
- The `reaction` key is unchanged and stays a 1:1 field.
- `GET /v2/comp/reactions` is unchanged; it is the range a member picks
  from.
- A group's `last_message` and `unread_count` do not count reactions.

A client learns of the reactions by reading history after the turn.

## 9. What a speaker sees

A group speaker's request carries the `[reactions]` fragment. It lists the
reactions on the group's user rows in the 1:1 window: stamped after the
previous user row and at or before the current one. They land after the row
they are on, so each is read on the following turn, once, by every speaker
of that turn.

```
[reactions]
对方说的「我升职了…」，你回了 🎉
对方说的「我升职了…」，小美回了 ❤️
```

- Her own reads 「你回了」; another member's reads under that member's
  name; a reactor whose session is gone reads 「某位群友回了」.
- Oldest first by `reacted_at`. The quote is cut as the 1:1 fragment cuts
  it.

## 10. Approaches

Where a group reaction is stored:

1. **A table of group reactions.** Picked. Several members react to one
   row, and each reaction names its member with a foreign key.
2. A JSON array on the message row. The member ids in it could carry no
   foreign key.
3. One table for every reaction of hers, 1:1 included. It moves a fact that
   one row already carries and changes a field clients read.

How the model is asked:

1. **One call per member that hit.** Picked. It runs on the existing block
   and prompt, each member reads her own persona, and a failed call costs
   one emoji.
2. One call for every member that hit, answering an emoji per member. One
   round trip a turn, but it needs a second prompt, one failure silences
   everyone, and one model playing several members tends to pick the same
   emoji for all of them.

## 11. Left to the builder

- How `run_group` gets each seated member's persona and the turn's client
  id for the call.
- The group transcript read for `[最近对话]`.
- How the history routes read a page's reactions, and only for a group
  session.
- How the group speaker's request reads the window from the new table, and
  where the reactor's name comes from.
- Tests: the cap at seven and `group_full` at the eighth; the `[同框]` line
  for two and for seven seats; each member's own roll; the payload with and
  without her reply and with and without `[群友的回复]`; the insert's
  predicates and the one-per-member rule; the null reactor; the history
  field on a group user row and its absence elsewhere; the three line forms
  of the group `[reactions]`.

## 12. Sequencing

One code PR with this spec, the cap and migration `0096`. Docs (group chat,
API, configuration, the migration note: run the migration before the new
image) go in the release's docs PR. A web issue covers the cap of seven and
reading `reactions` on a group's user rows.
