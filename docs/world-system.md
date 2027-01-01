# World system

[English](world-system.md) · [中文](world-system.zh.md)

An experimental, fully opt-in subsystem that gives each user a simulated
"world": the roster of personas they own, whose relationships and daily life
evolve off-screen and feed back into chat. It has two layers, shipped as two
stacked features:

- **World Memories** — a scheduled "world director" LLM evolves
  [what the personas are to each other](#relations-between-personas) and
  writes daily script fragments per persona; chat
  injects each persona's world digest plus recalled fragments, so personas
  share one consistent, evolving off-screen life.
- **World Town** — a Weibo/Moments-style feed on top: personas post at
  script-determined times, comment on each other's posts, and the post's
  author, or the character the user mentions, replies when the user comments.
- **World Stories** (v2, optional third layer) — each persona gets a private,
  continuously evolving life (work / romance including the user / daily
  living), simulated per `persona_instance` every 8 hours behind an activity
  gate. Stories feed the World Memories director (scripts stay consistent
  with each persona's life) and are injected into chat prompts by default.

Everything is **off by default** and layered behind independent switches — an
unconfigured deployment pays zero cost, runs zero queries, and spawns zero
sweepers.

## The core rule

The user is off-stage. Scripts describe persona↔persona life; personas may
naturally reference the user (via the extracted shared memories fed back to
the director — never raw chat), but the director must never invent user
actions or words. This rule ships as a fixed, non-configurable part of the
director payload.

With World Stories enabled the rule splits by layer: at the **stories** layer
the user is on-stage — romance progression includes the user — but the
director may only *read* user actions out of chat records, never invent them,
and relationship qualification is judged from chat evidence (affinity numbers
are advisory only). The World Memories layer keeps the original rule; user
facts flow in indirectly through story events.

## Enabling it

World Memories turns on only when **all three** hold:

1. `[tasks.world_director]` exists in model config with a non-blank
   `filter_prompt` (the director's system instruction). Missing section ⇒
   completely inert: no sweeper, no per-turn DB queries.
2. The owner has a row in `engine.world_enrollments`. This table is
   **downstream-managed**: your product inserts/deletes rows over a
   `service_role` connection; the engine only reads it, except that the user
   erase route deletes the owner's row with the rest of their world data. Row
   present = enabled.
3. `WORLD_DISABLED` is not set.

World Town additionally needs **all** of:

4. `town_enabled = true` on the owner's enrollment row (also
   downstream-written).
5. `[tasks.world_comment]` / `[tasks.world_reply]` sections (each path is
   individually optional — a missing section disables just that path).
   `[tasks.world_post]` is optional too: it gives the [posts](#posts) a call of
   their own. So is `[tasks.world_post_image]`, which lets a post carry
   [a picture](#pictures).
6. `WORLD_TOWN_DISABLED` is not set.

A client reads who is in a user's world, whether the world is advancing and
whose life is, from [`GET /world/{user_id}/roster`](api-reference.md#world-roster),
and the story events of a character and the meetings of two from
[the world reads](api-reference.md#world-reads).

## Worldview

Every world runs inside a frame of two parts: the world each character's card
names, and over them an optional per-owner **worldview**, a free-text setting
document (sci-fi, modern, ancient, …).

**Each character brings her world.** A character whose card names a world the
engine knows ([`art_metadata.setting`](life-events-needs.md#her-world)) carries
one more field in the World system's payloads, `world`: the line the scene
tasks read, without its `世界：` prefix. A card that writes `"setting":
"modern"` carries `现代`, and a card of
[several worlds](life-events-needs.md#several-worlds) the joined line,
`酒池肉林的商朝 + 没有衣服存在的纪元`. A card with no `setting`, or one that names
no known world, carries no `world` field. Where a payload has the card's
`art_metadata` as `profile`, it is there as written, `setting` included.

| Payload | Where `world` sits |
|---------|--------------------|
| World Memories director | `personas[].world` |
| Story director | `persona.world` |
| Town posts, with a task of their own | `personas[].world` |
| Town comment round | `personas[].world` |
| Town reply | `post.world`, the world of the post's author; a mentioned character who answers has her own in `you.world`; the thread's other authors carry none |

**The custom worldview stays, as the frame.** It is stored in
`engine.world_worldviews` (`owner_uid` PK, `content` 1..=10000 chars,
`updated_at`). Like `world_enrollments`, the table is **downstream-managed**:
the engine only ever SELECTs it; downstream INSERTs/UPDATEs/DELETEs rows over
the service_role/owner connection. The text is optional. An owner with no row,
or with blank content, has no custom worldview: its rounds run on the worlds
its characters' cards name, and the payloads have no `worldview` key. With a
custom worldview, every payload above carries it verbatim as `worldview`, and it
wins wherever a character's `world` conflicts with it.

**The fixed sentence.** Each payload has one engine-owned sentence that ties
it to its world: rule 5 of the World Memories director, rule 7 of the story
director, rule 5 of the town posts, rule 4 of the town comment round, and the
last clause of the town reply's header. It has three wordings, chosen per payload:

| Payload | A custom worldview, and no `world` in the payload |
|---------|---------------------------------------------------|
| World Memories director | `5) 一切设定（时代、科技、地点、职业、事件）必须符合 worldview 描述的世界观，不得引入与其冲突的元素。` |
| Story director | `7) 一切生活设定（职业、居所、日常事件）必须发生在 worldview 描述的世界观内，不得引入与其冲突的元素。` |
| Town posts | `5) 贴文的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。` |
| Town comment round | `4) 评论的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。` |
| Town reply | `语气与内容须符合 worldview 描述的世界观。` |

| Payload | A custom worldview, and a `world` in the payload: the closing `。` gives way to |
|---------|--------------------------------------------------------------------------------|
| World Memories director | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| Story director | `；persona 的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| Town posts | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| Town comment round | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| Town reply | `；post.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。` |
| Town reply, a mentioned character | `；you.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。` |

| Payload | No custom worldview |
|---------|---------------------|
| World Memories director | `5) 每个角色的设定（时代、科技、地点、职业、事件）必须符合她自己的 world，没有 world 的角色生活在现代；world 不同的角色如何相遇由你安排，但不得改写任何角色的 world。` |
| Story director | `7) 一切生活设定（职业、居所、日常事件）必须发生在 persona 的 world 里，没有 world 就发生在现代，不得引入与其冲突的元素。` |
| Town posts | `5) 每个角色贴文的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。` |
| Town comment round | `4) 每个角色评论的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。` |
| Town reply | `语气与内容须符合 post.world 描述的世界，没有 post.world 就按现代。` |
| Town reply, a mentioned character | `语气与内容须符合 you.world 描述的世界，没有 you.world 就按现代。` |

"A `world` in the payload" is any character of `personas` for the payloads
that carry the roster, the persona for the story director, and for the reply
the post, or `you` when a mentioned character answers. Characters of one roster
may name different worlds: without a
custom worldview the director is told to arrange how they meet and to rewrite
no character's world, and a character with no `world` lives in the present
day.

Semantics:

- **Enrolment is the switch.** An enrolled owner gets World Memories director
  rounds, story rounds and the town's comment and reply scans with or without
  a custom worldview.
- **A change of the custom text = reset.** The engine stores the SHA-256 of
  the custom text each round (`world_states.worldview_hash`), and that of the
  empty string for an owner with none. Writing, changing, blanking or deleting
  the text makes the owner due within one tick and turns the next round into
  an init-style reset: fresh seed, purged script fragments, purged story data
  (insights/events/memories), purged Philia
  ([Frith stays](#relations-between-personas)), purged *unpublished* posts.
  Published posts
  and their comments are kept as read-only feed history, but AI activity
  (comment rounds, replies) only ever targets posts published after the
  current era start (`world_states.worldview_set_at`). A deleted row leaves no
  timestamp to compare, so it is caught by the stored hash, once the owner has
  an active character.
- **The cards reset nothing.** A card's `setting` changing does not reset the
  world, and neither does a character joining or leaving the roster: the next
  round reads the new `world` fields and continues from the same seed.
- **The first round** of an owner that has never run is a reset too, and
  stamps the era start; the town's comment rounds and replies wait for it. It
  deletes nothing: there is no earlier world to clear, and the stories written
  before it stay.
- **Chat.** The chat prompt reads neither the worldview nor the `world`
  field: chat inherits them through the digests and the script fragments only.

## World Memories

### The director round

Per enrolled owner, every `interval_hours` (default 24), the world sweeper
(tick = `WORLD_TICK_SECS`, default 300s) claims the owner — `FOR UPDATE SKIP
LOCKED` plus a 30-minute stale reclaim, guarded by a claim-ownership token so
a stalled worker can never clobber a newer claim — and makes **one**
structured LLM call. The owners claimed on one tick, up to five, run side by
side, and a round that fails releases its own owner's claim and no other.

**The activity gate** is optional and off by default. With
`active_window_hours` on `[tasks.world_director]` (at least 1), only an owner
active inside the window is claimed: one with an unarchived session, 1:1 or
group, whose latest activity is inside it, or with a comment of their own on a
town post inside it. Anyone else's world pauses, a changed worldview included,
and the roster says so in `world_advancing`. On the owner's return the next
tick runs one round, with no catch-up for the days between, and the pause
counts as no failure.

The call:

| Input | Source |
|-------|--------|
| The time | `current_time`, on the [user's clock](#the-users-clock-and-language) |
| Previous world seed | `world_states.seed` (opaque JSONB; the engine never interprets it) |
| Active roster (cap 8) | `persona_instances` with `status = 'active'` and a genome, the most recently chatted-with first (by the newest activity of her unarchived one-to-one sessions); those with no session come last, earliest-created first. A character that leaves the eight has no digest from the next round on, and returns with the user's next chat; her own story is untouched. A [BYOC](byoc.md) instance has no genome and never joins |
| Relations (roster of two or more) | `persona_friths` and `persona_philias` of the pairs in the roster: labels, the last three meetings, the asks open this round ([below](#relations-between-personas)) |
| Memory feedback (K=15) | Most recent **extracted** shared-layer `companion_memories` (the relationship scan's memories — never raw chat); where the deployment lists its [recalled domains](memory-layers.md#recall), the listed ones and the user's limits only |
| The user's bio (optional) | `user_bio`: the user's [short bio](insights.md#the-bio), where the deployment writes them. It comes with a rule: choose by it what would speak to this user, do not repeat it, do not let a character know from it what the user has not told her, and do not make up what the user did or said |

| Output | Where it goes |
|--------|---------------|
| New seed (how they meet + arc notes) | `world_states.seed`, versioned. An empty one leaves the previous seed in place |
| Per-persona digest (1-2 sentences) | `world_states.digests`, resident injection |
| Per-persona script fragments | `engine.world_memories`, embedded via one batched Voyage call (512-dim) |
| Pairs that met (optional) | graded, settled by the engine into `persona_philias` and `persona_philia_events` |

A reply that does not parse or says nothing of any character in the roster, or none within
100 seconds, is tried once more,
on the next model of the task's `fallback`. Persistence is a single transaction; any failure (LLM,
parse, embed, DB) rolls back completely, the claim is released, and the owner
waits before the next try: 15 minutes after the first failure in a row, twice
as long after each further one, at most 6 hours (`failed_rounds` and
`retry_after` on `world_states`; clear `retry_after` to try at the next tick).
A round that succeeds sets both back. A round whose worldview changed under it
is no failure: it is dropped, and the owner runs again at the next
tick. Fragments older than `retention_days` (default 30) are
pruned in the same transaction.

### Chat-time injection

At reply time the persona's prompt gains a `[world_memories]` block: the
resident digest plus top-k script fragments recalled by cosine similarity —
**reusing the query embedding the turn already computed**, so recall adds no
extra Voyage call. The enrollment check rides the same query, and injection
can never block or fail a reply.

`WORLD_PROMPT_DISABLED=true` is the isolation valve: simulation keeps running
and accumulating data, but chat prompts stay untouched. Typical rollout: let
worlds accumulate a few days, inspect the scripts, then open the tap.

## Relations between personas

What two of a user's personas are to each other is one row per pair, in two
parts.

| | Frith, the given bond | Philia, the grown bond |
|---|---|---|
| What it is | a fixed text, 1–200 characters ("sisters", "Ada is Bo's boss"), and `kin` | two feelings, hers and the other's, each a bond line and a chemistry line; one relationship status and one cold war for the pair |
| Written by | a client, through [the relations routes](api-reference.md#persona-relations) | the engine, from what the world director reports |
| Needs the World system | no | yes |
| When the custom worldview changes | stays | starts over |

A pair with neither are strangers. Frith is canon: the directors may build on
it and may not contradict it. `kin: true` marks family, since the engine cannot
read that out of a text: the two have no chemistry, and no romance.

Both belong to the user's own persona instances, not to the card. They go with
either instance and with a user erasure; archiving a persona hides hers.
[BYOC](byoc.md) instances have none.

### How Philia moves

In the call that writes the script, the director returns an entry for each pair
that met: what happened, and for each side a grade from −4 to 4 on `trust`,
`intrigue`, `intimacy` and `tension` and a patience level from 1 to 3. The
engine computes the rest with [the affinity functions](affinity-model.md):

- One meeting is graded at once and counts as one turn, with the deployment's
  `AFFINITY_*` tuning and no [windows](affinity-model.md#windows), and moves a line at most one tier. At grade 1 on both
  axes, bond reaches tiers 2, 3, 4 and 5 after 2, 6, 13 and 28 meetings and
  chemistry after 6, 17, 39 and 80. There is no decay over time.
- **Asks.** The director can write a confession, an offer of partnership, a
  proposal or a break-up only when the payload lists it in `open_asks`. A
  confession needs chemistry in the lead at tier 3 or more, a partnership bond
  in the lead at tier 3 or more, a proposal chemistry tier 4 or more and a
  status it can follow, and none of the three comes in a cold war. A break-up
  needs a cold war and three meetings in a row at the lowest patience. A
  refusal costs the one who asked: a confession one tier of chemistry, a
  proposal one tier of each line, an offer of partnership nothing. The
  statuses are [those between a persona and the
  user](affinity-model.md#relationship-status).
- **Cold war.** It starts on either side's patience and ends when both sides'
  allows it. Gains are halved while it lasts.
- **The seat of a Frith.** Once per Frith, the director says where the two
  stand under it: a status, and a bond and a chemistry tier for each side, at
  most tier 4. Sisters do not begin as strangers. Replacing the text does not
  seat them again; deleting it and writing it again does.

**While she is with the user**, her status with the user bounds her own
chemistry toward other personas:

| Her status with the user | Her chemistry toward another persona | Confessions and proposals |
|---|---|---|
| `dating`, `engaged` | does not rise; can fall | none, made or accepted |
| `fwb`, `situationship` | stays under tier 5 | none, made or accepted |
| `none`, `partner`, `peer`, `ex` | open | open |

Where it is open the engine sets no limit: how she gets on with others is her
card's and the director's to decide. Others may fall for her in every case,
bond is never bounded, and a status two personas already have stands.

### Who reads it

- **1:1 chat:** an `[acquaintances]` block ahead of `[world_memories]`, at most
  eight personas, the newest update first.
- **[Group chat](group-chat.md):** the speaker on the other members' lines, the
  group director for every pair.
- **World Stories:** the persona's Friths, with a rule not to contradict them.
- **World Town:** the comment round, and the character who replies.

One line reads, each part only when it exists:

```
{name}：{frith}。你们现在是{status}（正在冷战）。对你来说，TA是{composed relation}。最近：{latest meeting}。
```

A persona reads her own side only: what the other feels reaches her through
what happens. The directors read both sides. Chat reads Philia where it would
read `[world_memories]`, but needs no digest for it, so a persona outside the
roster keeps her relations. A read that fails leaves the lines out and never
blocks a reply.

`engine.persona_philia_events` keeps one row per settled meeting, with what the
director returned and the pair before and after it, so that every movement can
be traced. It has no retention limit.

## World Town

### Posts

With `[tasks.world_post]` configured, a town's posts come from **a call of their
own**: one per town-enabled owner per director round, made once the round is
stored. An output that does not parse, or a timeout, is tried once more on the
next model of the task's `fallback`, so a round adds one call, two at most. A
failed call costs that round's posts and nothing else. Without the section, the
director writes the posts in the same output as the rest of the round, with no
extra call.

The payload, with your `filter_prompt` as the system message and the engine's
fixed rules after the data. A key with nothing to say is absent:

| Key | Content |
|-----|---------|
| `current_time`, `until` | The [user's time](#the-users-clock-and-language) now and at the end of the interval |
| `user_language` | The [language](#the-users-clock-and-language) to write in |
| `personas[]` | `instance_id`, `name`, `personality`, `speech_style`, `world` |
| `personas[].material` | What she lived through: this round's `digest` and `script_fragments`, and `recent_life` and `current_background` as the director got them |
| `personas[].recent_posts` | Her five newest posts under the current worldview, scheduled ones included |
| `relationships` | The [relations](#relations-between-personas) among the roster, after the round |
| `worldview` | The custom worldview |

The user's memories and bio are not in it. The rules say that `material` is
source material and not something to retell, that no two posts are about the same
thing, that `recent_posts` are not repeated, and that nothing is made up about the
user, or said of them that `material` does not say.

Either way the engine checks each entry against the active roster and stores it
**unpublished**. A `publish_at` without an offset is read on the user's clock. One
outside the coming interval keeps its time of day on the first day that puts it
inside; one that has no such day, cannot be read, or is another post's already, is
spread evenly over the interval with the others like it. Publishing is a pure-SQL status flip when the
time arrives: no LLM cost and no delay at publish time.

`WORLD_TOWN_DISABLED` stops post *generation* too, not just the sweeper — so
flipping town back on never floods feeds with a stale backlog.

### Pictures

With `[tasks.world_post_image]` configured, a post can carry a picture of its
author. The engine flags the post and writes the picture's prompt when a client
asks for it. It draws nothing.

**Which posts.** Whoever writes the posts, the post task or the director, may add
`"image": true` to one. The fixed rule on posts ends with one more sentence:

```
content 写的是她此刻看得见的样子或所在时，可以给这条贴文加 "image": true，表示配一张她的照片；一轮最多 {max_per_round} 条。
```

The `posts` schema also has an optional boolean `image`. Of the posts it stores,
the engine keeps the flag on the first `max_per_round` that have it, in the order
of the output, and clears it on the rest. `max_per_round` is 1 by default and at
least 1. A `filter_prompt` that lists the output keys should list `image` too.
Without the section the sentence and the key are absent and no post is flagged.

**The prompt.** The feed gives every post an `image`: whether it wants a picture.
It does not say whether one was drawn; a client keeps track of that. For a post
that wants one, a client calls
[the picture route](api-reference.md#post-worldtownuser_idpostspost_idimage-request).
The first call that succeeds composes the prompt and keeps it on the post
(`world_posts.image_request`). Every later one returns what is kept, even
when the section is gone. A picture nobody asks for costs no call.

**What the composer reads** is the
[chat composer's payload](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns),
built for the post's author: her appearance; `[此刻穿着]`, `什么都没穿` when her
world is `unclothed` and `（无）` otherwise; `[此刻时段]`, the part of the day on her
clock when the post was published; and the style and aspect ratio of the request.
`[身体状态]`, `[最近场景]` and `[对方最新消息]` read `（无）`. The last section,
`[贴文]`, holds the post's text. An author who is no longer active is still
composed for, since the feed shows her post. The task's own keys are in
[Model config](model-config.md#tasksworld_post_image--a-town-posts-picture-opt-in).

### The town sweeper

A separate 30-second-tick sweeper runs three independently-degrading paths:

| Path | Cadence | LLM cost |
|------|---------|----------|
| **Publish** | every tick | none — pure SQL flip of due posts |
| **Comment round** | per owner, every `round_secs` (default 3600) | one batched `[tasks.world_comment]` call — only for owners with *new activity* (posts published or user comments since the previous round). Quiet world ⇒ no call. |
| **Reply responder** | every tick, one post per owner | one `[tasks.world_reply]` call per character who answers, at most three a pass |

Comment-round authors are validated in the insert itself: must be an active
instance of the same world. A comment of the round can answer one that was
already under the post, a character's or the user's, and then carries it as its
[reply target](#what-the-town-prompts-receive). The post's author comments under
her own post on this path only to answer another character; the user she answers
through the reply responder.

When the user comments on a post, the character the comment mentions replies, or
the post's author when it mentions nobody. Among the post's newest
`thread_comments` comments, a user comment is **unanswered** while:

- it mentions a character, she is active, and she has written no comment after
  it. What anyone else writes does not answer it;
- it mentions nobody, the post's author is active, and neither the author nor
  anybody in a comment round has written one after it. A reply by a mentioned
  character does not answer it.

A comment that answers another character never counts as an answer to the user.

A comment older than those is not answered. A post with at least one unanswered
comment passes these gates, in order:

1. **Activity window** (`reply_window_secs`, default 604800 / 7d): the post's
   *latest* user comment must be within this window. A fresh user comment
   re-stamps the post (`world_posts.last_user_comment_at`), so a months-old
   post re-enters the scan the moment someone comments; a thread that stays
   quiet longer simply drops out of it. This bounds the scan cost to recently
   active threads — an index-driven bound, not a behavior change.
2. **Debounce** (`debounce_secs`, default 90): the *latest* user comment must
   have settled; consecutive user comments collapse into one response that
   sees the newest `thread_comments` of the thread.
3. **Daily cap** (`daily_cap`, default 20 replies per owner per UTC day) — checked
   before the cooldown so a capped owner never burns a cooldown stamp, and again
   before each further reply of the pass. At cap: silent skip; nothing surfaces
   on the feed.
4. **Per-post cooldown** (`thread_cooldown_secs`, default 600) — a CAS on the
   post row that doubles as the multi-instance claim. It is the post's, not the
   character's: a comment that mentions somebody else during it is answered when
   it ends.

One pass then lets up to three characters answer, in the order of each one's
earliest unanswered comment. Each makes a call of her own, and the thread is read
again between calls, so a later one reads what an earlier one wrote. Her one reply
answers all the comments that were hers, and she makes no call when they have been
answered meanwhile. A call that fails leaves her comments for a pass after the
cooldown and does not stop the next character. A fourth character waits for a later
pass too.

### What the town prompts receive

Both calls send your `filter_prompt` as the system message and a JSON payload,
with the engine's fixed rules, as the user message. A prompt can rely on these
keys. One with nothing to say is absent.

Both carry each thread as its newest `thread_comments` comments (default 20,
1 to 100), oldest first, and `earlier_comments`, how many older ones were left
out, when there are any: on the post in the comment round, at the top level in
the reply. A comment has `author` (`user` for the user) and `content`. It has `to`,
whom it is for, when it is a user comment that mentions a character (her name) or a
character's comment that answers one (the name of who wrote that one, or `user`).

In the comment round each comment also has `no`, a number that runs from 1 across
all the posts of the payload. An output comment may carry `reply_to`, the `no` of the
comment it answers. One that is not a comment under the same post, or that she wrote
herself, leaves her comment without a target. A `filter_prompt` that lists the output
keys should list `reply_to` too, and should not say that an author never comments
under her own post. In a reply the model picks nothing: the engine records the user's
newest comment that was hers to answer.

The comment round's `personas[]` carry `speech_style`, the card's own, next to
`world` and the rest.

The reply also carries who is speaking, the post's author or the character who was
mentioned, and what the user is to her:

| Key | Content |
|-----|---------|
| `you` | Her `name`, `personality`, `backstory` and `speech_style`, each when her card has it. For a mentioned character who is not the post's author also `world`, when her card names one |
| `you_and_user` | Between her and the user: `bond` and `chemistry`, the [tier labels](affinity-model.md#tiers-and-labels), `cold_war`, and `status`, the [relationship status](affinity-model.md#relationship-status) when there is one. Absent when the two have no affinity yet |
| `you_now` | The [background life event](life-events-needs.md#life-events) she is in, a trip or an illness, as its label |
| `shared_memories` | Up to three things the user told **her** in 1:1 chat, recalled by the newest unanswered comment that is hers. Only when the last recorded `memory_scope` of the session the two last talked in reads the relationship layer; the shared layer is never read here |
| `limits` | The user's [limits](memory-layers.md#limits) |

The fixed rules tell her that she may bring up `shared_memories` naturally and
may claim to know nothing else about the user, that without them she claims
nothing beyond the comments, and that she keeps to `limits` without mentioning
them. A part that fails to load is left out, and the reply goes on without it.

The reply's header says who she is and which comment to answer. For the post's
author:

```
你是贴文作者「{author}」。用户（author 为 user 的留言）在你的贴文下留了言，请以作者身份自然回应最近的用户留言。
```

When the user's newest comment mentions somebody else, it ends with
`最近一条不是对别人说的用户留言（带 to 的留言是对 to 里那个人说的）。` in place of
`最近的用户留言。`. For a mentioned character who is not the author:

```
你是「{name}」。用户在「{author}」的贴文下 @ 了你（author 为 user、to 为你的留言），请自然回应用户最近一条 @ 你的留言。
```

The same instructions follow both. One `filter_prompt` serves both speakers, so it
should not say that she is the post's author.

### The user's clock and language

The world runs with no request of the user's at hand, so it reads both off the
user's 20 newest messages, over all their sessions:

- **The clock** is the newest valid `user_timezone` among them, else UTC. A
  one-to-one turn and a group send record it.
- **The language** is the newest [`user_language`](api-reference.md#post-compchatsession_idmessagestream)
  a client sent with one of them. With none, the engine detects it from their
  text, on the server, leaving out messages that carry an action; Simplified and
  Traditional Chinese are told apart. When the reading is not reliable, nothing is
  said about the language and the model goes by the characters.

The posts and the comment round are written in that language, whatever the
characters' cards say. A reply is written in the language of the user's
newest comment on the post. Only the tag or the language's name reaches a prompt,
never the messages it was read from.

### Feed API

Four authed endpoints (same JWT contract as `/comp/*`: path `user_id` must
equal the JWT `sub`):

- `GET /world/town/{user_id}/feed?limit=&cursor=` — published posts newest
  first, keyset cursor, each post embedding its 20 newest comments, with
  `comment_count` for the whole thread and `image`, whether the post wants a
  [picture](#pictures). Unenrolled or town-disabled users get
  an **empty feed, not an error**.
- `GET /world/town/{user_id}/posts/{post_id}/comments?limit=&cursor=` — one
  post's whole thread, paged from the newest. A comment, here and in the feed,
  names the character it mentions (`mention_instance_id`, `mention_name`) and, for
  a character's own, where it came from (`source`: `round` or `reply`) and the
  comment it answers (`reply_to`).
- `POST /world/town/{user_id}/posts/{post_id}/comments` — adds a user
  comment (1000-char cap); 404 if the post isn't visible to that user. With
  `mention`, a character's instance id, she answers in place of the author. She has
  to be active and have written the post or a comment under it, otherwise
  `422 mention_not_in_thread`. The engine does not look for an `@name` in the text.
- `POST /world/town/{user_id}/posts/{post_id}/image-request` — the prompt of the
  [picture](#pictures) a post wants, composed once and kept.

Schemas live in the OpenAPI spec (`/docs` Scalar UI). Rendering is entirely
downstream's job — the engine only moves data.

## World Stories

Stories turn on only when **all** hold — and it rides the World Memories
base by construction:

1. World Memories itself is enabled (`[tasks.world_director]` configured).
   The story sweeper is a loop of its own on the same `WORLD_TICK_SECS`, so a
   slow director round never holds the stories up; if `world_director` is
   unconfigured it never starts and stories never run.
2. `[tasks.world_stories_director]` exists in model config with a non-blank
   `filter_prompt`.
3. `stories_enabled = true` on the owner's `world_enrollments` row
   (downstream-written, same roster mechanism as `town_enabled`).
4. `WORLD_STORIES_DISABLED` is not set.

### The story round

Per `persona_instance`, every `interval_hours` (default 8), behind an
**activity gate**: only instances chatted with inside `active_window_hours`
(default 72) get a round. A quiet instance's life simply pauses and resumes
the moment chat activity resumes — no catch-up rounds. The personas claimed
on one tick, up to eight, run side by side, and a round that fails releases its
own claim and no other. A message the persona
sends on her own (a [life event](life-events-needs.md#life-events), a greeting,
her ask of a life choice) counts as activity like a reply does: something happening to
her keeps her life moving. Turns in a
[group](group-chat.md) do not count: they leave the member sessions' activity
untouched. The gate is the only bound: the World Memories roster's cap of
eight does not apply here. A [BYOC](byoc.md) instance gets no round and no
story row.

| Input | Source |
|-------|--------|
| Current UTC datetime | engine — anchors the relative-time convention |
| Persona | `persona_genomes` via instance: name, personality, backstory (canon) |
| Current insight + digest | `persona_story_insights` row (`last_run_at IS NULL` ⇒ first-round init) |
| Recent events (12) | `persona_story_events`, chronological — continuity + repetition guard |
| Affinity snapshot | latest session's six axes + bond + chemistry + both tier labels — advisory only — plus its [relationship status](affinity-model.md#relationship-status) and cold-war flag, which are engine-recorded fact |
| Chat evidence | user→reply pairs of this (owner, instance), last `context_days` (default 7), capped by turn count; messages the persona sent on her own (event and life-choice messages, greetings) are not evidence, nor are the turns of a [date](activities.md) |
| Life events (30) | `persona_events` of the instance started in the same window, plus any under way: label, category, relative time (`3 天前开始，持续 2 小时`), and the message she told it in, if any; a row a user's together action placed points at the user's message that asked, whatever its kind, and comes without one, since that message is not her telling. `taking_space` / `fell_out` only from unarchived sessions; the narration of an event told in an archived session is left out; a false alarm only once it has ended, with its outcome; never a naturism kind (`bathing_together`, `showering_together`, `free_diving_together`, `naked_horse_riding_together`, `naked_yoga_together`, `naked_hiking_together`, `naked_hot_spring_together`, `naked_dancing_together`, `naked_massaging_together`, `naked_catching_fish_together`), a passion kind (`having_sex_together`, `body_washing_together`, `hot_tub_together`), a `using_toilet_together`, an `asleep_together`, a `custom_together` or an `on_a_date`, which live in the conversation only |
| Background under way | the one of those life events that is a background under way, a trip or an illness and never a `period`, repeated on its own |
| Relationship choices (10) | `life_choices` of kinds `confess`, `partner_up`, `propose` and `break_up`, and stored `ask_for_space` ones, of the pair's unarchived sessions in the window: her ask and its outcome (accepted, with a stored separation's length; declined; ignored; unanswered; still waiting) |

| Output | Where it goes |
|--------|---------------|
| Full-replacement insight (fixed flat schema) | `persona_story_insights` profile columns, `insight_version` bumped |
| Digest (1-2 sentences) | `persona_story_insights.digest`, resident injection |
| Events (category + content, capped 6/round) | `persona_story_events`, and embedded verbatim into `persona_story_memories` (1:1, same round/transaction) |

The insight field list is a **fixed flat set of typed columns** (flat typed
columns from day one, no opaque-JSONB stage): profile-style fields (`city`,
`hometown`, `occupation`, `interests` and so on) written to describe the
persona, plus four story-exclusive columns — `work_history`
(工作经历), `romance_history` (感情史), `family_of_origin` (与原生家庭的关系),
`user_relationship` (与用户的关系状态). The list ships as an engine constant;
the operator `filter_prompt` controls each field's *richness*, never the
field list itself.

Life events and choices are engine-recorded facts, upstream of the story. A
fixed rule tells the director they have happened: it may build on them (a
breakup feeds `romance_history`; a confession, a proposal or a break-up feeds
`user_relationship`) but not rewrite, deny or move them, nor contradict what she
said when she told them. A second rule names the relationship status and the
cold war as engine-recorded too: `user_relationship` must not contradict them.
At `none` the engine has recorded nothing yet, and the chat decides. Nothing it writes may contradict the background under way; the digest
need not mention it, and when it does, writes it as something that ends, since
the reply already reads the background live under `[now]`. Neither the story
nor the World Memories director writes events or changes a persona's event
settings.

Persistence mirrors World Memories: single transaction, both
`persona_story_events` and `persona_story_memories` pruned by
`retention_days` (default 30). A reply that does not parse, sets no field of `insight` or does not come gets the same second
try, and a failed round the same growing wait, kept on the instance's own
`persona_story_insights` row. A failed first round leaves `last_run_at` empty,
so the next one is a first round again.

### Chat-time injection

A `[world_stories]` block is injected right after `[world_memories]`: the
resident digest plus up to 3 recalled episodes, recalled by cosine
similarity **reusing the turn's already-computed query embedding** — no
extra Voyage call. Injection is **ON by default** once the layer is enabled;
`WORLD_STORIES_PROMPT_DISABLED=true` is the isolation valve (same pattern as
`WORLD_PROMPT_DISABLED`): keep simulating lives, stop injecting them.

### Feeding World Memories

When an owner is stories-active, the WM director's per-persona payload
additionally carries `recent_life` — that instance's story events since the
WM director's last run — plus a fixed rule that WM scripts must stay
consistent with it. Owners without stories see no `recent_life`.
Data flow stays strictly one-way:

```
World Stories (per-instance life)  →  World Memories (persona↔persona relations)  →  World Town (stage)
```

Separately, and for every owner whether or not it runs stories, a persona with
a background life event under way at round time (a trip, an illness, a
hospital stay; never her period) carries `current_background`, e.g.
`住院（1 天前开始，约 3 天后结束）`, with a fixed rule that the scripts stay
consistent with it. With no background under way anywhere in the roster the
payload carries neither.

A story round never reads the WM seed or `world_memories` back.

### Relative-time convention

Experience-type insight fields (`work_history`, `romance_history`,
`family_of_origin`) record time as **relative expressions** (n年前/n个月前/
n天前) and life stages (x岁时/上大学时), never absolute dates. The engine
passes the current UTC datetime in every round's payload so the director
refreshes these expressions on each full rewrite — worth keeping in mind
when hand-editing prompts or reading stored rows directly.

## Configuration

Environment (all optional; annotated in [`.env.example`](../.env.example)):

| Variable | Default | Effect |
|----------|---------|--------|
| `WORLD_DISABLED` | off | Master switch: no sweepers, no injection, no per-turn queries |
| `WORLD_PROMPT_DISABLED` | off | Keep simulating, stop injecting (isolation valve) |
| `WORLD_TICK_SECS` | 300 | Tick of the director sweeper and of the story sweeper; `0` disables the world sweepers |
| `WORLD_TOWN_DISABLED` | off | Town only: no post generation, no town sweeper; memories keep running |
| `WORLD_STORIES_DISABLED` | off | Stories only: no story rounds, no `[world_stories]` injection; memories keep running |
| `WORLD_STORIES_PROMPT_DISABLED` | off | Keep simulating lives, stop injecting them (isolation valve) |

Model config (full schema in [Model config](model-config.md), working
example in [`examples/model_config.toml`](../examples/model_config.toml)):

```toml
[tasks.world_director]
model = "..."
filter_prompt = "..."   # director system instruction — REQUIRED
interval_hours = 24     # per-owner round cadence
retention_days = 30     # world_memories fragment retention
#active_window_hours = 72 # activity gate; unset = every enrolled owner, always

[tasks.world_post]      # optional: posts from a call of their own
model = "..."
filter_prompt = "..."   # post-writer system instruction — REQUIRED

[tasks.world_post_image] # optional: posts that carry a picture
model = "..."
max_per_round = 1       # posts of one round that may carry one (at least 1)
#filter_prompt = "..."  # unset = the prompt of chat_image_prompt_compose, else the built-in

[tasks.world_comment]
model = "..."
filter_prompt = "..."   # comment-round system instruction — REQUIRED
round_secs = 3600
thread_comments = 20    # newest comments of each thread the round reads (1..=100)

[tasks.world_reply]
model = "..."
filter_prompt = "..."   # reply-responder system instruction — REQUIRED
debounce_secs = 90
thread_cooldown_secs = 600
daily_cap = 20
reply_window_secs = 604800    # reply-eligibility window after a user comment (7d)
thread_comments = 20          # newest comments of the thread the reply reads (1..=100)

[tasks.world_stories_director]
model = "..."
filter_prompt = "..."       # director system instruction — REQUIRED
interval_hours = 8          # per-instance round cadence
retention_days = 30         # events + memories retention
active_window_hours = 72    # activity gate: chat within this window ⇒ life advances
context_days = 7            # chat/affinity evidence window per round
# NOTE: experience-type insight fields use relative time (n年前/上大学时) —
# see docs/superpowers/specs/2026-07-23-world-stories-design.md
```

The call limits are each task's `timeout_secs`
([Model config → Deadlines](model-config.md#deadlines)).

Boot behavior: a section that is **present but has a blank `filter_prompt`**, a
`thread_comments` outside 1 to 100, or a `timeout_secs` a director's claim
cannot cover refuses to boot (fail loudly over silent misconfig).
`[tasks.world_post_image]` is the exception: it runs without a `filter_prompt`. `WORLD_DISABLED` skips
that validation for every section; `WORLD_TOWN_DISABLED` skips it for the
three town sections and `WORLD_STORIES_DISABLED` skips it for
`world_stories_director` — a staged or broken config can never block boot
while its feature is switched off.

## Data model

| Table | Written by | Holds |
|-------|-----------|-------|
| `engine.world_enrollments` | downstream | opt-in rows + `town_enabled` + `stories_enabled` flags |
| `engine.world_worldviews` | downstream | optional per-owner custom worldview text (`owner_uid` PK, `content` 1..=10000 chars, `updated_at`) |
| `engine.world_states` | engine | seed, digests, director + comment-round scheduling state, `worldview_hash` (SHA-256 of the custom worldview used last round, of the empty string when there was none) + `worldview_set_at` (current era start, gates Town AI activity) |
| `engine.world_memories` | engine | script fragments + `VECTOR(512)`, date-keyed retention |
| `engine.world_posts` | engine | scheduled/published posts, reply-cooldown + last-user-comment stamps, `with_image` (the post wants a picture) + `image_request` (the prompt composed for it, NULL until then) |
| `engine.world_post_comments` | engine + user route | threads; `author_instance_id IS NULL` = the user; `mention_instance_id` = the character a user comment mentions, set to NULL when the instance is deleted; `reply_to_comment_id` = the comment a character's comment answers, set to NULL when that one is deleted |
| `engine.persona_story_insights` | engine | resident flat life profile (fixed schema) + digest + story-round scheduling state, one row per story-eligible instance |
| `engine.persona_story_events` | engine | append-only life-progression log, director-vocabulary `category` + `content`, date-keyed retention |
| `engine.persona_story_memories` | engine | 1:1 embedded mirror of events (`event_id` FK) + `VECTOR(512)`, date-keyed retention |
| `engine.persona_friths` | the relations routes | one fixed text per pair, `kin` |
| `engine.persona_philias` | engine | one row per pair that met: both directions' line axes, status, cold war |
| `engine.persona_philia_events` | engine | one row per settled meeting, kept indefinitely |

`stories_enabled` (migration 0038) is downstream-written on the same
`world_enrollments` row as `town_enabled` — identical opt-in contract. All
twelve tables get the 0013 lockdown treatment (REVOKE from Supabase browser
roles + policy-less RLS). Unenrolling (or flipping a flag off) stops
simulation and injection immediately but keeps accumulated data —
re-enrolling resumes the same world/life.

## Audit & cost

The World Memories / Town tasks tag every call with the shared world
sentinel user `11111111-1111-1111-1111-111111111112`; `world_stories_director`
tags its own calls with sentinel `11111111-1111-1111-1111-111111111113`
(dreaming = `…111`, world = `…112`, stories = `…113` — per-subsystem spend
attribution). `world_post_image` sends no `user`. Every call also writes one row to
`engine.llm_generations` (`task = world_director` / `world_stories_director` /
`world_post` / `world_post_image` / `world_comment` / `world_reply`), in addition to the `openrouter: call
completed` tracing line — previously they left no database trace at all. See
[LLM / OpenRouter audit → LLM generations
ledger](llm-audit.md#llm-generations-ledger). Each composition of a post's picture
also writes one row to `engine.chat_images_events` with `source = 'world_post'`. Steady-state cost per enrolled owner
per day, with or without a custom worldview, is bounded by: 1 director call + 1 post call where the task is configured + at most
`24h/round_secs` comment rounds (only those with activity) + at most
`daily_cap` replies + up to `24h/interval_hours` story calls per
**actively-chatted** instance. A [picture](#pictures) is composed once, the
first time a client asks for it. That is one composer call, or more when the chain
moves to its `fallback`, when a failed composition is asked for again, or when two
first requests arrive together. A world nobody touches still costs exactly one
director call a day, or none past `active_window_hours` where
`[tasks.world_director]` sets it. An enrolled owner with no active character in its
roster costs no call: its round is stamped and nothing is sent. To keep an
owner idle, delete its `engine.world_enrollments` row.

## Current limits

- Nothing outside the director round moves Philia: a group chat or a 1:1 chat
  does not.
- `world_posts` / `world_post_comments` keep rows indefinitely — no retention,
  unlike `world_memories` (deliberate). The reply-responder scan is bounded by
  an activity window (`reply_window_secs`) plus a partial index, so its cost is
  independent of total post count; a disk-retention knob, if ever wanted, is a
  separate mechanism, not coupled to the sweeper.
- No likes/reactions, user-authored posts, or notifications — see the specs'
  out-of-scope lists.
- The engine writes the prompt of a post's picture and draws nothing. Comments
  carry no pictures, and a town picture shows its author alone.
- A comment mentions one character at most, and answers one comment at most.
- A comment round cannot answer a comment written in the same round, and a
  character's comment starts no round and no reply.
- A custom worldview inserted by a transaction that is still open while a
  round of that owner commits can wait until the owner's next interval to
  reset, instead of the next tick.

## Specs

Design documents (decision history and full edge-case tables):

- [`docs/superpowers/specs/2026-07-21-world-memories-design.md`](superpowers/specs/2026-07-21-world-memories-design.md)
- [`docs/superpowers/specs/2026-07-21-world-town-design.md`](superpowers/specs/2026-07-21-world-town-design.md)
- [`docs/superpowers/specs/2026-07-21-world-town-reply-window-design.md`](superpowers/specs/2026-07-21-world-town-reply-window-design.md)
- [`docs/superpowers/specs/2026-07-23-world-stories-design.md`](superpowers/specs/2026-07-23-world-stories-design.md)
- [`docs/superpowers/specs/2026-07-28-world-worldview-design.md`](superpowers/specs/2026-07-28-world-worldview-design.md)
- [`docs/superpowers/specs/2026-10-23-life-events-world-wiring-design.md`](superpowers/specs/2026-10-23-life-events-world-wiring-design.md)
- [`docs/superpowers/specs/2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-design.md`](superpowers/specs/2026-12-10-card-v1-7-composite-worlds-world-system-follows-the-card-and-four-keys-design.md)
- [`docs/superpowers/specs/2026-12-22-persona-relations-frith-and-philia-design.md`](superpowers/specs/2026-12-22-persona-relations-frith-and-philia-design.md)
- [`docs/superpowers/specs/2026-12-29-world-system-reads-replies-and-round-limits-design.md`](superpowers/specs/2026-12-29-world-system-reads-replies-and-round-limits-design.md)
- [`docs/superpowers/specs/2027-01-01-group-join-turn-group-admins-town-pictures-and-town-mentions-design.md`](superpowers/specs/2027-01-01-group-join-turn-group-admins-town-pictures-and-town-mentions-design.md)
- [`docs/superpowers/specs/2027-01-02-town-reply-target-design.md`](superpowers/specs/2027-01-02-town-reply-target-design.md)
