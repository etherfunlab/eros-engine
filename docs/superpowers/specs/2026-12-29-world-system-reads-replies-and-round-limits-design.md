# World system: two reads, a reply that knows her, and limits on the rounds

Issues #832, #833, #834, #835, #836.

## 1. Intent

A client shows the world to the user as a page instead of injecting it into chat. People then
judge the world by what the page shows, and a deployment runs the world tasks at a high
reasoning effort because of it. That needs reads that do not exist, a reply that sounds like
the character, room for slow calls, and bounds on what is billed.

Not goals: injecting any of this into chat; raw axes, scores or verdicts on the wire; a daily
limit on the user's comments (the client has one, and the engine keeps no product limits).

A failure even if it works: a character telling the user something they never told her, or a
round billed for an owner who left.

## 2. Two read endpoints (#832)

| | Trade-off |
|---|---|
| **A. Two endpoints beside the roster** (chosen) | Each pages on its own. |
| B. Fold the first into the roster | One request fewer, but the roster has no page to carry events. |

Both: bearer auth, `user_id` equals the token's `sub` (`403` otherwise), `limit` 20 by default
and 50 at most, an opaque `cursor` (`400` when malformed) answered as `next_cursor`. Both are
empty for a user who is not enrolled and while `WORLD_DISABLED` is set. The
`*_PROMPT_DISABLED` flags do not matter to them.

**`GET /world/{user_id}/stories`**, with an optional `instance_id`:

- `personas`: `instance_id`, `story_digest`, `world_digest`, in the roster's order. Either
  digest is `null` when there is none.
- `events`, newest first: `id`, `instance_id`, `category`, `content`, `story_date`,
  `created_at`.

While `WORLD_STORIES_DISABLED` is set or the owner's stories are off, `story_digest` is `null`
and `events` is empty.

**`GET /world/{user_id}/meetings`**:

- `pairs` that have met: `a` and `b` (instance ids), `status`, `cold_war`, and `a_to_b` and
  `b_to_a` with the labels of `PhiliaSideView`.
- `meetings`, newest first: `id`, `a`, `b`, `content`, `at`, `status_changed`. A round's row
  with no `content` is left out.

`personas` and `pairs` are whole on every page. Archived personas are left out of both reads.

## 3. The town reply and comments (#833)

**The reply** (`world_reply`) also carries:

| Key | What |
|---|---|
| `you` | the author's `name`, `personality`, `backstory` and speaking style from her card |
| `you_and_user` | the status, the bond and chemistry labels and the cold war, in the words a world round uses for a pair; absent when there is no affinity |
| `you_now` | the label of her background event under way, when there is one |
| `shared_memories` | up to 3 of her own relationship memories with the user, recalled against the user's newest comment through the recall and the gates of a 1:1 reply |
| `limits` | the user's boundaries as a 1:1 reply reads them; absent when there are none |

Two rules follow them: she may use `shared_memories`, and does not claim to know anything else
about the user; and she keeps to `limits` without ever bringing them up, since the user may have
told another character. `shared_memories` comes from her own layer alone, so nothing told to another
character reaches her. When she has several sessions with the user, the relationship is that of
the most recently active 1:1 session. That session's last recorded `memory_scope` decides
whether memories are read, so a client that keeps them out of chat keeps them out here; with
none recorded they are left out. A failed memory recall leaves the key out; the reply goes
on. Her mood and the chat tones stay out: the town is written, not a live talk.

**The comment round** (`world_comment`) gets each character's speaking style beside
`personality`. No backstory: the round carries the whole roster.

## 4. Room for a slow director (#834)

| | Trade-off |
|---|---|
| **A. Run a claimed batch concurrently** (chosen) | The claim covers one job's two tries, and a slow job does not hold up its batch. Up to 13 director calls at once. |
| B. Claim one job at a time | One call at a time, but at ten minutes a call the queue falls behind. |
| C. Derive the claim window from the deadline | A crashed worker's jobs stay claimed for hours. |

- `run_round` and `run_stories_scan` run their claimed jobs concurrently. Batch sizes and the
  1800 s claim stay. The stories run in a loop of their own, so a slow world job does not hold
  them up. One job's failure releases only its own claim.
- The boot check counts one job: `timeout_secs × 2` must stay under 1800, so 899 is the largest
  accepted value for both directors. Defaults stay at 100.
- `world_comment` and `world_reply` get a default deadline of 300 s.
- The Deadlines section of `docs/model-config.md` gives the ceiling per task.

## 5. The length of a thread (#835)

- `thread_comments` on `[tasks.world_comment]` and `[tasks.world_reply]`: how many of a post's
  newest comments the model reads, in thread order. Default 20, `1..=100`, checked at boot.
  When older ones are left out, the thread carries how many (`earlier_comments`).
- The feed embeds a post's 20 newest comments, in thread order, and adds `comment_count`.
- `GET /world/town/{user_id}/posts/{post_id}/comments` reads the whole thread, newest first,
  with `limit` and `cursor` as in section 2; `404` for a post the user cannot see.

The limits are applied in SQL, so a long thread is not loaded to be cut.

## 6. An activity gate on the World Memories round (#836)

`active_window_hours` on `[tasks.world_director]`. Unset: no gate, as today.

- An owner is active when, inside the window, one of their sessions that is not archived was
  active or they commented in the town.
- An inactive owner is not claimed: no round, nothing billed, no failure counted. The first
  tick after they return runs one round; there is no catch-up. A changed worldview waits too.
- The town needs nothing of its own. Posts already scheduled still publish, and a comment round
  needs a new post or a user comment as today.
- The roster answers `world_advancing`: enrolled, the director running, and no gate or inside
  it.

## 7. Rollout

- No migration.
- On the wire one thing narrows: a post in the feed carries 20 comments, not all. A client that
  shows long threads reads the new route.
- Three PRs: sections 4 to 6, then 3, then 2. One documentation PR follows.
