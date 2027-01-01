# Group chat

[English](group-chat.md) · [中文](group-chat.zh.md)

One user talks with up to 64 personas in a single conversation. The user
says something, and the personas who have a reason to answer do so in turn,
each in their own voice and with the relationship it already has with the user.
Later speakers hear what earlier speakers just said.

A group builds no relationship of its own. Each persona's affinity lives in its
1:1 session and is only read here.

## What a group is

- A group is a chat session with `channel = 'group'` and no persona instance
  (`instance_id` is NULL). It reuses the turn queue, history cursors, read
  markers, image-request recovery and `llm_generations` attribution of any
  other session.
- Its members are the caller's own 1:1 text sessions, **at most 64**
  (`MAX_GROUP_MEMBERS`). Member order is `joined_at`. A persona instance can
  appear once per group.
- It has a nullable `title`: trimmed, 1 to 64 characters, no control
  character. An untitled group is still a group; a client can render a name from
  its members. `PATCH` changes the title, and `null` clears it.
- Dissolving a group sets `archived = true`. Member sessions are untouched.
- Archiving a relationship (`DELETE /comp/instance/{instance_id}/sessions`)
  removes that persona from every group in the same transaction, along with its
  affinity and memories. Later turns cast only the remaining members.
- Group storage is `engine.chat_sessions` (`channel = 'group'`, `title`),
  `engine.chat_session_members` (group, member, `joined_at`, `is_admin`),
  `engine.chat_messages.speaker_session_id` (who spoke each assistant line) and
  `engine.chat_message_reactions` (the members' [reactions](#reactions) to the
  user's lines). The user's reaction to a member's line is on that line's own
  row (`engine.chat_messages.reaction`, `reacted_at`).

## Routes

Every route requires the JWT user to own the group; anything else is
`404 group_not_found`. Refusals on these routes carry the body
`{code, message, user_message}`.

### Management

| Method | Path | Body / effect |
|---|---|---|
| `POST` | `/v2/comp/group` | `{title?, member_session_ids: [1..=7]}` → group DTO |
| `GET` | `/v2/comp/groups` | the caller's non-archived groups, newest `last_active_at` first |
| `GET` | `/v2/comp/group/{group_id}` | group DTO |
| `PATCH` | `/v2/comp/group/{group_id}` | `{title}`; `null` clears |
| `POST` | `/v2/comp/group/{group_id}/members` | `{member_session_id}` |
| `PATCH` | `/v2/comp/group/{group_id}/members/{member_session_id}` | `{admin}`, a boolean: make the member an [admin](#admins), or not → group DTO |
| `DELETE` | `/v2/comp/group/{group_id}/members/{member_session_id}` | kick |
| `DELETE` | `/v2/comp/group/{group_id}` | dissolve |

Group DTO:

```json
{"group_id": "…", "title": "周末爬山",
 "members": [{"member_session_id": "…", "instance_id": "…", "joined_at": "…", "admin": false}],
 "created_at": "…", "last_active_at": "…",
 "last_message": {"message_id": "…", "role": "assistant", "speaker_session_id": "…",
                  "preview": "山顶的风好大", "is_image": false, "sent_at": "…"},
 "unread_count": 3}
```

`last_message` is the group's newest visible row, or `null`: a `user` or
`assistant` row that is not a product answer and has text or an image.
`speaker_session_id` is the speaker on an assistant row and `null` on a user
row; `preview` is the content trimmed and cut to its first 120 characters
(empty for an image-only row, with `is_image` true). A client lists groups
without fetching each one's history. Content that is only spaces, tabs and line
breaks does not count as text here, so the user row of a [join turn](#a-join-turn)
sent with an empty `content` is not visible and is never `last_message`.

`unread_count` is how many rows
[`POST /comp/chat/{session_id}/read`](api-reference.md#post-compchatsession_idread)
would stamp, made now on the group's id, among the rows `last_message` treats
as visible: the group's visible assistant rows with no `read_at`. It is always
present, `0` when nothing is unread, and comes on every response that carries
the group DTO. A client badges its group list from it and clears a group by
calling the read route when the group is open.

Create and add-member refusals:

| Condition | Response |
|---|---|
| The group already has 64 members | `409 group_full` |
| Member session is unknown or not the caller's | `404 session_not_found` |
| Member session is not a `text` session | `409 wrong_channel` |
| Member session is archived | `409 session_archived` |
| Another member has the same persona instance | `409 instance_already_member` |
| Member session belongs to a [BYOC](byoc.md) instance | `400 byoc_unsupported` |
| Blank, over-long or control-character title | `422 invalid_title` |
| `member_session_ids` is empty (create) | `422 unprocessable` |

Kicking a session that is not a member of the group, or setting `admin` on one,
returns `404 member_not_found`.

A kicked persona's past lines stay attributed through
`speaker_session_id`. Dissolving a group keeps the memory rows it produced:
they belong to the members' relationships.

### Admins

`admin` on a member says whether the user made that persona an admin of the
group. No member starts as one, and a group can have any number of admins. The
flag is on the membership, so a member who is kicked and added again is no longer
one.

It is an identity and carries no power. The admin reads her own role in her
`[群聊]` block, the other speakers read it in their roster
([One turn](#one-turn)), and the director reads it in `[成员]`
([The director](#the-director)). No rule, cast order or fallback reads it.

### Send

`POST /v2/comp/group/{group_id}/message/stream` → SSE. Stream only; there is no
async variant.

Request body: `content`, `client_msg_id`, `tier`, `prompt_traits`,
`user_timezone` / `user_country` / `user_region` / `user_language`, the 1:1 `image` block, the
1:1 `audit` block, an optional `mentions: [member_session_id]` for a
client-side @, an optional `joined: [member_session_id]` for the members the
user has just added, and an optional `member_scopes`: an object keyed by
`member_session_id`, each value `{memory_scope?, affinity_scope?}` with the
1:1 send's types. Each speaker runs on its own entry; a member without one,
or a missing key inside one, gets the engine default for that field
(`neutral_and_relationship`, `bond`), as every speaker did before. Within its
scope, each speaker is also narrowed by its own affinity with the user
([affinity gate](memory-layers.md#affinity-gate)). The map is
not stored; what the 1:1 send records for a scope, the speaker's row records.

```json
{"content": "…", "client_msg_id": "…",
 "member_scopes": {"<member_session_id>": {"memory_scope": "neutral_only", "affinity_scope": "chemistry"}}}
```

- Mentions must name members of the group; an unknown id returns
  `422 unprocessable`. A `member_scopes` key that is not a seated member is
  refused the same way, before anything is enqueued.
- `joined` makes the send a [join turn](#a-join-turn). Each id must name a
  member of the group; an unknown one returns `422 unprocessable` before
  anything is enqueued, and duplicates are dropped. `content` may be blank only
  when `joined` names somebody; otherwise a blank `content` returns
  `422 unprocessable`. The engine does not check when the members joined, so a
  client can open a group it just created by listing any of its members.
- An optional `expected_members: [member_session_id]` names the seats the
  client computed its checks against. When present and not the same set as the
  group's active members (order and duplicates do not matter), the send is
  refused with `409 members_changed` before anything is enqueued or any model
  is called; re-read the group and resend. The turn runs on the same member
  read, so on a matching send the director picks its speakers from exactly
  those seats. Absent: no check, and a
  member missing from `member_scopes` still runs on the defaults.
- `audit` takes the 1:1 caps (a violation returns `400 invalid_payload`) and
  rides each speaker's reply call; see [llm-audit.md](llm-audit.md).
- `image` means what it means on the 1:1 route: with it a picture the director
  gives a speaker is delivered, without it that speaker answers in text and the
  picture is [withheld](api-reference.md#a-withheld-picture).
  `image.force = true` returns `400 invalid_payload`, since a group turn
  has no single persona to force.
- A `byok` block returns `400 invalid_payload`.
- `409 group_empty` when the group has no member; `409 wrong_channel` when the
  session is not a group.
- A group stream counts toward the per-user in-flight stream cap;
  `429 rate_limited` at the cap.
- Resending a `client_msg_id`: while its turn is running, `409
  duplicate_in_progress`. Once the turn has settled, a replay re-emits each
  persisted row's `meta` (with `speaker_session_id`), `delta` and `done`, then
  `final`, or a terminal `error` when every row is a failed attempt. A replay
  carries no `cast`, `reasoning`, `speaker_error` or `image_request`.
  A turn that failed terminally without any assistant row returns
  `409 duplicate_failed`; send a fresh `client_msg_id`.

### Reused unchanged

These take a group session id as they are:

- `GET /comp/chat/{session_id}/history`;
- `GET /bff/v1/comp/chat/{session_id}/history`, with its cursors;
- `POST /comp/chat/{session_id}/read`;
- `GET /comp/chat/{session_id}/messages/{message_id}/image-request`.

History entries of a group carry `speaker_session_id` on assistant rows
(omitted otherwise). A client resolves a departed speaker's name through
session, then instance. A user row the members reacted to carries `reactions`,
and a member's line the user reacted to carries `reaction`
([reactions](#reactions)). The user row of a [join turn](#a-join-turn) carries
`joined`, the member session ids of that send, and its `content` may be blank; the
key is absent on every other row. A client draws its join notice from it.

### Routes that refuse a group session

A group session sent to a 1:1 route returns `409`. The 1:1 stream and async
send routes, `/v2/comp/session/{id}/open`, `/events` and `/effects` answer with
`code: wrong_channel`. Image edit and the video prompt
routes answer with their plain body, `{"error": "conflict", "message": …}`, whose `message` contains
`wrong_channel`. `GET /comp/chat/{user_id}/sessions` leaves groups out;
`/v2/comp/groups` lists them. Dreaming (the relationship scan) skips group
sessions, and group turns do not count toward it.

## One turn

```
POST /v2/comp/group/{gid}/message/stream
  └─ persist user row + claimed queue row (group session)
       └─ detached turn
            ├─ seat members: persona + affinity (read-only, decayed) → labels, rung
            ├─ director (streamed) ──► reasoning* ──► normalize | rule fallback
            │     └─ companion_decision_events (payload + reasoning)
            ├─ cast
            ├─ for each speaker, in order:
            │     build the reply request (this member's keys + [群聊] + group history)
            │     chat_companion stream ──► meta(speaker) delta* done [image_request]
            │     persist assistant rows (speaker_session_id)
            ├─ final
            ├─ settle the queue row
            └─ spawn post-process: memory and reactions (opt-in),
                                   both for a few members in a large group, then the views
                                   reader (once, when due); no affinity
```

The turn runs detached: a client that disconnects does not cancel it, and reads
the result from history. A resend of the same `client_msg_id` is answered as
described under [Send](#send).

Turns of one group are not serialized. A message sent while a relay is still
running starts a second relay at once; the two can interleave in history, and
a persona can speak in both.

**Seating.** The turn loads each member's persona and its 1:1 affinity. A
member whose persona instance is inactive is not seated that turn. Affinity is
read only: it is time-decayed and refreshed in memory, a member with no
affinity row yet gets the default in memory, and no row is created or written.
The snapshot is fixed for the turn, so a member kicked mid-turn may finish it.
Eight members load at a time.

**Speakers run one after another.** Each finishes, and its rows are persisted,
before the next starts. Every request is the 1:1 reply request, built with that
member's own keys: affinity and feeling clause, private and shared
memory recall, the user's [views](insights.md) as that member's affinity admits them
and, where configured, [by the sources a view needs and a roll per line](insights.md#chat-prompt),
[`[limits]`](memory-layers.md), world and stories context, items and wardrobe, the
local time and holiday, `prompt_traits` filtered by the tier, the 1:1 reply
plan and `TurnNudges` rolled from that member's affinity. Clothing comes from
the director's entry; with the
[wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
on, the director's `clothing` is not used, and the speaker's outfit line
carries her stored outfit, when it was stored in the last 45 minutes and the
steward dressed it, as on 1:1. With the steward on or off, a speaker without
clothing of her own also carries her stored outfit when it is what she changed
into for an accepted `ask_wear`. The stored outfit is one per persona instance,
shared with her 1:1 chat: her group picture stores what it dressed her in as a
1:1 picture does, written only while her own 1:1 session is live. `chat_companion` keeps its tier routing, retry chain,
fallback phrase, output filter and multi-bubble chaining. Every assistant row
a speaker writes carries `speaker_session_id`. A seat gets none of the situation
lines (what the user told a persona about their work, health and the like).

**The `[群聊]` block** is appended to each speaker's system prompt:

```

[群聊]
你现在在群聊「{title}」里。          ← 你现在在一个群聊里。 when untitled
你是这个群的管理员。                ← only when the speaker is an admin
在场的还有：
- {name}：{personality}；{relation}  ← each only when there is one; - {name} when neither
你刚被对方拉进这个群。              ← only on a join turn, for a speaker who just joined
只说你自己的话，不替别人说话，不在开头写名字。
```

`{relation}` is what that member is to the speaker, from her own side
([Relations between personas](world-system.md#relations-between-personas)). A
persona who is not in the group is not mentioned. An admin's line has `（管理员）`
after her name: `- {name}（管理员）：{personality}；{relation}`.

On a [join turn](#a-join-turn) a speaker who is not among the newcomers reads
`{name}、{name}刚被对方拉进这个群。` in place of `你刚被对方拉进这个群。`. On any
other turn neither line is there.

A speaker alone in the group gets `群里只有你和对方。` in place of the
`在场的还有：` line and its list.

**History a speaker sees.** The last `HISTORY_WINDOW` (20) group rows up to
the user row, plus the assistant rows earlier speakers persisted in this same
turn. A newer user message that arrived mid-relay is not included. This
speaker's own lines are `assistant`; the user's lines are `user` with the
prefix `用户：`; other personas' lines are `user` with the prefix `{name}：`
(`某位群友` when that persona is gone). The group transcript the director and
composer read skips empty non-image rows; an image row reads
`（发了一张照片）`. The user row of a [join turn](#a-join-turn) reads as its join line,
here and in the transcript, and is not skipped when its `content` is blank.

**Images.** Image availability is one value for the turn: whether
`[tasks.chat_image_prompt_compose]` is configured, as on 1:1. On a request with
no `image` block a speaker the director gave a picture is cast as `reply`, seats
no companion, and has `image_withheld: true` on the `meta` frame and the row.
For a `reply_text_image` entry the composer is spawned before the chat call
with that speaker's context, and the `image_request` frame follows the
speaker's `done`. The director's entry carries no image reference or aspect
ratio, so the 1:1 defaults apply.

**Prompt logs.** With `PROMPT_LOG_DIR` set, each speaker writes its own prompt
file keyed by the group session, with the speaker's member session id on a
`# speaker:` header line and at the end of the file name.

### Frames

```
reasoning*  (0..n, only with reasoning on)
cast
( meta → delta* → done → image_request?  |  meta → done{truncated:true} → speaker_error  |  speaker_error )  × speakers
final
```

A failed speaker emits `meta → done{truncated:true}` for each attempt and then
`speaker_error` when its chat chain is exhausted, or a bare `speaker_error`
when it leaves no row: its reply request could not be built, its image row
could not be persisted, or [the turn had no time left for it](#failure-and-settle). A terminal `error` can replace anything
after the first frame.

| Frame | Payload |
|---|---|
| `reasoning` | `{content}`: a reasoning delta from the director. A speaker's own reasoning comes as `{message_id, content}`, keyed by `message_id` like its `delta` (see [api-reference.md](api-reference.md)) |
| `cast` | `{speakers: [{member_session_id, action_type}]}`; `action_type` uses the `meta` wire values `reply` / `reply_image` / `reply_text_image`. Emitted after the rule fallback too, so a client can always show who is about to speak |
| `meta` | gains `speaker_session_id` on group turns; omitted on 1:1 turns, whose frames are unchanged. `image_withheld` is per speaker |
| `delta` / `done` / `image_request` | unchanged, keyed by `message_id`; `image_request` gains `companion` on a picture of two |
| `speaker_error` | `{speaker_session_id, code, message}`; non-terminal. A new frame rather than an `error` variant, because clients treat `error` as the end of the turn |
| `final` | the 1:1 shape; counters are summed over speakers, `filtered` / `prompt_injected` are true if any speaker's was, and `llm_attempts` / `gateway_errors` collect the failed attempts of the director, every speaker, any image composer and any wardrobe steward |

The engine only emits frames. Whether reasoning is shown in full, collapsed or
as a "thinking" indicator is the client's decision.

### Failure and settle

| Failure | Behavior |
|---|---|
| Director fails, is empty or is absent | Rule fallback; the audit row records the status |
| One speaker's chain is exhausted | `meta → done{truncated:true} → speaker_error` (the attempt row is persisted, as on 1:1); the relay continues with the next speaker |
| A speaker's request cannot be built, or its image row cannot be persisted | A bare `speaker_error`; the relay continues with the next speaker |
| Four fifths of `CHAT_QUEUE_GEN_TIMEOUT_SECS` are used and somebody has spoken | No further speaker starts. Each one left gets a bare `speaker_error` with the code `generation_timeout`, and the turn ends with `final` and runs its post-process |
| The composer fails | The text half lands; the `image_request` carries the speaker's portrait fallback and no `companion` |
| No speaker produced a reply | The stream ends with an `error` frame instead of `final`, and no post-process runs |
| `CHAT_QUEUE_GEN_TIMEOUT_SECS` expires while a speaker is still answering | One budget covers the director and every speaker. Speakers who finished stay persisted, the rest are skipped, and the terminal frame is `error generation_timeout`. No post-process runs: the finished speakers' lines stay, but the user's line reaches no member's memory for that turn |
| Settle | The turn settles `done` if any assistant row landed. A `system_error` notice, which carries no speaker, is written only when none did |
| Client disconnect | The turn completes and persists |
| The process dies mid-turn | The stale-claim reaper releases the claim, and the chat-queue worker settles a released group turn as unservable: failed, with one notice. A group turn is never re-driven in the background |

A failed speaker does not stop the relay: the other members are independent and
still answer. A group turn is a single attempt with no retry, and each speaker
is a single attempt too.

### A join turn

A send with `joined` lets the group react to the members the user has just added.
The user does not have to say anything:

```json
{"content": "", "client_msg_id": "…", "joined": ["<member_session_id>", "…"]}
```

Its frames, time budget, settle and replay are those of any turn.

**The row.** The user row stores `content` as sent, blank or not, and the ids in
`metadata.joined`. The director, the speakers and the picture composer read it, on
its own turn and later, as the join line:

```
（把{name}、{name}拉进了群聊）{content}
```

The names are in the order of `joined`, and the line ends at the parenthesis when
`content` is blank. A member who has since been removed keeps her name; `某位群友`
stands for one whose name cannot be resolved. On its own turn the join line takes
the place of the user's message: in the director's `[用户最新消息]`, in the user
message each speaker answers (after `用户：`) and in what the picture composer reads
as the user's text. On later turns it is that row's line in the transcript and in
every speaker's history. Two readers get `content` as sent and not the join line:
post-process, and a later speaker's [`[reactions]`](#reactions) section, which quotes
what the user said when a member reacted to the row.

**The director** reads who is new in a `[新成员]` line ([The director](#the-director)).
With blank `content` the normalized cast is cut to its first three speakers; with
text it is not cut.

**The rule fallback** casts the mentioned members first, all of them, then the
newcomers in the order of `joined` until the turn has three speakers, each with
`reply_text`. Nobody else is drawn. When no mentioned member and no newcomer is
seated, the [ordinary rule](#the-director) applies.

**The speakers** each read one more line in the `[群聊]` block, which says who was
just added ([One turn](#one-turn)).

**Afterwards**, a join turn with blank `content` runs no post-process: no memory row,
no reaction and no run of the views reader, which does not count the blank row as
a line either. With text, post-process runs as on any turn.

A newcomer whose persona instance is inactive is not seated. She is named in the
join line but not in `[新成员]` or the `[群聊]` line, and with no newcomer seated both
are absent.

## The director

One `[tasks.group_director]` call replaces the 1:1 PDE judge for a group turn:
it returns an ordered speaker list with a per-speaker action.

**Config.** The task takes `model`, `fallback`, `temperature`, `max_tokens`,
`structured_output` (default on) and a `filter_prompt` that sets the director's
taste. The shipped `examples/model_config.toml` carries an enabled example.

- Section absent: the rule fallback runs and group chat still works.
- Section present with a blank `filter_prompt`: the server refuses to boot.

Each attempt is bounded by the chat stream's per-attempt constants, and
OpenRouter's keepalives count as stream bytes, so a model that reasons for a
long time is not cut off.

**Reasoning** is turned on per deployment by a body rule; there is no separate
key:

```toml
[[providers.openrouter.body]]
tasks  = ["group_director"]
params = { reasoning = { effort = "medium" } }
```

Reasoning tokens stream to the client as `reasoning` frames, and the
full text is kept in the decision audit row. Content deltas are buffered and
parsed when the stream ends. If the call falls back to another model, that
model's reasoning keeps appending. Reasoning is display-only: it is not passed
to speakers and decides nothing. `reasoning = { exclude = true }` makes the
model reason but return no text, so no frames are sent. Reasoning tokens count
against `max_tokens`; bound them through the rule (`effort` or
`reasoning.max_tokens`) rather than by lowering `max_tokens`.

**The user message** is built by the engine and is not configurable, because
the engine parses what comes back. Sections appear in this order; an optional
section is omitted when it has nothing to say.

```
[群聊] {title}                                         ← only when a title is set
[成员]
- m1：{name}（{personality}）bond={bond_key} chemistry={chem_key} 亲密度=第 {rung} 档
- m2：{name} bond={bond_key} chemistry={chem_key} 亲密度=第 {rung} 档   ← no personality ⇒ no （…）
[成员关系]                                             ← only when two members have a relation
- m1 与 m2：{frith}。现在是{status}（正在冷战）。m1 眼中：{relation}；m2 眼中：{relation}   ← each part only when it exists
各人的心意只有本人知道，不要写进别人的 inner_state。
[图片能力] 本轮可发图={是|否}
[同框] 发图的发言人可用 with 指定一位同框成员（m1/m2），独自一人或不发图时为 null   ← only when a picture is available; the handles seated this turn
[最近群聊]
{transcript}                                           ← "（无）" when empty
[用户点名] {name}、{name}                               ← only when mentions are present
[新成员] {name}（m3）、{name}（m4）刚被用户拉进群。          ← only on a join turn

[用户最新消息]
{content}
```

Handles `m1`, `m2`, `m3` follow seat order. `bond_key` and `chem_key` are the
Bond and Chemistry tier keys; affinity reaches the director as tier labels and
a rung, never as numbers. Transcript lines are `用户：{content}` and
`{name}：{content}` (`{name}：（发了一张照片）` for an empty image row), joined
with `\n`.

An [admin](#admins)'s line has `[管理员]` right before `bond=`:
`- m1：{name}（{personality}）[管理员] bond=…`, or `- m2：{name} [管理员] bond=…`
with no personality.

On a [join turn](#a-join-turn) `[新成员]` lists the seated newcomers with their
handles, in the order of `joined`, and `{content}` is the join line. When the user
sent no text, the line goes on, after `刚被用户拉进群。`, with one more sentence:
`安排 1 到 3 位发言：新成员打招呼，或在场的成员招呼新成员，都可以。`

**Output:**

```json
{"speakers": [{"member": "m2", "action": "reply_text_image",
               "inner_state": "…", "reply_mode": null, "clothing": null, "with": "m1"}],
 "reason": "…"}
```

`member` is an enum over the handles present. `action` is `reply_text`,
`reply_image` or `reply_text_image`. `inner_state`, `reply_mode` and `clothing`
are optional: `inner_state` is a short mood folded into that speaker's prompt as
`[inner_state]`, `reply_mode` is `listen`, `follow`, `ask` or `judge`, and `clothing`
is her outfit; with the wardrobe steward on, `clothing` is not used. The 1:1 judge
writes none of these three. `with` is the handle of the one
member who is in the picture with the speaker, or `null`: a group picture
holds at most two people, the speaker and one companion.

**Normalization** (pure, in `eros-engine-core`): an unknown or unseated handle
is dropped; a repeated handle keeps its first occurrence; an image action on a
turn without image availability degrades to `reply_text` (an action only goes
down); a list that is empty afterwards counts as a director failure. `with` is
dropped, never an error, when it names no seated member, names the speaker's
own seat, or rides an action that carries no picture after that downgrade.

**A picture of two.** With a companion, the speaker's composer payload gains
one section after `[此刻穿着]`: `[同框人物]` with the companion's name,
appearance and personality, and the line
`这张图里有两个人：{speaker} 和 {companion}。`; the built-in composer prompt
knows the section. A picture also carries `[此刻状态]` after `[身体状态]` while the
speaker has an event live: the speaker's own state, never the companion's
([life-events-needs.md](life-events-needs.md#while-it-lasts)). It does not name [the cooldown of
a together action](life-events-needs.md#the-cooldown-of-a-together-action) the user started on 1:1,
so her picture here says nothing of that activity. When that state is sex together, or an
`asleep_together` whose ask carried `fkk`, the engine writes the speaker's `[此刻穿着]`,
什么都没穿, with no `[亲密]` section; a speaker whose `fear_cold` is `true` keeps a coat over it
as on 1:1 ([the coat](life-events-needs.md#the-coat)). A speaker whose world is `unclothed` wears 什么都没穿 in her picture and her reply, over every other line, with no coat and no steward ([a world without clothes](life-events-needs.md#a-world-without-clothes)). While her own `doing_makeup` or `changing_clothes` is the foreground, her line in both is half undone, as on 1:1, though a speaker whose `decorum` is `love` stays dressed for her makeup ([doing her makeup, changing clothes](life-events-needs.md#doing-her-makeup-changing-clothes)). What a together action put on her on 1:1, a swimsuit or a torn line included, reaches
the group as her [stored outfit](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in), inside its 45 minutes. Otherwise, with the wardrobe steward on, the
steward dresses the speaker; the companion is not in its payload. The `image_request` frame and
[`GET …/image-request`](api-reference.md#get-compchatsession_idmessagesmessage_idimage-request)
then carry `companion: {member_session_id, instance_id}`, so the client
fetches a second face reference and draws with both. When the composer chain
is exhausted and the wire prompt is the speaker's solo portrait, no
`companion` is sent; the compose audit row still records who was asked for.
The 1:1 path is unchanged.

**Rule fallback.** A few members speak `reply_text`. The mentioned ones come first, in
the order they were mentioned, and all of them speak. The others are drawn at random
until the turn has its number of speakers, itself drawn at random: from one to a quarter
of the people present, the user counted, rounded down.

| Seated members | Speakers, unless more are mentioned |
|---|---|
| 1 to 6 | 1 |
| 7 to 10 | 1 or 2 |
| 31 | 1 to 8 |
| 64 | 1 to 16 |

It
applies when the director fails, times out, returns unparseable output or an
empty list, and when `[tasks.group_director]` is absent. A
[join turn](#a-join-turn) has a cast of its own.

**Audit.** One `companion_decision_events` row per director run: the parsed
verdict, a `reasoning` key, the roster as the director saw it, and the
director's `generation_id`. See [llm-audit.md](llm-audit.md#group-director).

## What a group never does

- It runs **no affinity judge**, writes **no affinity** and touches **no ghost
  streak**. No member's `companion_affinity` row is created or written.
- Affinity is read from each member's 1:1 session: when the 1:1 relationship
  moves, the persona sounds different in the group from the next turn on. A
  speaker's `[relationship]` block carries the pair's status, composed relation (for an ex, the ex relation and the line on how she is with an ex)
  and cold war as in a 1:1 reply
  ([affinity-model.md](affinity-model.md#relationship)).
- A relationship conducted only in a group does not warm up there, and it cools
  under the 1:1 time decay, because no write refreshes its `updated_at`.
- A persona active only in groups does not count as active for stories.
- The member sessions' `last_active_at` does not move; the group's does.

## What reaches 1:1

Post-process is spawned once after `final` and never blocks the stream. A
turn that ends without `final` (no reply, or the generation timeout) runs
none, and neither does a [join turn](#a-join-turn) with blank `content`.

- **Memory.** The user's message is embedded once. With up to seven
  seated members, **every one of them**, whether or not it spoke, gets one
  private-layer row with the content `（群聊）用户：{message}` and `session_id` = the
  group. With more, only those who spoke or were mentioned get one: the others read the
  line in the group's recent history, and do not recall it in their 1:1 chats. No shared row is written.
  Each member write rechecks that the member session is not archived. See
  [memory-layers.md](memory-layers.md).
- **Views.** The user's line counts for the views reader, which runs at most once
  after the turn, when enough lines wait ([insights.md](insights.md)). There is no
  extraction call per speaker.
- **Not run:** affinity evaluation, the feeling-clause summary and ghost-streak
  updates.

## Reactions

Where the deployment configures
[`[tasks.chat_reaction]`](model-config.md#taskschat_reaction--she-reacts-to-the-users-message-opt-in),
the members may tap an emoji onto the user's message, as she does in a 1:1
chat. A group needs no configuration of its own: the block, its prompt and its
`probability` are the 1:1 ones.

- **Who rolls.** Every member seated for the turn rolls her own dice, whether
  or not she spoke, so one message can carry several reactions. With more than seven
  seated, seven drawn at random for the turn roll. The seats are
  the turn's snapshot: a member kicked mid-turn may still react to it. It is
  part of post-process, so only a turn at least one member answered rolls, and a
  [join turn](#a-join-turn) with blank `content` does not.
- **The call.** Each hit is one model call of that member's own, with her
  persona. The calls run together, and one that fails takes nothing from the
  others. The payload is the 1:1 one, read from the group: `[最近对话]` is the
  eight group rows before the user's, worded as the director's transcript is;
  `[她的回复]` is what she said this turn, `（无）` when she did not speak;
  `[群友的回复]` is what the other members said this turn, one `{name}：{text}`
  line each.
- **Storage.** One row per reaction in `engine.chat_message_reactions`: the
  message, the member's session, the emoji and when it was set. A member reacts
  to a message at most once, only on a user row of the group, and only while
  the group and her own 1:1 session are live. A reaction goes with its message
  and outlives its member: once her session is gone the row stays and names no
  one.
- **History.** A user row of a group carries `reactions`, an array of
  `{member_session_id, emoji, reacted_at}`, oldest first; the key is absent on
  a row without any, and `member_session_id` is omitted once that session is
  gone. No frame announces a reaction: the task ends after `final`, and a
  client reads history to draw it. A group's `last_message` and `unread_count`
  do not count reactions.
- **The next turn.** Every member who answers the following turn in text reads
  them once, in her `[reactions]` section (a member who only sends a picture
  does not): `你回了` for her own, the member's name for
  another's, `某位群友` for a member who is gone.

  ```
  [reactions]
  对方说的「我升职了…」，你回了 🎉
  对方说的「我升职了…」，小美回了 ❤️
  ```

The director does not read
reactions, and they move no affinity. At `probability = 0.25` a group of seven
or more averages 1.75 reactions a message; a deployment lowers `probability` to thin
them, for 1:1 and groups alike.

### The user's reaction on a member's line

The user reacts to a member's line with the 1:1 routes,
[`PUT` and `DELETE …/reaction`](api-reference.md#put-v2compsessionsession_idmessagemessage_idreaction),
given the group's session id and the line's message id. It needs no
configuration, and the allowed range is the deployment's
(`GET /v2/comp/reactions`).

- **One per line.** Another emoji replaces it, and `DELETE` clears it. The
  user's own row answers `409`, as in a 1:1 chat.
- **Storage.** On the line's own row, `engine.chat_messages.reaction` and
  `reacted_at`: the columns a 1:1 reaction uses.
- **History.** The line carries `reaction`, `{emoji, reacted_at}`. A user row
  of a group never carries `reaction`, and a member's line never carries
  `reactions`, so the key says whose it is.
- **The next turn.** Every member who answers the following turn in text reads
  it once, in the same `[reactions]` section and in the order things happened:
  the member whose line it is reads `你说的`, anyone else her name, and
  `某位群友` when the line's speaker is gone. The quote is cut as a 1:1
  `[reactions]` line cuts it: the line without its opening sentence and action
  blocks, 20 characters at most. A picture with no text reads `你发的照片`, or
  `小美发的照片`.

  ```
  [reactions]
  你说的「今晚吃什么」，对方回了 ❤️
  小美说的「早点睡」，对方回了 🔥
  ```

- It triggers no reply and moves no affinity, and no frame announces it.

## Not in v1

- Async send, voice, and user image upload (vision).
- User actions, gifts and tips.
- The persona's lingering effects, needs and feelings, sleep and life events: a speaker's prompt and the director's context carry none of them, and a group message does not wake her. A speaker's own events show in two places only. Her picture reads them for the composer's `[此刻状态]` and `[此刻穿着]`. Her reply reads them for its outfit line: half undone while `doing_makeup`, `changing_clothes` or an `fkk` event leaves her so, and torn by a fight or a spar in `battle_maidens`. The reply is not told what she is doing.
- Image edit and the video prompt composer.
- BYOK on the group route.
- Proactive group messages: the director only answers the user.
- More than one round per user turn: each member speaks at most once.
- Must-speak / may-speak dice weighted by affinity.
- A line in the transcript when a member is removed, or added without a [join turn](#a-join-turn): the roster states who is present.
- Dreaming over group sessions.
- A group turn moving what two personas are to each other: speakers and director read it, and only the world director's round changes it.
