# 记忆分层

[English](memory-layers.md) · [中文](memory-layers.zh.md)

记忆分两层。**共享层**由用户的每个角色读取：用户的喜好和作息、对恋爱的感受、说过不要对他做的事。启用[世界系统](world-system.zh.md)时，世界导演也会读它。**私有层**属于一段关系，只有那个角色读得到：用户告诉过它的处境和健康状况、对它说过的原话，以及引擎从对话里整理出来的这段关系的故事——一条持续改写的弧线、带日期的片段，和一本会在纪念日回到眼前的纪事。私有指的是这些记忆行：其中的内容仍可能[经由世界系统](#还有谁读共享层)传到另一个角色那里。

一条记忆放在哪一层，看一个问题：用户去和另一个角色聊天时，会希望她知道这件事吗？

本页讲这两层怎么写入、怎么存储、怎么召回、怎么进入 prompt。v2.6.0 之前的模型见[记忆（legacy）](memory-layers_legacy.zh.md)；升级步骤见 [v2.6.0 迁移指南](migrating/v2-6-0-memory.md)。

## 整体结构

五个写入方，各有各的节奏：

| 写入方 | 什么时候跑 | 写什么 |
|--------|------------|--------|
| [逐轮原文写入](#逐轮原文写入) | 约会之外的每个实质轮次，在 post-process 里 | 用户这一句，embed 后写进 `companion_memories` 的私有层 |
| [Dreaming](#dreaming)（`[tasks.dreaming_scan]`） | 按关系，待扫轮数到 20 或关系闲置之后 | 两层的记忆、一个片段、若干纪事 |
| [弧线改写](#关系弧线)（`[tasks.arc_rewrite]`） | 每第四个片段 | 这段关系的弧线 |
| [引擎自己](#纪事) | 时刻发生的那一轮，不调用 LLM | 初识、首次达到某档、礼物和第一次亲吻的纪事行 |
| [约会结算](activities.zh.md#记忆)（`[tasks.activity_judge]`） | 每场约会一次，在它结算时 | 一个片段、一条 `date` 纪事、若干纪事时刻 |

进入 1:1 prompt 的部分：

| prompt 部分 | 来源 |
|-------------|------|
| `[user_profile]` 的第一组 | 用户的[观念](insights.zh.md#聊天-prompt)，即他怎么看待人和事（不属于本页的表） |
| `[user_profile]` 的其余各组 | 按相似度召回、按类别分组的共享记忆 |
| [`[relationship_memories]`](#relationship_memories) | 用户告诉过这个角色的处境；这段关系的弧线、最近的片段和最相近的纪事；召回的原话行 |
| [`[limits]`](#limits) | 用户对任何角色说过的每一条界限 |
| `[now]` 下的纪念日行 | 纪事里会回归的行 |

有多少能进 prompt，由请求的 `memory_scope` 决定，在它之内再由这段关系的亲密度决定（[亲密度门控](#亲密度门控)）；`[limits]` 除外，它在每一种 scope 下都带上；语音通话首轮冻结的部分也除外（见[语音轮次](#语音轮次)）。

## 共享与私有

| 层 | 归属 | 存什么 | 生命周期 |
|----|------|--------|----------|
| **共享** | 用户（`instance_id` 为 NULL） | 扫描抽取出的、用户的每个角色都可以读的记忆，[世界导演](#还有谁读共享层)也会读 | 直到用户本人删除，或用户被抹除；[语音通话的副本](#语音轮次)里的界限留到抹除 |
| **私有** | 角色实例 | 用户告诉过这个角色的处境和健康状况、对它说过的原话，以及这段关系的弧线、片段和纪事 | 直到这段关系被归档，或用户被抹除；其中抽取出的记忆用户本人可以删除。[语音通话的副本](#语音轮次)里的处境行和弧线留到抹除 |

两层里抽取出的记忆和原话行，在所出自的 session 从数据库里删除时也会一起消失。引擎没有路由会删除 session，归档只是给它打上标记。

扫描给每条记忆标一个 domain，由 domain 决定放在哪一层：

| Domain | 内容 | 层 | 怎么进 prompt |
|--------|------|----|---------------|
| `romance` | 用户对恋爱的感受和期待 | 共享 | 按相似度召回 |
| `everyday` | 兴趣、作息、饮食，过敏和不吃的东西 | 共享 | 按相似度召回 |
| `limit` | 用户说过不要对他做的事，以及希望怎么被称呼 | 共享 | 每轮整组带上 |
| `other` | 以上都不合适的 | 共享 | 按相似度召回 |
| `circumstance` | 工作、学业、家庭、经济、身份，以及生活里正在发生的事 | 私有 | 1:1 轮次整组带上 |
| `health` | 身体与心理状况、用药，过敏和忌口除外 | 私有 | 1:1 轮次整组带上 |

名称和所属的层由引擎规定。每个 domain 具体包括什么，由部署方的 prompt 告诉模型；上表的说明取自示例 prompt。「整组带上」指不经检索，在各自的字数预算内全部带上；哪些 scope 和语气不带，见[检索与注入](#检索与注入)。

**处境和健康是私有的**，因为这些话是说给某一个角色听的。用户把欠债或病情告诉了一个角色，不等于告诉了其他角色。这类记忆只有那个角色读得到，也不进任何导出。

**界限是共享的**，因为不管用户在和谁聊，它都有效。如果只留在一个角色那里，用户就得对其他角色逐个重说一遍。

你跟 Aria 说你对花生过敏，那是 `everyday`：Kenji 和用户不再是陌生人之后也能知道。你告诉 Aria 你丢了工作，扫描标成 `circumstance` 时，你们 1:1 聊天 Aria 会记着，Kenji 读不到这条记忆，不过[世界系统](#还有谁读共享层)可能把这件事带给他。你跟 Aria 说别叫你「宝宝」，那是 `limit`：Kenji 从第一条消息起就会读到。Aria 提到她今晚在读 Bishop，那属于这段关系：Kenji 不该假装知道。扫描读到相应的那句话之后才有这条记忆（见 [Dreaming](#dreaming)），所以以上都不是立即生效的。

扫描标成看法、信仰或性偏好的新记忆不写入（见[不写入的标签](#dreaming)）；用户怎么看待人和事，属于[观念](insights.zh.md)。已经以这类标签存下的行仍可读到，原话行则保存用户打的任何内容。

### 还有谁读共享层

用户加入了[世界系统](world-system.zh.md#导演回合)时，世界导演每一回合都会读最新的 15 条共享记忆，界限也在内。这次读取不受亲密度门控，也不看 `memory_scope`。私有记忆一条都不读。部署列出了[可召回的 domain](#召回) 时，只读列出的那些和界限。

导演在这一回合写出的内容，经三条路到达各个角色：

- `[world_memories]`，1:1 和群聊的 prompt 里都有；
- [她们彼此是什么关系](world-system.zh.md#角色之间的关系)，包括最近一次来往：1:1 prompt 里是 `[acquaintances]`，群聊里是关于其他成员的那几行；
- [World Town](world-system.zh.md#world-town) 贴文，用户开启了小镇时才有，用户的其他角色评论时会读到。

三者都不看 `memory_scope`，也不受[亲密度门控](#亲密度门控)。所以一条共享记忆可能影响第 1 档的角色说的话，也可能影响 `none` 之下的一轮。

启用 [World Stories](world-system.zh.md#反哺-world-memories) 时，世界导演还会读每个角色近期的故事事件，而故事导演写这些事件的依据之一，就是那个角色与用户最近的聊天。这条路不读私有层的任何记忆行，但用户告诉一个角色的事，包括处境和健康，可能体现在另一个角色读到的内容里。

## 存储

**`companion_memories`** 存两层的行，用 `instance_id` 区分：

```sql
CREATE TABLE engine.companion_memories (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id   UUID NOT NULL REFERENCES engine.chat_sessions(id) ON DELETE CASCADE,
    user_id      UUID NOT NULL,
    instance_id  UUID,                         -- NULL = 共享层
    content      TEXT NOT NULL,
    embedding    VECTOR(512) NOT NULL,
    category     TEXT,                         -- 抽取出的行为 fact|preference|event|emotion|relation；原文行为 NULL
    metadata     JSONB,                        -- 扫描写下的其余字段，引擎读其中的 `domain`；原文行为 NULL
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

共享层只有抽取出的行。私有层两种都有：抽取出的行，即处境和健康记忆，以及逐轮原文行。

三个带过滤条件的索引，服务按归属者和按 session 的读取：

```sql
CREATE INDEX idx_memories_user_profile
  ON engine.companion_memories(user_id)
  WHERE instance_id IS NULL;

CREATE INDEX idx_memories_session
  ON engine.companion_memories(session_id)
  WHERE instance_id IS NOT NULL;

CREATE INDEX companion_memories_extracted_owner_idx
  ON engine.companion_memories (user_id, created_at DESC, id DESC)
  WHERE category IS NOT NULL;
```

第三个用于读取处境记忆、界限和用户本人的列表，三者都从最新的读起。

**这段关系的故事**存在自己的几张表里，按角色实例归属。它们都没有 `user_id`：实例决定了归属。

| 表 | 一行对应 | 存什么 |
|----|----------|--------|
| `relationship_episodes` | 扫过的一段对话，或结算过的一场约会 | 最多 400 字的摘要，`started_at` / `ended_at` 取自它覆盖的第一行和最后一行，以及弧线是否已经把它折入。只追加。 |
| `relationship_arcs` | 一段关系 | `opening`（这段关系怎么开始的，最多 150 字，只写一次）、`arc`（到目前为止的故事，最多 900 字）和 `previous_arc`。 |
| `relationship_journal` | 一个时刻 | `occurred_on`（用户当地的日期）、`kind`、`realm`（`real` 或 `roleplay`）、最多 200 字的一句话 `summary`、可选的 `due_on`，以及供语义召回的 embedding。 |
| `relationship_scan_state` | 一段关系 | 扫描的账：游标、待扫轮数、认领、失败计数、用户最近一次已知的时区。 |
| `relationship_scan_events` | 一次扫描或弧线改写 | 计数、id、模型名和状态名，没有用户的文字；给运维看（[LLM 审计](llm-audit.zh.md#关系扫描)）。关系归档后保留。 |

## Embedding

默认 `voyage-4-lite` 走 Voyage 原生 API：512 维、多语言。schema 是 `VECTOR(512)`，非 Voyage 路由会在请求里强制 `dimensions: 512`。

路由由 `[tasks.embedding]` 决定。`model` 带上 `@provider` 后缀就把调用发去别处：`@openrouter` 走内建的 OpenRouter embeddings 端点（URL 可用 `[providers].openrouter.embeddings` 覆盖），`@<name>` 走任何声明了 `embeddings` URL 的 `[providers]` 条目（密钥读 `<NAME>_API_KEY`）。另一种写法是配一对 `model_read`/`model_write`，把召回和入库模型拆开指定。两者必须成对出现、与 `model` 互斥，且只允许 voyage-4 系列及以上的 Voyage 模型：只有这个系列保证不同尺寸的模型共享同一个向量空间。

```rust
// crates/eros-engine-llm/src/embedding.rs — EmbeddingRouter
pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>, LlmError>;    // read 后端
pub async fn embed_document(&self, text: &str) -> Result<Vec<f32>, LlmError>; // write 后端
```

`embed_query` 服务每轮召回，`embed_document` 服务所有入库路径。在 Voyage 后端上两者是不同的 `input_type` 提示（`query` 与 `document`）；OpenRouter 兼容协议没有这个提示，所以那边只有 `model_read` 和 `model_write` 真的不同时，这个区分才有意义。

缺密钥会让启动失败。`VOYAGE_API_KEY` 的检查只在解析出的路由包含 Voyage 后端时触发；OpenRouter 和自定义路由检查各自的密钥（`OPENROUTER_API_KEY` / `<NAME>_API_KEY`）。

## 逐轮原文写入

`write_turn` 在 post-process 里对**每一个**实质轮次运行（用户话语非空，且至少有一条非空的助手消息），只有[约会](activities.zh.md#记忆)里的轮次除外，它们在约会结算时一次性进入记忆。它只 embed **用户这一句**，往这段关系的私有层写一行，`category` 和 `metadata` 都是 NULL。这一行带 `用户：` 前缀，召回出来仍能认出是用户的原话。共享层不写原文行：一句话只有听到它的角色才能召回。助手的回复从不 embed：它经召回回到 prompt 里，会把回复往重复同一句话的方向拉。

**群聊轮次**把用户消息 embed 一次，给入座成员的私有层各写一行。不超过七位时每一位都写，不论它有没有开口，因为每位成员都在场；超过七位时只写开了口或被点名的成员。角色实例未激活的成员这一轮不入座。共享层什么都不写。群聊来源的行 `session_id` 是群，内容带 `（群聊）用户：` 前缀，之后的 1:1 召回因此知道这句话是在哪里说的。详见 [group-chat.zh.md](group-chat.zh.md#进入-11-的内容)。

**不 embed 的东西。** `engine.chat_messages` 以纯文本保存完整的对话记录，从不 embed；它是「说过什么」的真相来源。[观念](insights.zh.md)的读取只写自己的表，不往这里写。

## 关系记忆

Dreaming 读取一段关系——一个角色实例和它的主人——的对话，把这段关系的故事整理成片段、弧线和纪事；途中发现的关于用户的记忆也一并写入各自所属的层。这里的一切都从对话中提炼，用户从不直接写入。片段、弧线和纪事没有端点对外暴露；抽取出的记忆在[用户本人的列表](#归档与抹除)里。

### Dreaming

Dreaming 就是关系扫描，`pipeline::dreaming`。它为每段关系保留一个游标，从游标往后读。

- **计数。** 每个 1:1 文字轮次给它所在的关系加一个待扫轮数；语音轮次也算，除非设置了 `DREAMING_VOICE_DISABLED`。群聊轮次不算，[约会](activities.zh.md#记忆)里的轮次也不算。一段关系第一个被计入的轮次创建它的扫描状态，游标就落在这一轮之前；更早的历史由[回填](#更早的历史)读取。
- **待扫轮数到 20** 时，这一文字轮次的 post-process 在本轮其它写入之后就地扫描，读到本轮自己最新的那一行为止。语音轮次从不就地扫描。
- **闲置清扫。** dreaming 清扫器每 `DREAMING_TICK_SECS`（默认 300）秒醒一次，按等待时间从长到短，扫描最多 10 段待扫轮数至少 **3**、最后一次被计入的轮次早于 `DREAMING_IDLE_SECS`（默认 3600）的关系。不到 3 轮的关系要等攒到 3 轮；它的行会被最终轮到它的那次扫描读到。
- **一次一个。** 两条路径扫描前都先认领这段关系，所以不会有两个 worker 同时扫同一段关系。
- **开关。** 没有 `[tasks.dreaming_scan]` 时什么都不扫。`DREAMING_DISABLED=1`（或 `DREAMING_TICK_SECS=0`）同时停掉清扫器和就地扫描。两种情况下轮次照样计数，引擎自己的纪事行也照样写。

一次扫描最多读游标之后的 **60** 行：这对组合未归档的文字与语音 session 里的用户行和助手行，按时间排序，v3.4 之前的产品问答行和约会子会话一律不读。它们作为一份对话记录发给模型，每行一句，带 `[#n YYYY-MM-DD HH:MM]` 戳，按用户时区记时（取这段关系的文字轮次最近带来的有效时区；没有就用 UTC）。语音助手行先剥掉 TTS 音频标签。带动作的用户行显示动作标记，角色回应之后再接上结果。

一次 `dreaming_scan` 调用返回全部三样产物：关于用户的记忆、一条片段摘要和若干纪事时刻。回复的契约见[模型配置](model-config.zh.md#tasksdreaming_scan--关系扫描opt-in)。记忆和纪事摘要在一次批量调用里 embed；随后先写片段，再写记忆，最后写纪事，游标移到读过的最后一行。超出 60 行上限的部分等下一次扫描。一段对话里没有可读的内容时，游标直接前移，不发调用。

**一条记忆放到哪里。** 引擎按模型给出的 `domain` 标签归档，匹配时去掉首尾的 ASCII 空白、不分大小写。引擎不要求模型给出层。

| 标签 | 归入 |
|------|------|
| `romance`、`everyday`、`limit`、`circumstance`、`health`、`other` | 同名 |
| `career`、`education`、`finance`、`family`、`basic_profile`、`location_culture` | `circumstance` |
| `mental_health` | `health` |
| `lifestyle`、`hobby`、`communication`、`technology` | `everyday` |
| `sexuality`、`kink`、`politics`、`religion`、`ideology`、`friendship`、`personality` | 不写入（[insights.zh.md](insights.zh.md)） |
| 其他任何取值，或没有标签 | `other` |

`circumstance` 和 `health` 写进被扫描的这段关系的私有层；其余写进共享层，归到实例主人名下。去向只看标签：一条处境如果被模型标成 `other`，或标了引擎不认识的名字，就会成为共享记忆。`metadata.domain` 存归档后的名称；这条记忆的其他键原样保存，`basis` 除外。

**一条记忆的依据。** 扫描的 prompt 可以要求每条记忆在 `basis` 数组里写明它依据对话记录的哪几行，示例 prompt 就是这样要求的。`basis` 是非空数组时，每个元素都指到这次扫描里显示出来的用户行，这条记忆才写入；显示成用户行的按钮点击也算。第 3 行写成 `"#3"`、`"3"` 或整数 `3` 都可以。只要有一个元素指到角色的行、指到不存在的行，或者是别的东西，这条记忆就丢弃。没有 `basis`、`basis` 是空数组或不是数组的记忆不检查，片段和纪事也不检查。`basis` 从不存下。这项检查拦不住引用了用户的行、却转述错了的记忆。

**重复。** `circumstance`、`health` 或 `limit` 的记忆，与同一层、同一 domain 里已有的某一行余弦相似度达到 0.96 时不写入。这几个 domain 是整组读取的，重复的行会占掉别的行的位置。其他 domain 的记忆不做比较。

日志行 `dreaming scan: memories` 按每次扫描记下：写入多少条记忆，其中多少条私有，跳过多少条重复，因标签丢弃多少条，以及因 `basis` 丢弃多少条（`uncited`）。

调用失败、回复无法解析、embedding 调用失败，或写入之前的数据库错误，都会让游标原地不动，清扫器隔一个闲置周期再试。连续第三次失败时带一条警告跳过这一段；它的原话仍留在 `chat_messages` 里。扫描进行中落下的归档或抹除优先：这次扫描不再写入任何东西。

### 关系弧线

弧线是这段关系到目前为止的故事，随片段累积不断改写。每写满第四个片段触发一次改写（`[tasks.arc_rewrite]`，prompt 由引擎持有），输入是开头、上一版弧线和还没折入的片段，各自带日期。prompt 要求按时间顺序写：先前的状态写成「曾经……后来……」，越早的事越简略，言行归到做出它的一方，角色扮演写成角色扮演。第一次改写同时写下**开头**——这段关系是怎么开始的——此后不再改写。

**字数范围。** 请求的末尾写明这一版的字数要求：

```
【字数】这一版不少于 623 字、不超过 900 字，尽量写在 683 字以内。
```

- 上限是 900 字。
- 下限是上一版弧线的 70%，向上取整，只在上一版超过 300 字时才有。没有下限时，这一行是 `【字数】这一版不超过 900 字，尽量写在 600 字以内。`
- 目标字数比下限多 60 字，不低于 600，不高于 800。

**拒绝。** 字数落在范围之外的改写会被引擎拒绝；第一次改写缺少开头，或开头超过 150 字，也会被拒绝。被拒绝的改写在同一次运行里再要一次，附上错在哪里和同样的字数要求。无法解析的回复和失败的调用不会再要一次。

一次运行到最后仍没有合格的改写时，上一版弧线继续生效，到下一个第四个片段时再试，等待中的片段一并带上；连续三次这样之后，这些片段标记为已折入，不产生新弧线。没有 `[tasks.arc_rewrite]` 时片段一直不折入，配上之后的第一次改写把它们一次全部折入。

一次运行在 `relationship_scan_events` 里留一行。`reject` 记第一次被拒绝的原因（`too_long`、`shrunk`、`opening_missing` 或 `opening_too_long`），第二次的回复合格时也照记。出现过拒绝的运行可能产生两次计费调用；这一行的 `generation_id` 指向最后一次，最后一次没有得到回复时为 `NULL`。

### 纪事

纪事记下这段关系里的时刻，一个时刻一行，带日期。每一行都有 `realm`：角色和用户之间真正发生的是 `real`，两人演的一场戏是 `roleplay`。`realm` 看**发起权**，与是否在物理上发生无关：角色主动，或用户邀约、角色同意，是 `real`；用户提供剧本、设定场景或直接描述这一刻、角色配合演出，是 `roleplay`。

一部分行由引擎自己写入，不调用 LLM，`realm = real`：

| 时刻 | `kind` | 是否回归 |
|------|--------|----------|
| 这段关系的第一次聊天，在它的第一个轮次被计入时记下，日期取最早的一行聊天 | `first_meet` | 先按月，后按年 |
| 第一次达到 `acquaintance` 之上的 bond 标签或 `spark` 之上的 chemistry 标签，与好感度写入同一个事务 | `tier_reached` | 否 |
| 被接受的 `give`、`gift` 或 `tip` 动作（打赏从不写金额） | `gift` | 否 |
| 第一次被接受的 `kiss` 或 `french_kiss` 动作 | `first_intimacy` | 否 |
| 一场[约会](activities.zh.md#记忆)，在它结算时写，日期是约会开始那天用户的当地日期：`约会：在{place}，{content}` | `date` | 否 |

这段关系已经记过的标签不会再记，哪怕之后的 session 再次达到。某条线下降时，它掉到之下的那些标签的 `tier_reached` 行若不满 24 小时就一并撤回，不论下降来自判官评估的轮次、被拒绝的动作，还是生活抉择。其余动作都不记。

其余由扫描的模型写入：`confession`、`first_intimacy`、`conflict`、`reconciliation`、`promise`、`gift`、`shared_plan` 和 `user_shared_milestone`，日期取自它所出自的那份对话记录里的时间戳。结算约会的判官写同样几种时刻（`gift` 除外），全部是 `real`，日期是约会开始那天。带到期日的 `promise` 或 `shared_plan` 会在那一天回归。只该有一行的地方由一个键保留先写入的那一行：一个 `first_meet`，每种 realm 一个 `first_intimacy`，每条消息一个 `gift`，每条线的每个标签一个 `tier_reached`。

引擎自己写的行不带向量，dreaming 清扫器在下一次醒来时为它们补上，每次最多 100 行、一次调用。在那之前，以及在清扫器不运行的部署上，它们不参与语义召回；纪念日行不需要向量。

### 更早的历史

实时扫描从每段关系第一个被计入的轮次开始。`backfill-dreaming` 子命令读取在那之前的历史（[部署 → 子命令](deploying.zh.md#子命令)）：它是由运维手动执行、按调用计费的一步，`serve` 从不运行它。

## 检索与注入

每轮对话都会把记忆读回 prompt，由请求的 `memory_scope` 控制（取值见 [api-reference.zh.md](api-reference.zh.md)；默认 `neutral_and_relationship`）。回复 handler（`pipeline::handlers`）从这些来源拼出上下文：

- **观念。** 用户怎么看待人和事，排在 `[user_profile]` 的最前面。这一轮能用哪些类别，由 `memory_scope` 和这段关系的亲密度决定（[insights.zh.md](insights.zh.md#聊天-prompt)）。
- **共享层。** 抽取出的记忆按相似度召回、按 `category` 分组，在 `[user_profile]` 里排在观念之后；用户的界限在 [`[limits]`](#limits) 里。召回的记忆要求 scope 保留共享层（`full` / `neutral_and_relationship`）；界限在每一种 scope 下都读。
- **私有层。** 用户对这个角色说过的原话，按与当前轮的相似度召回；在 1:1 prompt 上再加用户告诉过它的处境，以及这段关系的弧线、最近的片段、最相近的纪事和纪念日行。这些都要求 scope 保留私有层（`full` / `neutral_and_relationship` / `relationship_only`）；语音通话里首轮冻结的部分，由首轮的 scope 决定（见[语音轮次](#语音轮次)）。

`emotional`、`erotic`、`drowsy` 三种语气的回复没有 `[user_profile]` 段，也不按相似度召回任何东西。它们带上的记忆只有最近的片段和 `[limits]`。

`memory_scope = none` 跳过两层记忆的注入，只有 `[limits]` 照样带上。语音通话首轮冻结的部分也是例外：之后某一轮即使是 `none`，除观念以外仍会带上（见[语音轮次](#语音轮次)）。**`memory_scope` 只管 prompt，不管记忆写入：**即使是 `none`，逐轮原文写入照样存下这一轮，这一轮照样计入 dreaming，观念的读取和好感度评估也照常跑。一轮记录下来的 scope 还决定这一对能不能被问到浪漫生活选择（见 [life-events-needs.zh.md](life-events-needs.zh.md#浪漫选择)）。

### 召回

每次检索都按 pgvector 的 `<=>` 余弦距离，把归属者自己的行对本轮查询排序。每层检索一次：共享层检索 `limit` 以外的抽取行，私有层检索这段关系的原文行。处境记忆和界限不经检索，整组读取。每次检索都先按归属者过滤，再排序：

```sql
WITH owned AS MATERIALIZED (
  SELECT id, session_id, user_id, instance_id, content, category, metadata,
         created_at, embedding <=> $2::vector AS distance
  FROM engine.companion_memories
  WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL
    AND metadata ->> 'domain' IS DISTINCT FROM 'limit'
)
SELECT id, session_id, user_id, instance_id, content, category, metadata,
       created_at, 1 - distance AS similarity
FROM owned
ORDER BY distance
LIMIT $3;
```

物化的 CTE 保证排序是精确的。直接对表排序，规划器就可能选用 `embedding` 上的 IVFFlat 索引，它先挑列表、后按归属者过滤，会漏行。私有层的检索按 `instance_id` 过滤，只取 `category` 为 NULL 的行，并排除内容里含 `\nAI：` 的行，那是早期写入方留下的逐字对话记录。纪事用同一个查询向量检索，走它自己的 IVFFlat 索引。

还没有抽取出共享记忆的用户，要等扫描写下第一条，prompt 里才会有共享记忆。没有原文行顶替。

**原文行从 30 条候选里挑。** 它们存的是用户对这个角色说过的原话。从最近的开始看，遇到下面的行就跳过：

- 它对应的消息已经在这次 prompt 带的历史里：按 session 和时间判断，从注入的最早一条用户消息算起；
- 去掉 `（群聊）` 和 `用户：` 前缀后，不足 4 个字母、数字或汉字；
- 只比较字母、数字和汉字、不分大小写时，与本轮查询是同一句，或与已经取了的原文行是同一句。

剩下的取前 K 条，可以不足 K 条，也可以一条都没有。历史窗口没带上的行仍然可以召回。

**抽取行**默认按类别凑名额：文字每类取最近的 2 条，语音 1 条，不管多远。

**可召回的 domain（opt-in）。** [`recall_domains`](model-config.zh.md#tasksembedding--已激活) 列出聊天和[世界导演](#还有谁读共享层)可以召回的共享 domain，从 `romance`、`everyday`、`other` 里选。没有这个键时，每一条共享行都可能召回。有这个键时，不在列表里的共享行等于不存在：按类别的召回和合并排序里都不占位置；共享记忆全在名单之外的用户，仍然算有记忆：prompt 不会写她刚认识他。剩下的行照常经过[亲密度门控](#亲密度门控)和下面的门槛，所以列出的 `romance` 仍要等到它的 chemistry 档位。

- 已存的标签按[扫描归档的方式](#dreaming)读：`hobby` 算 `everyday`，不认识的标签和没有标签算 `other`。
- 带七个不保留主题的标签（`sexuality`、`kink` 等，[表](#dreaming)里标为「不写入」的那些）的行，以及读作 `circumstance` 或 `health` 的共享行，不管列表怎么写都不返回。后一种是迁移 `0105` 留在共享层里的，它们所在的 session 没有角色。所以三个名字全列和不写这个键并不一样。
- 空列表表示一条共享行都不召回。
- 这个列表不管 `limit`：`[limits]` 整组读取这些行，世界导演也照样读。它也不改变扫描写什么、私有层，以及列出、导出和删除用户记忆的路由。

**相似度门槛（opt-in）。** 配置了 [`[tasks.embedding.recall_floors]`](model-config.zh.md#tasksembeddingrecall_floors--召回的相似度门槛opt-in) 之后，抽取行不分类别一起排序：文字最多 6 条，语音最多 3 条，在 prompt 里仍按类别分组。两层里与查询的相似度低于各自门槛的行都不注入（共享行看 `profile`，原文行看 `relationship`），所以一轮里可以一条都不召回。处境记忆和界限不受门槛约束。

**按概率显示（opt-in）。** 配置了 [`[tasks.embedding.recall_chance]`](model-config.zh.md#tasksembeddingrecall_chance--按概率显示共享记忆opt-in) 之后，召回为这一轮选中的每一条共享行，按一个概率显示。每行各掷一次，每一轮都重新掷。没掷中的行不进这一轮的 prompt，也没有别的行补上。概率是

```
min(1, base_max × i / 7 + lift_max × max(fame, 0))
```

`i` 是 bond 线的档位从最低一档数起的序号，所以基础概率从 `0` 到 `base_max` 逐档等量上升。没有亲密度记录的组合按第 1 档算。以示例配置里的 `base_max = 0.7` 为例：

| bond 档位 | −3 | −2 | −1 | 1 | 2 | 3 | 4 | 5 |
|-----------|----|----|----|---|---|---|---|---|
| `i` | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
| 基础概率 | 0 | 0.1 | 0.2 | 0.3 | 0.4 | 0.5 | 0.6 | 0.7 |

- `fame` 是用户的 [fame](affinity-model.zh.md#fame)，每个用户一个值，他的所有角色共用。还没有 fame 的用户按 `0` 算，读取失败也按 `0` 算。fame 低于 `0` 时不会从基础概率里扣。
- [亲密度门控](#亲密度门控)和相似度门槛在前，由它们选出行。两条线里较高的那一档是第 1 档时，不管概率是多少，都不显示共享行。
- 这段关系的原文行、处境行和 `[limits]` 不掷。[观念](insights.zh.md#聊天-prompt)另有自己的一张表。
- 适用于 1:1 回复、角色主动发出的消息、群聊席位（各按自己的 bond 档位）和语音。

没有这张表时，选中的行全部显示。

检索找到了行、但一条都没留下时，prompt 里不出现这一部分。占位语（「刚认识，还不了解他」「还没有专属记忆，慢慢来」）只在检索对这对组合什么都没找到、或根本没有检索，而且这一段也没有其他内容时出现。被 `recall_domains` 排除在外的共享行算作找到了，掷完一条都没留下的也算。界限不在这次检索之内：一个用户的共享行如果只有界限，又没有可发送的观念，prompt 里仍是「刚认识，还不了解他」，旁边是有内容的 `[limits]`。

真正检索过的召回各写一条 `info` 日志 `memory recall`，只有计数、没有原文：每次检索找到多少行、最高的相似度，以及在名额取满之前，各条规则各跳过多少、门控扣下多少、低于门槛多少、留下多少。配置了 `recall_chance` 时，从共享层召回的一轮还会再写一条 `info` 日志 `shared memories rolled`，记下选中的行数 `chosen`、掷完留下的行数 `kept` 和概率 `probability`。

### `[relationship_memories]`

在 1:1 prompt 上（文字轮次、主动消息、改图回复），这一段是：

```
[relationship_memories]
他告诉过你的事：
- {处境记忆}
- {处境记忆}
{opening}
{arc}
- 2026-10-12：{片段摘要}
- 2026-10-20：{片段摘要}
- 2026-08-15（扮演）：{纪事摘要}
- 用户：…
```

- 处境行，放在 `他告诉过你的事：` 之下：这段关系的每一条 `circumstance` 和 `health` 记忆，最新的在前，不做相似度检索，也不受亲密度门控。它们有自己的 **600 字**；剩余字数放不下的行跳过，继续试下一行。没有这类记忆时不出现这个标题。
- 弧线段落：开头和弧线，各占一行。
- 最多三个片段，取结束时间最新的三个，从旧到新排，日期取片段开始时间在请求时区里的日期（没有时区就用 UTC）。
- 最多两条纪事，与本轮最相近的在前，日期取 `occurred_on`；`roleplay` 的纪事标 `（扮演）`。
- 召回的原话行。
- **预算：处境行之后的全部内容 1,200 字。** `[world_memories]`、`[world_stories]` 和 `[character_state]` 各段不计在内。超出时依次删：片段从最旧的删起，再删原话行（从排名最低的删起），最后删纪事（从最远的删起）。弧线永不删。
- 没有弧线、没有片段、也没有与本轮相近的纪事的关系，只有处境行和原话行，原话行不设预算。这些也都没有时，这段关系根本没有可召回的行就显示占位语；有、但没有一条适合本轮，就不出现这一段。

群聊席位有召回的原话行，但没有处境行、弧线、片段和纪事。原话行不按内容过滤：用户在 1:1 聊天里对这个角色说过的话，也可能出现在其中。`emotional`、`erotic`、`drowsy` 三种语气的回复在这一段里只有最近的片段。

### `[limits]`

```
[limits]
他说过的界限（照着做，不要主动提起）：
- 不要叫他宝宝
- 不要提他的前任
```

用户的每一条 `limit` 记忆，不论是哪个角色听到的，最新的在前。不做相似度检索，也不受亲密度门控：用户刚认识的角色，和已到第 5 档的角色，读到的是同样的行。这些行共 **400 字**；剩余字数放不下的行跳过，继续试下一行。

回复和角色主动发出的消息，都把这一段接在完成的 prompt 之后，每种语气、每个群聊席位都有；它也是[语音引导快照](#语音轮次)的一部分。只要用户有界限，`memory_scope` 的六个取值下都有这一段，`none` 也一样：调用方不能用 scope 把它关掉。

### 纪念日行

纪念日行放在 `[now]` 里生日行之后，每轮最多两行，初识的排在前面。它们读取这段关系会回归的 `real` 纪事行，并且和节日行一样需要请求带 `user_timezone`：

- `first_meet`，第 1–11 个月：只在每月的同一天（超出当月天数就取月末）当天出现：`今天是你们认识满 N 个月的日子。`
- `first_meet`，满 12 个月起：每年的这一天，提前六天开始出现：`今天` / `明天` / `N 天后是你们认识满 Y 年的日子。`
- 到期的 `promise` 或 `shared_plan`，当天出现：`今天是你们约好的日子：{summary}。`

### 亲密度门控

`memory_scope` 是上限。在它之内，这段关系当前的亲密度决定有多少内容进 prompt：一个跟用户还不熟的角色，除了[界限](#limits)之外不召回共享层的任何内容，用户对它说过的话也只记得很少几句。门控读取时间衰减后亲密度的 bond 和 chemistry 两条线的档位（1–5，见 [affinity-model.zh.md](affinity-model.zh.md)）；没有亲密度记录的组合两条线都按第 1 档算。它只做减法——从不加回 scope 排除的东西——并且作用在每一条注入路径上：文字轮次、群聊里的每个席位（用该席位自己的亲密度）、语音，以及改图请求生成的文字回复。语音通话首轮冻结的部分，除观念之外，既不看之后各轮的 scope，也不经过这道门控（见[语音轮次](#语音轮次)）。

- **观念**按类别门控（[insights.zh.md](insights.zh.md#聊天-prompt)）。
- **共享层。** K 跟着两条线里较高的那一档走：第 1 档完全不召回这一层，第 2 档取平常 K 的一半（向上取整），第 3 档及以上取平常的 K。按类别的召回和合并排序都照此执行。此外，有两类记忆还要看 chemistry 线：

  | `metadata.domain` | 线 | 起始档 |
  |-------------------|----|--------|
  | `romance` | chemistry | 2 |
  | `sexuality`、`kink` | chemistry | 4 |

  扫描[不写入](#dreaming)后两种标签的记忆；这条门控针对已存储的、带这种标签的行。匹配标签时去掉首尾空白、不分大小写，其他 domain 都只受 K 的限制。按类别召回时，被扣下的行照样占它所在类别的名额：检索按平常的 K 只跑一次，门控再裁剪结果。合并排序时，被扣下的行不占位置，在文字路径上也不占那 30 条候选。
- **界限**不受门控。
- **私有层。** 原话行的 K 是平常的 K，但不超过两条线里较高的那一档（文字：第 1 / 2 / 3+ 档分别 1 / 2 / 3 条；语音：1 / 2 条）。内容不过滤：这些是用户对这个角色说过的话。处境行、弧线、片段、纪事和纪念日行完全不受门控，在任何档位都会渲染。

### 语音轮次

语音端点（`POST /comp/voice/{session_id}/turn/stream`）读取同样的几层，但走一条更精简的路径——请求体见 [api-reference.zh.md](api-reference.zh.md#post-compvoicesession_idturnstream)，`[tasks.chat_voice]` 块见 [model-config.zh.md](model-config.zh.md)。

- **引导快照。** 只在 session 首轮组装一次，冻结进 `chat_sessions.metadata.voice_bootstrap`；此后每轮读的是快照，不是各张表。分七部分，按渲染顺序：

  | 部分 | 所在的段 | 对首轮 `memory_scope` 的要求 |
  |------|----------|------------------------------|
  | 用户的[观念](insights.zh.md#语音) | `[关于他]` | scope 放行的类别 |
  | 处境行，最多 600 字 | `[他告诉过你的事]` | 保留私有层 |
  | 这段关系的开头和弧线，已有弧线时才有 | `[你们的故事]` | 保留私有层 |
  | 上一通语音通话最后 8 条消息组成的纯文字记录 | `[上次通话]` | |
  | 通话读取关系线的那个文字 session 的余效（见[接口参考](api-reference.zh.md#get-v2compsessionsession_ideffects)） | `[身体状态]` | |
  | 通话开始时角色的需求 | `[身体状态]` | |
  | 界限，最多 400 字 | `[limits]` | |

  各部分各自独立降级，组装失败时标记不落，下一轮重试。只有观念每轮再过滤一次，按当轮的 `memory_scope` 和档位；部署[按概率显示观念](insights.zh.md#语音)时，只在冻结快照时掷一次。其余部分，包括 `[limits]`，在通话的每一轮都按冻结时的样子发送，不看当轮的 scope。通话期间删除的处境记忆或界限，仍会发送到这通电话结束。通话结束后，这份副本留在 session 的 metadata 里，记忆被删除或关系被归档时也在；[抹除](insights.zh.md#抹除)会移除它。
- **逐轮召回。** 与文字路径相同的 `companion_memories` 检索（受 `memory_scope` 门控，经 `memory_hygiene` 做跨层去重），但 K 小得多：共享记忆每类 1 条（配置了相似度门槛时一共 3 条）、原话行 2 条（文字路径分别是 2 或 6 条、3 条），等这对组合的亲密度（并行读取，和文字一样做时间衰减）返回后再由[亲密度门控](#亲密度门控)裁剪。整体包在 300 ms 预算里：超时或检索出错只丢掉这一轮的召回块，打一条 warn 日志，绝不是 error 帧。去掉空白和标点后不足 4 个字母数字字符的话语（嗯 / 好啊 / 哈哈）跳过召回，也不发 embedding 调用。语音的逐轮召回不检索纪事。`[tasks.chat_voice] recall = false`（默认 `true`）关闭召回，优先级高于请求的 `memory_scope`。
- **写入都经由 dreaming。** 语音轮次自己不写任何记忆：没有原文行，没有好感度评估。它的那一行会被[观念的读取](insights.zh.md#何时运行)读到，但语音轮次本身不触发读取。它计入所在关系的 [dreaming](#dreaming)，但从不就地扫描；关系闲置且待扫轮数至少 3 之后由清扫器扫描，文字轮次的就地扫描也会读到范围内的语音行。扫描把通话和这段关系的文字行放在一起读，像对文字一样写出记忆、片段和纪事；之后的通话和文字聊天都能召回它们。`DREAMING_VOICE_DISABLED=1` 把语音 session 排除在扫描之外，语音轮次也不再计数。游标按时间前进，所以开关打开期间被越过的语音行，关掉开关后也不会再读。
- **被打断的那轮留下什么。** 被打断的轮次存下的是客户端上报的「实际播出」文本，而不是完整生成内容，所以 dreaming 读到的是用户**听到**的东西。在第一个可听的词之前就被切断的轮次只存用户那一行，因为根本没有写入助手行。

## 归档与抹除

- **`DELETE /comp/instance/{instance_id}/sessions`** 归档这段关系：它的 session 标为已归档；它在 `companion_memories` 里的私有行（处境和健康记忆，以及原文行），以及它在 `relationship_scan_state`、`relationship_episodes`、`relationship_arcs`、`relationship_journal` 里的行都被删除。共享记忆保留，在这段关系里得知的也保留。同一个实例上重新开始的关系会有新的扫描状态和新的初识。
- **`GET /v2/comp/user/{user_id}/memories`** 列出用户自己的抽取记忆（`category` 有值），两层都有。`instance_id` 是私有记忆所属的角色，共享记忆为 `null`；`domain` 是标签按[上面的表](#dreaming)归档后的名称；属于「不写入」的标签返回它自己，去掉首尾空白并转成小写。
- **`DELETE /v2/comp/user/{user_id}/memories/{memory_id}`** 让用户本人删除其中一条，哪一层都可以。删除会在 `GET /svc/v1/rows/deletions` 上给镜像留一条墓碑（[Insights → 导出与删除](insights.zh.md#导出与删除)）。被迁移 `0105` 移到私有层的记忆同样可以删除；迁移为它写下的墓碑保持不变，不再写第二条。
- **逐轮原文行**（`category` 为 NULL）原样保存用户的消息，不在列表里，也不能逐条删除（`404`）。删除一条记忆不会删掉它所出自的原话，听到这些话的角色仍可能召回它们。
- **弧线、片段和纪事**里可能有和被删除的记忆相同的事实，prompt 会读到它们。除了归档和抹除，没有路由可以删除它们。
- **`GET /svc/v1/memories/changes`** 导出抽取出的共享记忆。私有记忆不进任何导出。
- **`POST /svc/v1/users/{user_id}/erase`** 删除用户在两层里的记忆，其角色实例在四张关系表里的行，以及其语音 session 冻结的引导快照副本（[Insights → 抹除](insights.zh.md#抹除)）。
- `relationship_scan_events` 在归档和抹除之后都保留：它只有计数、id、模型名和状态名，没有用户的文字。

## 设计文档

- [2026-12-24-memory-3-0-design.md](superpowers/specs/2026-12-24-memory-3-0-design.md)——共享层与私有层、各个 domain，处境和界限在 prompt 里的位置
- [2026-10-28-memory-2-dreaming-plus-design.md](superpowers/specs/2026-10-28-memory-2-dreaming-plus-design.md)——dreaming、弧线、纪事及它们在 prompt 里的位置
- [2026-08-09-voice-memory-bootstrap-recall-design.md](superpowers/specs/2026-08-09-voice-memory-bootstrap-recall-design.md)——语音引导快照与逐轮召回
- [2026-08-09-voice-dreaming-ingestion-design.md](superpowers/specs/2026-08-09-voice-dreaming-ingestion-design.md)——语音行进入 dreaming
- [2026-12-22-memory-recall-cleanup-design.md](superpowers/specs/2026-12-22-memory-recall-cleanup-design.md)——召回跳过什么、合并排序和相似度门槛
- [2026-11-12-activity-sub-session-design.md](superpowers/specs/2026-11-12-activity-sub-session-design.md)——约会留下的一个片段和几条纪事，以及约会回合不进逐轮原文和 dreaming
- [2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md](superpowers/specs/2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md)——可召回的 domain、每种 scope 下的界限、`basis` 的检查
- [2026-12-26-injection-by-chance-and-view-sources-design.md](superpowers/specs/2026-12-26-injection-by-chance-and-view-sources-design.md)——召回的共享记忆按概率显示

## 源码

- `crates/eros-engine-core/src/memory_domain.rs`——各个 domain、它们的标签，以及各自所属的层
- `crates/eros-engine-core/src/scope.rs`——`memory_scope` 与亲密度门控
- `crates/eros-engine-core/src/chance.rs`——共享行显示的概率
- `crates/eros-engine-store/src/memory.rs`——`MemoryRepo`：`companion_memories` 的写入与检索
- `crates/eros-engine-server/src/memory_hygiene.rs`——召回的原文行怎么取舍，以及跨层去重
- `crates/eros-engine-store/src/scan_state.rs`、`episode.rs`、`arc.rs`、`journal.rs`、`scan_event.rs`——关系各表：游标与认领、片段与分段读取、弧线、纪事（含引擎自己写的行）、事件行
- `crates/eros-engine-llm/src/voyage.rs`——Voyage 原生客户端
- `crates/eros-engine-llm/src/embedding.rs`——`EmbeddingRouter` + OpenRouter 兼容客户端
- `crates/eros-engine-server/src/pipeline/post_process.rs`——逐轮原文写入；把每个文字轮次计入 dreaming
- `crates/eros-engine-server/src/pipeline/dreaming/`——dreaming：触发与清扫器（`mod.rs`）、扫描与弧线改写（`scan.rs`）、回复解析与守卫（`parse.rs`）、对话记录（`render.rs`）
- `crates/eros-engine-server/src/relationship_context.rs`——为一轮加载弧线、片段、纪事、处境行和界限，持有它们的字数预算，渲染 `[relationship_memories]`
- `crates/eros-engine-server/src/pipeline/activity.rs`——约会的结算：它的片段和纪事行（[活动](activities.zh.md#记忆)）
- `crates/eros-engine-server/src/anniversary.rs`——纪念日行
- `crates/eros-engine-server/src/backfill.rs`——`backfill-dreaming` 子命令
- `crates/eros-engine-server/src/pipeline/handlers.rs`——召回与 prompt 注入，含 `[limits]`
- `crates/eros-engine-server/src/pipeline/voice.rs`——语音引导快照与逐轮召回
- `crates/eros-engine-server/src/routes/user_rows.rs`——用户本人的列表与删除
- `crates/eros-engine-store/migrations/0000_baseline.sql`——`companion_memories` 及其索引，以及五张关系表
- `crates/eros-engine-store/migrations/0105_memory_layers.sql`——`companion_memories_extracted_owner_idx`，以及把已存储的处境和健康行移到私有层
