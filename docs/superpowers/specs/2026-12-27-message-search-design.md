# Search one user's messages across every persona

## 1. Intent

A user remembers that something was said but not who said it or when. One request finds it
in all of their conversations, and the client opens the conversation at that message.

Goals:

- Find Chinese text without a tokenizer missing it, and any other language the same way.
- Page through every hit, newest first.
- Give a client enough to open the hit with the existing history route.

Not goals: relevance ranking, fuzzy or semantic matching, matching traditional against
simplified characters, hit counts, grouping by conversation, searching memories, and an
operator search across users.

A failure even if it works: a hit from another user's conversation, or from one its owner
deleted.

## 2. Approaches

| | Trade-off |
|---|---|
| **A. Substring match over the user's own messages** (chosen) | No extension, index, migration or stored copy. Time grows with one user's message count. No ranking. |
| B. PGroonga full-text index | Tokenizes and ranks. The extension is missing from the `pgvector` image that CI uses, so CI and self-hosted deployments would need another image. |
| C. Tokenize in Rust, store a `tsvector` | No extension. A word cut the wrong way is never found, every message is stored twice, old rows need a backfill and a new dictionary needs a rebuild. |

`pg_trgm` does not help: a pattern needs three characters to use its index, and most
Chinese words have two.

A is fast enough because the search never leaves one user. In a production deployment the
median user has 5 messages, the 99th percentile 914 and the largest 12,836. Reading all of
the largest user's messages took about 40 ms with the data in cache, whether or not
anything matched. The request is therefore synchronous. An index is worth another look
when single users reach about a hundred thousand messages.

## 3. Request

`POST /v2/comp/user/{user_id}/messages/search`, bearer auth. `user_id` must equal the JWT
subject.

It is a POST so that the words a user searches for stay out of URLs, which proxies and
hosting platforms log.

| Field | |
|---|---|
| `q` | Required. Split into words on whitespace (the full-width space included) and control characters. |
| `session_id` | Optional. Only this conversation. |
| `channels` | Optional. Only conversations of these kinds: a list of one or more of `text`, `voice`, `group` and `activity` (a date). Absent: all four. With `session_id`, both apply. |
| `limit` | Default 20, clamped to 1..=50. |
| `before`, `before_id` | The `next` of the previous page. They come together. |

A message matches when it contains every word, in any order, ignoring case. `%`, `_` and
`\` in a word are matched literally. One-character words are allowed.

| Status | When |
|---|---|
| 400 | `q` has no word or is longer than 100 characters; `channels` is an empty list; half a cursor |
| 401 | missing or invalid bearer |
| 403 | `user_id` is not the caller; `session_id` belongs to someone else |
| 404 | `session_id` does not exist or was deleted |
| 422 | a malformed body, or a value in `channels` that is not one of the four |

## 4. What is searched

- Every conversation the user has not deleted, of the kinds in `channels`.
- `user` and `assistant` rows, on `content` as the history shows it. `system_error`
  notices are left out, and so is `pre_filter_content`, which the user never saw.

## 5. Response

```json
{
  "messages": [
    {
      "id": "…",
      "session_id": "…",
      "channel": "text",
      "instance_id": "…",
      "speaker_session_id": null,
      "role": "assistant",
      "content": "…",
      "sent_at": "2026-12-27T08:00:00Z"
    }
  ],
  "next": { "sent_at": "2026-12-27T08:00:00Z", "id": "…" }
}
```

- Order is `(sent_at, id)`, newest first.
- `channel` is the conversation's: `text`, `voice`, `group` or `activity` (a date).
- `instance_id` is the persona of the conversation. In a group it is the persona who
  spoke, and `null` on the user's own message.
- `speaker_session_id` is set only on a persona's message in a group, as in the history.
- `content` is the whole message. The client cuts and highlights it: messages are short,
  and only the client knows how much it has room for.
- `next` is present when the page is full, as in the memory list. The last page can
  therefore be empty.

To open a hit: `GET /bff/v1/comp/chat/{session_id}/history?around={id}`.

## 6. Where it goes

- `eros-engine-store`, `ChatRepo::search_messages`: one query from the user's sessions to
  their messages, through the existing `idx_chat_sessions_user` and
  `idx_chat_messages_session`. The words are escaped there and bound as
  `content ILIKE ALL($n)`.
- `eros-engine-server`, `routes/message_search.rs`: the DTOs, the checks of section 3 and
  the OpenAPI entry.
- `docs/api-reference.md` and its Chinese version, in a separate docs PR after the code.

The change only adds, so it needs no migration guide.

## 7. Tests

- Store: a two-character Chinese word inside a sentence; all words required; case;
  literal `%`, `_` and `\`; another user's and a deleted conversation left out; every
  channel found without a filter, and only the named ones with one or with several;
  `system_error` left out; `instance_id` in a group for both roles; pages that share one
  `sent_at` neither repeat nor skip a row.
- Route: each status in section 3, and `next` present on a full page and `null` on a
  short one.
