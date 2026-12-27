# 架構

[English](architecture.md) · [中文](architecture.zh.md)

## Crate 結構

```
┌─────────────────────────────┐
│ eros-engine-server          │   Axum HTTP、auth 中間件、
│   ↓ 依赖全部三者            │   pipeline 接線
├─────────────────────────────┤
│ eros-engine-llm             │   OpenRouter + Voyage 客戶端、
│                             │   TOML 模型配置
│ eros-engine-store           │   Postgres + pgvector 倉儲、
│                             │   sqlx 遷移
│   ↓ 两者都只依赖 core       │
├─────────────────────────────┤
│ eros-engine-core            │   純領域——好感度、ghost、
│                             │   PDE、人格、類型。零 I/O。
└─────────────────────────────┘
```

依賴圖嚴格向下——`core` 不知道有 `llm`，`llm` 不知道有 `store`，如此類推。這意味著：

- `core` 是一個普通 Rust crate，可以拉進任何別的項目。沒有 async、沒有 Postgres、沒有 HTTP。毫秒級單元測試。
- `llm` 跟 `store` 是獨立集成。换掉 embedder 现在是配置层面的事——`[tasks.embedding]` 可以指向内建的 Voyage 客户端、内建的 OpenRouter 端点，或任何 `[providers].<name>.embeddings` URL——不必换 crate；换掉 pgvector 用别的向量库，还是得换 `store` 这个 crate。
- `server` 把這些黏起來。如果你不要 HTTP，直接依賴 `core + llm + store` 把引擎當庫嵌進去就行。

## Pipeline

`pipeline::stream::run_stream(state: Arc<AppState>, user_msg: PersistedUserMessage, prefetched_persona: Option<CompanionPersona>)` 編排單輪對話，返回 SSE 帧流：

```
加載上下文              用 PersonaRepo 加載人格
                        load_or_create Affinity → apply_time_decay
                        計算 ConversationSignals
       │
       ▼
判官                    先定沉默：离线类事件会 ghost 这一轮，其次 goodwill 低时
                        可能 ghost，再次按分数掷骰（ghost_chance，默认 0）。
                        由引擎定，判官定不了
                        再定用户的动作：规则和掷骰能定的先定
                        最后才是可选的 LLM 判官，
                        [tasks.pde_decision].filter_prompt，只在还有问题的回合
                        问一个问题：接不接受动作，或者附不附图。没开、失败或
                        没有回答时，动作按接受处理，不附图。判官以流式调用，
                        模型返回的任何推理都会以 `reasoning` 帧到达客户端
                        越过前两种 ghost 的每一轮都记录到
                        companion_decision_events——payload = 判官的回答，
                        inputs = 引擎算出的状态和掷骰
                        （mode = "legacy"：判官每轮都提出整个动作，失败时回退
                         到规则引擎 eros_engine_core::pde::decide）
                        可选的场景主管 [tasks.pde_scene] 与判官并行，在回复
                        路径之前汇合——定这一轮她在哪，记录到
                        chat_scene_events；她的场景状态，即存在
                        chat_scene_state 里的地方和穿着，在场景主管开始之前读
                        一次
       │
       ▼
本轮事实                由决策、场景主管的场景、场景状态和这一轮的事件一次
                        构建 TurnFacts：回复、服装管家、图片合成器和场景秘书
                        读的都是这一份事实
       │
       ▼
action 分派             run_stream 里的 inline `match plan.action_type`：
                        Ghost     → 标记该行 ghosted + record_ghost（不调 LLM）
                        ProductQa → 独立的产品问答执行器（仅 legacy）
                        其余      → 回复路径构建 ChatRequest
       │
       ▼
chat 執行               若有 ChatRequest：state.openrouter.execute(req).await?
                        （reply_text_image：这张图需要服装管家时，先问它，
                         最多等 2 秒，让回复读到这张图用的穿着；
                         图片合成器在 chat 调用前就已
                         tokio::spawn，文本回复流完后才 join——合成这一跳
                         藏在 chat 调用下面；一张图把她的穿着存进
                         chat_scene_state）
                        經 ChatRepo 寫入 assistant 消息
                        在 final 帧之前把这一轮的场景存进 chat_scene_state
       │
       ▼
spawn post_process     tokio::spawn——跟返回響應並行：
                        - affinity 写入（LLM 判官读本轮的档，并给
                          窗口收口的线打分 → 引擎写入管线 → DB）
                        - memory   （Voyage embed → pgvector upsert）
                        - 场景秘书（可选的 [tasks.scene_extraction]：LLM 记下
                          她此刻在哪 → chat_scene_events，并在同一个事务里把
                          地方存进 chat_scene_state，供下一轮读取）
                        - reaction（可选的 [tasks.chat_reaction]：掷骰掷中时，
                          LLM 给用户这条消息挑一个 emoji → 写在那条用户行的
                          reaction 上，供下一轮读取）
                        - turn signal（可选的 [tasks.turn_signal]：LLM 给用户
                          这条消息贴标签 → 记进那条用户行上她的状态，供下一轮
                          读取）
                        - 图片描述（回复模型自己看了用户发的图时，回复发出后由
                          [tasks.chat_vision] 描述这张图；场景秘书和 reaction
                          等它的结果）
                        （六个 future 经 tokio::join! 并发执行）
                        - 关系扫描：本轮先于这六个计入所在关系；待扫轮数到
                          20 时，在它们之后就地扫描（dreaming）
                        - 观念抽取（可选的 [tasks.view_extraction]），排在最
                          后：用户未读的行达到 batch_lines 时运行一次
                          → user_views + user_view_evidence
```

**群聊轮次**（`pipeline::group::run_group_turn`）通过 `[tasks.group_director]` 调用选出发言者，再让每位发言者走同一条回复路径；详见 [group-chat.zh.md](group-chat.zh.md)。

**Ghost streak 重置** 由編排器在 spawn post-process 之前處理：Reply 動作會在一個冪等 UPDATE 裡把 streak 清零；Ghost 動作則調 `AffinityRepo::record_ghost`。好感度的写入本身（`persist_windowed_turn`，demo 会话是 `persist_with_event`）从不碰 streak。

**离线。** 角色的离线类生活事件（`away_from_phone`、`busy`、`in_battle`、`napping`、两个聚会、`having_sex`、女性角色的 `out_shopping`，以及存量的分开）进行期间，不带用户动作、也不带 `image.force` 的文字轮在 PDE 之前就被 ghost（除非部署关掉了 ghosting，即 `[tasks.pde_decision]` 上 `ghosting = false`）：该行被标记为已 ghost，发出 ghost 帧，判官和 `record_ghost` 都不运行。她夜里的睡眠不是离线类事件：她睡着时发来的消息会把她叫醒，这一轮和别的轮次一样走。见 [ghost-mechanics.zh.md](ghost-mechanics.zh.md#engine-强制的-ghost)。

**PDE 动作列表。** 一轮的 action 是以下之一：
`reply_text` | `ghost` | `reply_image` | `reply_text_image` | `product_qa`。
每一种由谁选，取决于 `[tasks.pde_decision] mode`：

| 动作 | `"decisions"`（默认） | `"legacy"` |
|---|---|---|
| `reply_text` | 下面几种都不成立时 | 判官或规则引擎，以及所有降级的提议 |
| `ghost` | 引擎：离线类事件、goodwill 低，或按分数掷骰 | 前两种，或判官，或规则引擎按分数判定 |
| `reply_image`、`reply_text_image` | 判官，被问到要不要附图时 | 判官 |
| `product_qa` | 不可用 | 判官 |

两种 `mode` 下，被接受且带图的动作由引擎改为 `reply_text_image`，`image.force`
则改为 `reply_image`。判官要发图，要求 `[tasks.chat_image_prompt_compose]`
已配置：能产出图片 prompt 的只有合成器。请求没有 `image` 块时，带图的一轮改为
`reply_text`，并标上 [`image_withheld`](api-reference.zh.md#a-withheld-picture)。
`product_qa` 要求 `[tasks.chat_product_qa]` 已配置，且判官已开启。`legacy` 下，
不可用的提议降级为 `reply_text`——只降级、绝不升级；带用户动作的轮次里，`ghost`
和 `product_qa` 同样降级。`product_qa` 会短路整条伴侣链路（不注入人格 prompt、
不跑 post-process）：它路由到一个独立的产品问答执行器，而不是回复路径。两种
`mode` 见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)。

## Auth

中间件（`auth::middleware::require_auth`）保护除 `/healthz`（在 auth 层之外合并）、`/docs`（在 `main.rs` 里合并）和 `/svc/v1/*`（四棵子树，各以自己的共享 secret header 放行，各自只在设置了那个 secret 或覆盖它的主密钥时挂载）以外的一切——目前即 `/comp/*`、`/v2/comp/*`、`/bff/v1/*`、`/world/*`、`/persona/*`。该层挂在 `routes/mod.rs` 的合并子路由上，而不是某个路径前缀上，所以新增命名空间（如 `/persona/*`）不需要任何额外的鉴权接线。它讀 `Authorization: Bearer …` 頭，調 `state.auth.validate(token)`，把 `AuthUser(user_id)` 作為 extension 注入請求。每個受保護的 handler 讀 `Extension(AuthUser(user_id))`；請求體裡的 `user_id` 永不被信任。同一个子路由上还有第二层 `auth::middleware::require_caller_secret`，先于它运行：设置了 `CALLER_SECRET` 时，没带匹配 `x-caller-secret` header 的请求直接被拒为 `403 caller_forbidden`，根本不会去看它的 JWT；未设置时这一层全部放行。

默认验证器是 `SupabaseJwtValidator`；它依 token 的 `alg` 头派发，优先用基于 JWKS 的非对称验证（ES256/RS256/EdDSA）——这是 Supabase 自 2025 年 JWT Signing Keys 上线后的默认机制——来源是 `SUPABASE_JWKS_URL` 或由 `SUPABASE_URL` 推导；未迁移的项目则回退到用 `SUPABASE_JWT_SECRET` 的旧版 HS256。自部署用其他 IdP 的話實現 `AuthValidator` trait，把實例注入 `AppState.auth` 即可。

## 數據流

```
瀏覽器 / 手機客戶端
    │  Authorization: Bearer <Supabase JWT>
    ▼
eros-engine-server :8080
    │
    ├─► auth 中間件 → 從 JWT claims 提取 user_id
    │
    ├─► pipeline::stream::run_stream(state, user_msg)
    │       │
    │       └─► spawn post_process(state.clone(), …)
    │              │
    │              ▼
    ├─► routes::persona（/persona/{instance_id}/image/compose）
    │       └─► 出图 prompt 合成器 LLM——落一行到 chat_images_events 和
    │           llm_generations；无聊天状态、无好感度、无记忆
    │
    └────────────► Postgres（`engine` schema）
                       chat_sessions / chat_messages / chat_session_members
                       companion_affinity / companion_affinity_events
                       companion_memories（vector(512)）
                       relationship_scan_state / relationship_episodes /
                       relationship_arcs / relationship_journal /
                       relationship_scan_events
                       persona_genomes / persona_instances / persona_instance_items
                       user_views / user_view_evidence / user_metadata
                       user_erasures / row_deletions
                       companion_decision_events
                       view_extraction_events
                       chat_images_events / chat_vision_events /
                       chat_video_events
                       chat_scene_events / chat_scene_state
                       llm_generations（每次 LLM 调用，审计）
```

post-process spawn 返回 `()` 是 fire-and-forget 設計——用戶面前的響應不會被 affinity / memory / views 寫入阻塞。它們任何一個失敗，對話回覆還是會落地；失敗會記日誌但不會冒給用戶。

**`chat_messages.channel`**：`NULL` = 普通文本；`'voice'` = 语音频道；
`'product_qa'` = 出戏产品问答——非 NULL 的行会被排除在短期回忆、对话信号、
好感度评估之外，但在实时流、重放和客户端历史记录里完全可见。
另有两处也读 `'voice'` 的行，但仍然排除 `'product_qa'`：关系扫描（dreaming）默认会把它们和同一段关系的文字行一起读（可用
`DREAMING_VOICE_DISABLED` 关掉）；观念抽取（[insights.zh.md](insights.zh.md)）读其中用户说的话。

**频道归属在写入侧双向强制。** `companion_stream` 拒绝语音或群 session，`voice`
拒绝非语音 session，群发送路由拒绝非群 session，都在落库任何一行之前返回 `409 wrong_channel`。少了
这层对称性，文本轮次会落进语音会话，它的 `client_msg_id` 还会和语音轮次的
查找撞车。

**一个语音轮次最多挂一条 assistant 回复**，由
`(user_message_id) WHERE role='assistant' AND channel='voice'` 上的 partial
unique index 保证（`chat_messages_voice_assistant_reply_uidx`，在 `0000_baseline.sql` 里）。文本路径没有这条约束——它本来就会通过
`continues_from_message_id` 为同一个用户轮次写多条 assistant 行。这条索引存在
是因为一个语音轮次有两个可能的写入方：流式生成器，以及上报客户端实际播出内容
的 barge-in interrupt 端点。两者靠 user 行上共享的 `FOR UPDATE` 锁排序：
`content` 归 interrupt，审计列（`generation_id`——join 进 `llm_generations` 的
key，模型和花费都在那张表里）归生成器。
user 行上带 `metadata.voice_interrupt` 表示这一轮是用户主动打断的——这也正是
区分「重试」与「可修复的掉线」的依据。详见
[voice barge-in](superpowers/specs/2026-08-11-voice-barge-in-interrupt-design.md)。

## 為甚麼 core 必須純領域

兩個原因：

1. **思考負擔。** 好感度數學、ghost 決策、PDE 規則——這些是承重邏輯。把它們做成無 I/O 的，意味著 0 依賴的 cargo test 0ms 跑完，不會因為網絡抖動而 flake。`core` 的测试是上层所有东西的安全网。（可选 LLM 判断器层在 `server` 里，不在 `core` 里，所以 `core` 保持零 I/O。）
2. **可嵌入性。** 任何想在這個基礎上做別的產品的人——日記式 agent、語言教練、教練類陪伴——可以只拉 `core` 進來，不用繼承 HTTP 的形狀、Postgres schema、JWT auth。六維好感度模型才是別人最想拿走的部份；我們把這件事做成輕巧的。

## 文件結構

```
crates/
├── eros-engine-core/
│   └── src/
│       ├── affinity.rs       # 6 維向量 + 档位写入管线 + 時間衰退 + 標籤
│       ├── cycle.rs          # 她的 28 天周期，由她的事件行推导
│       ├── effects.rs        # 被接受的 give 的余效（曲线 + active_effects）
│       ├── events.rs         # 生活事件的分类、种类与两段抽取
│       ├── ghost.rs          # 評分公式 + 4 層保護
│       ├── group.rs          # 群聊导演输出规整、兜底点名、转录角色映射
│       ├── drives.rs         # 她的需求和情绪的动力学：衰减，消息、标签和时间各自的作用，折算
│       ├── memory_domain.rs  # 记忆的 domain，以及各自进哪一层
│       ├── needs.rs          # 她的需求和情绪的档位、她的习惯，give、动作和事件对她状态的作用
│       ├── pde.rs            # 規則型動作決策
│       ├── persona.rs        # PersonaGenome + Instance + CompanionPersona
│       ├── relationship.rs   # 关系状态、冷战的连续规则、组合关系、前任关系
│       ├── scope.rs          # 逐请求注入范围（InsightMode / MemoryScope）
│       ├── sleep.rs          # 她什么时候睡：卡上钟表的六个小时、安静半小时、把她叫醒的消息
│       ├── tone.rs           # 一轮聊天抽到的语气（default / emotional / focused / erotic / mean / drowsy）
│       ├── types.rs          # ActionType / Event / DecisionInput / ConversationSignals
│       └── views.rs          # 观念的词表、由证据算出的档位、对抽取操作的检查
├── eros-engine-llm/
│   └── src/
│       ├── openrouter.rs     # ChatRequest / ChatResponse / fallback 重試
│       ├── voyage.rs         # 512 維 embedding，空 key 直接 fail
│       └── model_config.rs   # TOML 加載器
├── eros-engine-store/
│   ├── migrations/           # 0000_baseline（v3.2.2 schema）+ 其後增量
│   └── src/
│       ├── pool.rs           # PgPoolOptions 構造
│       ├── chat.rs           # ChatRepo
│       ├── events.rs         # EventRepo（persona_events：进行中的事件、历史、离线时段、虚惊）
│       ├── group.rs          # GroupRepo（群聊会话、成员关系、成员的 reaction）
│       ├── life_choices.rs   # LifeChoiceRepo（角色的生活选择：选择行、待回答、结算、连续起算点）
│       ├── activity.rs       # ActivityRepo（约会：开启、结算的认领、约会的对话记录）
│       ├── affinity.rs       # AffinityRepo（persist_windowed_turn、persist_with_event、record_ghost、persist_life_choice_drop_in_tx、关系状态与冷战）
│       ├── memory.rs         # MemoryRepo（共享层与私有层）
│       ├── user_view.rs      # UserViewRepo（观念与证据，抽取用的行、游标与认领，导出）
│       ├── erasure.rs        # ErasureRepo（用户抹除、删除流）
│       ├── row_deletion.rs   # RowDeletionRepo（逐条删除的记忆与观念的墓碑及其流）
│       ├── scan_state.rs     # ScanStateRepo（关系扫描的游标、待扫轮数、认领、回填窗口）
│       ├── episode.rs        # EpisodeRepo（片段摘要、扫描的分段读取）
│       ├── arc.rs            # ArcRepo（关系弧线）
│       ├── journal.rs        # JournalRepo（带日期的时刻；引擎自己写的行）
│       ├── scan_event.rs     # ScanEventRepo（relationship_scan_events 读数）
│       └── persona.rs        # PersonaRepo（upsert_genome 給 seed 用；create_genome / update_genome 给 genome 路由用）
└── eros-engine-server/
    └── src/
        ├── main.rs           # serve | migrate | seed-personas | print-openapi | backfill-dreaming | backfill-views 子命令
        ├── state.rs          # AppState（pool / auth / openrouter / embed / config）
        ├── error.rs          # AppError → axum IntoResponse
        ├── auth/             # AuthValidator trait + Supabase 實現 + 中間件
        ├── pipeline/         # stream（run_stream）/ group + group_director / reasoning_call / handlers / post_process / signal / view_extraction / dreaming / …
        ├── prompt.rs         # system prompt 構造（affinity → 行為指令）
        ├── routes/           # health / companion / companion_stream / companion_async / image_edit / video_compose / voice / persona / session_open / session_events / session_effects / life_choices / activities / persona_items / user_rows / reaction / group / world_town / svc（服务间导出，`/svc/v1/*`）/ genomes（genome 写入，`/svc/v1/genomes`）/ bff / dto / mod
        └── openapi.rs        # utoipa ApiDoc 元數據
```

## 子頁面

- [好感度模型](affinity-model.zh.md)——6 個維度、档位写入管线、時間衰退、關係標籤、关系状态与冷战
- [Ghost 機制](ghost-mechanics.zh.md)——評分公式 + 保護規則 + 實例計算
- [群聊](group-chat.zh.md)——一位用户加至多 64 位角色、导演、发言者接力
- [生活事件与需求](life-events-needs.zh.md)——角色的需求和情绪、她的睡眠、事件抽取、背景事件、离线类、虚惊、生活选择与冷战
- [活动：约会](activities.zh.md)——作为子会话的约会：邀约与门槛、约会回合、暂停的东西、结算、留下的记忆
- [記憶層](memory-layers.zh.md)——共享层与私有层的记忆、dreaming、embedding、检索
- [部署](deploying.zh.md)——Docker、自带 Postgres / IdP
- [API 參考](api-reference.zh.md)——每個 `/comp/*` 端點
