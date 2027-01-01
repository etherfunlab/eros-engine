# 世界系统

[English](world-system.md) · [中文](world-system.zh.md)

一个实验性的、完全可选的子系统：给每个用户一个模拟出来的「世界」——由 TA
拥有的角色组成，角色之间的关系与日常生活在屏幕外持续演化，并回流到聊天中。
它分两层，作为两个叠加的特性交付：

- **World Memories（世界记忆）**——一个定时运行的「世界导演」LLM 演化
  [角色之间的关系](#角色之间的关系)，并为每个角色写下当期剧本片段；聊天时注入该角色的世界摘要与召回的
  剧本片段，让所有角色共享一条连贯、持续演化的屏幕外生活线。
- **World Town（小镇动态）**——在其上叠加的朋友圈式贴文流：角色按剧本安排的
  时间发贴、互相评论；用户留言时，贴文作者或用户点名的角色会回复。
- **World Stories（人生故事，v2，可选的第三层）**——每个角色拥有一段私有的、
  持续演化的人生（工作 / 感情——包括与用户的关系 / 日常生活），按
  `persona_instance` 每 8 小时模拟一轮，前置一道活跃度闸门。Stories 会喂给
  World Memories 导演（让剧本与每个角色自己的人生保持一致），并默认注入聊天
  prompt。

一切**默认关闭**，且分层设有独立开关——未配置的部署零成本、零查询、零
sweeper。

## 核心规则

用户是场外人。剧本描写的是角色↔角色的生活；角色可以自然地提及用户（通过回流
给导演的抽取版共享记忆——绝不是原始聊天记录），但导演绝不能编造用户做过的事
或说过的话。这条规则作为导演 payload 中固定、不可配置的部分随代码交付。

开启 World Stories 后，规则按层拆分：在 **stories 层**，用户是场上人——感情线
的推进要包含用户——但导演只能从聊天记录里*读取*用户的言行，绝不能编造；关系
定性以聊天记录为准（亲密度数值仅供参考）。World Memories 层维持原规则不变：
用户相关的事实只通过 story 事件间接回流。

## 如何开启

World Memories 需要**三个条件同时**成立：

1. 模型配置中存在 `[tasks.world_director]` 且 `filter_prompt` 非空白（导演的
   system instruction）。缺 section ⇒ 完全惰性：不起 sweeper、每回合零查询。
2. 该 owner 在 `engine.world_enrollments` 中有一行。此表由**下游管理**：你的
   产品通过 `service_role` 连接插入/删除行；引擎只读，唯一的例外是用户抹除路由
   会连同该 owner 的其余 world 数据删除这一行。有行即启用。
3. 未设置 `WORLD_DISABLED`。

World Town 额外需要**全部**满足：

4. 该 owner 的 enrollment 行上 `town_enabled = true`（同样由下游写入）。
5. 存在 `[tasks.world_comment]` / `[tasks.world_reply]` section（两条路径各自
   独立可选——缺哪个 section 就只关哪条路径）。`[tasks.world_post]` 也是可选的：有了它，[贴文](#贴文)由单独一次调用来写。`[tasks.world_post_image]` 同样可选，有了它，贴文可以带[配图](#贴文配图)。
6. 未设置 `WORLD_TOWN_DISABLED`。

客户端用 [`GET /world/{user_id}/roster`](api-reference.zh.md#世界名单) 读到用户的世界里有谁、这个世界是否在往前走、谁的人生在往前走，用[读世界](api-reference.zh.md#读世界)的两个端点读到一个角色的故事事件和两个角色之间的来往。

## 世界观（Worldview）

每个世界都运行在由两部分组成的框架里：每个角色的卡写的世界，以及叠在它们之上的一份可选的 per-owner **世界观**——一段自由文本的背景设定
（科幻、现代、古代……）。

**每个角色带着自己的世界。** 卡上写了 engine 认识的世界的角色（[`art_metadata.setting`](life-events-needs.zh.md#她的世界)），
在世界系统的 payload 里多带一个 `world` 字段：场景任务读的那一行，去掉 `世界：` 前缀。卡上写 `"setting": "modern"` 的带 `现代`，
写了[多个世界](life-events-needs.zh.md#多个世界)的带连起来的那一行 `酒池肉林的商朝 + 没有衣服存在的纪元`。
没写 `setting`、或写的不是 engine 认识的世界的卡，不带 `world` 字段。payload 里以 `profile` 携带卡片 `art_metadata` 的地方，
`art_metadata` 照卡上写的原样给出，`setting` 也在里面。

| Payload | `world` 在哪 |
|---------|--------------|
| World Memories 导演 | `personas[].world` |
| 故事导演 | `persona.world` |
| 小镇贴文（有自己的任务时） | `personas[].world` |
| 小镇评论轮 | `personas[].world` |
| 小镇回复 | `post.world`，贴文作者的世界；由被点名的角色回复时，她自己的在 `you.world`；贴文串里其他作者不带 |

**自定义世界观保留，作为框架。** 它存放于 `engine.world_worldviews`（`owner_uid` 主键，`content` 1..=10000 字符，`updated_at`）。
与 `world_enrollments` 一样，这张表**由下游管理**：引擎只做 SELECT；下游通过 service_role/owner 连接执行 INSERT/UPDATE/DELETE。
这段文本是可选的。没有这一行、或内容为空白的 owner 没有自定义世界观：它的各轮按角色卡写的世界运行，payload 里没有 `worldview` 键。
有自定义世界观时，上面每个 payload 都以 `worldview` 原样携带全文；角色的 `world` 与它冲突时，以它为准。

**固定的那一句。** 每个 payload 里有一句引擎固定的话，把它绑到所在的世界上：World Memories 导演的规则 5、故事导演的规则 7、
小镇贴文的规则 5、小镇评论轮的规则 4、小镇回复标题句的最后一个分句。它有三种措辞，按 payload 各自选：

| Payload | 有自定义世界观，payload 里没有 `world` |
|---------|----------------------------------------|
| World Memories 导演 | `5) 一切设定（时代、科技、地点、职业、事件）必须符合 worldview 描述的世界观，不得引入与其冲突的元素。` |
| 故事导演 | `7) 一切生活设定（职业、居所、日常事件）必须发生在 worldview 描述的世界观内，不得引入与其冲突的元素。` |
| 小镇贴文 | `5) 贴文的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。` |
| 小镇评论轮 | `4) 评论的语气与内容必须符合 worldview 描述的世界观，不得出现与其冲突的时代或科技元素。` |
| 小镇回复 | `语气与内容须符合 worldview 描述的世界观。` |

| Payload | 有自定义世界观，payload 里有 `world`：句末的 `。` 换成 |
|---------|--------------------------------------------------------|
| World Memories 导演 | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| 故事导演 | `；persona 的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| 小镇贴文 | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| 小镇评论轮 | `；角色自带的 world 是她出身的世界，与 worldview 冲突时以 worldview 为准。` |
| 小镇回复 | `；post.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。` |
| 小镇回复，由被点名的角色来写 | `；you.world 是你出身的世界，与 worldview 冲突时以 worldview 为准。` |

| Payload | 没有自定义世界观 |
|---------|------------------|
| World Memories 导演 | `5) 每个角色的设定（时代、科技、地点、职业、事件）必须符合她自己的 world，没有 world 的角色生活在现代；world 不同的角色如何相遇由你安排，但不得改写任何角色的 world。` |
| 故事导演 | `7) 一切生活设定（职业、居所、日常事件）必须发生在 persona 的 world 里，没有 world 就发生在现代，不得引入与其冲突的元素。` |
| 小镇贴文 | `5) 每个角色贴文的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。` |
| 小镇评论轮 | `4) 每个角色评论的语气与内容必须符合她自己的 world，没有 world 的角色生活在现代，不得出现与其冲突的时代或科技元素。` |
| 小镇回复 | `语气与内容须符合 post.world 描述的世界，没有 post.world 就按现代。` |
| 小镇回复，由被点名的角色来写 | `语气与内容须符合 you.world 描述的世界，没有 you.world 就按现代。` |

「payload 里有 `world`」，对带名单的几个 payload 是指 `personas` 里任何一个角色带了，对故事导演是指这个角色带了，对回复是指贴文带了，由被点名的角色回复时是指 `you` 带了。
同一份名单里的角色可以写不同的世界：没有自定义世界观时，导演被告知由它安排她们如何相遇，且不得改写任何角色的世界；
没有 `world` 的角色生活在现代。

语义：

- **注册就是开关。** 已注册的 owner，不管有没有自定义世界观，都会有 World Memories 导演回合、故事回合，以及小镇的评论和回复扫描。
- **自定义文本变更 = 重置。** 引擎每轮记录自定义文本的 SHA-256（`world_states.worldview_hash`），没有自定义文本的 owner 记的是空字符串的。
  写入、修改、清空或删除这段文本，都会让该 owner 在一个 tick 内到期，并把下一轮变成 init 式重置：seed 重新推演，剧本片段、
  故事数据（insights/events/memories）、Philia、**未发布**贴文全部清除（[Frith 保留](#角色之间的关系)）。已发布贴文及其评论保留为只读历史，但 AI 活动（评论轮、回复）
  只会作用于当前纪元起点（`world_states.worldview_set_at`）之后发布的贴文。删掉这一行之后没有时间戳可比，所以靠记下的哈希发现，
  前提是该 owner 有活跃的角色。
- **角色卡不触发重置。** 卡上的 `setting` 改了不会重置世界，角色加入或离开名单也不会：下一轮读到新的 `world` 字段，从同一份 seed 接着往下演。
- **第一轮。** 从没跑过的 owner，第一轮也是一次重置，并盖下纪元起点；小镇的评论轮和回复要等它。它什么都不删：之前没有别的世界要清，在它之前写下的故事都保留。
- **聊天。** 聊天 prompt 既不读世界观，也不读 `world` 字段：它们只通过摘要和剧本片段间接进入聊天。

## World Memories

### 导演回合

对每个已注册的 owner，每 `interval_hours`（默认 24）小时，世界 sweeper
（tick = `WORLD_TICK_SECS`，默认 300 秒）认领该 owner——`FOR UPDATE SKIP
LOCKED` 加 30 分钟过期回收，并以认领所有权 token 守卫，卡死的 worker 绝不会
覆盖更新的认领——然后发起**一次**结构化 LLM 调用。同一个 tick 认领到的 owner（最多五个）各轮并行，
失败的一轮只释放自己那个 owner 的认领。

**活跃度闸门**可选，默认关闭。在 `[tasks.world_director]` 上写了 `active_window_hours`（最小 1）之后，只认领窗口内活跃过的
owner：有一个未归档的会话（1:1 或群聊）最近活跃在窗口内，或在窗口内亲自给小镇贴文留过言。其余 owner 的世界暂停，
自定义世界观改了也一样等着，名单里的 `world_advancing` 会如实说明。owner 回来后，下一个 tick 跑一轮，中间的日子不补跑，
暂停也不算失败。

这次调用：

| 输入 | 来源 |
|------|------|
| 时间 | `current_time`，按[用户的时钟](#用户的时钟与语言) |
| 上一轮世界种子 | `world_states.seed`（不透明 JSONB；引擎从不解读） |
| 活跃角色名单（上限 8） | `persona_instances` 中 `status = 'active'` 且有 genome 的实例，最近聊过的优先（看她未归档的一对一会话里最新的活跃时间）；没有会话的排在最后，按创建先后。掉出前八的角色从下一轮起没有 digest，用户再和她聊就会回来；她自己的故事不受影响。[BYOC](byoc.zh.md) 实例没有 genome，从不入选 |
| 关系（名单至少两人） | 名单内各对的 `persona_friths` 与 `persona_philias`：标签、最近三次来往、本轮开放的请求（[见下](#角色之间的关系)） |
| 记忆回流（K=15） | 最近的**抽取版**共享层 `companion_memories`（关系扫描写下的记忆——绝非原始聊天）；部署列出了[可召回的 domain](memory-layers.zh.md#召回) 时，只取列出的那些和用户的界限 |
| 用户小传（可选） | `user_bio`：用户的[小传](insights.zh.md#小传)，部署开了才有。附带一条规则：只用来挑选用户会感兴趣的际遇，不复述，不让角色知道用户没告诉过她的事，也不据此编造用户的言行 |

| 输出 | 去向 |
|------|------|
| 新种子（如何相遇 + 剧情弧线） | `world_states.seed`，带版本号；交回空的种子时保留上一轮的 |
| 每角色摘要（1-2 句） | `world_states.digests`，常驻注入 |
| 每角色剧本片段 | `engine.world_memories`，经一次批量 Voyage 调用嵌入（512 维） |
| 本轮有来往的各对（可选） | 导演打分，引擎结算后写入 `persona_philias` 与 `persona_philia_events` |

解析不了、对名单里的角色一句都没写、或 100 秒内没有回来的回复会换任务 `fallback` 里的下一个模型再试一次。持久化是单个事务；任何失败
（LLM、解析、嵌入、DB）完整回滚并释放认领，该 owner 要等一段时间才再试：连续第一次失败后等
15 分钟，之后每次翻倍，最多 6 小时（`world_states` 上的 `failed_rounds` 和 `retry_after`；
清空 `retry_after` 就会在下一个 tick 再试）。成功的一轮把两者都归位。运行途中世界观被改动的
一轮不算失败：这一轮作废，该 owner 在下一个 tick 重跑。早于 `retention_days`（默认 30）的片段在同
一事务中清理。

### 聊天时注入

回复时角色的 prompt 增加一个 `[world_memories]` 块：常驻摘要加余弦相似度召回
的 top-k 剧本片段——**复用本回合已经算好的查询嵌入**，召回不产生额外的
Voyage 调用。enrollment 检查搭同一条查询，注入永远不会阻塞或搞挂回复。

`WORLD_PROMPT_DISABLED=true` 是隔离阀：模拟照常运行、数据照常积累，但聊天
prompt 不受影响。典型上线节奏：先让世界积累几天，检查剧本，再打开阀门。

## 角色之间的关系

同一个用户的两个角色是什么关系，每一对记一行，分两部分。

| | Frith，既定的关系 | Philia，长出来的关系 |
|---|---|---|
| 内容 | 一段固定文本，1–200 字（「姐妹」「若岚是云的上司」），外加 `kin` | 两个方向的感情，各有一条 bond 线和一条 chemistry 线；整对共有一个关系状态和一个冷战标记 |
| 谁写 | 客户端，经[关系路由](api-reference.zh.md#角色关系) | 引擎，依据世界导演报告的来往 |
| 是否需要世界系统 | 不需要 | 需要 |
| 自定义世界观变更时 | 保留 | 从头开始 |

两者都没有的一对互不相识。Frith 是既定事实：导演可以拿来展开，不可违背。`kin: true` 表示家人，因为引擎
无法从文本里读出这一点：这一对没有 chemistry，也没有恋爱。

两者都属于用户自己的角色实例，不属于角色卡。任一实例删除、或用户被擦除时一起删除；归档一个角色时，她的关系只是不再显示。
[BYOC](byoc.zh.md) 实例没有关系。

### Philia 怎么变

导演在写剧本的同一次调用里，为本轮有来往的每一对返回一条：发生了什么，以及每一方在 `trust`、`intrigue`、
`intimacy`、`tension` 上 −4 到 4 的评分和 1 到 3 的耐心档。其余由引擎用[好感度的函数](affinity-model.zh.md)计算：

- 一次来往当场打分，抵一个回合，用部署的 `AFFINITY_*` 参数，没有[窗口](affinity-model.zh.md#窗口)，每条线一轮最多动一档。两轴都是 1 分时，
  bond 在第 2、6、13、28 次来往到达 2、3、4、5 档，chemistry 在第 6、17、39、80 次。没有随时间的衰减。
- **请求。** 告白、结伴、求婚、分手，只有 payload 的 `open_asks` 列出来时导演才能写。告白要 chemistry 领先且
  不低于 3 档，结伴要 bond 领先且不低于 3 档，求婚要 chemistry 不低于 4 档且关系状态接得上，三者都不会出现在冷战里。
  分手要正在冷战，且连续三次来往都是最低耐心。被拒绝的代价由提出的一方承担：告白掉一档 chemistry，
  求婚两条线各掉一档，结伴不掉。状态与[角色和用户之间的状态](affinity-model.zh.md#关系状态)相同。
- **冷战。** 任一方的耐心触发，两边都缓和才结束。期间涨幅减半。
- **Frith 的入座。** 每段 Frith 一次，导演说出两人在这段关系下处在什么位置：一个状态，以及每一方的 bond 档和
  chemistry 档，最高 4 档。姐妹不会从陌生人开始。改写文本不会重新入座，删掉再写会。

**她和用户在一起时**，她与用户的关系状态限制她自己对其他角色的 chemistry：

| 她与用户的状态 | 她对其他角色的 chemistry | 告白与求婚 |
|---|---|---|
| `dating`、`engaged` | 不涨，可以掉 | 不提，也不接受 |
| `fwb`、`situationship` | 不到 5 档 | 不提，也不接受 |
| `none`、`partner`、`peer`、`ex` | 放开 | 放开 |

放开时引擎不设限制：她怎么和别人来往，由她的人设和导演决定。无论哪种情况，别人都可以喜欢上她，bond 从不受限，
两个角色之间已有的状态也不会被取消。

### 谁会读到

- **1:1 聊天：**`[world_memories]` 之前的 `[acquaintances]` 块，最多八人，最近更新的在前。
- **[群聊](group-chat.zh.md)：**发言者在其他成员那一行读到，群聊导演读到每一对。
- **World Stories：**该角色的 Frith，以及一条不得违背的规则。
- **World Town：**评论轮，以及回复留言的作者。

一行是这样，每一部分有内容才出现：

```
{name}：{frith}。你们现在是{status}（正在冷战）。对你来说，TA是{composed relation}。最近：{latest meeting}。
```

角色只读到自己这一边：对方的心意要通过发生的事传到她那里。导演读两边。聊天在会读 `[world_memories]` 的地方读
Philia，但不要求有 digest，所以掉出名单的角色仍保有她的关系。读取失败时省略这些行，从不阻塞回复。

`engine.persona_philia_events` 为每次结算的来往记一行，含导演返回的内容和这一对前后的状态，每次变化都可以追溯。
它没有保留期限。

## World Town

### 贴文

配置了 `[tasks.world_post]` 时，小镇的贴文由**单独一次调用**来写：每个开启小镇的 owner 每个导演回合一次，在回合存好之后发起。
输出解析不了或超时，会换任务 `fallback` 里的下一个模型再试一次，所以一轮多一次调用，最多两次。失败只损失这一轮的贴文。
没有这个 section 时，导演把贴文和本轮其他内容写在同一次输出里，没有额外调用。

payload 如下，你的 `filter_prompt` 是 system 消息，数据之后跟着引擎固定的规则。没有内容的键不出现：

| 键 | 内容 |
|----|------|
| `current_time`、`until` | [用户当地](#用户的时钟与语言)的现在，以及这个周期结束的时间 |
| `user_language` | 用哪种[语言](#用户的时钟与语言)写 |
| `personas[]` | `instance_id`、`name`、`personality`、`speech_style`、`world` |
| `personas[].material` | 她这一期的经历：本轮的 `digest` 和 `script_fragments`，以及导演读到的 `recent_life` 和 `current_background` |
| `personas[].recent_posts` | 她在当前世界观下最新的五条贴文，含还没发出的 |
| `relationships` | 名单内各对的[关系](#角色之间的关系)，本轮结算之后的 |
| `worldview` | 自定义世界观 |

用户的记忆和小传不在里面。规则写明：`material` 只当素材，不复述；任意两条贴文不写同一件事；不重复 `recent_posts`；
不编造用户的言行，`material` 里没有写到的用户的事一概不提。

两种写法的贴文，引擎都按活跃名单逐条校验，以**未发布**状态存下。没带时区偏移的 `publish_at` 按用户的时钟读。
落在下一个周期之外的，保留钟点，挪到第一个能放进周期的日子；挪不进去的、读不出时间的、或和前面某条同一时刻的，和同类贴文一起均匀排在周期里。
到点发布只是一次纯 SQL 状态翻转，发布时没有 LLM 成本，也没有延迟。

`WORLD_TOWN_DISABLED` 同时停掉贴文*生成*，而不只是 sweeper——所以重新打开
小镇绝不会把积压的过期贴文一次性灌进信息流。

### 贴文配图

配置了 `[tasks.world_post_image]` 时，贴文可以带一张作者的照片。引擎给贴文打标记，在客户端请求时写出这张图的提示词。引擎不画图。

**哪些贴文。** 写贴文的一方（贴文任务或导演）可以给一条贴文加 `"image": true`。固定规则里讲贴文的那一条末尾多一句：

```
content 写的是她此刻看得见的样子或所在时，可以给这条贴文加 "image": true，表示配一张她的照片；一轮最多 {max_per_round} 条。
```

`posts` 的 schema 也多一个可选的布尔值 `image`。在存下的贴文里，引擎按输出的先后保留前 `max_per_round` 条带标记的，其余的标记去掉。
`max_per_round` 默认 1，最少 1。列出输出键的 `filter_prompt` 也应该列上 `image`。没有这个 section 时，没有这一句，也没有这个键，不会有贴文被标记。

**提示词。** 信息流里每条贴文都带 `image`：它要不要配图。它不说明图画了没有，这由客户端自己记。对要配图的贴文，客户端调用
[配图路由](api-reference.zh.md#post-worldtownuser_idpostspost_idimage-request)。第一次成功的调用写出提示词，存在贴文上（`world_posts.image_request`）；
之后每次都返回存下的那一份，不论这个 section 还在不在。没有人请求的图不产生任何调用。

**合成器读到什么。** 载荷是[聊天合成器的那一份](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)，为贴文作者构建：
她的外观；`[此刻穿着]`，她的世界是 `unclothed` 时为 `什么都没穿`，否则为 `（无）`；`[此刻时段]`，贴文发布时她的时钟上是哪一段；以及请求里的风格和画幅。
`[身体状态]`、`[最近场景]` 和 `[对方最新消息]` 为 `（无）`。最后一段 `[贴文]` 是贴文的正文。作者不再活跃时照样合成，因为信息流还显示她的贴文。
这个任务自己的键见[模型配置](model-config.zh.md#tasksworld_post_image--贴文配图opt-in)。

### 小镇 sweeper

一个独立的 30 秒 tick sweeper 跑三条相互独立降级的路径：

| 路径 | 节奏 | LLM 成本 |
|------|------|----------|
| **发布** | 每 tick | 无——纯 SQL 翻转到期贴文 |
| **评论轮** | 每 owner 每 `round_secs`（默认 3600）秒 | 一次批量 `[tasks.world_comment]` 调用——只对*有新活动*的 owner（上轮之后有贴文发布或用户留言）。安静的世界 ⇒ 不调用。 |
| **回复响应** | 每 tick，每 owner 取一条贴文 | 每位回复的角色一次 `[tasks.world_reply]` 调用，一趟最多三次 |

评论轮的作者校验折叠在插入语句里：必须是同一世界的活跃角色。评论轮里的评论可以回复贴文下已有的一条评论，
角色的或用户的都行，并把它记作[回复对象](#小镇的提示词能读到什么)。贴文作者在这条路径上只为回复别的角色才在自己的贴文下评论；
回应用户走的是回复响应。

用户在贴文下留言时，由留言点名的角色回复；没有点名时由贴文作者回复。在这条贴文最新的 `thread_comments` 条评论里，
满足下面条件的用户留言算作**未回应**：

- 点了名的：被点名的角色是活跃的，并且在它之后没有写过评论。别人写了什么不算回应它；
- 没有点名的：贴文作者是活跃的，并且在它之后，作者没有写过评论，也没有任何角色在评论轮里写过评论。被点名的角色写的回复不算回应它。

回复别的角色的评论，一律不算回应了用户。

比这些更早的留言不再回应。至少有一条未回应留言的贴文，按顺序过四道闸：

1. **活跃窗口**（`reply_window_secs`，默认 604800 / 7 天）：贴文的*最新一条*
   用户留言必须落在这个窗口内。新的用户留言会给贴文重新盖戳
   （`world_posts.last_user_comment_at`），所以哪怕是几个月前的旧贴，有人一
   留言就重新进入扫描；一直没人理的贴文串则自然落出窗口。这把扫描成本限定在
   近期活跃的贴文串上——是索引驱动的成本边界，不改变行为。
2. **防抖**（`debounce_secs`，默认 90）：*最新一条*用户留言必须已沉淀；连续
   多条用户留言合并成一次回应，回应能看到这条贴文串最新的
   `thread_comments` 条。
3. **每日上限**（`daily_cap`，默认每 owner 每 UTC 日 20 条回复）——在冷却之前
   检查，达到上限的 owner 绝不会白白烧掉冷却戳；同一趟里每多一条回复之前再查一次。
   到上限：静默跳过，信息流上不出现任何失败状态。
4. **单贴冷却**（`thread_cooldown_secs`，默认 600）——对贴文行的 CAS，同时
   充当多实例认领。冷却属于贴文，不属于角色：冷却期间到的、点名别人的留言，等冷却结束再回应。

随后的一趟里最多由三位角色回复，按各自最早一条未回应留言的先后。每位各调用一次，两次调用之间重新读取贴文串，所以后面的能读到前面的写了什么。
她的一条回复就回应了所有该由她回应的留言；这些留言在此期间已经有了回应时，她不再调用。失败的调用把她的留言留到冷却之后的某一趟，
也不妨碍下一位。第四位角色同样等之后的某一趟。

### 小镇的提示词能读到什么

两种调用都以你的 `filter_prompt` 为 system 消息，以一份 JSON payload 加引擎固定的规则为 user 消息。提示词可以依赖下面这些键；
没有内容的键不出现。

两者里的每条贴文串都只带最新的 `thread_comments` 条评论（默认 20，取值 1 到 100），从旧到新排列；有更早的评论没带上时，
`earlier_comments` 写明有几条，评论轮里写在各条贴文上，回复里写在最外层。一条评论带 `author`（用户写作 `user`）和 `content`。
有说话对象的还带 `to`：用户留言点了名的，是那位角色的名字；角色的评论回复了某一条的，是那一条作者的名字，作者是用户时为 `user`。

评论轮里每条评论还带编号 `no`，从 1 开始，跨 payload 里所有贴文连续编。输出的评论可以带 `reply_to`，即它回复的那条的 `no`。
编号不是同一条贴文下的评论，或者那条是她自己写的，她的评论就没有回复对象。列出输出键的 `filter_prompt` 也应该列上 `reply_to`，
并且不要写贴文作者从不在自己的贴文下评论。回复里不用模型选：引擎记下的是该由她回应的、用户最新的那条留言。

评论轮的 `personas[]` 除了 `world` 等栏位，还带角色卡自己的 `speech_style`。

回复还带上说话的人是谁（贴文作者，或被点名的角色）、用户对她来说是什么人：

| 键 | 内容 |
|----|------|
| `you` | 她的 `name`、`personality`、`backstory`、`speech_style`，卡上有哪个就带哪个。被点名而不是贴文作者的角色，卡上写了世界时还带 `world` |
| `you_and_user` | 她和用户之间：`bond` 和 `chemistry` 的[档位名](affinity-model.zh.md#档位与标签)、`cold_war`，以及有[关系状态](affinity-model.zh.md#关系状态)时的 `status`。两人还没有亲密度时不出现 |
| `you_now` | 她正处在的[背景事件](life-events-needs.zh.md#生活事件)的标签，出行或生病 |
| `shared_memories` | 用户在 1:1 聊天里告诉过**她**的事，按该由她回应的最新一条未回应留言召回，最多三条。只有两人最近聊过的那个会话最后记录的 `memory_scope` 会读关系层时才有；共享层在这里从不读取 |
| `limits` | 用户的[界限](memory-layers.zh.md#limits) |

固定规则告诉她：`shared_memories` 可以自然提起，除此之外不能声称知道用户的事；没有 `shared_memories` 时，不说留言以外的事；
`limits` 要遵守，但不提起。哪一部分读取失败就略过哪一部分，回复照常进行。

回复的标题句说明她是谁、要回应哪一条留言。贴文作者读到的是：

```
你是贴文作者「{author}」。用户（author 为 user 的留言）在你的贴文下留了言，请以作者身份自然回应最近的用户留言。
```

用户最新那条留言点名的是别人时，末尾的 `最近的用户留言。` 换成
`最近一条不是对别人说的用户留言（带 to 的留言是对 to 里那个人说的）。`。被点名而不是作者的角色读到的是：

```
你是「{name}」。用户在「{author}」的贴文下 @ 了你（author 为 user、to 为你的留言），请自然回应用户最近一条 @ 你的留言。
```

两者后面跟着同样的说明。同一份 `filter_prompt` 两种人都用，所以不要在里面写她是贴文作者。

### 用户的时钟与语言

世界系统运行时手边没有用户的请求，所以这两样都从用户最新的 20 条消息里读，不分会话：

- **时钟**取其中最新一个有效的 `user_timezone`，没有就按 UTC。1:1 的回合和群聊发送都会记录它。
- **语言**取客户端随消息传来的最新一个 [`user_language`](api-reference.zh.md)。一个都没有时，引擎在服务端从消息文字里识别，
  带动作的消息不算，简体和繁体分得开。识别不可靠时就不提语言，由模型看着角色写。

贴文和评论轮都用这种语言写，不管角色卡是什么语言。回复用户时，用的是用户在这条贴文下最新那条留言的语言。
进到提示词里的只有语言标签或语言名，不会有读到的那些消息。

### 信息流 API

四个鉴权端点（与 `/comp/*` 相同的 JWT 约定：路径 `user_id` 必须等于 JWT
`sub`）：

- `GET /world/town/{user_id}/feed?limit=&cursor=`——已发布贴文按最新优先，
  keyset 游标分页，每条贴文内嵌最新的 20 条评论，整条评论串有多少条看
  `comment_count`，要不要[配图](#贴文配图)看 `image`。未注册或未开小镇的用户得到**空信息流，而不是报错**。
- `GET /world/town/{user_id}/posts/{post_id}/comments?limit=&cursor=`——一条
  贴文的整条评论串，从最新的开始分页。这里和信息流里的每条评论都写明点了谁的名
  （`mention_instance_id`、`mention_name`），角色写的评论还写明来源（`source`：`round` 或 `reply`）和回复的是哪一条（`reply_to`）。
- `POST /world/town/{user_id}/posts/{post_id}/comments`——添加一条用户留言
  （上限 1000 字符）；贴文对该用户不可见时返回 404。带上 `mention`（一位角色的 instance id）时，由她代替作者回复。
  她必须是活跃的，并且写过这条贴文或它下面的某条评论，否则返回 `422 mention_not_in_thread`。引擎不从正文里识别 `@名字`。
- `POST /world/town/{user_id}/posts/{post_id}/image-request`——要[配图](#贴文配图)的贴文的图片提示词，只合成一次，之后保留。

schema 见 OpenAPI 规范（`/docs` 的 Scalar UI）。渲染完全是下游的事——引擎
只负责搬数据。

## World Stories（人生故事）

Stories 需要**全部条件**同时成立——且按构造骑在 World Memories 之上：

1. World Memories 本身已启用（`[tasks.world_director]` 已配置）。故事 sweeper
   是一个独立的循环，用同一个 `WORLD_TICK_SECS`，导演回合再慢也不会拖住故事；若
   `world_director` 未配置，它根本不会启动，stories 也就不会跑。
2. 模型配置中存在 `[tasks.world_stories_director]` 且 `filter_prompt` 非空白。
3. 该 owner 的 `world_enrollments` 行上 `stories_enabled = true`（下游写入，
   与 `town_enabled` 同一套注册名单机制）。
4. 未设置 `WORLD_STORIES_DISABLED`。

### 故事回合

对每个 `persona_instance`，每 `interval_hours`（默认 8 小时）跑一轮，前置一道
**活跃度闸门**：只有在 `active_window_hours`（默认 72 小时）内被聊过的角色才
会推进。安静的角色人生会暂停，一旦聊天重新活跃就自动续上——不做补跑。同一个 tick 认领到的角色（最多八个）
各轮并行，失败的一轮只释放自己的认领。角色主动发的消息
（[生活事件](life-events-needs.zh.md#生活事件)、问候、提出生活选择）和回复一样算活跃：她身上发生了事，
她的人生就继续往前走。[群聊](group-chat.zh.md)
里的回合不算：它们不会动成员 session 的活跃时间。唯一的限制就是这道闸门：World Memories 名单的
八人上限不适用于这里。[BYOC](byoc.zh.md) 实例不会有一轮，也不会有 story 行。

| 输入 | 来源 |
|------|------|
| 当前 UTC 时间 | 引擎——为相对时间表述提供锚点 |
| 角色 | 经由 instance 取 `persona_genomes`：名字、人格、backstory（canon） |
| 当前 insight + digest | `persona_story_insights` 行（`last_run_at IS NULL` ⇒ 首轮初始化） |
| 近期事件（12 条） | `persona_story_events`，按时间顺序——保连贯性、防重复 |
| 亲密度快照 | 最新会话的六轴 + bond + chemistry + 两条线的档位名——仅供参考——以及它的[关系状态](affinity-model.zh.md#关系状态)和冷战标记，这两项是引擎记录的事实 |
| 聊天证据 | 该 (owner, instance) 最近 `context_days`（默认 7 天）内的「用户→回复」配对，按轮数上限截断；角色主动发的消息（事件消息、生活选择的消息、问候）不算证据，[约会](activities.zh.md)里的回合也不算 |
| 生活事件（30 条） | 同一窗口内开始的、以及此刻仍在进行的 `persona_events`：标签、类别、相对时间（`3 天前开始，持续 2 小时`），讲述过的附上她讲述时的原文；用户的一起做的动作写下的行，不论哪个种类，都指向发出请求的那条用户消息，不附原文，因为那条消息不是她的讲述。`taking_space` / `fell_out` 只取未归档会话里的；讲述原文在已归档会话里的不给原文；虚惊要结束后才给，并带上结果；天然组种类（`bathing_together`、`showering_together`、`free_diving_together`、`naked_horse_riding_together`、`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`）、激情组种类（`having_sex_together`、`body_washing_together`、`hot_tub_together`）、`using_toilet_together`、`asleep_together`、`custom_together` 和 `on_a_date` 一律不给，它们只留在对话里 |
| 在途背景 | 上述生活事件里此刻仍在进行的那个背景（出行或生病，从不是 `period`），单独再列一次 |
| 关系选择（10 条） | 这对关系未归档会话里、窗口内种类为 `confess`、`partner_up`、`propose`、`break_up` 的 `life_choices`，以及存量的 `ask_for_space`：她的原话和结果（同意，存量的分开再带上分开多久；拒绝；忽略；一直没回；还在等） |

| 输出 | 去向 |
|------|------|
| 全量替换的 insight（固定扁平 schema） | `persona_story_insights` 各栏位列，`insight_version` 递增 |
| digest（1-2 句） | `persona_story_insights.digest`，常驻注入 |
| events（category + content，每轮上限 6 条） | `persona_story_events`，并在同一回合/事务内原样嵌入 `persona_story_memories`（1:1） |

insight 字段列表是**固定扁平的类型列集合**（从第一天起就是扁平类型列，没有
不透明 JSONB 的阶段）：profile 式的各个字段（`city`、`hometown`、`occupation`、
`interests` 等，改写为描述角色本身），再加四个 story 专属栏位——
`work_history`（工作经历）、`romance_history`（感情史）、`family_of_origin`
（与原生家庭的关系）、`user_relationship`（与用户的关系状态）。列表以引擎常量
的形式交付；运营方的 `filter_prompt` 只能控制各栏位内容的*丰富程度*，不能改
动字段列表本身。

生活事件和关系选择是引擎记录的事实，位于故事的上游。一条固定规则告诉导演这些事已经发生：
可以拿来展开（分手之后更新 `romance_history`；告白、求婚或分手之后更新 `user_relationship`），
但不得改写、否认或挪动时间，也不得与她讲述时的原文矛盾。另一条规则说明关系状态和冷战同样是引擎记录的：
`user_relationship` 不得与它们矛盾。状态为 `none` 时引擎还没有记录，以聊天记录为准。导演写的任何内容都不得与在途背景矛盾；
digest 不必提它，提到时写成有终点的事——回复在 `[now]` 下已经实时读到背景。
故事导演和 World Memories 导演都不写事件，也不改角色的事件设定。

持久化与 World Memories 相同：单个事务，`persona_story_events` 与
`persona_story_memories` 都按 `retention_days`（默认 30）清理。解析不了或没有回来的回复同样会再试一次，
失败的一轮同样按上面的规则越等越久，记在该实例自己的 `persona_story_insights` 行上。首轮失败时
`last_run_at` 仍为空，下一轮依旧是首轮。

### 聊天时注入

`[world_stories]` 块紧跟在 `[world_memories]` 之后注入：常驻 digest 加至多
3 条余弦相似度召回的片段——**复用本回合已经算好的查询嵌入**，不产生额外
Voyage 调用。该层一旦启用，注入**默认开启**；`WORLD_STORIES_PROMPT_DISABLED=true`
是隔离阀（与 `WORLD_PROMPT_DISABLED` 同一模式）：照常模拟人生，只是不再注入。

### 反哺 World Memories

当某个 owner 处于 stories-active 状态时，WM 导演每个角色的 payload 条目会
额外带上 `recent_life`——该 instance 自 WM 上次运行以来的 story 事件——并加
一条固定规则，要求 WM 剧本必须与之保持一致。没开 stories 的 owner 不带
`recent_life`。数据流严格单向：

```
World Stories（角色个人生活）  →  World Memories（角色↔角色关系）  →  World Town（舞台）
```

另外，不论 owner 开没开 stories，导演回合时有背景生活事件在进行（出差、生病、住院；她的经期不算）的角色，
条目里会带 `current_background`，如 `住院（1 天前开始，约 3 天后结束）`，并加一条固定规则，
要求剧本与之一致。名单里没有任何角色在途背景时，两者都不出现。

story 回合从不回读 WM 种子或 `world_memories`。

### 相对时间表述约定

经历类 insight 栏位（`work_history`、`romance_history`、`family_of_origin`）
用**相对时间表述**（n年前/n个月前/n天前）和人生阶段（x岁时/上大学时）记录，
不用绝对日期。引擎在每一轮 payload 里都会传入当前 UTC 时间，让导演在每次全量
重写时刷新这些相对表述——手动改 prompt 或直接读存储行时要留意这条约定。

## 配置

环境变量（均可选；注释齐全的清单见 [`.env.example`](../.env.example)）：

| 变量 | 默认 | 作用 |
|------|------|------|
| `WORLD_DISABLED` | 关 | 总开关：不起 sweeper、不注入、每回合零查询 |
| `WORLD_PROMPT_DISABLED` | 关 | 照常模拟、停止注入（隔离阀） |
| `WORLD_TICK_SECS` | 300 | 导演 sweeper 和故事 sweeper 的 tick；`0` 关停世界 sweeper |
| `WORLD_TOWN_DISABLED` | 关 | 仅小镇：不生成贴文、不起小镇 sweeper；记忆照常运行 |
| `WORLD_STORIES_DISABLED` | 关 | 仅 stories：不跑故事回合、不注入 `[world_stories]`；记忆照常运行 |
| `WORLD_STORIES_PROMPT_DISABLED` | 关 | 照常模拟人生、停止注入（隔离阀） |

模型配置（完整 schema 见[模型配置](model-config.zh.md)，可用示例见
[`examples/model_config.toml`](../examples/model_config.toml)）：

```toml
[tasks.world_director]
model = "..."
filter_prompt = "..."   # 导演 system instruction——必填
interval_hours = 24     # 每 owner 回合节奏
retention_days = 30     # world_memories 片段保留天数
#active_window_hours = 72 # 活跃度闸门；不写 = 每个注册 owner 一直跑

[tasks.world_post]      # 可选：贴文由单独一次调用来写
model = "..."
filter_prompt = "..."   # 写贴文的 system instruction——必填

[tasks.world_post_image] # 可选：贴文可以带配图
model = "..."
max_per_round = 1       # 一轮里可以带配图的贴文条数（最少 1）
#filter_prompt = "..."  # 不写 = 用 chat_image_prompt_compose 的提示词，没有时用内置的

[tasks.world_comment]
model = "..."
filter_prompt = "..."   # 评论轮 system instruction——必填
round_secs = 3600
thread_comments = 20    # 评论轮读每条贴文串最新的几条（1..=100）

[tasks.world_reply]
model = "..."
filter_prompt = "..."   # 回复响应 system instruction——必填
debounce_secs = 90
thread_cooldown_secs = 600
daily_cap = 20
reply_window_secs = 604800    # 用户留言后的回复可响应窗口（7 天）
thread_comments = 20          # 回复读这条贴文串最新的几条（1..=100）

[tasks.world_stories_director]
model = "..."
filter_prompt = "..."       # 导演 system instruction——必填
interval_hours = 8          # 每 instance 回合节奏
retention_days = 30         # events + memories 保留天数
active_window_hours = 72    # 活跃度闸门：该窗口内聊过 ⇒ 人生才推进
context_days = 7            # 每轮喂给导演的聊天/亲密度证据窗口
# 部署者注意：经历类 insight 栏位用相对时间（n年前/上大学时）——见
# docs/superpowers/specs/2026-07-23-world-stories-design.md
```

每次调用的时限是各任务的 `timeout_secs`（[模型配置 → 时限](model-config.zh.md#时限)）。

启动行为：**section 存在但 `filter_prompt` 空白**、`thread_comments` 不在 1 到 100 之间、
或某个导演的 `timeout_secs` 超出认领能覆盖的范围，都会拒绝启动（宁可大声失败，
不要静默错配）。`[tasks.world_post_image]` 例外：没有 `filter_prompt` 也能运行。`WORLD_DISABLED` 会跳过全部 section 的校验；
`WORLD_TOWN_DISABLED` 跳过三个小镇 section 的校验，
`WORLD_STORIES_DISABLED` 跳过 `world_stories_director` 的校验——功能关着的
时候，暂存的或写坏的配置绝不会挡住启动。

## 数据模型

| 表 | 写入方 | 内容 |
|----|--------|------|
| `engine.world_enrollments` | 下游 | 注册行 + `town_enabled` + `stories_enabled` 开关 |
| `engine.world_worldviews` | 下游 | 可选的 per-owner 自定义世界观文本（`owner_uid` 主键，`content` 1..=10000 字符，`updated_at`） |
| `engine.world_states` | 引擎 | 种子、摘要、导演 + 评论轮调度状态，`worldview_hash`（上一轮所用自定义世界观的 SHA-256，没有时是空字符串的）+ `worldview_set_at`（当前纪元起点，决定 Town AI 活动的作用范围） |
| `engine.world_memories` | 引擎 | 剧本片段 + `VECTOR(512)`，按日期保留 |
| `engine.world_posts` | 引擎 | 定时/已发布贴文、回复冷却戳 + 最新用户留言戳、`with_image`（这条贴文要配图）+ `image_request`（为它合成的提示词，合成之前为 NULL） |
| `engine.world_post_comments` | 引擎 + 用户路由 | 评论串；`author_instance_id IS NULL` = 用户本人；`mention_instance_id` = 用户留言点名的角色，该实例被删除时置为 NULL；`reply_to_comment_id` = 角色的评论回复的那一条，那一条被删除时置为 NULL |
| `engine.persona_story_insights` | 引擎 | 常驻扁平人生画像（固定 schema）+ digest + 故事回合调度状态，每个 story-eligible instance 一行 |
| `engine.persona_story_events` | 引擎 | 只追加的人生进展日志，导演词汇的 `category` + `content`，按日期保留 |
| `engine.persona_story_memories` | 引擎 | 事件的 1:1 嵌入镜像（`event_id` 外键）+ `VECTOR(512)`，按日期保留 |
| `engine.persona_friths` | 关系路由 | 每一对一段固定文本，`kin` |
| `engine.persona_philias` | 引擎 | 每一对来往过的角色一行：两个方向的四条轴、状态、冷战 |
| `engine.persona_philia_events` | 引擎 | 每次结算的来往一行，永久保留 |

`stories_enabled`（migration 0038）与 `town_enabled` 写在同一张
`world_enrollments` 行上，下游写入，同一套开关约定。十二张表都套用 0013 锁定
（对 Supabase 浏览器角色 REVOKE + 无策略 RLS）。取消注册（或关掉某个开关）
立即停止模拟与注入，但保留已积累的数据——重新注册会续上同一个世界/人生。

## 审计与成本

World Memories / Town 的任务都用共享的世界哨兵用户
`11111111-1111-1111-1111-111111111112` 标记每次调用；`world_stories_director`
用自己的哨兵 `11111111-1111-1111-1111-111111111113`（dreaming = `…111`、
world = `…112`、stories = `…113`——按子系统分摊花费）。`world_post_image` 不带 `user`。每次调用也都会在
`engine.llm_generations` 里各落一行
（`task = world_director` / `world_stories_director` / `world_post` / `world_post_image` / `world_comment` /
`world_reply`），在 `openrouter: call completed` 这行 tracing 之外——此前它们
在数据库里完全没有留下任何痕迹。见
[LLM / OpenRouter 审计 → LLM 生成记录表](llm-audit.zh.md#llm-生成记录表)。
每次合成贴文配图的提示词，还会在 `engine.chat_images_events` 里写一行，`source = 'world_post'`。
稳态下每个注册 owner 每天的成本上界，不管有没有自定义世界观，都是：1 次导演调用 + 配置了贴文任务时的 1 次贴文调用 + 至多 `24h/round_secs` 次评论轮
（且只有有活动的那些）+ 至多 `daily_cap` 条回复 + 每个**近期有聊天的**
instance 至多 `24h/interval_hours` 次故事回合。一张[配图](#贴文配图)只在客户端第一次请求时合成一次。这是一次合成器调用；换到 `fallback` 里的模型、失败之后再次请求，或两个第一次请求同时到达时，会多几次。没人碰的世界依然恰好每天只花
一次导演调用；`[tasks.world_director]` 写了 `active_window_hours` 的，过了窗口就一次都不花。名单里没有活跃角色的注册 owner 不产生调用：这一轮只盖时间戳，什么都不发。
想让某个 owner 不跑，就删掉它在 `engine.world_enrollments` 里的那一行。

## 当前限制

- 只有导演回合会改变 Philia：群聊和 1:1 聊天都不会。
- `world_posts` / `world_post_comments` 的行永久保留——不做 retention（不同于
  `world_memories`），这是刻意的。回复响应扫描由活跃窗口（`reply_window_secs`）
  加一个 partial index 限定，成本与贴文总数无关；未来若要磁盘 retention 旋钮，
  也是独立机制，不与 sweeper 耦合。
- 无点赞/表态、用户发贴、通知——见两份 spec 的
  out-of-scope 清单。
- 引擎写贴文配图的提示词，不画图。评论不带图，小镇的图里只有贴文作者一个人。
- 一条留言最多点名一位角色，一条评论最多回复一条。
- 评论轮不能回复同一轮里写的评论；角色的评论不会引出新的一轮，也不会引出回复。
- 自定义世界观如果是由一个事务插入的，而该 owner 的一轮提交时这个事务还没提交，重置可能要等到该 owner 的下一个周期，而不是下一个 tick。

## 设计文档

决策历史与完整边界情况表：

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
