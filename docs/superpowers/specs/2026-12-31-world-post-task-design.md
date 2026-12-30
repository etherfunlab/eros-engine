# World Town posts from a call of their own

## 1. Intent

A town post should read like someone sharing her day on a social feed. Today the World Memories
director writes the posts in the same output as the seed, the digests, the fragments and the
pairs, and several posts of one round tend to retell the same meeting. That the shared call
causes it is inferred, not shown: only a run with a real model, read by a person, can tell.

Three gaps go with it: the director is not told the time, nothing says which language the user
uses, and an empty shell of an output is stored as a round.

Not goals: per-character calls, a cadence of its own for posts, a digest or fragments in the
user's language, a scorer for how posts read.

A failure even if it works: a character writing about something the user told someone else.

## 2. Approaches

| | Trade-off |
|---|---|
| **A. One call per owner, after the round is saved** (chosen) | One more call per round. The characters' posts see each other, so they can differ. A failed call costs that round's posts and nothing else. |
| B. The same call, before the round is saved | Shares the transaction, but its time comes out of the round's 1800 s claim, and a slow call puts the round at risk. |
| C. One call per character | Up to 8 calls a round, and no character sees what another posts. |
| D. A sweeper of its own | A free cadence, for a claim column and a migration. |

## 3. `[tasks.world_post]`

Keys: `model` (or `model_preset`), `fallback`, `filter_prompt`, `temperature`,
`max_tokens`, `timeout_secs` (default 300), `structured_output` (default true) and the sampling
keys. No section: the director writes the posts, as before. A section whose `filter_prompt` is
blank refuses to boot, unless `WORLD_TOWN_DISABLED` is set.

With the section, a town owner's director call carries no posts rule and no `posts` schema.
Once its round is committed, one `world_post` call runs. An output that does not parse, or a
timeout, is tried once more on the next fallback model. A failure is a warning.

The payload:

| Key | What |
|---|---|
| `current_time`, `until` | section 4 |
| `user_language` | section 5, absent when unknown |
| `personas[]` | `instance_id`, `name`, `personality`, `speech_style`, `world` |
| `personas[].material` | `digest` and `script_fragments` of this round, `recent_life` and `current_background` as the director got them |
| `personas[].recent_posts` | the contents of her 5 newest posts, scheduled ones included |
| `relationships` | the roster's relations after the round, as the comment round carries them |
| `worldview` | the owner's custom text |

The user's memories and bio are not in it. Engine rules: use only the given ids; `material` is
source material, not something to retell; no two posts about the same event; do not repeat
`recent_posts`; never make up what the user did or said, and say nothing about the user that
`material` does not; the worldview sentence; the shape and the times of `posts`. An empty array
is a valid answer.

The posts are inserted only while the owner's town is on and the stored worldview hash is the
one the round stamped, so that a worldview changed meanwhile gets no post of the old era.

## 4. Time

- The director payload always carries `current_time`; with posts to write it also carries
  `until`, the end of the interval. Both are RFC 3339 in the user's timezone, the newest valid
  `user_timezone` on their 20 newest messages, else UTC.
- The interval runs from the `current_time` the writer was told, however long the calls took.
- `publish_at` without an offset is read as the user's local time.
- A time outside `[now, until]` moves by whole days to the first moment inside it with the same
  time of day. One that has none, cannot be read, or is another post's already is spread
  evenly over the interval with the others like it.

## 5. The user's language

The client's word first, the engine's reading by default:

1. **`user_language`**, an optional string beside `user_timezone` on the bodies that carry a
   user message: `/comp/chat/{session_id}/message/stream`,
   `/v2/comp/session/{session_id}/message/async` and
   `/v2/comp/group/{group_id}/message/stream`.
   A BCP 47 tag, `zh-Hant` or `pt-BR`. It is kept in the message's metadata as
   `user_language`; a value that is not a language, with a script and a region at
   most, is dropped, and the turn goes on. A chat prompt does not read it.
2. Without one on any of the user's 20 newest messages, the language the engine reads off
   their text, by a small detection crate. Chinese is told apart as Simplified or Traditional
   by the characters that differ. Messages that carry an action are left out of the reading,
   since a client writes their text. An unreliable reading counts as none.
3. With neither, the key is left out of the payload.

Only a tag or a language's name reaches a prompt. Sending sample messages to the model was
rejected: private chat could surface in a post.

`user_language` goes to whichever call writes the posts and to the comment round, each with a
rule. The reply is told to answer in the language of the user's comment, which it already reads.

A group send also records `user_timezone`, `user_country` and `user_region` on the message, as
a one-to-one turn does, so that an owner who only chats in groups has a clock here too.

## 6. An empty shell is a failure

- World Memories director: no persona of the roster with a digest or a fragment is an output
  that did not parse. It goes to the retry, then to `release_claim`.
- The same with personas but an empty `seed`: the previous seed stays.
- Story director: an `insight` with no field set is an output that did not parse. Today it
  overwrites the whole insight.

## 7. Rollout

No migration. On the wire there is one new optional request field, which an older engine
ignores. An older engine can share the database. The section
has to land with an engine that knows it.
