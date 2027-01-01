# Group join turn, group admins, town pictures, and town mentions

Four additions for v3.5.2, two in group chat and two in World Town, and one
change to the reply prompt (§8). Each is independent of the others; they share
a release.

## 1. Intent

- **A member speaks first when somebody joins a group.** Today nobody speaks
  after a member is added until the user sends a message. A group should
  react to a newcomer the way a real one does.
- **The user can name members as group admins.** An admin is an identity the
  members and the director know about. The engine attaches no behaviour to it.
- **Town posts can carry a picture.** The engine decides which posts want one
  and writes the picture's prompt; a client draws it.
- **The user can address a comment to one character under a town post.** Today
  only the post's author answers the user. The addressed character answers
  instead.

## 2. Goals, non-goals, anti-goals

Goals: the four behaviours above, each off or unchanged for a client that
sends nothing new.

Non-goals:

- Admin powers of any kind: kicking, muting, speaking order, a fallback role.
- Pictures on comments; two people in a town picture; the engine storing or
  drawing a picture.
- More than one mention per comment; mentioning a character who has not
  appeared under the post.
- A join or leave line written when a member is added or removed. The only
  row is the one a join turn writes.

Anti-goals:

- Breaking `expected_members` and `409 members_changed`.
- A second stored copy of who is in a group or when they joined:
  `chat_session_members` stays the only source.
- Changing who answers a comment that carries no mention.

## 3. Approaches

**Join turn.** (a) The add-member route streams the relay itself. (b) The
group send route takes a `joined` list and runs the relay as a turn. (c) A
relay with no anchoring row, as the 1:1 `/open` greeting. Chosen: (b). A join
turn needs every per-turn parameter a send carries (tier, scopes, locale,
image, audit, `expected_members`); (a) would duplicate them on the add route
and (c) would give up replay, settle and the timeout budget, which all hang
off the user row and its queue row. With (b) several members added in a row
get one relay.

**Town pictures.** (a) Compose every flagged post's prompt when the round
stores its posts, and carry it in the feed. (b) Flag the post at round time
and compose when a client asks for that post's picture. Chosen: (b). The
style, aspect ratio and prompt variant of a picture come from the client per
picture, as on a chat turn, and nothing at round time knows them. (b) also
spends a composer call only on posts somebody is about to draw.

**Town mentions.** (a) One mention per comment, a column on the comment row.
(b) Several, in a join table. Chosen: (a), by the user.

## 4. Join turn

### 4.1 Request

`POST /v2/comp/group/{group_id}/message/stream` takes one new optional field:

```json
{"content": "", "client_msg_id": "…", "joined": ["<member_session_id>", "…"]}
```

- `joined`: member sessions the user has just added. Absent or empty: an
  ordinary send, nothing below applies.
- Every id must be a seated member, else `422 unprocessable`, before anything
  is written (the rule `mentions` follows). Duplicates are dropped.
- `content` may be blank only when `joined` is not empty. With `joined` empty
  a blank `content` is refused as today.
- Every other field means what it means on an ordinary send, `mentions`,
  `member_scopes`, `image` and `expected_members` included.

The engine does not check when the members joined. A client may list any
seated members, so the same call opens a group that was just created.

### 4.2 The row

The turn is anchored on a user row like any send: `role = 'user'`, the content
as sent (possibly empty), and `metadata.joined` holding the ids. It is
enqueued born-claimed and replayed by `client_msg_id` exactly as today.

History entries (`GET /comp/chat/{id}/history` and the BFF history) carry
`joined: [member_session_id]` on such a row; the key is absent on every other
row. A client draws its join notice from it.

Wherever the row's text is read, it reads as the **join line**:

```
（把{names}拉进了群聊）{content}
```

`{names}` joined with `、`, resolved as a speaker's name is (a member who was
since removed keeps her name; `某位群友` only when no name resolves). With
blank content the line ends after the parenthesis.

- On its own turn it stands wherever the user's message of the turn does: the
  director's `[用户最新消息]`, each speaker's driving user message, the picture
  composer's user text.
- On later turns it is the row's line in the director's and the composer's
  transcript (`用户：` in front, as any user row) and in every speaker's
  history. A join row is never skipped for being empty.

What is stored is the content as sent. Post-process reads the stored content,
not the join line.

The group DTO's `last_message` and `unread_count` are unchanged: a join row
with blank content is not a visible message.

### 4.3 The director

On a join turn the director's user message gains one section, after
`[用户点名]` (or where it would be) and before `[用户最新消息]`:

```
[新成员] {name}（m3）、{name}（m4）刚被用户拉进群。
```

With blank content the section ends with one more sentence:
`安排 1 到 3 位发言：新成员打招呼，或在场的成员招呼新成员，都可以。`, and the
normalized cast is cut to its first three speakers. With content the sentence
is absent and the cast is not cut: the user said something, and the turn is an
ordinary one whose director also knows who is new.

### 4.4 The rule fallback

When the director is absent, fails or returns nobody, on any join turn: the
mentioned members first, all of them, then the newcomers in the order `joined`
lists them until the cast has three speakers; each one `reply_text`, nobody
else drawn. More than three mentioned members all speak and no newcomer is
added.

### 4.5 The speakers

The `[群聊]` block gains one line, before the closing line, on a join turn:

- for a speaker who is in `joined`: `你刚被对方拉进这个群。`
- for every other speaker: `{names}刚被对方拉进这个群。`

Everything else about a speaker's request is unchanged. A newcomer reads the
same history window as everybody else.

### 4.6 After the turn

With blank content the turn runs no post-process: no memory rows, no view
count, no reaction rolls. With content, post-process runs as on any turn.

### 4.7 Frames, failures

Unchanged. A join turn in which nobody produced a reply ends in `error` and
writes the `system_error` notice as today.

## 5. Group admins

### 5.1 Storage

`engine.chat_session_members.is_admin boolean NOT NULL DEFAULT false`
(migration 0115). A group may have any number of admins, none included. The
flag leaves with the member row.

### 5.2 Routes

- `PATCH /v2/comp/group/{group_id}/members/{member_session_id}` with
  `{"admin": true|false}` returns the group DTO. `404 group_not_found`;
  `404 member_not_found` when the session is not a member.
- The group DTO's `members[]` entries gain `admin: bool`, always present.
- Create and add-member are unchanged; a member starts as not an admin.

### 5.3 Prompts

- A speaker who is an admin reads, right after the first line of her `[群聊]`
  block: `你是这个群的管理员。`
- In any speaker's roster, an admin's line reads `- {name}（管理员）` with the
  rest of the line unchanged.
- In the director's `[成员]` list an admin's line carries `[管理员]` right
  after the name and its `（personality）`.

No rule, cast order or fallback reads the flag.

## 6. Town pictures

### 6.1 Turning it on

A new optional block:

```toml
[tasks.world_post_image]
max_per_round = 1        # posts of one round that may carry a picture; min 1
model = "..."            # its own chain, as any task; `fallback` optional
# filter_prompt: optional. Without it the task uses the prompt of
# [tasks.chat_image_prompt_compose] (its variants included), else the
# built-in composer prompt.
```

The block absent: no post is ever flagged, the post rules do not mention
pictures, and the route below answers `409` for a post flagged earlier that
has no stored prompt.

### 6.2 Flagging

With the block present, the `posts` schema (the post task's and the
director's, which share it) gains an optional boolean `image`, and the fixed
rules gain one sentence, in both writers:

```
content 写的是她此刻看得见的样子或所在时，可以给这条贴文加 "image": true，表示配一张她的照片；一轮最多 {max_per_round} 条。
```

The engine keeps the flag on the first `max_per_round` flagged posts that
survive scheduling, in output order, and clears it on the rest.

### 6.3 Storage

On `engine.world_posts` (migration 0115):

- `with_image boolean NOT NULL DEFAULT false`
- `image_request jsonb`: NULL until a prompt has been composed; then
  `{composed_prompt, aspect_ratio?, style?, generation_id?}`.

### 6.4 Feed

`FeedPostDto` gains `image: bool`, always present: the post wants a picture.
It says nothing about whether one was drawn; that is the client's to track.

### 6.5 Composing

`POST /world/town/{user_id}/posts/{post_id}/image-request`, same auth as the
feed. Body, all optional:

```json
{"image": {"style": "…", "style_text": "…", "aspect_ratio": "…", "prompt_variant": "…"}}
```

the chat send's `image` block; `force` is ignored. Response:

```json
{"post_id": "…", "composed_prompt": "<base64>", "image_ref": "face", "aspect_ratio": "…"}
```

the chat `image-request` payload with `post_id` in place of `message_id`.
`aspect_ratio` is omitted when none was given.

- The first successful call composes and stores `image_request`; every later
  call returns what is stored and ignores its body. Two first calls racing
  both compose; the first to store wins and the other returns the stored one.
- `404`: the post is not one the owner's feed shows, or `with_image` is false.
  This is checked first.
- `409 image_unavailable`: the post is flagged, nothing is stored, and either
  the task is not configured now or the author's card cannot be loaded. An
  author who is no longer `active` is still composed for: the feed shows her
  post.
- `5XX`: the composer chain produced nothing. The status and body are those of
  `POST /persona/{instance_id}/image/compose` on an exhausted chain (the
  provider's own status passed through). Nothing is stored, so a later call
  tries again. No portrait fallback.

The composer's payload is the chat composer's, built for the post's author:
her appearance; `[此刻穿着]` from the engine's world rules alone (an
`unclothed` world's line, otherwise `（无）`); a `[贴文]` section holding the
post's text in place of the recent scene and the user's message; `[此刻时段]`
from `published_at` on her clock; the style and aspect ratio of the body. The
built-in composer prompt gains one sentence saying that `[贴文]`, when
present, is what the picture shows. The finished prompt is layered as a chat
picture's (`compose_image_prompt`).

The call is recorded in `engine.llm_generations` as `task = world_post_image`,
and each composition writes a row of
`engine.chat_images_events` with `source = 'world_post'` (a new value of that
column's CHECK), as the chat composer's do.

## 7. Town mentions

### 7.1 Request

`POST /world/town/{user_id}/posts/{post_id}/comments` takes one new optional
field: `{"content": "…", "mention": "<instance_id>"}`.

The mentioned instance must be `active` and be the post's author or the
author of a comment already under the post. Otherwise
`422` with `{code: "mention_not_in_thread", message, user_message}` and
nothing is written. The check and the insert are one statement.

The engine does not parse `content`; a client that shows `@name` in the text
puts it there itself.

### 7.2 Storage

`engine.world_post_comments.mention_instance_id uuid` (migration 0115),
nullable, `REFERENCES engine.persona_instances(id) ON DELETE SET NULL`,
indexed, with a CHECK that it is NULL on a character's comment. A mention
whose character is deleted becomes a plain comment.

### 7.3 DTO

`FeedCommentDto`, in the feed and in the thread route, gains three keys,
always present:

- `mention_instance_id`, `mention_name`: `null` when the comment mentions
  nobody.
- `source`: `"round"` or `"reply"` on a character's comment, `null` on the
  user's.

### 7.4 Who answers

Only the post's newest `thread_comments` comments count, in the scan and in
the pass alike: the slice the reply reads. Among them a user comment is
**unanswered** when no later comment is:

- one by the mentioned character, when it mentions one who is still `active`;
- when it mentions nobody: a `round` comment by anybody, or any comment by the
  post's author. This is today's rule, since today only the author writes
  `reply` comments. A reply some other character wrote to a mention does not
  answer it.

A comment whose mentioned character is no longer `active` is never
unanswered. A comment that has dropped out of the slice is not answered any
more.

The four gates keep their meaning and their order. What changes:

- **Candidate scan.** A post is a candidate when it passes the window,
  debounce and cooldown gates as today and has at least one unanswered user
  comment. The post's author must be `active` only for a comment that
  mentions nobody. The scan and the pass must agree on what is unanswered, so
  that a candidate always has somebody to answer.
- **A pass.** After the daily-cap check and the cooldown claim, the pass
  loads the thread as today and lists the responders: for each unanswered
  user comment among the loaded ones, the mentioned character, else the
  author; distinct, in the order of their earliest unanswered comment, at
  most three. Each responder makes one `world_reply` call in turn, the thread
  reloaded between calls so a later responder reads the earlier reply. The
  daily cap is checked before each call. A failed call leaves its comment
  unanswered for a later pass.
- **Cooldown** stays per post. A mention that arrives inside another
  responder's cooldown is answered when the cooldown ends.

### 7.5 The reply's payload

- Every user comment in a town thread (the reply's and the comment round's)
  that mentions somebody carries `"to": "{name}"`.
- The speaker blocks (`you`, `you_and_user`, `you_now`, `shared_memories`,
  `limits`) are loaded for the responder. `shared_memories` is recalled by the
  newest unanswered comment that is hers to answer.
- For the author the header sentence is unchanged, with one exception: when
  the newest user comment in the thread mentions somebody other than her, she
  is in the pass for an older comment, and the sentence names it:
  `…请以作者身份自然回应最近一条不是对别人说的用户留言（带 to 的留言是对 to 里那个人说的）。`
  For a mentioned character who is not the author it reads:
  `你是「{name}」。用户在「{author}」的贴文下 @ 了你（to 为你的留言），请自然回应最近一条 @ 你的留言。`
  followed by the same instructions as the author's.
- The world clause of the header must speak of the responder's world. For a
  non-author responder her own world rides `you.world`, and the clause's three
  wordings name `you.world` where the author's name `post.world`.

## 8. This turn's state over the world blocks

The reply prompt orders its blocks `[acquaintances]`, `[world_memories]`,
`[world_stories]`, `[character_state]`, and the header of `[character_state]`
ends `与上面冲突时以上面为准`. "Above" was meant as the card. With the world
blocks in between, an outfit a script fragment mentions outranks the outfit
of this turn. Where she is already sits under `[now]` for this reason.

The blocks keep their order. The header of `[character_state]` becomes:

```
[character_state]（这段关系里目前的状况，不是人设；与人设冲突时以人设为准，与上面的近况冲突时以这里为准）
```

The same wording whether or not a world block is present. Nothing else in the
prompt changes.

## 9. Left to the builder

- The exact byte layout of the changed prompt lines beyond what is quoted
  here, and the tests that pin them.
- How the candidate scan is written, as long as it stays driven by
  `idx_world_posts_reply` and one candidate per owner per tick.
- Where the `joined` flavour lives in `GroupTurn` and how the three readers of
  the row share its wording.
- Whether 0115 is one migration file or one per table.

## 10. Docs

`group-chat`, `world-system`, `api-reference`, `model-config`, `llm-audit`
(English and Chinese), `examples/model_config.toml`, and the
"v1 不包含" list of `group-chat`, in a docs PR after the code. No migrating
guide: every change is additive and a client that sends nothing new sees
nothing new.
