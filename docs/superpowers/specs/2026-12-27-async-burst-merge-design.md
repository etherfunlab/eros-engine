# Async turns: a burst is answered once, and a history row says how its turn stands

## 1. Intent

A client may send every plain 1:1 text turn through
`POST /v2/comp/session/{id}/message/async` and show the reply whole, the way a
messaging app does. Two things stand in the way:

- The queue answers the newest pending message first and then every older one.
  Three quick lines get three replies, the last of them to the first line. A
  person reads the three and answers once.
- A client cannot tell a turn that is still being generated from one she left
  unanswered. Both look like a user message with no reply under it, so a
  "typing" indicator has nothing to stop on.

## 2. Goals and non-goals

Goals:

- Plain text lines that pile up while a turn is being generated are answered by
  one reply, given with all of them in view.
- Each user row in the history says whether its turn is pending, answered,
  ghosted or failed, and which message it was merged into.
- No change for a client that sends one message at a time.

Not goals:

- An artificial delay before the first message of a burst. It starts at once.
- Groups, BYOK and BYOC on the async endpoint.
- Merging on the stream endpoint.
- Any change to how pictures are delivered.

It must not lose a line: a merged message reaches relationship memory, recall
and the memory scan like any other.

## 3. Approaches

| | Trade-off |
|---|---|
| **A. The engine merges when it claims a turn** (chosen) | Costs one migration and a transaction in the claim. Every client gets it, and nothing waits that did not already have to. |
| B. The client collects lines for a few seconds and sends one message | No engine work. Every message waits for the timer, each client builds it again, and lines sent during a long generation still pile up. |
| C. The engine waits a moment after each enqueue | Catches bursts that arrive before the first claim. Adds a delay to every turn. |

## 4. Merging

### 4.1 When

`claim_next` still claims the newest pending row of a session with no turn in
flight. In the same transaction it then folds the session's older pending rows
into that row, walking back from it and stopping at the first one that is not
foldable. If the claimed row itself is not foldable, nothing is folded.

Claims take a transaction-level advisory lock, so they run one at a time across
all workers. Two at once could each take a row of one session, neither seeing the
other's claim or fold.

A row is foldable when all of these hold:

- its `params` carry no `action`, `image_url`, `reply_to_message_id`, `outfit`
  or `byok`, and `image.force` is not true. An `image` object that only states
  style or aspect does not count: clients send it on ordinary text;
- its message has no reply yet and was not ghosted. A turn that timed out just
  after its reply was stored goes back to pending, and the replay guard closes
  it on its next claim.

A message with an action, a picture or a quote is therefore answered on its own,
in the queue's newest-first order as today.

The pending cap bounds a burst: the enqueue check counts pending and claimed
rows and also the rows merged into one of those, so merging frees no slot until
the turn is over.

The reply uses the claimed row's own parameters (tier, scopes, traits, locale).
It is attached to that row's message.

### 4.2 Storage

Migration `0110` on `engine.chat_turn_queue`:

- `status` also allows `merged`;
- `merged_into uuid NULL REFERENCES engine.chat_turn_queue(id) ON DELETE SET
  NULL`, with an index.

A merged row keeps its `params`. It has no outcome of its own: whatever happens
to the row it points at happened to it.

### 4.3 Failure and retry

- A released turn goes back to `pending` and its merged rows stay attached. Its
  next claim loads them again.
- If a newer message arrived meanwhile, that one is claimed and folds the
  released row; the rows merged into the released row are re-pointed at the new
  one. `merged_into` always names the row that drives the turn, never another
  merged row.
- A turn that fails for good gives one `system_error` notice, on the driving
  message.

### 4.4 Sending the same `client_msg_id` again

A merged message is resolved through its driving row, on both the async and the
stream endpoint: `already_queued` while that turn runs, `already_completed` when
it is done, `failed` when it failed. The stream endpoint replays the driving
turn's reply. A merged row whose driving row was deleted reads as completed.

## 5. What the turn reads

### 5.1 A burst is one user message

Everything a model reads treats the burst as one user message whose text is its
lines, oldest first, joined by newlines:

- The turn's own text (`PersistedUserMessage.content`, and the event built from
  it) is the joined text. The judge, the scene director, memory recall and the
  whole post-process take it from there.
- The transcript reads (`history_up_to` and the judge's transcript built on it)
  leave merged rows out and give the driving row the joined text, before the
  limit is applied. A burst takes one place in `history_rows`, now and on every
  later turn, and her last reply before it keeps its place. The emotional, erotic
  and drowsy replies, which read the driving row alone, get the whole burst the
  same way.
- The input filter rewrites the joined text. Its result, on the driving row,
  stands for the whole burst.
- The affinity judge's stretch leaves out the rows merged into the turn being
  judged, as they are already in its text. Everything else in the stretch stays,
  turns answered in between included.
- Conversation signals (hours since the user's last message, message count) skip
  the rows merged into the turn, so a burst after two days away still reads as
  two days away.

The stored rows are untouched, and the history routes serve every line.

### 5.2 A reply stands with the message it answers

While A is being generated, B and C arrive; A's reply is stored after C. A
window cut at C by time alone drops that reply, and she answers A again. So
`history_up_to` also takes the replies to user messages inside the window that
were stored after its anchor, and orders each reply right after the message it
answers. Replies to the anchor itself stay out, as do user messages newer than
the anchor and their replies. The anchor is still the last row. When turns do
not overlap the result is what it is today.

### 5.3 What is written

| | |
|---|---|
| Affinity, turn label, reaction | Once per turn. The label and the emoji go on the driving message. |
| Relationship memory | One row per line, as if each had been its own turn. |
| Memory scan | Counts one turn. For a new relationship the scan starts at the first line. |
| `read_at` | Stamped on the merged messages together with the driving one. |
| `product_qa` | The joined text is the question, and every line's row gets the channel. |

## 6. The history

Every response that lists history rows (both history routes and the BFF start
route) gives each `user` row that has a queue row, group sessions included:

```json
"turn": { "status": "pending", "merged_into": "<message id>" }
```

| `status` | Meaning |
|---|---|
| `pending` | Waiting or being generated |
| `answered` | The turn is over and she took it up |
| `ghosted` | The turn is over and she left it unanswered on purpose |
| `failed` | The turn is over with a `system_error` notice |

`merged_into` is omitted unless the message was merged; it names the message the
reply is attached to, and `status` is that turn's. The whole `turn` is omitted on
rows that never had a queue row: voice, image edits, assistant rows.

It is computed from the queue table and `ghost_decision` on read. Nothing is
stored for it.

## 7. Rollout

- Any client already on the async endpoint starts getting merged replies when
  the engine is deployed. No request changes.
- An engine from before `0110` running beside a new one never claims a merged
  row and answers a repeated `client_msg_id` of one with `already_queued`. If it
  picks up a released turn that has merged rows, its reply sees them as plain
  history, but they get no relationship-memory rows; the memory scan still reads
  them. Both end with the old machine.
- Rolling back to an earlier image needs no down migration, only that the image
  does not run its `migrate` step, which refuses a database ahead of it.

## 8. Tests

- Three plain lines behind a running turn give one reply, on the newest message;
  the other two are `merged`.
- An action, a picture, a quote, a named outfit and a forced picture each stop
  the walk, and as the newest row fold nothing.
- `image` with only a style does not stop it.
- A released turn keeps its merged rows; a newer message takes over both.
- A turn whose reply is already stored is not folded.
- Repeating a merged `client_msg_id` in each state, on both endpoints.
- A burst longer than `history_rows` keeps every line and her last reply, on the
  ordinary and the emotional path.
- A reply stored after the anchor stands after its own message; the anchor stays
  last; a newer turn and its reply stay out.
- Recall text, signals, stretch, memory rows, scan start and `read_at` for a
  burst, also one that folds across an answered turn.
- A burst routed to `product_qa`.
- The cap counts rows merged into an unfinished turn.
- `turn` on both history routes for each status, merged and not.

## 9. Left to the builder

The shape of the fold statement, and whether the merged lines are returned by
the claim or loaded by the worker.
