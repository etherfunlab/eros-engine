# The User's Reaction in a Group, Claims Released on Stop, and `http` 1.5.0 — Design

- **Date:** 2026-12-28
- **Status:** Approved by the owner, 2026-12-28
- **Type:** Engine change, for v3.4.1. No migration. One route stops refusing
  group sessions; nothing else on the wire changes.
- **Owner:** enriquephl (sole dev)
- **Issues:** #823, #825, #821
- **Builds on:** `2026-10-05-message-reactions-design.md` (the user's reaction
  in 1:1), `2026-12-07-group-seven-members-and-group-chat-reaction-design.md`
  (members' reactions on the user's rows), `2026-08-20-async-chat-endpoint-design.md`
  and `2026-08-21-stream-on-queue-design.md` (the chat queue).

Three independent changes that ship together. Each is its own pull request.

## 1. The user reacts to a member's line (#823)

### Intent

In 1:1 the user can put an emoji on her message and she reads it on her next
turn. In a group the same routes answer `409 wrong_channel`, so a group thread
shows the members' reactions to the user and nothing the other way round.
*(Owner.)* The user can react to a member's line, and every member who speaks
next reads it.

### What exists

A member's line is a row of `engine.chat_messages` in the group session, with
`speaker_session_id`. The 1:1 columns `reaction` / `reacted_at` are on that row
and unused in a group. Both history routes already map those columns onto
`reaction` for every row whatever the channel. The only thing that refuses a
group is the guard in `routes/reaction.rs`, `assistant_row`.

### Design

- **Routes.** `PUT` / `DELETE /v2/comp/session/{session_id}/message/{message_id}/reaction`
  accept a group session. The `wrong_channel` guard goes. Everything else is the
  1:1 path: same checks in the same order, same allowlist
  (`GET /v2/comp/reactions`), same refusals (`403` not the caller's session,
  `404` no such message, `409` not an assistant row, `400` bad or disallowed
  emoji), same "re-sending the current emoji keeps `reacted_at`".
- **Storage.** `chat_messages.reaction` / `reacted_at` on the member's row. No
  new table, no migration.
- **History.** Nothing to add. An assistant row of a group carries `reaction`
  (the user's, singular: `{emoji, reacted_at}`); a user row of a group carries
  `reactions` (the members', plural). The two keys never appear on the same
  row.
- **Prompt.** Every member who speaks on the next turn reads the user's
  reaction in `[reactions]` *(owner)*:
  - the member whose line it is: `你说的「…」，对方回了 ❤️`, a picture row
    `你发的照片，对方回了 ❤️` — the 1:1 lines;
  - any other speaker: `小美说的「…」，对方回了 ❤️`, a picture row
    `小美发的照片，对方回了 ❤️`. A line whose speaker has no session or no name
    reads `UNKNOWN_SPEAKER`.

  The window is the one members' reactions already use: stamped after the
  newest user row sent before this turn's, at or before this turn's row,
  group-wide and not bounded by the history window.
  `GroupRepo::reactions_since_previous_user_row` returns both kinds in one
  list, oldest first, so the block keeps the order things happened in. The
  quote of a member's line is cut from the text as injected history shows it
  (`reaction_quote_source`), as in 1:1.

### My calls (the owner may overturn)

- The user cannot react to their own row: `409`, as in 1:1.
- A reaction never triggers a reply and never moves affinity, as in 1:1.
- No frame and no event on the user's bus; history is enough, as in 1:1.
- The director does not read it. Only speakers do, and only those who answer
  in text: a member the director gives a picture only reads no `[reactions]`,
  as with the members' reactions.
- A reaction set after the next turn's read is never read (the 1:1 window).
- A blank member row that is not a picture gives no line.

### Not done

- Reactions from the user on their own rows.
- A count or list of who reacted: there is one user, so one emoji per row.

## 2. Claims go back when the process is asked to stop (#825)

### Intent

Every `serve` instance runs the chat-queue worker. An instance that is stopped
while a claimed turn is generating leaves the claim until
`CHAT_QUEUE_GEN_TIMEOUT_SECS + CHAT_QUEUE_CLAIM_STALE_SECS` (600 s by default),
and the session's other async turns wait behind it. Nothing handles a stop
signal today: `main` awaits `axum::serve` and the process dies where it stands.

### Approaches

1. **Release on SIGTERM / SIGINT.** General: covers a platform stopping an idle
   instance and every deploy. An on-demand instance still claims, and a turn it
   was generating when stopped is generated again elsewhere.
2. **Keep the worker on some instances only**, from shared config compared
   against a per-instance platform variable. No generation is thrown away, but
   a deploy or a crash still strands a claim for 600 s, and the public repo
   grows a platform-shaped config surface.
3. Both.

*(Owner.)* The first.

### Design

- `serve` listens for SIGTERM and SIGINT. On either:
  1. the worker stops claiming;
  2. the turns this process's worker is driving are aborted, and the worker
     waits for those tasks to end;
  3. the claims of the drives the abort cut short go back to `pending` in one
     statement, with `last_error = 'released at shutdown'`. A claim is the
     queue row and the attempt it was claimed on: a row that is no longer
     `claimed`, or that went back and was claimed again on a later attempt, is
     not touched;
  4. the process exits.
- Abort comes before release so the stopped process cannot persist a reply
  after another instance has claimed the turn. A reply that was persisted
  before the abort is caught by the next claimer's replay guard
  (`turn_already_served`), which settles the turn without driving it.
- Another instance picks the turn up at its next wake: the tick
  (`CHAT_QUEUE_TICK_SECS`, 5 s by default) at the latest.
- The worker tracks its claims in process, one per drive task. A drive that
  ended on its own has settled its row; one that panicked is left to the stale
  window, as it is without a stop. No `claimed_by` column.

### My calls (the owner may overturn)

- The released claim keeps its attempt: `attempts` is not given back. A stop
  is not a failure of the turn, so a turn released on its last attempt is
  driven once more, and its next failure is terminal.
- Only worker-claimed turns are released. A turn claimed by its own handler (a
  1:1 stream turn, a group turn) is left as it is today: its user saw the
  connection die, it is a single-attempt turn, and it is reaped after the stale
  window.
- No graceful HTTP shutdown. In-flight requests are cut as they are today; the
  exit only waits for the abort and the one statement.
- With the worker disabled (`CHAT_QUEUE_DISABLED`, `CHAT_QUEUE_CONCURRENCY=0`)
  the signal just ends the process.
- A SIGKILL, a crash or a lost database connection at stop still falls back to
  the stale window. That path is unchanged.

## 3. `http` back to 1.5.0 (#821)

### Intent

`Cargo.lock` moved `http` from 1.5.0 to 1.6.0 in v3.4. From 1.6.0,
`HeaderValue::from_str` accepts printable ASCII only, so a provider header
value with a non-ASCII character, accepted through v3.3.2, makes `serve` exit
at boot.

### Approaches

1. **Pin the lockfile back to 1.5.0.** No code change; the image is built
   `--locked`, so it gets 1.5.0. Gives up the other fixes of 1.6.0, lasts until
   the lockfile is next updated, and does not reach a consumer of the published
   crates, who resolves `http` on their own.
2. **Build the value with `HeaderValue::from_bytes`** at the three call sites
   and stay on 1.6.0.

*(Owner.)* The first.

### Design

- `Cargo.lock`: `http` 1.6.0 → 1.5.0. Nothing in the tree requires 1.6.
- A test in `eros-engine-llm`'s `model_config` that a non-ASCII header value
  (`App³`) passes `check_header_pairs` and comes out of the header map with the
  same bytes. It fails the day the lockfile moves forward again, in CI and not
  at a deployment's boot. *(My call.)*

## 4. Shipping

- Three code pull requests into `dev`, in this order: §1, §2, §3. Each squash
  commit carries `Fixes #N`.
- One documentation pull request after them: `docs/group-chat.md`,
  `docs/api-reference.md` (the reaction routes and history), `docs/deploying.md`
  (stopping an instance), `docs/model-config.md` (header values may carry
  non-ASCII characters), each with its `.zh.md`.
- No migration and no migrating note: everything is additive.
- Then v3.4.1: release pull request, promote, tag, image, release notes,
  crates.

## 5. Left to the builder

- How the worker learns of the stop (a watch channel, a token) and how it holds
  its in-flight tasks.
- The shape of the store's rows for the two kinds of reaction in a group
  window.
- Test names and fixtures.
