# 記憶層（legacy）

[English](memory-layers_legacy.md) · [中文](memory-layers_legacy.zh.md)

> 记忆（legacy）是 v2.5.2 及之前的记忆模型，v2.6.0 起被取代：现行模型见
> [记忆分层](memory-layers.zh.md)，升级步骤见
> [v2.6.0 迁移指南](migrating/v2-6-0-memory.md)。本页描述的是 v2.5.2 发布时的状态，
> 源码路径和指向其他页面的链接此后可能已变动。页内提到的画像（`human_insights` 及其事实账本、
> `character_insights`、`user_insights`）在 v3.3 已移除，表和路由都不存在；相关链接指向当时的设计文档。

兩張 pgvector 表存著人格對你的印象。它們服務不同的回憶需求，分開查詢。

## Profile vs Relationship

| 層 | `instance_id` | 存甚麼 | 生命周期 |
|---|---|---|---|
| **Profile** | `NULL` | 跨 session 的事實——任何人格跟用户熟起来之后都能知道的东西。 | 永久 |
| **Relationship** | `<uuid>` | per-session 的回想——這個特定人格跟這位用戶之間的小事。 | 隨 session |

這個區分要緊，因為 **跨人格的角色穩定性** 跟 **單個關係內的親密度** 是不同的需求。如果你跟 Aria 說你對花生過敏，那是 profile 事實——Kenji 和用户不再是陌生人之后也能知道（见[亲密度门控](#亲密度门控)）。如果 Aria 提到她今晚在讀 Bishop，那是 relationship 記憶——Kenji 不應該假裝知道這事。

## 存儲

單表，兩層用 `instance_id` 區分：

```sql
CREATE TABLE engine.companion_memories (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id   UUID NOT NULL REFERENCES engine.chat_sessions(id) ON DELETE CASCADE,
    user_id      UUID NOT NULL,
    instance_id  UUID,                         -- NULL = profile 層
    content      TEXT NOT NULL,
    embedding    VECTOR(512) NOT NULL,
    category     TEXT,                         -- fact|preference|event|emotion|relation；逐轮原文写入的行为 NULL
    metadata     JSONB,                        -- 每条记忆的不透明抽取载荷；逐轮原文写入的行为 NULL
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

兩個帶過濾條件的索引——一層一個——讓熱路徑檢索保持便宜：

```sql
CREATE INDEX idx_memories_user_profile
  ON engine.companion_memories(user_id)
  WHERE instance_id IS NULL;

CREATE INDEX idx_memories_session
  ON engine.companion_memories(session_id)
  WHERE instance_id IS NOT NULL;
```

## Embedding

默认 `voyage-4-lite` 走 Voyage 原生 API。512 维、多语言——schema 是 `VECTOR(512)`，非 Voyage 路由也会在请求里强制 `dimensions: 512`。

路由由 `[tasks.embedding]` 决定。`model` 带上 `@provider` 后缀就把调用发去别处：`@openrouter` 走内建的 OpenRouter embeddings 端点（URL 可用 `[providers].openrouter.embeddings` 覆盖），`@<name>` 走任何声明了 `embeddings` URL 的 `[providers]` 条目（密钥读 `<NAME>_API_KEY`）。另一种写法是配一对 `model_read`/`model_write`，把召回和入库模型拆开独立指定——两者必须成对出现、与 `model` 互斥，且只允许 voyage-4 系列及以上的 Voyage 模型：只有这个系列保证不同尺寸模型共享同一向量空间。

```rust
// crates/eros-engine-llm/src/embedding.rs — EmbeddingRouter
pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>, LlmError>;    // read 后端
pub async fn embed_document(&self, text: &str) -> Result<Vec<f32>, LlmError>; // write 后端
```

`embed_query` 服务每轮召回路径，`embed_document` 服务入库路径。在 Voyage 后端上，两者变成不同的 `input_type` 提示（`query` vs `document`）；OpenRouter 兼容协议没有这个提示，所以在那边这个区分只在 `model_read`/`model_write` 确实不同时才有意义。

密钥缺失时引擎依然**大声拒绝启动**——但 `VOYAGE_API_KEY` 这道 boot 闸只在解析出的路由包含 Voyage 后端时才触发；OpenRouter 和自定义路由改由各自的密钥把关（`OPENROUTER_API_KEY` / `<NAME>_API_KEY`）。閉源版的 eros-gateway 有個已知回歸：空 key 會悄悄關掉 embeddings；eros-engine 拒絕繼承這個坑。

## 檢索

走 pgvector 的 `<=>` 操作符做餘弦相似度，配 IVFFlat 索引：

```sql
CREATE INDEX idx_memories_embedding
  ON engine.companion_memories
  USING ivfflat (embedding vector_cosine_ops)
  WITH (lists = 100);
```

Profile 層查詢：

```sql
SELECT id, session_id, user_id, instance_id, content, category, metadata, created_at
FROM engine.companion_memories
WHERE user_id = $1 AND instance_id IS NULL
ORDER BY embedding <=> $2::vector
LIMIT $3;
```

Relationship 层查询改为过滤 `instance_id = $2`，并多一条 `content NOT LIKE '%\nAI：%'`（`$3`）排除旧版逐字转录行（issue #113），embedding 和 LIMIT 随之后移到 `$4`、`$5`。代码里任何地方都不计算相似度分数——结果直接按 `<=>` 余弦距离原值排序，检索就是 `LIMIT` 取 top-K；没有相似度阈值，最近的 K 行不管绝对距离多远都会返回。

`lists = 100` 是中小規模表（≲ 1M 行）的平衡默認值。語料更大就調高（經驗法則：`lists ≈ √rows`）。

## 甚麼會被 embed

两个互相独立的写入方，跑在不同的节奏上：

1. **逐轮原文写入**（`write_turn`，post-process）——在**每一个**实质轮次都跑：用户话语非空，且至少有一条非空的助手消息。它只把**用户话语**embed 进两个层，不存助手的回复文本——助手回复经记忆召回重新进入模型自己的 prompt 会形成反馈回路，让后续回复反复出现同一句话（issue #113）。关系层那一份带 `用户：` 前缀，召回出来后仍能认出是用户原话。这些行的 `category` 和 `metadata` 都是 NULL。
2. **Dreaming-lite 清扫器**（`[tasks.memory_extraction]`，`pipeline::dreaming`）——后台的、由 session 闲置触发的一遍，问 LLM 要值得长期保留的记忆候选。它**只写 profile 层**，带 `category ∈ {fact, preference, event, emotion, relation}`（模型自创的其它类别一律收敛成 `fact`），外加一份不透明的 `metadata`。

`insight_extraction` 是**另一条**流水线，不往这张表写任何东西：它把关于用户的原子事实记进事实账本（`human_facts`），再由按计划的重建从账本派生出扁平的 `human_insights` 画像，这些都不在这里 embed（见[事实账本的设计](superpowers/specs/2026-10-26-insights-2-fact-ledger-design.md)）。另外两条实验性、按关系分开的链（`character_insight_*`、`user_insight_*`）各自 UPSERT 进自己的扁平表——`character_insights`（见[设计文档](superpowers/specs/2026-08-22-user-insights-and-api-v2-design.md)）和 `user_insights`（见[设计文档](superpowers/specs/2026-08-22-user-insights-and-api-v2-design.md)）；跟 `human_insights` 一样，这两张表都不会 embed 进这张表。`user_insights` 不会被注入任何 chat、voice 或 PDE prompt；`character_insights` 会——它的四个字段渲染 chat prompt 里的 `[character_state]` 块，整行填得有多满还决定注入的历史窗口大小（见[部署 → 運維注意事項](deploying.zh.md#運維注意事項)）。

所以 embedding 是每个实质轮次生成一次，不是「只有 LLM 挑出来的高光才生成」。

**群聊轮次**走同一个逐轮原文写入器，用户消息只 embed 一次。Profile 层写一行（`instance_id` 为 NULL）；关系层为每一位入座成员各写一行，不论它有没有开口，因为每位成员都在场。角色实例未激活的成员这一轮不入座。群聊来源的行 `session_id` 是群（话是在那里说的），内容带 `（群聊）用户：` 前缀，之后的 1:1 召回因此知道这句话出自哪里。这些行按各成员的 `instance_id` 归属，所以 `DELETE /comp/instance/{instance_id}/sessions` 会连同该关系的其余数据一并删除它们。详见 [group-chat.zh.md](group-chat.zh.md#进入-11-的内容)。

## 甚麼不被存

原始對話消息存在 `engine.chat_messages` 裡（完整逐字記錄、純文本）。它們 **不被** embed。記憶表存的是 *摘要* 跟 *事實*，不是完整消息日誌。想拿真實對話內容直接查 `chat_messages`——那才是「說了甚麼」的真相之源。

## 检索与注入

每轮对话都会把记忆读回 prompt，由每次请求的 `memory_scope` 控制（取值与默认值
见 [api-reference.zh.md](api-reference.zh.md)；默认 `neutral_and_relationship`）。回复
handler（`pipeline::handlers`）从两个来源拼出画像 / 关系上下文块：

- **画像层** —— 由两个来源合并。基础画像 bullet 直接来自扁平的
  **`human_insights`** 表，即从用户事实账本派生出的画像（[设计文档](superpowers/specs/2026-10-26-insights-2-fact-ledger-design.md)）；
  `memory_scope` 决定是否带上私密字段（`full` / `insights_only`）还是只带
  中性子集（`neutral_*`）。与之并列，画像层的 `companion_memories` 行也会按相似度
  检索出来并按 `category` 分组注入，但仅当 scope 保留画像记忆时才会跑（`full` /
  `neutral_and_relationship`）——`relationship_only`、`neutral_only`、
  `insights_only`、`none` 都会整段跳过这一半，只剩下 `human_insights` bullet
  （如果该 scope 下还有 bullet 的话）。
- **关系层** —— `companion_memories` 行，按对当前轮的语义（embedding）相似度
  检索拉取，在 scope 保留关系记忆时纳入（`full` / `neutral_and_relationship` /
  `relationship_only`）。

`memory_scope = none` 完全跳过记忆注入。**`memory_scope` 只管 prompt 注入，
不管写入。** 即使是 `none`，逐轮原文写入照样把这一轮 embed 并存下来，insight 抽取和
好感度评估也照常跑；目前没有任何 scope 取值能抑制写入。前端的
`/comp/user/{user_id}/profile` 端点当时返回类型化的 `human_insights` 行，作为已收集
内容的人类可读视图。

### 亲密度门控

`memory_scope` 是上限。在它之内，这段关系当前的亲密度决定有多少内容进 prompt：
一个跟用户还不熟的人格，不知道用户跟别的人格说过什么，也不会把用户说的话记得多清楚。
门控读取时间衰减后亲密度的 bond 和 chemistry 两条线的档位（1–5，见
[affinity-model.zh.md](affinity-model.zh.md)）；没有亲密度记录的组合两条线都按第 1 档算。
它只做减法——scope 排除的东西永远不会被加回来——并且作用在每一条注入路径上：
文字轮次、群聊里的每个席位（用该席位自己的亲密度）、语音，以及改图请求生成的文字回复。

- **基础画像私密字段** —— 每个字段只看一条线，并有这条线上的起始档；对照表在
  [亲密度门控的设计文档](superpowers/specs/2026-10-27-affinity-gated-profile-recall-design.md)。
- **画像层** —— K 跟着两条线里较高的那一档走：第 1 档完全不召回这一层，第 2 档取平常 K
  的一半（向上取整），第 3 档及以上取平常的 K。按类别分组的召回和未分类兜底都照此执行。
  此外，`metadata.domain` 对应某个私密字段的记忆行，还要达到那个字段的档位：

  | `metadata.domain` | 线 | 起始档 | 对应字段 |
  |-------------------|----|--------|----------|
  | `sexuality`、`kink` | chemistry | 4 | `kinks` |
  | `romance` | chemistry | 2 | `love_values` |
  | `family` | bond | 3 | `family` |
  | `finance` | bond | 4 | `finance_status` |
  | `health`、`mental_health` | bond | 4 | `mental_health` |

  domain 是 `memory_extraction` prompt 写下的标签（见 [model-config.zh.md](model-config.zh.md)），
  匹配时去掉首尾空白、不分大小写。其他取值、非字符串或没有 domain 的行只受 K 的限制。
  未分类的行（原话行，dreaming 清扫器还没处理到这个用户之前）没有 domain，所以也只受 K 限制。
  被扣下的行照样占它所在类别的检索名额：检索按平常的 K 只跑一次，门控再裁剪结果。
- **关系层** —— K 是平常的 K，但不超过两条线里较高的那一档（文字：第 1 / 2 / 3+ 档分别
  1 / 2 / 3 条；语音：1 / 2 条）。内容不过滤：这些是用户对这个人格说过的话。

### 语音轮次

语音端点（`POST /comp/voice/{session_id}/turn/stream`）读取同样的两层，但走
一条更精简的语音专属路径——请求体见
[api-reference.zh.md](api-reference.zh.md#post-compvoicesession_idturnstream)，
`[tasks.chat_voice]` 块见 [model-config.zh.md](model-config.zh.md)。

- **引导快照** —— 仅在 session 首轮组装一次，冻结进
  `chat_sessions.metadata.voice_bootstrap`，此后每轮原样重新注入（OpenRouter
  是无状态的，线路上不存在"只注入一次"这回事——之后的轮次也改不了它）。分四
  部分：默认中性档的 `human_insights` bullets（档位可由首轮的 `memory_scope`
  调整）；上一通语音通话最后 8 条消息渲染出的纯文字记录；通话所读亲密度
  那条记录所属的文字 session 的余效（见
  [接口参考](api-reference.zh.md#get-v2compsessionsession_ideffects)）；以及
  通话开始时角色的需求。各部分
  各自独立降级；组装失败时标记位不落，下一轮重试。标记位本身不变，但每一轮都用当轮的档位
  让其中的基础画像 bullets 过一遍[亲密度门控](#亲密度门控)。
- **逐轮召回** —— 与聊天路径相同的 `companion_memories` 检索（受
  `memory_scope` 门控，经 `memory_hygiene` 做跨层去重），但 K 值小得多：
  分组画像 1/类别 + 原始兜底 2 + 关系记忆 2（聊天路径是 2/4/3），等这对组合的亲密度
  （并行读取，和文字端一样做时间衰减）返回后再由[亲密度门控](#亲密度门控)裁剪；整体包在
  300 ms 预算里——超时或检索出错只是丢掉这一轮的召回块，打一条 warn 日志，
  绝不是 error 帧。去掉空白和标点后不足 4 个字母数字字符的话语（嗯 / 好啊 /
  哈哈这类应和词）直接跳过召回，不发起 embedding 调用。部署方可以用
  `[tasks.chat_voice] recall = false`（默认 `true`）强制关闭，优先级高于
  请求里的 `memory_scope`。
- **只在通话结束后写入** —— 语音轮次进行中从不写入：没有逐轮原文写入，没有
  insight 抽取，也没有好感度评估。一通电话留下的东西是在它结束之后才写的：
  session 空闲满 `DREAMING_IDLE_SECS` 之后，dreaming-lite 清扫器会读它的通话
  记录，蒸馏出带 category 的画像层 `companion_memories` 行——和文字 session
  的处理完全一样。这些行就是普通记忆，之后的语音通话和文字聊天都能召回。
  语音助手行里的 TTS 音频标签（开了 `tts_audio_tags` 时的 `[laughs]`、
  `[sighs]`）会先被剥掉，舞台提示不会变成记忆文本。部署方可以用
  `DREAMING_VOICE_DISABLED=1` 整个关掉，恢复到早先只扫文字的过滤条件；注意
  在开关打开期间已被扫过的通话，关掉开关后不会重扫（`classified_at` 只盖一次）。
  关系层的行仍然从不由语音写入。
- **被打断的那轮留下什么** —— 被打断的轮次贡献的是客户端上报的「实际播出」
  文本，而不是完整生成内容，所以清扫器蒸馏的是用户**听到**的东西。在首个可听
  词之前就被切断的轮次只贡献用户那一行，因为根本没有写入 assistant 行。两种
  情况下通话记录都与这通电话本身一致——这正是记录 interrupt 的意义所在。

设计文档：
[2026-08-09-voice-memory-bootstrap-recall-design.md](superpowers/specs/2026-08-09-voice-memory-bootstrap-recall-design.md)
（引导快照 + 召回）与
[2026-08-09-voice-dreaming-ingestion-design.md](superpowers/specs/2026-08-09-voice-dreaming-ingestion-design.md)
（通话结束后的记忆写入）。

## 源碼

- `crates/eros-engine-store/src/memory.rs`——`MemoryRepo`（upsert + search，7 个 sqlx::test 集成测试）
- `crates/eros-engine-store/src/human_insight.rs`——扁平类型化的 `human_insights` 存储；画像重建的 `replace_profile` 写入，回复 handler 在注入时读取；事实账本在 `human_fact.rs`
- `crates/eros-engine-llm/src/voyage.rs`——Voyage 原生客户端
- `crates/eros-engine-llm/src/embedding.rs`——`EmbeddingRouter` + OpenRouter 兼容客户端
- `crates/eros-engine-server/src/pipeline/post_process.rs`——逐轮原文写入路径
- `crates/eros-engine-server/src/pipeline/dreaming.rs`——dreaming-lite 清扫器
- `crates/eros-engine-server/src/pipeline/handlers.rs`——检索 + prompt 注入
- `crates/eros-engine-server/src/pipeline/voice.rs`——语音轮次的引导快照 + 逐轮召回
- `crates/eros-engine-store/migrations/0000_baseline.sql`——表、索引与 `category` / `metadata` 列（由 baseline 之前的迁移链折叠而来）
