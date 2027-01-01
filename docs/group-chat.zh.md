# 群聊

[English](group-chat.md) · [中文](group-chat.zh.md)

一位用户和至多 64 位角色在同一场对话里聊天。用户说一句话，有理由回应的角色按顺序开口，
每位都用自己的声音，带着自己和用户已有的关系。后面的发言者能听到前面的发言者刚说了什么。

群不会自己建立关系。每位角色的好感度留在它的 1:1 会话里，群里只读取它。

## 群是什么

- 群是一条 `channel = 'group'` 的 chat session，没有角色实例（`instance_id` 为 NULL）。
  它沿用其他 session 的轮次队列、历史游标、已读标记、图片请求恢复和 `llm_generations` 归因。
- 成员是调用者自己的 1:1 文本 session，**至多 64 个**（`MAX_GROUP_MEMBERS`）。成员顺序按
  `joined_at`。同一个角色实例在一个群里只能出现一次。
- 群有一个可空的 `title`：去掉首尾空白后 1 到 64 个字符，不含控制字符。没有标题的群仍然是群，
  客户端可以用成员名字拼一个显示名。`PATCH` 修改标题，`null` 清空。
- 解散群就是设置 `archived = true`，成员 session 不受影响。
- 归档一段关系（`DELETE /comp/instance/{instance_id}/sessions`）会在同一个事务里把该角色从所有群里
  移除，连同它的好感度和记忆。之后的轮次只在剩下的成员里选发言者。
- 群的存储是 `engine.chat_sessions`（`channel = 'group'`、`title`）、
  `engine.chat_session_members`（群、成员、`joined_at`、`is_admin`）、
  `engine.chat_messages.speaker_session_id`（每条 assistant 消息是谁说的）和
  `engine.chat_message_reactions`（成员给用户消息按的[表情](#成员按表情)）。用户给成员的消息按的表情
  存在那条消息自己的行上（`engine.chat_messages.reaction`、`reacted_at`）。

## 路由

所有路由都要求 JWT 用户拥有该群，否则 `404 group_not_found`。这些路由的拒绝响应体都是
`{code, message, user_message}`。

### 管理

| 方法 | 路径 | 请求体 / 效果 |
|---|---|---|
| `POST` | `/v2/comp/group` | `{title?, member_session_ids: [1..=7]}` → 群 DTO |
| `GET` | `/v2/comp/groups` | 调用者未归档的群，按 `last_active_at` 倒序 |
| `GET` | `/v2/comp/group/{group_id}` | 群 DTO |
| `PATCH` | `/v2/comp/group/{group_id}` | `{title}`；`null` 清空 |
| `POST` | `/v2/comp/group/{group_id}/members` | `{member_session_id}` |
| `PATCH` | `/v2/comp/group/{group_id}/members/{member_session_id}` | `{admin}`，布尔值：把成员设为或取消[管理员](#管理员) → 群 DTO |
| `DELETE` | `/v2/comp/group/{group_id}/members/{member_session_id}` | 踢出成员 |
| `DELETE` | `/v2/comp/group/{group_id}` | 解散 |

群 DTO：

```json
{"group_id": "…", "title": "周末爬山",
 "members": [{"member_session_id": "…", "instance_id": "…", "joined_at": "…", "admin": false}],
 "created_at": "…", "last_active_at": "…",
 "last_message": {"message_id": "…", "role": "assistant", "speaker_session_id": "…",
                  "preview": "山顶的风好大", "is_image": false, "sent_at": "…"},
 "unread_count": 3}
```

`last_message` 是群里最新一条可见的行，没有则为 `null`：`user` 或 `assistant` 行，
且有文字或有图。`speaker_session_id` 在 assistant 行上是发言人、在用户行上为 `null`；`preview` 是
去掉首尾空白后的前 120 个字符（只有图的行为空串，`is_image` 为 true）。客户端列群时不用再逐个拉 history。
只有空格、制表符和换行的文字在这里不算有文字，所以以空的 `content` 发出的[进群轮次](#进群轮次)，用户行不可见，也不会成为 `last_message`。

`unread_count` 是此刻用群的 id 调用 [`POST /comp/chat/{session_id}/read`](api-reference.zh.md#post-compchatsession_idread)
会盖章的行里、`last_message` 算作可见的那些：群里可见且没有 `read_at` 的 assistant 行。它总会出现，没有未读时为 `0`，
凡是带群 DTO 的响应都有。客户端用它给群列表打角标，群打开时调用已读路由来清零。

创建与加人时的拒绝情形：

| 条件 | 响应 |
|---|---|
| 群里已有 64 位成员 | `409 group_full` |
| 成员 session 不存在或不属于调用者 | `404 session_not_found` |
| 成员 session 不是 `text` session | `409 wrong_channel` |
| 成员 session 已归档 | `409 session_archived` |
| 另一位成员是同一个角色实例 | `409 instance_already_member` |
| 成员 session 属于 [BYOC](byoc.zh.md) 实例 | `400 byoc_unsupported` |
| 标题为空白、过长或含控制字符 | `422 invalid_title` |
| 创建时 `member_session_ids` 为空 | `422 unprocessable` |

踢出一个不在群里的 session，或对它设置 `admin`，返回 `404 member_not_found`。

被踢出的角色过去说过的话仍通过 `speaker_session_id` 保持归属。解散群时，它产生的记忆行保留：
它们属于成员各自的关系。

### 管理员

成员的 `admin` 表示用户有没有把这位角色设为群管理员。成员一开始都不是管理员，一个群可以有任意多位管理员。
这个标记在成员关系上，所以被踢出后再加进来的成员重新从不是管理员开始。

它只是一个身份，不带任何权力。管理员自己在 `[群聊]` 块里读到自己的身份，其他发言者在名单里读到（见[一轮](#一轮)），
导演在 `[成员]` 里读到（见[导演](#导演)）。没有任何规则、发言顺序或兜底会读它。

### 发送

`POST /v2/comp/group/{group_id}/message/stream` → SSE。只有流式，没有异步版本。

请求体：`content`、`client_msg_id`、`tier`、`prompt_traits`、
`user_timezone` / `user_country` / `user_region` / `user_language`、1:1 的 `image` 块、1:1 的 `audit` 块，
可选的 `mentions: [member_session_id]`（客户端 @ 用），可选的 `joined: [member_session_id]`（用户刚加进来的成员），以及可选的 `member_scopes`：以 `member_session_id`
为键的对象，每个值是 `{memory_scope?, affinity_scope?}`，类型与 1:1 发送相同。每位发言人用自己那份；
没给的成员，或份里缺的那个字段，走 engine 默认（`neutral_and_relationship`、`bond`），和以前每位发言人一样。
在 scope 之内，每位发言人还会按自己和用户的亲密度再收窄（见[亲密度门控](memory-layers.zh.md#亲密度门控)）。
这份映射不存储；1:1 发送给 scope 记什么，发言人那一行就记什么。

```json
{"content": "…", "client_msg_id": "…",
 "member_scopes": {"<member_session_id>": {"memory_scope": "neutral_only", "affinity_scope": "chemistry"}}}
```

- 点名必须是群里的成员，未知 id 返回 `422 unprocessable`。`member_scopes` 里不是座上成员的键同样拒绝，
  在入队之前。
- 带 `joined` 的发送是一次[进群轮次](#进群轮次)。每个 id 都必须是群里的成员，未知 id 在入队之前返回 `422 unprocessable`，
  重复的 id 去掉。只有 `joined` 里有成员时 `content` 才可以为空白，否则空白的 `content` 返回 `422 unprocessable`。
  engine 不检查成员是什么时候加入的，所以客户端刚建好一个群时，可以列出其中任意几位成员来开场。
- 可选的 `expected_members: [member_session_id]` 写明客户端做检查时依据的那组座位。带了它、且与群当前
  在座成员不是同一个集合（顺序与重复不计）时，发送以 `409 members_changed` 拒绝，在入队与调用任何模型之前；
  客户端重新读群后再发。本轮用的就是这一次读到的成员，所以匹配通过的发送，导演只会从这些座位里挑发言人。
  不带：不做这项检查，`member_scopes` 里没给的成员照旧走默认值。
- `audit` 沿用 1:1 的上限（超限返回 `400 invalid_payload`），随每位发言者的回复调用发出；
  见 [llm-audit.zh.md](llm-audit.zh.md)。
- `image` 的含义与 1:1 路由相同：带了它，导演给发言者安排的图会交付；不带，那位发言者只回文字，图[不交付](api-reference.zh.md#a-withheld-picture)。
  `image.force = true` 返回 `400 invalid_payload`，因为群聊轮次没有可以强制的单个角色。
- 带 `byok` 块返回 `400 invalid_payload`。
- 群里没有成员时 `409 group_empty`；session 不是群时 `409 wrong_channel`。
- 群的流计入每用户的并发流上限，达到上限时 `429 rate_limited`。
- 重发同一个 `client_msg_id`：轮次还在进行时返回 `409 duplicate_in_progress`。轮次结算之后则是重放：
  按落库的每一行重发 `meta`（带 `speaker_session_id`）、`delta` 和 `done`，最后是 `final`；
  如果每一行都是失败的尝试，最后是一个终止性的 `error`。重放不带 `cast`、`reasoning`、
  `speaker_error` 和 `image_request`。轮次终止性失败且没有任何 assistant 行时返回
  `409 duplicate_failed`，需要换一个新的 `client_msg_id`。

### 原样复用的路由

下列路由原样接受群 session id：

- `GET /comp/chat/{session_id}/history`；
- `GET /bff/v1/comp/chat/{session_id}/history`，含游标；
- `POST /comp/chat/{session_id}/read`；
- `GET /comp/chat/{session_id}/messages/{message_id}/image-request`。

群的历史条目里，assistant 行带 `speaker_session_id`（其余省略）。客户端通过 session 再到
instance 解析已离群发言者的名字。成员按过表情的用户行带 `reactions`，
用户按过表情的成员消息带 `reaction`（见[成员按表情](#成员按表情)）。[进群轮次](#进群轮次)的用户行带 `joined`，
即那次发送列出的成员 session id，它的 `content` 可能为空白；其他行都没有这个键。客户端据此画出进群提示。

### 拒绝群 session 的路由

把群 session 发给 1:1 路由会返回 `409`。1:1 的流式与异步发送、`/v2/comp/session/{id}/open`、
`/events` 和 `/effects` 的响应带 `code: wrong_channel`。改图和视频提示词路由用它们的普通响应体
`{"error": "conflict", "message": …}`，`message` 里含 `wrong_channel`。
`GET /comp/chat/{user_id}/sessions` 不列出群，群由 `/v2/comp/groups` 返回。
dreaming（关系扫描）跳过群 session，群聊轮次也不计入扫描。

## 一轮

```
POST /v2/comp/group/{gid}/message/stream
  └─ 写入用户行 + 已认领的队列行（群 session）
       └─ 分离执行的轮次
            ├─ 入座：角色 + 好感度（只读、已衰减）→ 档位标签、intimacy 档
            ├─ 导演（流式）──► reasoning* ──► 规整 | 规则兜底
            │     └─ companion_decision_events（payload + reasoning）
            ├─ cast
            ├─ 每位发言者依次：
            │     构建回复请求（该成员自己的键 + [群聊] + 群历史）
            │     chat_companion 流 ──► meta(speaker) delta* done [image_request]
            │     写入 assistant 行（speaker_session_id）
            ├─ final
            ├─ 结算队列行
            └─ 启动 post-process：记忆、按表情（opt-in），
                                   大群里两者都只涉及一部分成员；然后是观念读取
                                   （一次，到量时）；不碰好感度
```

轮次是分离执行的：客户端断线不会取消它，之后从历史里读结果。重发同一个 `client_msg_id` 时的响应见
[发送](#发送)。

同一个群的轮次不串行。接力还在进行时发来的新消息会立刻开始第二场接力；两场接力在历史里可能交错，
同一位角色也可能在两场里都开口。

**入座。** 轮次为每位成员加载角色和它的 1:1 好感度。角色实例未激活的成员这一轮不入座。好感度只读：
在内存里做时间衰减和端点刷新，还没有好感度行的成员在内存里取默认值，不会创建或写入任何行。
成员快照在整轮里固定，所以轮次中途被踢出的成员可能把这一轮说完。
一次同时加载八位成员。

**发言者依次运行。** 每位说完、行落库之后，下一位才开始。每个请求都是 1:1 的回复请求，用该成员
自己的键构建：好感度与感受分句、私有层与共享层记忆召回、按该成员好感度放行的用户[观念](insights.zh.md)（部署配置了的话，还要看[观念需要的来源，并逐行掷骰](insights.zh.md#聊天-prompt)）、[`[limits]`](memory-layers.zh.md)、世界与故事上下文、
物品与衣柜、当地时间与节日、按档位过滤的 `prompt_traits`、1:1 的回复计划，以及按该成员好感度
掷出的 `TurnNudges`。穿着来自导演给这位成员的条目；开启[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)时不使用导演的 `clothing`，
发言人的穿着一行带的是她存下的穿着，前提是它在最近 45 分钟内存下、由服装管家定，和 1:1 相同。不论开不开服装管家，
自己没有穿着的发言人，在她存下的穿着是为被接受的 `ask_wear` 换上的那一身时，也会带上它。存下的穿着每个角色实例一份，
和她的 1:1 聊天共用：她在群里的图和 1:1 的图一样存下给她定的穿着，只在她自己的 1:1 session 还有效时才写入。`chat_companion` 的档位路由、重试链、
兜底话术、输出过滤和多气泡串联都不变。发言者写入的每条 assistant 行都带 `speaker_session_id`。入座成员拿不到任何处境行（用户对某个角色说过的工作、健康这类情况）。

**`[群聊]` 块**追加在每位发言者的 system prompt 后面：

```

[群聊]
你现在在群聊「{title}」里。          ← 没有标题时是：你现在在一个群聊里。
你是这个群的管理员。                ← 仅在发言者是管理员时
在场的还有：
- {name}：{personality}；{relation}  ← 各自有才出现；都没有时是：- {name}
你刚被对方拉进这个群。              ← 仅在进群轮次，给刚进群的发言者
只说你自己的话，不替别人说话，不在开头写名字。
```

`{relation}` 是那位成员对发言者来说是什么人，只取发言者自己这一边（见[角色之间的关系](world-system.zh.md#角色之间的关系)）。
不在群里的角色不会被提到。管理员那一行在名字后面带 `（管理员）`：`- {name}（管理员）：{personality}；{relation}`。

在[进群轮次](#进群轮次)里，不在新成员之列的发言者读到的不是 `你刚被对方拉进这个群。`，而是
`{name}、{name}刚被对方拉进这个群。`。其他轮次两行都没有。

群里只有这位发言者时，`在场的还有：` 那一行和后面的列表换成一行 `群里只有你和对方。`

**发言者看到的历史。** 截至用户行的最近 `HISTORY_WINDOW`（20）条群消息，加上本轮前面的发言者已经
落库的 assistant 行。轮次进行中到达的更新的用户消息不包含在内。这位发言者自己的话是 `assistant`；
用户的话是 `user`，前缀 `用户：`；其他角色的话是 `user`，前缀 `{name}：`（该角色已不在时用
`某位群友`）。导演和图片合成器读取的群转录会跳过内容为空的非图片行；图片行读作
`（发了一张照片）`。[进群轮次](#进群轮次)的用户行在这里和群转录里都读作它的进群行，`content` 为空白时也不跳过。

**图片。** 本轮是否可发图是一个值，与 1:1 相同，看有没有配置 `[tasks.chat_image_prompt_compose]`。请求没有 `image` 块时，
导演安排了图的发言者在 `cast` 里是 `reply`，没有同框成员，`meta` 帧和落库的行带 `image_withheld: true`。对于 `reply_text_image` 条目，合成器在聊天调用
之前、带着该发言者的上下文启动，`image_request` 帧跟在该发言者的 `done` 之后。导演的条目不带图片
引用和宽高比，所以沿用 1:1 的默认值。

**Prompt 日志。** 设置了 `PROMPT_LOG_DIR` 时，每位发言者各写一个 prompt 文件，以群 session 为键，
发言者的成员 session id 写在 `# speaker:` 头行里，也写在文件名末尾。

### 帧

```
reasoning*  （0..n 条，仅在开启推理时）
cast
( meta → delta* → done → image_request?  |  meta → done{truncated:true} → speaker_error  |  speaker_error )  × 发言者
final
```

失败的发言者有两种帧序列：聊天链用尽时，每次尝试发一对 `meta → done{truncated:true}`，最后发
`speaker_error`；没有留下任何行就失败时（回复请求构建失败、图片行落库失败，或[这一轮已没有时间留给它](#失败与结算)），只发一个
`speaker_error`。第一帧之后的任何位置都可能被一个终止性的 `error` 取代。

| 帧 | 载荷 |
|---|---|
| `reasoning` | `{content}`：导演的一段推理增量。发言人自己的推理以 `{message_id, content}` 出现，和它的 `delta` 一样按 `message_id` 对应（见 [api-reference.zh.md](api-reference.zh.md)）|
| `cast` | `{speakers: [{member_session_id, action_type}]}`；`action_type` 用 `meta` 的线上取值 `reply` / `reply_image` / `reply_text_image`。规则兜底之后同样会发，客户端始终能显示谁即将发言 |
| `meta` | 群聊轮次多一个 `speaker_session_id`；1:1 轮次省略，帧不变。`image_withheld` 按发言人各自给出 |
| `delta` / `done` / `image_request` | 不变，以 `message_id` 为键；双人图的 `image_request` 多一个 `companion` |
| `speaker_error` | `{speaker_session_id, code, message}`；非终止。它是新帧而不是 `error` 的变体，因为客户端把 `error` 当作轮次结束 |
| `final` | 与 1:1 形状相同；计数在各发言者之间求和，`filtered` / `prompt_injected` 只要有一位发言者为真就为真，`llm_attempts` / `gateway_errors` 汇总导演、每位发言者、图片合成器和服装管家失败的尝试 |

引擎只负责发帧。推理是完整展示、折叠还是只显示"思考中"，由客户端决定。

### 失败与结算

| 失败 | 行为 |
|---|---|
| 导演失败、返回空或未配置 | 规则兜底；审计行记录状态 |
| 某位发言者的链用尽 | `meta → done{truncated:true} → speaker_error`（尝试行照 1:1 的方式落库）；接力继续，轮到下一位 |
| 某位发言者的请求构建失败，或图片行落库失败 | 只发一个 `speaker_error`；接力继续，轮到下一位 |
| `CHAT_QUEUE_GEN_TIMEOUT_SECS` 已用掉五分之四，且已经有人开口 | 不再开始下一位发言者。剩下的每位各发一个 `speaker_error`，code 是 `generation_timeout`；这一轮以 `final` 结束，并照常运行 post-process |
| 图片合成器失败 | 文字部分照常落库；`image_request` 带发言人的单人肖像兜底，不带 `companion` |
| 没有任何发言者产出回复 | 流以 `error` 帧结束，不发 `final`，也不运行 post-process |
| 某位发言者还在回答时 `CHAT_QUEUE_GEN_TIMEOUT_SECS` 到期 | 导演和所有发言者共用一份预算。已经说完的发言者保留，其余跳过，终止帧是 `error generation_timeout`。不运行 post-process：已说完的发言者的话留在历史里，但这一轮用户说的话不会进入任何成员的记忆 |
| 结算 | 只要有一条 assistant 行落库，这一轮就结算为 `done`；一条都没有时才写 `system_error` 通知，该通知不带发言者 |
| 客户端断线 | 轮次照常完成并落库 |
| 进程在轮次中途死亡 | 陈旧认领回收器释放认领，聊天队列 worker 把被释放的群聊轮次结算为无法服务：失败，附一条通知。群聊轮次不会在后台被重新驱动 |

某位发言者失败不会中断接力：其他成员是独立的，照样回答。群聊轮次只尝试一次、不重试，每位发言者也只尝试一次。

### 进群轮次

带 `joined` 的发送让群里对用户刚加进来的成员作出反应。用户可以什么都不说：

```json
{"content": "", "client_msg_id": "…", "joined": ["<member_session_id>", "…"]}
```

它的帧、时间预算、结算和重放与任何一轮相同。

**用户行。** 用户行按原样存下 `content`，不论是否空白，id 存在 `metadata.joined` 里。不论在这一轮还是之后，导演、发言者和图片合成器
读到的这一行都是进群行：

```
（把{name}、{name}拉进了群聊）{content}
```

名字按 `joined` 的顺序排列；`content` 为空白时，这一行到括号为止。之后被移出群的成员仍用她的名字，名字解析不到的写作 `某位群友`。
在它自己的这一轮，进群行占据用户消息的位置：导演的 `[用户最新消息]`、每位发言者要回答的那条用户消息（前面有 `用户：`），
以及图片合成器读到的用户文字。之后的轮次里，它是这一行在群转录和每位发言者历史里的样子。有两处读的是原样的 `content`，不是进群行：post-process，以及之后发言者的 [`[reactions]`](#成员按表情) 段，成员给这一行按过表情时，那里引用的是用户说的话。

**导演**在 `[新成员]` 一行里读到谁是新来的（见[导演](#导演)）。`content` 为空白时，规整后的发言者列表只留前三位；有文字时不截。

**规则兜底**先选被点名的成员，全部开口，再按 `joined` 的顺序选新成员，补到这一轮有三位发言者为止，每位都是 `reply_text`。
不再抽别人。被点名的成员和新成员都没有入座时，按[平常的规则](#导演)来。

**发言者**各自在 `[群聊]` 块里多读一行，写明谁刚被加进来（见[一轮](#一轮)）。

**这一轮之后**，`content` 为空白的进群轮次不运行 post-process：不写记忆行，不按表情，也不运行观念读取；观念读取也不把这条空白行算作一行。
有文字时，post-process 和任何一轮一样运行。

角色实例未激活的新成员不入座。进群行里有她的名字，`[新成员]` 和 `[群聊]` 的那一行里没有；没有一位新成员入座时，这两处都不出现。

## 导演

一次 `[tasks.group_director]` 调用在群聊轮次里取代 1:1 的 PDE 判官：它返回一个有序的发言者列表，
每位发言者带各自的动作。

**配置。** 任务支持 `model`、`fallback`、`temperature`、`max_tokens`、`structured_output`（默认开）
和决定导演口味的 `filter_prompt`。随仓库发布的 `examples/model_config.toml` 带了一份已启用的示例。

- 任务块缺失：走规则兜底，群聊照常工作。
- 任务块存在但 `filter_prompt` 为空白：服务器拒绝启动。

每次尝试受聊天流的单次尝试常量约束，OpenRouter 的 keepalive 算作流字节，所以推理很久的模型不会被切断。

**推理**由部署方通过 body 规则打开，没有单独的 key：

```toml
[[providers.openrouter.body]]
tasks  = ["group_director"]
params = { reasoning = { effort = "medium" } }
```

推理 token 以 `reasoning` 帧流给客户端，完整文本保存在决策审计行里。内容增量会被缓冲，
流结束后再解析。调用回退到别的模型时，那个模型的推理继续追加。推理只用于展示：不会传给发言者，
也不决定任何事。`reasoning = { exclude = true }` 表示模型照常推理但不返回文本，因此不发帧。
推理 token 计入 `max_tokens`；用这条规则（`effort` 或 `reasoning.max_tokens`）去限制，
而不是调低 `max_tokens`。

**用户消息**由引擎构建，不可配置，因为引擎要解析返回内容。各段按下面的顺序出现；可选的段落在没有
内容时整段省略。

```
[群聊] {title}                                         ← 仅在设置了标题时
[成员]
- m1：{name}（{personality}）bond={bond_key} chemistry={chem_key} 亲密度=第 {rung} 档
- m2：{name} bond={bond_key} chemistry={chem_key} 亲密度=第 {rung} 档   ← 没有 personality 就没有 （…）
[成员关系]                                             ← 仅在有两位成员存在关系时
- m1 与 m2：{frith}。现在是{status}（正在冷战）。m1 眼中：{relation}；m2 眼中：{relation}   ← 每一部分有才出现
各人的心意只有本人知道，不要写进别人的 inner_state。
[图片能力] 本轮可发图={是|否}
[同框] 发图的发言人可用 with 指定一位同框成员（m1/m2），独自一人或不发图时为 null   ← 仅在本轮可发图时；列的是本轮入座的代号
[最近群聊]
{transcript}                                           ← 为空时写 "（无）"
[用户点名] {name}、{name}                               ← 仅在有点名时
[新成员] {name}（m3）、{name}（m4）刚被用户拉进群。          ← 仅在进群轮次

[用户最新消息]
{content}
```

句柄 `m1`、`m2`、`m3` 按入座顺序。`bond_key` 和 `chem_key` 是 Bond 与 Chemistry 的档位 key；
好感度以档位标签和 intimacy 档的形式交给导演，从不给数值。转录行是 `用户：{content}` 和
`{name}：{content}`（图片行内容为空时是 `{name}：（发了一张照片）`），用 `\n` 连接。

[管理员](#管理员)那一行在 `bond=` 前面带 `[管理员]`：`- m1：{name}（{personality}）[管理员] bond=…`，
没有 personality 时是 `- m2：{name} [管理员] bond=…`。

在[进群轮次](#进群轮次)里，`[新成员]` 按 `joined` 的顺序列出入座的新成员和各自的句柄，`{content}` 是进群行。用户没有发文字时，
这一行在 `刚被用户拉进群。` 之后再接一句：`安排 1 到 3 位发言：新成员打招呼，或在场的成员招呼新成员，都可以。`

**输出：**

```json
{"speakers": [{"member": "m2", "action": "reply_text_image",
               "inner_state": "…", "reply_mode": null, "clothing": null, "with": "m1"}],
 "reason": "…"}
```

`member` 是当前存在的句柄上的枚举。`action` 是 `reply_text`、`reply_image` 或 `reply_text_image`。
`inner_state`、`reply_mode`、`clothing` 可选：`inner_state` 是一段简短的心情，作为 `[inner_state]` 写进该发言者的 prompt；`reply_mode` 取 `listen`、`follow`、`ask` 或 `judge`；`clothing` 是她的穿着，开启服装管家时不使用。1:1 判官不写这三项。`with` 是和发言人同框的那一位成员的句柄，
没有则为 `null`：一张群聊图最多两个人，发言人加一位同框成员。

**规整**（纯函数，在 `eros-engine-core`）：未知或未入座的句柄丢弃；重复的句柄保留第一次出现；
没有图片能力的轮次上，图片动作降为 `reply_text`（动作只降不升）；规整后列表为空，按导演失败处理。
`with` 指到非座上成员、指到发言人自己，或挂在降级后不带图的动作上时，静默丢弃，不报错。

**双人图。** 有同框成员时，发言人的 composer payload 在 `[此刻穿着]` 之后多一段 `[同框人物]`：
同框成员的名字、外貌与性格，以及一句 `这张图里有两个人：{发言人} 和 {同框成员}。`；内建的 composer
提示词认得这一段。发言人有事件在进行时，图的 payload 还在 `[身体状态]` 之后带一段 `[此刻状态]`：写的是发言人自己的状态，
从不写同框成员的（见 [life-events-needs.zh.md](life-events-needs.zh.md#持续期间)）。用户在 1:1 里开始的一起做的动作，它的[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)不写在这里，所以她在群聊里的图不提那件事。这个状态是一起上床，或邀请时带了 `fkk` 的 `asleep_together` 时，engine 把发言人的 `[此刻穿着]` 写成 什么都没穿，没有 `[亲密]` 这一段；`fear_cold` 为 `true` 的发言人外面披着一件外套，和 1:1 相同（见[那件外套](life-events-needs.zh.md#那件外套)）。世界是 `unclothed` 的发言人，图里和回复里都是 什么都没穿，盖过其他每一行，不披外套，也不问服装管家（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。她自己的 `doing_makeup` 或 `changing_clothes` 是前景时，两处她的那一行都解开一半，和 1:1 相同，只是 `decorum` 为 `love` 的发言人化妆时照常穿着（见[化妆与换衣服](life-events-needs.zh.md#化妆与换衣服)）。一起做的动作在 1:1 里让她穿上的（泳衣、撕破的那一行都算），在 45 分钟之内作为她[存下的穿着](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)带进群聊。除此之外，开启服装管家时由服装管家给发言人定穿着，同框成员不在它的载荷里。随后 `image_request` 帧和
[`GET …/image-request`](api-reference.zh.md#get-compchatsession_idmessagesmessage_idimage-request)
都带 `companion: {member_session_id, instance_id}`，客户端据此再取一张脸的参考图，两张一起画。
composer 链路耗尽、wire prompt 退回发言人单人肖像时，不发 `companion`；compose 审计行仍记录当时要的是谁。
1:1 路径不变。

**规则兜底。** 由几位成员各说一句 `reply_text`。被点名的排在前面，按点名的顺序，全部开口；其余随机抽，
补到这一轮的发言人数为止。人数也是随机的：从 1 到在场总人数（含用户）的四分之一，向下取整。

| 入座成员 | 发言人数（点名的更多时以点名为准） |
|---|---|
| 1 到 6 | 1 |
| 7 到 10 | 1 或 2 |
| 31 | 1 到 8 |
| 64 | 1 到 16 |

导演失败、超时、返回无法解析的输出或
空列表时，以及 `[tasks.group_director]` 缺失时，都会走它。[进群轮次](#进群轮次)有自己的选法。

**审计。** 每次导演运行写一行 `companion_decision_events`：解析后的裁决、一个 `reasoning` 键、导演
当时看到的名单，以及导演的 `generation_id`。见 [llm-audit.zh.md](llm-audit.zh.md#群聊导演)。

## 群从不做的事

- 它**不跑好感度判官**，**不写好感度**，**不碰 ghost streak**。任何成员的 `companion_affinity` 行
  都不会被创建或写入。
- 好感度从各成员的 1:1 会话读取：1:1 关系有变化，这位角色在群里从下一轮起就换了口吻。发言人的 `[relationship]` 段和 1:1 回复一样带这一对的关系状态、组合关系（前任则是前任关系和怎么与前任相处的那一行）和冷战（见 [affinity-model.zh.md](affinity-model.zh.md#relationship)）。
- 只在群里维系的关系不会在群里升温，并且会按 1:1 的时间衰减变冷，因为没有任何写入刷新它的
  `updated_at`。
- 只在群里活跃的角色，不算 stories 意义上的活跃。
- 成员 session 的 `last_active_at` 不会变动，群的会变。

## 进入 1:1 的内容

post-process 在 `final` 之后启动一次，从不阻塞流。没有走到 `final` 就结束的轮次（没有回复，或生成超时）
不运行 post-process，`content` 为空白的[进群轮次](#进群轮次)也不运行。

- **记忆。** 用户消息只 embed 一次。入座成员不超过七位时，**每一位**不论有没有开口，都在私有层
  得到一行，内容是 `（群聊）用户：{message}`，`session_id` 是群。超过七位时，只有开了口或被点名的成员得到这一行：
  其他成员在群的最近历史里读得到这句话，但在 1:1 里不会想起它。不写共享层的行。每次成员写入都会复查该成员 session
  没有被归档。见 [memory-layers.zh.md](memory-layers.zh.md)。
- **观念。** 用户这句话计入观念读取；读取在一轮之后、攒够行数时最多跑一次
  （[insights.zh.md](insights.zh.md)）。不按发言者做任何抽取调用。
- **不运行：**好感度评估、感受分句摘要和 ghost streak 更新。

## 成员按表情

部署配了 [`[tasks.chat_reaction]`](model-config.zh.md#taskschat_reaction--她给用户消息按表情opt-in) 时，
群成员可以给用户的消息按一个 emoji，和她在 1:1 聊天里一样。群不需要另外的配置：用的就是 1:1 的那个块、
那份提示词和那个 `probability`。

- **谁来掷。** 这一轮入座的每位成员各掷一次，不管她这一轮有没有开口，所以一条消息可以有好几个 reaction。
  入座超过七位时，每轮随机抽七位来掷。
  入座名单是这一轮的快照：中途被踢的成员仍可能按上。它属于 post-process，所以只有至少一位成员回复了的轮次才掷，
  `content` 为空白的[进群轮次](#进群轮次)不掷。
- **调用。** 每掷中一次，就是那位成员自己的一次模型调用，带她自己的人格。这些调用一起跑，一个失败不影响别的。
  载荷是 1:1 的那一份，从群里读：`[最近对话]` 是用户这条消息之前群里的八行，写法和导演读的对话记录相同；
  `[她的回复]` 是她这一轮说的话，没开口时为 `（无）`；`[群友的回复]` 是其他成员这一轮说的话，每行一条 `{name}：{text}`。
- **存储。** 每个 reaction 在 `engine.chat_message_reactions` 里占一行：消息、成员的 session、emoji 和按下的时间。
  一位成员对一条消息最多按一次，只按在这个群的用户行上，也只在群和她自己的 1:1 session 都仍然有效时写入。
  reaction 跟着它的消息走，但活得比按它的成员久：她的 session 没了之后，这一行还在，只是不再指向谁。
- **历史。** 群的用户行带 `reactions`，是 `{member_session_id, emoji, reacted_at}` 的数组，按时间从早到晚；
  没有 reaction 的行不带这个键，那位成员的 session 没了之后 `member_session_id` 省略。没有帧通知 reaction：
  任务在 `final` 之后才结束，客户端读历史来画它。群的 `last_message` 和 `unread_count` 不把 reaction 算进去。
- **下一轮。** 下一轮用文字回复的每位成员都会在自己的 `[reactions]` 段里读到它们，只读一次（只发图的成员读不到）：自己按的写作 `你回了`，
  别的成员按的写那位成员的名字，已经不在的成员写作 `某位群友`。

  ```
  [reactions]
  对方说的「我升职了…」，你回了 🎉
  对方说的「我升职了…」，小美回了 ❤️
  ```

导演不读 reaction，
reaction 也不影响亲密度。`probability = 0.25` 时，七人及以上的群平均每条消息 1.75 个 reaction；想少一些就调低
`probability`，1:1 和群一起变。

### 用户给成员的消息按表情

用户用 1:1 的那两条路由给成员的消息按表情：
[`PUT` 和 `DELETE …/reaction`](api-reference.zh.md#put-v2compsessionsession_idmessagemessage_idreaction)，
传群的 session id 和那条消息的 id。不需要任何配置，允许的范围就是部署的那一份
（`GET /v2/comp/reactions`）。

- **每条消息一个。** 再按一个 emoji 会替换原来的，`DELETE` 撤掉。对用户自己的行返回 `409`，和 1:1 一样。
- **存储。** 存在那条消息自己的行上，`engine.chat_messages.reaction` 和 `reacted_at`，也就是 1:1 的 reaction 用的那两列。
- **历史。** 那条消息带 `reaction`，即 `{emoji, reacted_at}`。群的用户行从不带 `reaction`，成员的消息从不带
  `reactions`，所以看键名就知道是谁按的。
- **下一轮。** 下一轮用文字回复的每位成员都会在同一个 `[reactions]` 段里读到它，只读一次，按发生的先后排列：
  被按的那位读到 `你说的`，其他人读到她的名字，那条消息的发言者已经不在时写作 `某位群友`。
  引用的截法和 1:1 的 `[reactions]` 一样：去掉开头那一句和动作块，最多 20 个字。
  没有文字的图片写作 `你发的照片` 或 `小美发的照片`。

  ```
  [reactions]
  你说的「今晚吃什么」，对方回了 ❤️
  小美说的「早点睡」，对方回了 🔥
  ```

- 它不触发回复，不影响亲密度，也没有帧通知。

## v1 不包含

- 异步发送、语音，以及用户上传图片（vision）。
- 用户动作、礼物和打赏。
- 角色的余效、需求和情绪、睡眠和生活事件：发言者的 prompt 和导演的上下文都不带这些，群里的消息也不会把她叫醒。发言者自己的事件只在两处看得到。她的图读它们，用于合成器的 `[此刻状态]` 和 `[此刻穿着]`。她的回复只用它们写穿着那一行：`doing_makeup`、`changing_clothes` 或带 `fkk` 的事件让她半脱时，这一行解开一半；在 `battle_maidens` 里并肩作战或切磋时，这一行是撕破的。回复里不会写她正在做什么。
- 改图和视频提示词合成器。
- 群路由上的 BYOK。
- 群里的主动消息：导演只回应用户。
- 每个用户轮次多于一轮发言：每位成员最多说一次。
- 按好感度加权的必说 / 可说骰子。
- 成员被移出，或不经[进群轮次](#进群轮次)加入时，在转录里写一行：名单本身说明了谁在场。
- 对群 session 做 dreaming。
- 用群聊改变角色之间的关系：发言者和导演会读到它，只有世界导演的回合会改变它。
