# Migrating to v3.4: a burst of async messages is answered once

**Applies to:**
- callers of `POST /v2/comp/session/{session_id}/message/async`: several messages can now share one reply;
- clients that read the history routes: user rows carry a new `turn` field;
- anything of your own that reads `engine.chat_turn_queue`: a new `status` value and a new column.

A caller that only streams has nothing to change.

The other notes for this release: [groups of 64](v3-4-groups-of-64.md), [internet cafes and card 1.7.6](v3-4-internet-cafe-and-card-1-7-6.md), [the time of day in pictures](v3-4-picture-time-of-day.md), [the withheld picture](v3-4-withheld-picture.md), [the old judge contract removed](v3-4-legacy-judge-removed.md), [the migration baseline](v3-4-migration-baseline.md).

**Design:** [`2026-12-27-async-burst-merge-design.md`](../superpowers/specs/2026-12-27-async-burst-merge-design.md)

The rules are in the API reference: [the async route](../api-reference.md#post-v2compsessionsession_idmessageasync) and [`turn`](../api-reference.md#get-compchatsession_idhistorylimit20offset0).

## What changes without touching anything

- **One reply for a burst.** Before, every queued message got a reply of its own, the newest first and the oldest last. Now the plain text messages that arrive while a turn is being generated are answered together, by one reply whose `user_message_id` is the newest of them. The first message of a burst still starts at once. A message with an action, a picture, a quote or an outfit, or one that forces a picture, is answered on its own as before.
- **One turn of everything else too.** Such a burst is judged once, moves affinity once and makes one set of model calls, where each message did before.
- **A reply stands after its own message in what the models read.** Before, a reply stored after a newer message had arrived was left out of that newer turn's history, and she could answer the older message again.

Nothing in the request changes, and there is no switch.

## The steps

1. Run `migrate` before you start the new image, as for any release. `0110` lets `engine.chat_turn_queue.status` be `merged` and adds the nullable column `merged_into`, a reference to the row that drives the turn. No row is rewritten.
2. **If you wait for one reply per message, stop.** Match a reply by its `user_message_id`, and read a message as handled when its `turn.status` is anything but `pending`. With `merged_into` set, the reply is under that id.
3. **If you show her typing,** end it when no user row on the page is `pending`. That covers a turn she leaves unanswered on purpose (`ghosted`), which stores no reply.
4. **If you merged quick messages yourself** before sending them, you can send each at once instead.
5. **If you read the queue table,** treat a `merged` row as having the outcome of the row in `merged_into`.

## Mixed versions and rollback

An older instance running beside a new one never claims a merged row. If it picks up a turn that was released with messages merged into it, those messages reach that reply as plain history, and get no relationship-memory row of their own.

Going back to an earlier image needs no down migration. Do not run that image's `migrate`, which refuses a database ahead of it. An earlier image answers a repeated `client_msg_id` of a merged message with `already_queued` every time ([the baseline guide](v3-4-migration-baseline.md#rollback)).
