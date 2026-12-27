# eros-engine

**一个让 AI 伴侣如真人般鲜活的开源 Rust 引擎：具备持久记忆、持续演变的关系模型，以及让人设历经数千轮对话仍保持一致的决策引擎。**

[![CI](https://github.com/etherfunlab/eros-engine/actions/workflows/ci.yml/badge.svg)](https://github.com/etherfunlab/eros-engine/actions/workflows/ci.yml)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](https://www.gnu.org/licenses/agpl-3.0)
[![Crates.io: core](https://img.shields.io/crates/v/eros-engine-core.svg?label=eros-engine-core)](https://crates.io/crates/eros-engine-core)
[![Crates.io: store](https://img.shields.io/crates/v/eros-engine-store.svg?label=eros-engine-store)](https://crates.io/crates/eros-engine-store)
[![Crates.io: llm](https://img.shields.io/crates/v/eros-engine-llm.svg?label=eros-engine-llm)](https://crates.io/crates/eros-engine-llm)
[![GHCR: eros-engine](https://img.shields.io/badge/ghcr.io-etherfunlab%2Feros--engine-blue)](https://github.com/etherfunlab/eros-engine/pkgs/container/eros-engine)

[English](README.md) · **中文** · [日本語](README.ja.md)

## 亮点

大多数 AI 角色应用用不了多久就会忘记你。关系被压缩成 prompt 里的一段文字，聊得越久，人设越容易漂移。`eros-engine` 把这些真正重要的部分变成持久状态：伴侣能跨会话记住你，关系会随着相处而变化，每次回复也会依照人设作出决定，而不是让一个通用助手临场发挥。

引擎建立在十项基础能力之上：

- 🧠 **双层记忆**——共享层由每个角色读取（喜好与作息、对感情的态度、不希望别人对自己做什么），私有层每段关系一份：用户对这个角色讲的处境和健康、对它说的原话，以及两人的故事——一条持续改写的弧线、带日期的片段，和一本会在纪念日回到眼前的纪事。→ [记忆分层](docs/memory-layers.zh.md)
- 💞 **演变的亲密度**——六个关系维度按档位写入、经衰减落库，也会随时间回落，逐渐影响语气、深度，甚至是否回复。→ [亲密度模型](docs/affinity-model.zh.md) · [ghost 机制](docs/ghost-mechanics.zh.md)
- 🎭 **人设决策引擎（PDE）**——生成回复前，由引擎的规则和掷骰决定她怎么应对这一轮。默认即可运行；可选的 LLM 判官只裁定规则和掷骰没有定下的事，例如是否接受一个动作、要不要发图，并可把它的推理流式送到客户端。→ [模型配置](docs/model-config.zh.md)
- 🧩 **观念**——引擎记录用户怎样看待人和事，每条一句话，可信级别按支撑它的场景数出来。用户本人可以查看和删除。可选的 keyset 导出让下游服务维护只读镜像，一次抹除调用删除或清空引擎关于某个用户派生出的数据（[抹除留下什么](docs/insights.zh.md#抹除留下什么)）。→ [洞察](docs/insights.zh.md) · [API 参考](docs/api-reference.zh.md)
- ⚡ **完整的聊天链路**——SSE 流式输出、图像理解与生成请求、prompt traits、按任务选模型、故障回退及调用审计。OpenRouter 是默认提供方，也可通过 `[providers]` 接入其他兼容 OpenAI 的聊天和 embedding 服务。→ [API 参考](docs/api-reference.zh.md) · [模型配置](docs/model-config.zh.md) 下游还可以让终端用户按轮自带聊天端点和密钥。→ [BYOK](docs/byok.zh.md) 下游也可以提供引擎从不存储的角色：每个请求带一张用实例密钥封装的角色卡。→ [BYOC](docs/byoc.zh.md)
- 🎙️ **为打断而设计的语音回合**——独立通道上的低延迟回合端点，支持 barge-in：客户端停止播放并回报用户实际听到的内容，因此历史记录的是用户**听到**的，而不是模型生成的。因掉线而丢失的回合可以重新生成，不会卡死。→ [API 参考](docs/api-reference.zh.md#post-compvoicesession_idturnstream)
- 🌍 **模拟世界**——人设拥有台面下的生活。定时的「世界导演」演进共享关系图谱与每日剧本；信息流让人设彼此发帖、互相评论；每个人设的故事线让工作、感情与日常保持长期一致。完全可选，且由多个独立开关分层控制——没有配置的部署不会跑任何查询，也不会启动任何扫描任务。→ [世界系统](docs/world-system.zh.md)
- 🗓️ **生活事件与需求**——角色有自己的一天。调用方请求时，引擎抽出这一天里发生的事：几小时以内的插曲，以及持续数天的出差、旅行或生病，由每个角色的设置和冷却决定。有几种会让她离线：在小睡、在忙、没看手机，这段时间她不回消息，之后再解释。配置了 LLM 评判时，她还有一份内在状态：社交、情感、外出、享受四项需求和六种情绪，随你发来的消息、她接受的东西、发生在她身上的事和时间变化（消息说了什么，要可选的 `[tasks.turn_signal]` 或 `legacy` 判官打了标签才算数），也会影响抽到什么事、她怎么说话。角色卡上写了时区时，她夜里按自己的钟表睡觉，有消息发来会把她叫醒。→ [生活事件与需求](docs/life-events-needs.zh.md)
- 🥂 **约会**——用户可以约角色出去：一个地点、一项安排、一小时或四小时。她答应了，两人就在一段单独的对话里聊，主聊天先等着。约会结束时整场只评一次，每条关系线最多挪一档，并作为一个片段连同其中的里程碑记进记忆。→ [活动：约会](docs/activities.zh.md)
- 👥 **群聊**——一位用户和至多 64 位人设在同一场对话里。导演调用决定谁来回答、按什么顺序；每位发言者用自己的声音、带着自己和用户的 1:1 关系回复，后面的发言者能听到前面的发言。群只读取好感度，从不写入。→ [群聊](docs/group-chat.zh.md)

它不是通用 agent 框架，而是为同一人设与同一用户长期相处而做的有状态核心，适合 AI 伴侣、日记伙伴、教练、语言导师和角色聊天。

## 架构

```txt
┌───────────────────────────────────────────────────────────┐
│ /comp/* HTTP routes  ←  Supabase JWT middleware           │
│         │                                                 │
│         ▼                                                 │
│ pipeline orchestrator: load → PDE → handler → chat → post │
│                                                       │   │
│  ┌────────────────────────────────────────────────────┴─┐ │
│  │ post-process, spawned after reply                    │ │
│  │   • affinity: graded lines + derived endpoints       │ │
│  │   • memory:   Voyage embed → pgvector upsert         │ │
│  │   • views:    typed lines → evidence → level         │ │
│  └──────────────────────────────────────────────────────┘ │
└───────────────────────────────────────────────────────────┘
```

四个 crate 分别承载领域逻辑、模型访问、持久化和 HTTP 服务。你可以将 `eros-engine-server` 作为 API 运行，也可以把 `core + llm + store` 嵌入自己的 Rust 服务。边界与数据流详见[架构](docs/architecture.zh.md)。

## 库集成

三个库 crate 均已发布到 crates.io（[core](https://crates.io/crates/eros-engine-core) · [store](https://crates.io/crates/eros-engine-store) · [llm](https://crates.io/crates/eros-engine-llm)）：

```bash
cargo add eros-engine-core eros-engine-store eros-engine-llm
```

```toml
[dependencies]
eros-engine-core  = "3.3"
eros-engine-store = "3.3"   # optional: Postgres + pgvector persistence
eros-engine-llm   = "3.3"   # optional: model and embedding clients
```

`eros-engine-server` 不发布到 crates.io，请使用 Docker 镜像运行。

## Docker 镜像

每个 `v*` tag 都会向 GitHub Container Registry 发布多架构镜像：

```bash
docker pull ghcr.io/etherfunlab/eros-engine:3.3.2
# Or follow the latest tagged release
docker pull ghcr.io/etherfunlab/eros-engine:latest
```

```bash
docker run --rm -p 8080:8080 --env-file .env \
  ghcr.io/etherfunlab/eros-engine:3.3.2 serve
```

你需要自行提供 Postgres 和 `.env`；同一个 `docker/Dockerfile` 可部署到任意容器托管平台。详见[部署](docs/deploying.zh.md)。

## 文档

- [架构](docs/architecture.zh.md)——crate 边界、pipeline 阶段和数据流。
- [亲密度模型](docs/affinity-model.zh.md)——关系维度、档位评分、衰减和标签。
- [ghost 机制](docs/ghost-mechanics.zh.md)——伴侣何时以及为何保持沉默。
- [记忆分层](docs/memory-layers.zh.md)——共享层与私有层记忆、dreaming、embedding 和检索。
- [群聊](docs/group-chat.zh.md)——至多 64 位人设的群、导演与发言者接力。
- [世界系统](docs/world-system.zh.md)——实验性的 World Memories、World Town 与 World Stories 模拟。
- [模型配置](docs/model-config.zh.md)——任务、模型选择、故障回退及通过 `[providers]` 实现的多提供方路由。
- [Prompt traits](docs/prompt-traits.zh.md)——按请求调整 prompt 行为及 tier 白名单。
- [自带密钥](docs/byok.zh.md)——让终端用户用自己的聊天端点和密钥生成伴侣回复。
- [自带角色](docs/byoc.zh.md)——提供引擎从不存储的角色，每个请求带一张封装好的卡片。
- [LLM / OpenRouter 审计](docs/llm-audit.zh.md)——用户与会话归因。
- [部署](docs/deploying.zh.md)——Docker、Postgres、身份认证和运维。
- [API 参考](docs/api-reference.zh.md)——路由、请求结构和 SSE 帧。

## 快速开始

你需要 Rust、带 `pgvector` 的 Postgres 16+、一个 OpenRouter API key，以及一个鉴权来源。默认 embedding 路由使用 Voyage；embedding 也可路由到其他提供方，只有在读取和写入均不再使用 Voyage 时，才无需 `VOYAGE_API_KEY`。

```bash
git clone https://github.com/etherfunlab/eros-engine
cd eros-engine
cp .env.example .env   # Set DATABASE_URL, OPENROUTER_API_KEY, VOYAGE_API_KEY, and one auth source

cargo run -p eros-engine-server -- migrate
cargo run -p eros-engine-server -- seed-personas examples/personas
cargo run -p eros-engine-server -- serve
```

服务默认监听 `0.0.0.0:8080`，Scalar API 文档位于 `/docs`。官方 Eros Chat Web 客户端并未开源，请自行提供 UI，或将这些 crate 嵌入其他服务。

## API 一览

核心流程很简单：创建人设会话，然后向 SSE 流式端点发送对话。语音走独立通道——用 `channel: "voice"` 创建会话并调用语音回合端点（prompt 更精简，另带一个打断调用）；两个通道不会写进彼此的会话。另有一个只入队的备选端点（`POST /v2/comp/session/{session_id}/message/async`），面向无法保持流式连接的 bot 式调用方——回复由后台 worker 生成，落库后从历史记录 / Realtime 读取，而不是走流式帧。引擎还提供历史记录、会话、观念、记忆及好感度路由，`/v2/comp/group*` 下的群管理，以及一个让角色的一天里发生点什么的生活事件路由（`POST /v2/comp/session/{session_id}/events`）。默认使用 Supabase JWT 鉴权，也可通过 `AuthValidator` 替换。设置 `CALLER_SECRET` 后，这些路由还要求 `x-caller-secret` header，只有部署自己的服务器能调用，持有 JWT 的终端用户无法直连。可选的 `/svc/v1/*` 服务路由改用共享 secret 放行，分成四棵子树，设置了自己的 secret，或设置了覆盖它的万能 secret，才会挂载（`SUPER_SECRET` 覆盖全部四棵，`ADMIN_SECRET` 覆盖用户抹除以外的三棵）：`INSIGHTS_EXPORT_SECRET`（记忆导出，以及已抹除用户流）、`VIEWS_EXPORT_SECRET`（观念导出，以及同一条用户流）、`USER_ERASE_SECRET`（用户抹除）和 `GENOME_WRITE_SECRET`（创建、更新角色 genome）。具体路径、payload 与流式帧详见 [API 参考](docs/api-reference.zh.md)。

## 配置

至少需要设置 `DATABASE_URL`、一个身份验证来源，以及 `OPENROUTER_API_KEY`——OpenRouter 是内置默认提供方，启动时始终需要它的 key。`[providers]` 可加入兼容 OpenAI 的聊天和 embedding 端点，各用各的 key；默认 Voyage embedding 配置需要 `VOYAGE_API_KEY`，除非 `[tasks.embedding]` 将读取和写入都路由到其他提供方。

完整环境变量见 [`.env.example`](.env.example)，运维说明见[部署](docs/deploying.zh.md)，路由细节见[模型配置](docs/model-config.zh.md)。

## 路线图

- [ ] **原生音频 I/O**——低延迟的语音回合 API 与打断已经就位，STT/TTS 目前由调用方负责。
- [ ] **视频生成**——由伴侣发送短视频片段。

## 非目标

本仓库只提供对话、记忆和关系状态的核心。匹配、完整的社交产品体验，以及人设市场或来源逻辑不属于本引擎。可复用的中心是亲密度、记忆与观念 pipeline。

## 内容提示

`examples/personas/` 下是面向成人的角色聊天示例。关系发展到相应阶段时，它们可能调情或表达欲望，同时会拒绝不尊重或越界的行为。如果产品需要默认 SFW，请在部署前替换这些人设。

也可通过 [`prompt_traits`](docs/prompt-traits.zh.md) 调整每次请求的行为。引擎将其文本视为不透明内容，具体策略由你的前端或中间件负责。

## 合作伙伴

- **[DemonRoute](https://demonroute.com/etherfun)**——预付费、隐私优先的模型网关，提供开放权重模型与无审查模型。不记录 IP 日志，提示词从不留存。可通过 `[providers]` 与 BYOK 接入。→ [模型配置](docs/model-config.md) · [BYOK](docs/byok.md)

<sub>合作伙伴链接可能为 eros-engine 带来推荐佣金。</sub>

## 贡献

请阅读 [`CONTRIBUTING.md`](CONTRIBUTING.md)。贡献者须在首次 PR 时通过 cla-assistant.io 接受 [`CLA`](CLA.md)。

## 许可

`eros-engine` 以 AGPL-3.0-only 授权。如需商业授权，请联系 `henrylin@etherfun.xyz`。
