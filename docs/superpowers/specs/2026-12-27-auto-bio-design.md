# Auto-bio: one short paragraph about the user

The engine keeps one short paragraph per user saying what kind of person they are. It is
written from what the engine already holds, the shared memories and the views, and it is
for readers that have never met the user: the world director, and a downstream service
that judges whether two people get on. Chat replies do not read it.

The two readers want it for different ends. One arranges what comes to the persona the
user is with, the love for whoever is in front of you (Eros); the other looks for the one
who is not there yet (Pothos, the longing for the absent, as the *Cratylus* has it).

## 1. How it is written

- **Whole, from the rows.** Each writing starts from the user's current rows. The model
  never sees the previous text, so nothing the user deleted can come back out of it.
- **Material.** The newest 60 shared memories and up to 40 views, the `high` ones before
  the `mid` ones, newest first in each.
  - Memories are held to `[tasks.embedding].recall_domains`, as the world director's are.
    Where that key is unset: `everyday`, `romance` and `other`.
  - Limits are left out (their readers get them verbatim), and so is everything private
    to one relationship: situation and health.
  - Views are held to `view_categories`, every category but `kink` by default. A bio is one
    paragraph, so a category in it reaches every reader of it.
- **Enough of it.** With fewer than `min_sources` pieces (default 8) there is no bio.
- The reply is `{"bio": "…"}`. A reply that is not that, is empty, was cut for length or
  runs past 1,500 characters is a failure, and nothing is stored.

## 2. When

A sweeper (`AUTO_BIO_TICK_SECS`, 300; `AUTO_BIO_BATCH`, 20; `AUTO_BIO_DISABLED`) looks at
each user with enough rows at most once a day. It makes a call only when the material or
the prompt changed since the bio was written. A user whose material fell below
`min_sources` loses the bio. A failed call waits for the next day like any other look.

**A delete by the user** of a shared memory or of a view clears the bio in the same
transaction and lifts the wait, so the next sweep writes a new one. It also takes the claim
of a run under way, whose text is then not stored.

## 3. Storage

Four columns on `engine.user_metadata` (migration `0111`): `bio`, `bio_sources` (the digest
of the material and prompt it was written from), `bio_changed_at` (when it was last written
or cleared), and `bio_tried_at` (the last look, which is also a run's claim). Erasing a user
deletes the row, and an erased user is never claimed.

## 4. Readers

- **World director.** The payload gains `user_bio`, and a rule: choose by it what would
  speak to this user, never repeat it, never let a persona know from it what the user has
  not told her, never make up what the user did or said. Without a bio, or without
  `[tasks.auto_bio]`, the payload is what it was.
- **`GET /svc/v1/bios/changes`**, under the views secret, since a bio is drawn from views.
  Rows `{user_id, bio, changed_at}` in `(changed_at, user_id)` order; `bio: null` is a
  cleared one, to be dropped by a mirror. Erased users come on `/svc/v1/views/deletions`.

## 5. Configuration

`[tasks.auto_bio]`, opt-in. A present section needs a `filter_prompt`. `min_sources`,
`view_categories` and `only_users` are optional. Views count only where
`[tasks.view_extraction]` is set, which is what gives a view its level.

## 6. Approaches

- **One paragraph rewritten whole (chosen).** Cheap to read, and a delete is honoured by
  construction. It costs a full read of the material on each writing.
- **Entries added and revised one by one.** Keeps sources per sentence, but with a lot of
  material models copy entries rather than rewrite them, and the list becomes a second
  memory store.
- **Written only when a reader asks.** No unread bios, but the reader waits on a model call
  and there is nothing to look at before the readers exist.

## 7. Left out

- The chat prompt. If it is to read the bio, it will be by chance and behind an intimacy
  gate, after the texts have been looked at for a while.
- An owner-facing route. The rows a bio is written from are already listed and deletable.
