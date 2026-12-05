# `chat_reaction`: she reacts to the user's message with an emoji

## 1. Intent

A user can already tap an emoji onto one of her messages. This adds the other
direction: after a chat turn, she may tap one onto the user's message. It is a
post-process task like the affinity judge: it runs after the reply, off the
reply path, and never delays or fails a turn.

The engine decides how often; a model decides which emoji, or none.

## 2. Goals, non-goals, anti-goals

Goals
- A deployment turns it on with one task block and sets how often she reacts.
- Her reaction is stored on the user's row and read back through the history
  routes with the field a client already knows.
- She knows on the next turn that she reacted.

Non-goals
- No reaction in group chats, on voice turns, on a ghost turn, or on the
  image-edit endpoint's turn.
- No frame on the chat stream. The task finishes after `final`.
- No route for the user to set or clear her reaction.
- Her reaction does not move affinity and is not read by the affinity judge,
  the PDE judge, memory or insight extraction.

Anti-goals
- A reaction on most messages. The dice, not the model, sets the rate.

## 3. Owner's rulings

- The engine rolls first; the model is called only on a hit and answers with
  one emoji or none.
- It is a post-process task alongside affinity.
- The engine stores her reaction on the user's message. The user's reaction on
  her messages stays as it is.
- She reacts only on a turn she answers. A ghost turn stays silent.

## 4. Configuration

```toml
[tasks.chat_reaction]
model         = "deepseek/deepseek-v4-flash-0731"
fallback      = ["google/gemini-3.1-flash-lite"]
retry_depth   = 1
temperature   = 0.7
max_tokens    = 40
probability   = 0.25
filter_prompt = """…"""
```

- Off unless the block exists with a non-blank `filter_prompt`, as
  `pde_wardrobe` and `pde_scene` are.
- `probability` is a new task key, read on this block only: the chance in
  `[0.0, 1.0]` that a turn calls the model. Absent ⇒ `0.25`. A value outside
  the range refuses boot.
- The example's provider body rule that turns reasoning off names no task
  and already covers this one.

The example prompt (Chinese, in `examples/`):

```
你在替角色决定:要不要给对方刚发的这条消息按一个表情。
读 [角色人格]、[最近对话]、[对方这条消息] 和 [她的回复],按她的性格和这段对话的气氛选。
只输出 JSON:{"emoji":"…"}。
  emoji 是恰好一个表情符号;有 [可用表情] 时只能从里面选。
  这条消息不值得按、或者她的回复已经把意思说尽了,就输出 {"emoji":""}。
不要输出 JSON 以外的任何内容。
```

## 5. When it runs

In `post_process::run_with`, joined with the other futures, on a turn that
meets all of:

- the turn is a 1:1 chat turn (the stream and async-queue paths); the
  image-edit endpoint's turn does not run it;
- the event is a user message whose row has `role = 'user'` and no channel;
- the dice hit: a uniform draw below `probability`.

A turn she does not answer gets no reaction. A ghost turn never reaches
post-process, and a turn whose reply resolved empty and has no picture is
skipped here. A date's turns qualify.

A miss writes nothing and calls nothing.

## 6. The call

System message: `filter_prompt`. User message, sections in this order:

| Section | Body |
|---|---|
| `[角色人格]` | the block the PDE judge reads under that name: her name, gender, age, MBTI, speech style, verbal tics and tip personality |
| `[最近对话]` | the judge's transcript: the eight rows before the driving one |
| `[对方这条消息]` | the user's line as the scene secretary reads it: the text with its action marker, the description of a picture the user sent in front when the turn made one |
| `[她的回复]` | the turn's messages joined by a newline; the picture's caption on a picture-only turn |
| `[可用表情]` | the `CHAT_REACTION_EMOJI` bases in order, space-separated; absent when the deployment allows every emoji |

A turn whose `[对方这条消息]` would be blank calls nothing: there is nothing
for her to react to.

The answer is JSON `{"emoji": "…"}`.

- The emoji goes through the same validation as a user's: exactly one
  standard emoji, within `CHAT_REACTION_EMOJI` when set, stored fully
  qualified.
- A blank emoji, an emoji that fails validation, or an answer that does not
  parse is "no reaction". It is definitive: the fallback chain is walked only
  on a transport failure, as the input filter's is.
- Every call that returned is recorded through `record_generation` under the
  task name `chat_reaction`, with the turn's OpenRouter client id as the other
  post-process calls use it.

There is no audit table. Her reactions are the user rows that carry one; the
calls are the generation rows of the task.

## 7. Storage

Migration `0094`: drop `chat_messages_reaction_assistant_only`. Nothing
replaces it; the two writers each name the role they write.

A row's reaction is the other side's: on an assistant row the user's, on a
user row hers. `chat_messages_reaction_pair` stays.

The write:

```sql
UPDATE engine.chat_messages
SET reaction = $2, reacted_at = clock_timestamp()
WHERE id = $1 AND role = 'user' AND reaction IS NULL
```

`reacted_at` is the time of the write, not of the transaction's start. The
write waits on the session's lock, and a reaction dated before a message the
user sent during that wait would fall outside every later turn's window (§9).

It runs under the session-live guard the other post-process writes use, so an
archived session or an erased user gets none.

## 8. API

- History (`ChatHistoryEntry`, `BffHistoryEntry`): a user row carries
  `reaction: { emoji, reacted_at }` when she reacted, under the same
  key-presence contract as on assistant rows.
- `PUT` and `DELETE …/reaction` are unchanged and still answer 409 on a user
  row.
- `GET /v2/comp/reactions` is unchanged; it is also the range she picks from.

A client learns of her reaction by reading history after the turn.

## 9. What she sees

The `[reactions]` fragment of the next user-driven text turn lists her own
reactions with the user's, oldest first by `reacted_at`:

```
[reactions]
你说的「今晚想吃什么…」，对方回了 ❤️
对方说的「我升职了…」，你回了 🎉
```

- The window is the existing one: reactions stamped after the previous user
  row and at or before the current one. Her reaction lands after the row it
  is on, so it is read on the following turn, once.
- The quote of a user row is its effective text, cut as an assistant quote
  is. A row with no text reads 「对方发的图片，你回了 {emoji}」 when it
  carries a picture and 「对方的动作，你回了 {emoji}」 when it carries only
  an action.

## 10. Approaches

How often she reacts:

1. **The engine rolls, the model picks.** Picked. The rate is a number in the
   config, and a missed roll costs nothing.
2. Call the model every turn and let it decide. One more call per turn, and
   models react more often than people do.
3. React only on turns she does not reply to. Narrow: no reaction ever sits
   beside a reply.

Where it is stored:

1. **The two existing columns, on the user's row.** Picked. One fact, one
   place, and the history field is the one clients already read.
2. A table of her reactions. A second home for a fact the row can carry.

## 11. Left to the builder

- How `run_with` learns the turn is a chat turn and not the image-edit
  endpoint's, and how it gets the sent picture's description on a date, where
  no secretary turn carries it.
- The parse of the model's answer, on the lenient JSON helpers the judges
  use.
- Which `examples/model_config.d` file holds the block; the single-file
  example mirrors it.
- Tests: the dice gate, the payload's sections, the validation of the answer
  against the allowlist, the write's `role` and `IS NULL` predicates, the
  history field on a user row, both line forms of `[reactions]`.

## 12. Sequencing

One code PR with this spec and migration `0094`. Docs (API, configuration,
the 2.10.1 migration note: run the migration before the new image) go in the
release's docs PR. A web issue covers reading the field after a turn.
