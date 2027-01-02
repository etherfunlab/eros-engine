# 模型配置

[English](model-config.md) · [中文](model-config.zh.md)

引擎的 LLM 模型选择配置位于服务器启动时加载的 TOML 文件中。它为每个任务配置模型和参数，并可在其上添加可选的 per-tier 覆盖。

## 文件位置

- 默认路径：`examples/model_config.toml`（相对于工作目录）。`examples/` 下的文件是示例模板——请根据自己的需求调整（或通过 `MODEL_CONFIG_PATH` 指向自己的文件）。
- 覆盖方式：`MODEL_CONFIG_PATH` 环境变量（单文件），或 `MODEL_CONFIG_DIR`（目录模式，见下）。两者互斥——同时设置会导致启动报错。
- 服务器启动时由 `eros-engine-server/src/main.rs` 加载一次（`resolve_config_source` → `ModelConfig::from_toml_file` / `from_toml_dir`）。对于嵌入该库的应用，`crates/eros-engine-llm/src/model_config.rs` 中的 `ModelConfig::load()` 执行相同的解析逻辑，并使用相同的默认路径（`examples/model_config.toml`）。
- 以 `Arc<ModelConfig>` 保存在 `AppState` 中；由所有 chat / post-process 轮次共享
- 服务器启动时还会调用 `dotenvy::dotenv()`，因此快速入门中执行 `cp .env.example .env` 后无需显式执行 `source .env`

## 目录模式

`MODEL_CONFIG_DIR` 指向一个目录，启动时将其中的 `.toml` 文件合并成完整配置——用于把大配置按 section 拆分，而不是分层覆盖：

- 只读取目录第一层（不递归）；dotfile 和非 `.toml` 条目会被跳过。目录中没有任何 `.toml` 文件会导致启动报错。
- 每个文件独立解析后合并；加载顺序为文件名字节序（重复即报错，因此顺序不影响结果，只保证报错信息可复现）。
- `[defaults]` 和每个 `[tasks.<name>]` 只能来自一个文件。同一 section 定义两次会启动失败并点名两个文件：`model_config merge failed: [tasks.chat_companion] in chat.toml already defined in base.toml`。文件之间不存在覆盖或优先级。
- `[model_presets]` 和 `[providers]` 一样是一个完整的 section：所有 preset 写在同一个文件里，任何文件里的任务都可以引用。
- 合并成功后服务器会记录文件清单日志：`model_config: loaded from dir`（含目录、文件名列表和数量）。
- 发布的 Docker 镜像内置了 `MODEL_CONFIG_PATH`（`docker/Dockerfile`）。要在该镜像中使用目录模式，需在传入目录的同时清空它：`-e MODEL_CONFIG_PATH= -e MODEL_CONFIG_DIR=/etc/eros/model.d`（空值视为未设置）。

拆分示例：

```toml
# defaults.toml
[defaults]
fallback_model       = "x-ai/grok-4.20"
fallback_temperature = 0.5

# chat.toml
[tasks.chat_companion]
model = "provider/chat-model"

# memory.toml
[tasks.dreaming_scan]
model = "provider/extract-model"
[tasks.arc_rewrite]
model = "provider/extract-model"
```

完整可用的拆分见 [`examples/model_config.d/`](../examples/model_config.d/)：把自带的 `examples/model_config.toml` 按子系统切成多个文件，每个子系统一个（`providers`、`presets`、`chat`、`chat_vision`、`views`、`memory`、`decision`、`affinity`、`group`、`world`、`embedding`）。两者是同一份配置，由测试保证一致。用 `MODEL_CONFIG_PATH= MODEL_CONFIG_DIR=examples/model_config.d` 运行。

## Schema

```toml
[defaults]
fallback_model       = "x-ai/grok-4.20"   # used when a task has no model and no per-task fallback
fallback_temperature = 0.5
fallback_max_tokens  = 200

[model_presets.<name>]                      # optional — a model + fallback pair named once; see "模型预设"
model        = "<provider>/<model-id>"      # required; the same three forms as a task's model
fallback     = ["<provider>/<model-id>"]    # optional

[tasks.<name>]
model        = "<provider>/<model-id>"      # optional — absent falls through to [defaults].fallback_model, then the compiled-in default; also accepts an array (round-robin) or table (weighted) — see "Primary model selection"
fallback     = "<provider>/<model-id>"      # optional secondary model
model_preset = "<name>"                     # optional — takes the place of model and fallback; never together with them
temperature  = 0.85                         # optional, falls back to defaults.fallback_temperature
max_tokens   = 600                          # optional, falls back to defaults.fallback_max_tokens
top_p              = 0.9                    # optional, (0.0, 1.0]  — omitted from the request when unset
frequency_penalty  = 0.4                    # optional, [-2.0, 2.0] — omitted when unset
presence_penalty   = 0.2                    # optional, [-2.0, 2.0] — omitted when unset
repetition_penalty = 1.15                   # optional, (0.0, 2.0]  — omitted when unset; 1.0 is the no-op identity
timeout_secs       = 60                     # optional, 1..=3600 — the task's deadline; see "时限"
allow_traits = ["tag_a", "tag_b"]           # optional, prompt-trait allow-list (three-state)
description  = "free-form note"             # optional, documentation only — not consumed by code

# Tier 子表只有 `chat_companion` 和 `chat_output_filter` 会读——见下方
# “tier 块只对两个任务生效”。
[tasks.chat_companion.tiers.<tier>]
model        = "<provider>/<model-id>"      # optional, overrides task-level model for this tier
fallback     = "<provider>/<model-id>"      # optional, overrides task-level fallback for this tier
model_preset = "<name>"                     # optional, takes the place of this tier's model and fallback
allow_traits = ["tag_a"]                    # optional, overrides task-level allow_traits for this tier
```

#### tier 块只对两个任务生效

引擎里只有两个 resolver 会带 tier 解析：`chat_companion`（聊天回复）和
`chat_output_filter`。其余任务全部按无 tier 解析，所以
`[tasks.<其他任务>.tiers.<tier>]` 块无论写什么都永远选不到。

**引擎遇到这样的块会拒绝启动**，而不是让它静默无效（issue #215）。拒绝的是整个
块而不只是 `filter_prompt`——`model`、`fallback`、`allow_traits`、
`retry_depth`、`trigger`、`timing` 在那里同样不可达。处理办法是把这些设置挪到
`[tasks.<其他任务>]` 任务级，或者直接删掉这个块；反正它本来就没起作用。

字段详情：

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `defaults.fallback_model` | `String` | 否 | 任务配置未提供 model 时使用的最终 fallback。若仍然缺失，代码使用编译时内置默认值 `x-ai/grok-4.20`。 |
| `defaults.fallback_temperature` | `f64` | 否 | 优先级相同；编译时内置默认值为 `0.5`。 |
| `defaults.fallback_max_tokens` | `u32` | 否 | 优先级相同；编译时内置默认值为 `200`。 |
| `tasks.<name>.model` | `String` \| `Array<String>` \| `Table<String,f64>` | 否 | 主模型。字符串 = 固定；数组 = round-robin；表 = weighted 随机。缺失（或为空）时依次回退到 `defaults.fallback_model`、编译时内置默认值——`[tasks.<name>]` 块不写 `model` key 也能正常解析并启动。例外：`[tasks.chat_voice]` 块一旦存在，`model` 必须是单一固定且非空的 id，否则拒绝启动。参见“主模型选择”。 |
| `tasks.<name>.fallback` | `String` | 否 | 主调用失败时由 `OpenRouterClient` 使用的次要模型。 |
| `tasks.<name>.model_preset` | `String` | 否 | `[model_presets]` 里某个条目的名字，由它提供这个块的 `model` 和 `fallback`。写了它的块不再自己写这两个 key。tier 块里也可以用；`[tasks.embedding]` 不能用。参见“模型预设”。 |
| `model_presets.<name>.model` | `String` \| `Array<String>` \| `Table<String,f64>` | 是 | preset 的主模型，三种写法与 `tasks.<name>.model` 相同。 |
| `model_presets.<name>.fallback` | `String` \| `Array<String>` | 否 | preset 的 fallback 链。 |
| `tasks.<name>.retry_depth` | `u32` | 否 | 把解析出的 `fallback` 链截断：primary + 最多这么多个 fallback，之后的条目永远不会被尝试。默认值：走通用 `resolve()` 的任务为 `2`（含 `chat_companion`；可按 tier 覆盖），单一用途任务为 `1`——参见“Fallback 截断（`retry_depth`）”。 |
| `tasks.<name>.temperature` | `f64` | 否 | 每任务的采样 temperature。无 per-tier 覆盖。 |
| `tasks.<name>.max_tokens` | `u32` | 否 | 每任务的 token 上限。无 per-tier 覆盖。 |
| `tasks.<name>.top_p` | `f32` | 否 | 核采样（nucleus sampling）概率质量。**除 `embedding` 外的每个任务都可以设置**；仅任务级——tier 会继承该值但不能覆盖，也没有 `[defaults]` 回退。合法区间 `(0.0, 1.0]`；越界或非有限值会拒绝启动。缺失时 ⇒ 请求里直接省略 `top_p`，而不是发送某个默认值。 |
| `tasks.<name>.frequency_penalty` | `f32` | 否 | OpenAI 风格的 frequency penalty。作用域规则与 `top_p` 相同。合法区间 `[-2.0, 2.0]`；缺失时同样从请求中省略。 |
| `tasks.<name>.presence_penalty` | `f32` | 否 | OpenAI 风格的 presence penalty。作用域规则与 `top_p` 相同。合法区间 `[-2.0, 2.0]`；缺失时同样从请求中省略。 |
| `tasks.<name>.repetition_penalty` | `f32` | 否 | 重复惩罚——针对退化式尾部复读的旋钮，`temperature` 处理不了这种情况（复读本就是接近贪心解码的特征，调低 temperature 反而推向错误方向）。作用域规则与 `top_p` 相同。合法区间 `(0.0, 2.0]`，其中 `1.0` 是不产生任何效果的恒等值；缺失时同样从请求中省略。 |
| `tasks.<name>.timeout_secs` | `u64` | 否 | 任务的时限，单位秒，每个 LLM 任务都读。仅任务级。`1..=3600`，其余取值拒绝启动。默认值、一个时限管到哪里，各任务不同。参见“[时限](#时限)”。 |
| `tasks.<name>.allow_traits` | `Array<String>` | 否 | 此任务的 prompt-trait allow-list（三态：缺失 = 不设门控；`[]` = 丢弃所有 trait；`["a","b"]` = 白名单）。找不到匹配的 tier 块时使用。 |
| `tasks.<name>.tiers.<tier>` | 子表 | 否 | Per-tier 覆盖。可设置 `model`、`fallback`（或用 `model_preset` 代替这两个）、`allow_traits` 和/或 `retry_depth`。不覆盖 `temperature`、`max_tokens`、`top_p`、`frequency_penalty`、`presence_penalty` 或 `repetition_penalty`——这六个都只在任务级生效。**`<name>` 只能是 `chat_companion` 或 `chat_output_filter`**——其余任务都按无 tier 解析，在它们下面写 tier 块会拒绝启动（见上）。 |
| `tasks.chat_companion.input_filter` | `bool` \| `f64` | 否 | 用户输入改写 filter 的全局 trigger。仅可在 `chat_companion` 的任务级配置中设置（无 per-tier 覆盖）。`false`/缺失 = 关闭，`true` = 每轮执行，`0.8` = 约 80% 的轮次执行（超出 `[0.0, 1.0]` 的数字会被拒绝）。参见“`input_filter`”。 |
| `tasks.chat_companion.vision_models` | `Array<String>` | 否 | 自己读用户所发图片的回话模型，写裸 model id。仅可在 `chat_companion` 的任务级配置中设置（无 per-tier 覆盖）。缺失或为空 = 没有。参见“[由回话模型自己看图](#由回话模型自己看图)”。 |
| `tasks.chat_companion.tones` | table | 否 | 聊天语气：`{ emotional = <f64>, focused = <f64>, erotic = <f64>, mean = <f64>, drowsy = <f64> }`，各为 `[0.0, 1.0]` 内的概率。仅可在 `chat_companion` 的任务级配置中设置（无 per-tier 覆盖）。哪个键缺失或为 `0`，哪种语气就关闭；超出范围的值、或这五个以外的语气名会拒绝启动。参见“`tones`”。 |
| `tasks.chat_companion.styles` | `{ tones, text }` 的数组 | 否 | 部署方自己写进聊天回复 system prompt 的行，按语气选用。仅可在 `chat_companion` 的任务级配置中设置（无 per-tier 覆盖）。缺失 = 没有。参见“[风格](#风格)”。 |
| `tasks.chat_companion.history_rows` | `u32` | 否 | 随聊天回复发出的历史行数，包括这一轮自己的那一行。默认 `3`，`1..=60`，超出拒绝启动。仅可在 `chat_companion` 的任务级配置中设置（无 per-tier 覆盖）。参见“[`history_rows`](#history_rows--回复的历史仅限-chat-任务)”。 |
| `tasks.chat_companion.open_timeout_secs` | `u64` | 否 | 等一条流式回复打开的秒数，不管是哪个任务在流。默认 `20`，`1..=3600`，超出拒绝启动。只在 `chat_companion` 上读。参见“[时限](#时限)”。 |
| `tasks.pde_wardrobe.wait_secs` | `u64` | 否 | 文字回复等服装管家的秒数。默认 `2`，`1..=3600`，超出拒绝启动。只在 `pde_wardrobe` 上读。参见“[服装管家](#taskspde_wardrobe--服装管家opt-in)”。 |
| `tasks.<name>.description` | `String` | 否 | 文档字段，代码忽略。 |

**`defaults.ignore_providers` 和 `defaults.provider_sort` 已移除。** 残留
其中任一 key 会拒绝启动，报错信息指向 `[[providers.<name>.body]]` 替代
方案——参见下文 `[providers]` 一节的“自定义 body 参数”。

### `[providers]` — 自定义 chat/embeddings 端点（opt-in）

```toml
[providers]
venice = { chat = "https://api.venice.ai/api/v1/chat/completions" }
mixed  = { chat = "https://x/v1/chat/completions", embeddings = "https://x/v1/embeddings" }
local  = { embeddings = "http://127.0.0.1:8080/v1/embeddings" }

[providers.proxy]           # TOML section 写法也可以
chat    = "https://proxy.internal/v1/chat/completions"
headers = { "X-Team" = "companion", "X-Env" = "prod" }
```

每个条目都是一张表，最多五个 key——`chat`（OpenAI 兼容的
chat-completions URL）、`embeddings`（OpenRouter 兼容的 embeddings
URL，wire 形态见
[`https://openrouter.ai/docs/api_reference/embeddings`](https://openrouter.ai/docs/api_reference/embeddings)）、
`headers`（原样发到该条目所有端点的每个请求上），`body`（见下文的规则），以及 `web_search`（[见下](#web-search)）。**字符串值会被拒绝**：
0.9.4 之前的写法（`venice = "https://…"`）已彻底移除、无兼容层，启动报错
会指出正确的表写法。适用 `deny_unknown_fields`——未知 key、空表、空
URL 字符串同样拒绝加载。

在内置 OpenRouter client 之外声明额外的端点。在任何接受
`model` / `fallback` 的位置（三种形态：固定、轮询、加权）给模型 slug 加
`@<name>` 后缀即可引用（chat 类任务）；embedding 则在
`[tasks.embedding]` 的模型字段上加后缀：

```toml
[tasks.chat_companion]
model = "venice-uncensored@venice"   # 由 [providers].venice.chat 提供服务
fallback = ["x-ai/grok-4.20"]        # 无后缀 → 内置 OpenRouter

[tasks.embedding]
model = "bge-m3@local"               # 由 [providers].local.embeddings 提供服务
```

以下规则全部在启动时强制校验（任一违反即拒绝启动）：

- **名称**匹配 `[a-z0-9_]+`。`voyage` 仍为保留字——它的原生 API 不是本
  机制所讲的 OpenRouter 兼容 embeddings 格式，且 `$VOYAGE_API_KEY` 已属于
  内置的原生 Voyage 客户端。`byok` 同样是保留字，因为 `@byok` 在审计记录里标记自带密钥的 hop（见 [byok.zh.md](byok.zh.md)）。`openrouter` 是可以声明的合法名字：它不新增
  一个独立 provider，而是**按 key 覆盖内置的 OpenRouter 端点 URL**（见下）。
- **URL** 完整、原样 POST——引擎不做任何路径拼接。被 chat 类任务引用的
  provider 必须声明 `chat`；被 `[tasks.embedding]` 引用的必须声明
  `embeddings`。缺失其一即拒绝启动，并点名 slug、条目和缺失的 key。
- **`headers`**（可选）是原样发到该条目所有端点（`chat` 和
  `embeddings` 都算）每个请求上的表。`Authorization` 和 `Content-Type`
  是引擎自有的，声明它们（不区分大小写）即拒绝加载——静默覆盖
  `Authorization` 是最糟糕的那种坑。其余每个 name/value 都必须是合法的
  HTTP header，否则拒绝加载。值可以带非 ASCII 字符（`App³`），按 UTF-8 字节发送；
  换行会被拒绝。
- **API key** 来自环境变量 `<大写名称>_API_KEY`（`venice` →
  `$VENICE_API_KEY`），一个 key 同时覆盖该条目的 `chat` 和 `embeddings`
  端点，仅对被某个模型 slug 实际引用的 provider 强制要求；已声明但未引用
  的条目无需 key。`openrouter` 继续用现有的 `$OPENROUTER_API_KEY`——命名
  约定退化为那个本来就存在的变量。
- **模型 id 用该 provider 自己的 slug**，原样上线——引擎从不在 provider
  之间转译模型名。
- 模型 id 中的字面 `@` 用 `\@` 转义。TOML 双引号字符串写作
  `"weird\\@vendor/m"`；每个 slug 至多一个未转义的 `@`。
- **按模型匹配的表用裸 id**：`model_name_display_override`、`output_regex`
  的 `models`、`output_filter` trigger 的 `models`，匹配时都不带
  `@provider`。
- **wire 形态**：自定义 provider 收到严格的 OpenAI 兼容子集，外加该条目
  自己声明的 `headers`，以及该条目自己声明的 `[[providers.<name>.body]]`
  规则（见下文），绝不会收到 OpenRouter 归因标头。
- **审计**：自定义 provider 服务的行记录
  `model = "<上游回显>@<name>"`，`generation_id` 原样存 provider 返回的
  id——用 `generation_id` 去 join OpenRouter 日志时这些行会 miss，
  `model` 列会说明原因。
- 使用 `MODEL_CONFIG_DIR` 时，`[providers]` 作为单个顶层 key 整体合并
  （同 `[defaults]`，不同于 `[tasks]`）：所有 provider 必须写在同一个文件里。

#### 通过 `[providers].openrouter` 覆盖内置端点

```toml
[providers.openrouter]
embeddings = "http://my-proxy/v1/embeddings"
headers    = { "HTTP-Referer" = "https://eros.example", "X-OpenRouter-Title" = "Eros" }
```

- 声明的每个 key（`chat` 和/或 `embeddings`）覆盖对应的内置 URL；缺失的
  key 保留内置默认值（`https://openrouter.ai/api/v1/chat/completions` /
  `https://openrouter.ai/api/v1/embeddings`）。这条“部分覆盖”规则只对
  `openrouter` 生效——普通条目缺 key 且被引用时是启动报错，因为它没有内置
  默认值可以兜底。
- 覆盖**只**改变 URL。流量走的仍然是完整的 OpenRouter wire（`session_id`、
  `metadata`），任何 `[[providers.openrouter.body]]` 规则（见下文）也会
  合并进请求体——和只收到严格 OpenAI 子集的自定义 provider 不同。
- **归因 header 现在只从这里来。** 没有 `[providers.openrouter]` 条目，
  或有条目但没写 `headers`，就不发任何归因 header。
  `OPENROUTER_APP_REFERER` / `OPENROUTER_APP_TITLE` /
  `OPENROUTER_APP_CATEGORIES` 环境变量**软废弃**：仍然设置也会被静默
  忽略，不是启动报错——请把同样的 header 改到
  `[providers.openrouter].headers` 下（对应关系见
  [`llm-audit.zh.md`](llm-audit.zh.md)）。
- API key 仍然是 `$OPENROUTER_API_KEY`。
- **`OPENROUTER_BASE_URL` 环境变量已不存在。** 唯一的覆盖方式是
  `[providers].openrouter.chat` / `[providers].openrouter.embeddings`。仍然
  设置 `OPENROUTER_BASE_URL` 不会被读取，也不会导致启动报错——它现在只是
  一个无关的环境变量。
- `voyage` 仍不能在 `[providers]` 中声明（见上文）。

<a id="web-search"></a>
#### `web_search` — 让回复可以联网搜索

```toml
[providers.openrouter]
web_search = "exa"          # OpenRouter 搜索工具用的引擎

[providers.venice]
chat       = "https://api.venice.ai/api/v1/chat/completions"
web_search = "venice"       # 这个端点认 Venice 的搜索参数
```

带 [`web_search: true`](api-reference.zh.md#web-search) 发送的 1:1 文字回合，在实际回复的条目写了这个 key 时可以搜索。没写的条目从不搜索。

- 在 `openrouter` 上，值是引擎名：`exa`、`parallel`、`perplexity`、`firecrawl`、`native` 或 `auto`。后两个在模型自带搜索时用模型自己的，价格和结果随模型而变；指名的引擎对每个模型都一样。各引擎的价格和要求见 [OpenRouter 文档](https://openrouter.ai/docs)。
- 在其他条目上，只有 `"venice"` 一个值，而且该条目必须声明 `chat`。
- 其他值拒绝启动。

在 OpenRouter 上一次搜索最多带回三个网页，在 Venice 上由 provider 决定数量。可以搜索的那一跳，system prompt 会多一段话，让她只在不查就答不上来时才查，并用自己的话说。网页内容按输入 token 计。搜索费由 provider 算在这次调用里，所以已经包含在 `engine.llm_generations` 的 `usage.cost` 中。

engine 在合并 body 规则之后才加上自己的参数：`tools` 多一项，`venice_parameters` 保留规则写的其他键。用 body 规则直接打开 provider 的搜索不在此列：它对匹配到的每次调用都生效，没要求搜索的回合查到的网页也不会收进 `sources`。

不支持工具的模型会用 `404` 拒绝 OpenRouter 的搜索工具。engine 会先去掉搜索再问它一次，然后才往下一个模型走；所以这种模型在每个要求搜索的回合都多一次往返。

#### `[[providers.<name>.body]]` — 自定义 body 参数

部署方自定义的 JSON，按任务合并进 chat/completions 请求体。`params` 原样
透传（TOML → JSON）——引擎从不解读它的内容。规则有四种限定方式，全部对上
才生效：

| 限定 | 对照什么 | 不写时 |
|---|---|---|
| 规则所在的 provider | 由该 provider 服务的调用 | — |
| `tasks` | 这次调用的引擎任务名（精确匹配，区分大小写；任务名表见下文） | 所有任务 |
| `tones` | 聊天回复用的语气 | 所有调用 |
| `models` | 正在发出的请求里的 model id | 所有模型 |

规则按声明顺序生效，后面的规则在 key 冲突
时获胜，且合并进的 params 会覆盖引擎自己构建的字段：**任何**引擎自建的 wire
字段都会输给 body 参数，包括 `temperature`、`max_tokens` 以及四个采样旋钮
（`top_p`、`frequency_penalty`、`presence_penalty`、`repetition_penalty`）。

reasoning 控制只走 body 规则，没有别的入口——不存在任务级 `reasoning` 键
（写了 `[tasks.*].reasoning` 会拒绝启动，报错里给出替代写法）。示例对该
provider 上的所有任务关掉了它：示例里有几个模型不明说就会推理，而推理
token 计入任务的 `max_tokens`：

```toml
[[providers.openrouter.body]]
params = { reasoning = { enabled = false } }
```

`params.reasoning` 就是 OpenRouter 自己的 `reasoning` 对象，原样透传——
`{ exclude = true }` 照常生成但不返回，`{ effort = "low" }` 之类同理。加上
`tasks` 可限定范围；后面指名某任务的规则会替换该任务的 `reasoning`，示例
正是这样让群聊导演保留推理。tier 继承所属任务的规则。
`model`、`messages`、`stream` 是引擎自有字段，声明
它们会拒绝启动。规则若指名 `embedding` 会记录警告且永不生效（该调用自己
构建请求体，也不接受任何 chat 形态的参数）。自定义 provider 必须声明
`chat` 才能使用 body 规则；保留名 `openrouter` 条目可以只声明规则而不覆盖
端点。

**`tasks` 按精确字符串匹配，不按链匹配。** 关系扫描的两次调用带不同的任务名：
扫描是 `dreaming_scan`，每满四个片段触发的弧线改写是 `arc_rewrite`（见下文
任务名表）。`ChatRequest::task` 只用于配置路由：它限定 body 规则的作用范围、
作为 `llm_generations.task` 的键，从不发给供应商。一条
`tasks = ["dreaming_scan"]` 的规则只限定到扫描，不作用于改写，而且不会有
启动警告，因为 `arc_rewrite` 是一个合法任务名，只是不在这条规则的列表里。
如果一条规则本来是想覆盖这两次调用，就要把两个都列上：
`tasks = ["dreaming_scan", "arc_rewrite"]`。指名了引擎不认识的任务（包括
已退役的）的规则，启动时会警告，并且不作用于任何东西。

在用 body 规则代替任务块之前先掂量一下取舍：规则是**按 provider 限定**的，
而 `fallback` 链会跨 provider——一个 primary 和 fallback 分别落在不同
`[providers]` 条目上的任务，同一个参数得声明两遍，两边还可能悄悄不一致；
而且 `params` 是没有 schema 的透传，key 拼错永远不会被发现。凡是
`[tasks.<name>]` 表达得了的就用它，body 规则留给它表达不了的（厂商专有字
段、OpenRouter 路由偏好）。

```toml
[providers.venice]
chat = "https://api.venice.ai/api/v1/chat/completions"

[[providers.venice.body]]
tasks  = ["chat_companion", "chat_output_filter"]
params = { venice_parameters = { include_venice_system_prompt = false } }

[[providers.openrouter.body]]
params = { provider = { ignore = ["some-bad-provider"], sort = "price" } }
```

第二个例子就是被移除的 `[defaults].ignore_providers` /
`[defaults].provider_sort` 的替代写法：OpenRouter 路由偏好现在是普通的
body 参数（裸 OpenRouter provider slug，不带 `@openrouter` 后缀），可以像
任何其他规则一样按任务限定范围。旧的两个 key 会拒绝启动，并给出这条迁移
提示。注意被移除的两个 key 以前也会喂给 `chat_vision` 的请求体；由于 body
规则现在同样覆盖 vision，上面这条未限定 `tasks` 的规则也会作用到 vision
调用——若只想让路由偏好作用于 chat，请用 `tasks` 限定范围。

`chat_vision` 虽然不是 chat/completions 任务，但同样被覆盖：它的 describe
调用自己构建请求体，而该请求体也会走同一套合并，因此规则照样能到达
vision 前置阶段。

```toml
[[providers.openrouter.body]]
tasks  = ["chat_vision"]
params = { reasoning_effort = "none" }
```

这一点很重要：有些模型会无视 `reasoning = { enabled = false }`，照样推理并
照样计费——而 `reasoning_effort` 是独立的顶层字段，不属于 `reasoning` 对象，
一条 body 规则可以同时带上两者。vision 的 `messages` 是块数组（text +
`image_url`）而不是 chat 的形态，但 `messages` 属于引擎自有字段、启动时就会
被拒绝，所以任何规则都不可能把它压平。

群聊导演的推理同样由 body 规则打开，没有单独的 key：

```toml
[[providers.openrouter.body]]
tasks  = ["group_director"]
params = { reasoning = { effort = "medium" } }
```

推理 token 计入该任务的 `max_tokens`，所以要通过这条规则（`effort` 或 `reasoning.max_tokens`）限制推理。推理文本以 `reasoning` 帧流给客户端；`reasoning = { exclude = true }` 表示模型照常推理但不返回文本。见 [group-chat.zh.md](group-chat.zh.md)。

**`tones` 把规则限定在某几种语气的聊天回复上。** 聊天回复（`chat_companion`）用 `default`、`emotional`、`focused`、`erotic`、`mean`、`drowsy` 之一写成（见 `[tasks.chat_companion]` 的 `tones`）。带 `tones` 的规则只作用于用其中一种语气写的回复；没有抽到语气的回复算 `default`，群聊里每个发言人的回复、随改好的照片一起发的那段文字也都算 `default`。`tones` 与 `tasks` 要同时对上。其他任务都不带语气，所以带 `tones` 的规则永远落不到它们身上。写了不认识的语气或空列表，启动时拒绝。

```toml
[[providers.openrouter.body]]
tasks  = ["chat_companion"]
params = { reasoning = { effort = "medium" } }

[[providers.openrouter.body]]
tones  = ["emotional", "erotic", "drowsy"]
params = { reasoning = { enabled = false } }
```

**`models` 把规则限定在某几个模型上。** 它列的是裸 model id，不带 `@provider` 后缀，与正在发出的请求里的 id 逐字对照，所以 fallback 那一跳按它自己的 id 匹配。不写或写空列表，匹配所有模型。各模型对推理档位的叫法不一样：这个模型叫 `medium` 的，另一个可能叫 `high`。给每个模型各写一条规则，就能让它们各用自己的中间档：

```toml
[[providers.openrouter.body]]
tasks  = ["chat_companion"]
models = ["provider/model-a"]
params = { reasoning = { effort = "medium" } }

[[providers.openrouter.body]]
tasks  = ["chat_companion"]
models = ["provider/model-b"]
params = { reasoning = { effort = "high" } }
```

回复带的语气（1:1 回合、`/open`、`/events`、`/life-choices`）就是引擎为它抽的那一种。回复自己的推理以带该回复 `message_id` 的 `reasoning` 帧流给客户端，见 [api-reference.zh.md](api-reference.zh.md)。

### `model_name_display_override`（仅限 chat 任务）

控制 chat SSE `meta` frame 中发送给客户端的 `model` 值。它**只**影响客户端显示——绝不影响 OpenRouter 请求、持久化的 assistant 记录或用量日志。该字段位于 `[tasks.chat_companion]` 的任务级配置中；所有 tier 都会继承。为其他任务设置该字段可以通过解析，但不会产生效果。

| 形式 | 示例 | 行为 |
|---|---|---|
| `false` *（缺失时的默认值）* | `false` | frame 中**省略** `model` |
| `true` | `true` | 发送真实 model id（0.x 之前的行为） |
| 字符串 | `"Aria"` | 始终发送 `"Aria"` |
| 数组 | `["Aria","Nova"]` | 每个气泡随机选择（历史重放时重新随机） |
| map | `{ "deepseek/x" = "Aria", default = "Companion" }` | 将真实 id 映射为名称；未列出时使用 `default`；没有 `default` 时省略 |

由于显示名称从不持久化，**数组**形式会在历史重放时重新随机；`bool`/`string`/`map` 形式是确定性的。

在 BYOK hop 上（见 [byok.zh.md](byok.zh.md)）不读取该覆盖：`meta.model` 始终是该 hop 的真实模型 id，实时流与重放都一样。该覆盖只作用于部署自己的 hop，包括 BYOK 轮次回退到的那些 hop。

### `output_filter` — 二次回复改写（仅限 chat 任务）

在客户端看到完整的 chat 回复之前，先将其交给第二个 LLM 处理。filter **默认关闭**，除非显式启用，否则不会产生任何效果。

#### 启用 filter

`[tasks.chat_companion]` 上的 `output_filter` 取 `false`、`true` 或 `"inline"`。`true` 跑本节描述的第二个模型；`"inline"` 改由回话模型软化自己的回复（[见下文](#inline--由回话模型自己软化)）。其他取值会拒绝启动。它充当任务级默认值，任何 tier 子表都可以覆盖：

```toml
[tasks.chat_companion]
output_filter = true              # task-level default; applies when no matching tier block exists

[tasks.chat_companion.tiers.gold]
output_filter = true              # per-tier override; takes precedence over the task default

[tasks.chat_companion.tiers.free]
output_filter = "inline"          # this tier's reply model softens its own reply
```

解析遵循与其他所有 `chat_companion` 字段相同的优先级：

```
matched tier block > task default block
```

两处都未设置 `output_filter` 时，编译时内置默认值为 `false`。

#### 门控规则

仅当以下条件**全部**满足时，filter 才会在当前轮次运行：

1. 按上述优先级解析后，当前 tier 的 `output_filter` 为 `true`。
2. 配置中存在 `[tasks.chat_output_filter]`。
3. 当前 tier 解析得到的 `filter_prompt` 非空白。
4. 所有已设置的 `trigger` 谓词均通过（见下文）。

任何条件不满足时，filter 都**不生效**——原始回复不经修改直接交付。

#### `[tasks.chat_output_filter]` 字段

```toml
[tasks.chat_output_filter]
model        = "openai/gpt-5.4-nano"
fallback     = ["google/gemini-3.1-flash-lite", "z-ai/glm-4.7-flash"]
retry_depth  = 1     # fallbacks to try on filter failure (default 1 = primary + first fallback)
temperature  = 0.3
max_tokens   = 400
filter_prompt = """
Rewrite the assistant reply below per <your policy>. Output only the rewrite.
"""
# trigger: AND of the predicates you specify; omit all ⇒ filter every turn.
trigger      = { random = 0.3, models = ["x/y"], traits = { any = ["nsfw_boost"], when = "present" } }
timing       = "after_extract"   # or "before_extract"

[tasks.chat_output_filter.tiers.gold]
filter_prompt = "..."            # any field is optional; falls back to the default block
```

**`chat_output_filter` 推荐模型：**

- **Primary**：`openai/gpt-5.4-nano`——速度快，过滤后的输出稳定。
- **不要**使用 `openai/gpt-4.1-nano` 作为 filter 模型——根据实际测试，它会返回类似 `"对不起，无法满足你的要求"` 的拒绝文本和 HTTP 200。下文的有效性检查会拦下它们并换下一个模型，所以每次拒绝都白白多花一跳。
- **推荐 fallback**：`google/gemini-3.1-flash-lite`——失败时返回正确的错误响应（非 200），使引擎的 fail-open 路径生效并输出原始回复。
- **节省成本的 fallback**：`z-ai/glm-4.7-flash`——成本更低，失败模式相近。
- **不要**使用 `anthropic/claude-haiku-4.5` 作为 filter——它对 NSFW 输入的容忍度（非常适合 extraction）并未延伸至输出；输出侧的安全对齐足够严格，导致 filter LLM 经常完全拒绝生成改写文本。

| 字段 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `model` | `String` \| `Array` \| `Table` | — | Primary filter 模型。接受与 `chat_companion.model` 相同的三种形式。 |
| `fallback` | `String` \| `Array<String>` | — | filter 调用的 fallback 链。 |
| `retry_depth` | `u32` | `1` | filter 放弃前可尝试的 `fallback` 条目数。`0` = 仅 primary；`1` = primary + 第一个 fallback（默认）。 |
| `temperature` | `f64` | `defaults.fallback_temperature` | filter 模型的采样 temperature。**仅限任务级——无 per-tier 覆盖**（与其他所有任务相同）。 |
| `max_tokens` | `u32` | `defaults.fallback_max_tokens` | filter 响应的 token 上限。**仅限任务级——无 per-tier 覆盖。** |
| `top_p` | `f32` | 缺失 | 核采样，`(0.0, 1.0]`。未设置时从请求中省略。 |
| `frequency_penalty` | `f32` | 缺失 | OpenAI 风格的 frequency penalty，`[-2.0, 2.0]`。未设置时省略。 |
| `presence_penalty` | `f32` | 缺失 | OpenAI 风格的 presence penalty，`[-2.0, 2.0]`。未设置时省略。 |
| `repetition_penalty` | `f32` | 缺失 | 重复惩罚，`(0.0, 2.0]`（`1.0` 为恒等值）。未设置时省略。 |
| `filter_prompt` | `String` | — | **filter 生效的必要条件。** 发送给 filter 模型的 system/instruction prompt。空白或缺失 → filter 不生效。 |
| `inline_prompt` | `String` | — | 仅在 `output_filter = "inline"` 时读取：追加到回话模型 system prompt 的那段指令。空白或缺失 → 不生效。[见下文](#inline--由回话模型自己软化)。 |
| `trigger` | inline table | 缺失（每轮） | 决定何时应用 filter 的 AND 门控。省略整个 key 即过滤每个符合条件的轮次。 |
| `timing` | `"after_extract"` \| `"before_extract"` | `"after_extract"` | 控制回复之后的任务读原始文本还是过滤后文本（见下文）。 |

Per-tier 子表（`[tasks.chat_output_filter.tiers.<tier>]`）可以覆盖 `model`、`fallback`、`retry_depth`、`filter_prompt`、`inline_prompt`、`trigger` 和 `timing`；tier 中省略的字段会回退到默认的 `[tasks.chat_output_filter]` 块。**`temperature`、`max_tokens` 以及四个采样旋钮仅限任务级**（per-tier 子表不覆盖它们——与其他所有任务相同）。

#### `trigger` 谓词

`trigger` 是可选的 inline table。设置的每个谓词都必须通过；省略的谓词视为通过。完全省略 `trigger`，即可过滤每个符合条件的轮次。

| 谓词 | 类型 | 语义 |
|---|---|---|
| `random` | `(0.0, 1.0]` 范围内的 `f64` | 当前轮次通过的概率。`random = 0.3` → 约 30% 的轮次会被过滤。与 `input_filter` 不同，该范围**不会在启动时校验**：由于每轮抽样均匀分布于 `[0.0, 1.0)`，`random ≥ 1.0` 会一直触发，`random ≤ 0.0` 则永不触发——加载和运行时都不会报错。 |
| `models` | `Array<String>` | 仅当生成回复的 model id 在列表中时，当前轮次才通过。 |
| `traits` | `{ any = [...], when = "present" \| "absent" }` | 仅当 `any` 中至少一个 tag 在**实际注入** prompt 的 tag 中存在（`when = "present"`）或不存在（`when = "absent"`）时，当前轮次才通过；这里指经过 tier `allow_traits` 门控后、与 `final` frame 的 `prompt_injected` 所报告内容相同的集合。被 tier 丢弃的 trait 不算存在。 |

#### `timing` 与 extract 行为

| `timing` | 回复之后的任务读什么 | 说明 |
|---|---|---|
| `"after_extract"` *（默认）* | 原始（filter 前）文本 | 好感度评估、场景秘书和按表情的任务读未修改的回复；仅改写后的文本会交付客户端并持久化到 `chat_messages`。 |
| `"before_extract"` | 过滤后文本 | 这些任务也读改写后的文本。filter 对内容做规范化、并且希望这些任务看到规范化结果时使用。 |

关系扫描读的是已存储的行，所以不管 `timing` 怎么设，记忆始终从过滤后的文本里抽取。

#### 交付方式

过滤后的回复是逐步流给客户端的，不是最后一次性给一整块。引擎会先把 filter
模型输出的前 120 个字符攒住（如果流提前结束就用整段），像对一段完整回复那样
检查这段开头有没有拒答，通过之后才开始发 `delta` 帧——检查通过之前客户端
什么都收不到。如果某次尝试已经吐出文本之后才失败，本轮会用下一次尝试（或 fail-open 的
原文）起一个新气泡顶替它，而不是接着写旧的——具体帧序列见
[api-reference.zh.md](api-reference.zh.md#post-compchatsession_idmessagestream)。
这套攒字与顶替都是内部机制；客户端体验不到过滤轮次和普通流式回复有什么区别。

**Fail-open：**链上每个模型有 `timeout_secs` 秒（默认 15）。超时、出错，或没通过有效性检查（回复为空、`finish_reason = content_filter`、前 120 个字符里出现拒绝用语，或总长不足 80 个字符）的尝试会换下一个模型；整条链用完时，引擎原样交付**原始**回复（filter 绝不会阻塞 chat 响应）。所以不足 80 个字符的回复总是不经过滤送出。

#### 存储和显示的内容

只有**过滤后**文本会写入 `chat_messages` 并显示给客户端。当 `timing = "after_extract"`（默认）时，原始文本供回复之后的任务读取，随后被丢弃。因此历史重放显示的是过滤后的版本。

#### `"inline"` — 由回话模型自己软化

`output_filter = "inline"` 时不跑第二个模型，由回话模型软化自己的回复：trigger 通过的轮次，`inline_prompt` 原样追加为它 system prompt 的最后一段，回复照常流式送出。

```toml
[tasks.chat_companion.tiers.free]
output_filter = "inline"

[tasks.chat_output_filter]
inline_prompt = "Keep this reply suggestive rather than explicit."
trigger = { traits = { any = ["nsfw_boost"], when = "absent" } }
```

- `[tasks.chat_output_filter]` 存在、且解析出的 `inline_prompt`（先 tier 块，再任务块）非空白时才生效，否则不起作用。
- `trigger` 就是改写式 filter 读的那个 key。`random` 每轮抽一次，`traits` 读实际注入的 tag；`models` 按回复链试到的每个模型分别判断，所以列表没点名的 fallback 发出的 prompt 不带这段指令。
- `model`、`fallback`、`retry_depth`、`timing`、`filter_prompt` 和采样旋钮都不读，只写 `inline_prompt` 和 `trigger` 的块是合法的。`filter_prompt` 与 `inline_prompt` 可以放在同一个块里：开关决定读哪一个，所以把某一档从一种做法换成另一种只改一个值。
- 一档只跑其中一种，不会两种同时跑。`output_regex` 和平常一样生效。
- 回复所在的行会记下来：`metadata.inline_filter` 存 trigger 里实际触发的谓词，写法与改写式 filter 的 `filter_triggers` 相同，trigger 没有谓词时是 `{}`。`filter_model`、`pre_filter_content` 和 `filter_triggers` 不写，`final.filtered` 仍为 `false`，因为客户端收到的就是模型自己的输出。某一跳在气泡打开之后失败会留下它自己的一条空行，那一跳的 prompt 带了指令时这条行上也有这个 key。
- 群聊轮次同样生效，按发言者逐个判断。

#### SSE `final` frame 字段

chat SSE stream 结束时发出的 `final` event 包含几个新字段。无论 filter 是否运行，这些字段始终会在 frame 发出时存在。

| 字段 | 类型 | 说明 |
|---|---|---|
| `filtered` | `bool` | 当前轮次客户端收到的是非原始输出时为 `true`——由 regex 过滤（`output_regex`）、改写式 `output_filter` 或两者同时触发时置为 `true`；否则为 `false`。由回话模型软化的轮次不置位。 |
| `retries_chat` | `u32` | chat 模型调用消耗的 fallback 重试次数（0 = primary 成功）。 |
| `retries_filter` | `u32` | filter 模型调用消耗的 fallback 重试次数（0 = primary 成功或 filter 未运行）。 |
| `prompt_injected` | `Array<String>` \| `null` | 当前轮次注入 prompt 的 trait tag；若无则为 `null`。与 filter 无关。 |
| `tier` | `String` \| `null` | 原样返回请求中的 `tier` 字段；若未发送则为 `null`。与 filter 无关。 |

### `output_regex` — 确定性 per-model 正则过滤（仅限 chat 任务）

`output_regex` 是 `[tasks.chat_companion]` 上的规则数组（仅限任务级——无 per-tier 覆盖）。每条规则对 `models` 中任意模型生成的助手回复进行正则匹配，删除或替换匹配内容。**默认关闭**（缺失或空数组均表示不过滤）。

```toml
[tasks.chat_companion]
output_regex = [
  # 在 reply_text_image 轮次中，去掉模型自述的发图行。
  { models = ["thedrummer/cydonia-24b-v4.1"],
    pattern = '\s*\[你给对方发送了一张照片[：:][^\]]*\]\s*$' },
  # 替换而非删除（replacement 默认 "" = 删除）：
  # { models = ["x/y"], pattern = '...', replacement = "…" },
]
```

#### 规则结构

| 字段 | 类型 | 必填 | 说明 |
|---|---|---|---|
| `models` | `Array<String>` | 是 | 此规则适用的模型 id 列表。与生成回复的 chat 模型 id 进行精确字符串匹配——即行上的 `model` 列，而非 `filter_model`（过滤生效时 `filter_model` 被设为 `"<regex>"`）。 |
| `pattern` | `String` | 是 | Rust `regex` crate 正则表达式。**不支持 lookaround 或反向引用**——请使用 `$`、`^`、`\s*`、字符类等锚定。无效 pattern 会导致服务器启动失败。 |
| `replacement` | `String` | 否 | 替换每个匹配项的文本。缺失或 `""` = 删除匹配内容。 |

规则按声明顺序检查；所有匹配规则依次作用于同一条回复。

#### 执行顺序——第 0 层

Regex 过滤在所有其他处理之前运行：

1. Regex 过滤（第 0 层）——最先执行，客户端看到任何内容之前
2. LLM `output_filter`（如已启用）——第二轮处理
3. 记忆与好感度——读取已过滤后的文本

因此，匹配到的文本**既不会到达客户端**，**也不会写入 `content`**，**更不会进入记忆与好感度**——与 `[tasks.chat_output_filter]` 的 `timing` 设置无关。

#### 审计列

| 列 | 过滤生效时的值 |
|---|---|
| `pre_filter_content` | 过滤前的原始回复 |
| `filter_model` | `"<regex>"` |

仅当至少一条规则实际改变了回复时才会设置这些列（与 LLM filter 行为一致——无变更的过滤不会设置这些列）。

#### 只剩 artifact 的回复 ⇒ 空气泡

当回复**整体**就是一个 artifact 时（例如一个裸的
`[你给对方发送了一张照片：…]`，别无其它内容），strip 会把它清空。**没有
fail-safe**：客户端**收不到任何内容气泡**（不发 delta），该行落库时 `content`
为空字符串（`""`），审计列照样会被设置（`pre_filter_content` = 过滤前的原始
回复，`filter_model` = `"<regex>"`）。空/NULL 回复怎么渲染由下游客户端自己
决定——参考 web 客户端直接不显示，效果类似已读不回，反而更容易让用户追问
（更像跟真人聊天）。

#### `filtered` 标志

SSE `final` frame 的 `filtered` 字段在客户端收到的是非原始输出时为 `true`——由 **regex 过滤**、LLM `output_filter` 或两者同时触发均会置为 `true`。

BYOK hop 使用其请求中 `byok` 块的 `output_regex` 规则，而不是这里的规则（见 [byok.zh.md](byok.zh.md)）；这里的规则只作用于部署自己的 hop。

### `input_filter` — 用户输入改写（仅限 chat 任务）

`input_filter` 是 `[tasks.chat_companion]` 上的 trigger（默认 `false`，仅限任务级——无 per-tier 覆盖）。它接受 **bool 或概率值**：`false` = 关闭，`true` = 每轮执行（= `1.0`），`0.8` = 每轮抛硬币，约 80% 的轮次触发。超出 `[0.0, 1.0]` 的数字（或非有限数）会在配置加载时被拒绝。当用户的 **Reply** 轮触发时，该轮输入会在生成之前交给第二个 LLM（`[tasks.chat_input_filter]`）。filter 返回 JSON verdict：

- `{"rewrite": false}`——输入有意义；引擎原样使用。
- `{"rewrite": true, "content": "…", "reason": "…"}`——输入无意义（例如 `1111`、`？？？`、乱按键盘）；引擎改用 `content`。

用户的**原始**文本始终作为 `content` 持久化并显示给客户端。改写内容存储在 `pre_filter_content`（仅供模型使用）、`filter_model`、`f_generation_id` 和 `filter_triggers = {"reason": …}` 中。对于用户记录，模型和 memory recall 读取有效文本（`pre_filter_content ?? content`）；观念抽取、记忆和好感度仍读取原始文本。

仅当 `input_filter` 触发（值为 `true`，或当前轮次的概率抽取通过）并且 `[tasks.chat_input_filter]` 存在且 `filter_prompt` 非空白时，filter 才会运行。它采用 **fail-open**：任何错误、超时、无法解析的 verdict 或拒绝都会保留原始输入不变。带用户动作且 `content` 为空白的轮次会跳过该 filter——没有可改写的内容。请选择快速、低成本的模型——当 `input_filter = true` 时，每个用户轮次都会在生成前运行该模型。

#### `[tasks.chat_input_filter]` 字段

复用标准任务结构：`model`、`fallback`、`retry_depth`（默认 1）、`temperature`、`max_tokens`、`filter_prompt`。`trigger`、`timing` 和 `allow_traits` 会被忽略（input filter 没有 trigger 或 timing）；`tiers` 块会拒绝启动，因为 tier 块只允许出现在 `chat_companion` 和 `chat_output_filter` 上。

### `tones` — 聊天语气（仅限 chat 任务）

`[tasks.chat_companion]` 上的 `tones` 打开 engine 的聊天语气。它只在任务级设置，没有 per-tier
覆盖。它有五个键，`emotional`、`focused`、`erotic`、`mean` 和 `drowsy`；每个键缺失或为 `0` 即关闭，五个键各管各的，互不依赖。
五个都关（默认）时，每个 prompt、请求和落库的行都和没有这张表时一样。
超出 `[0.0, 1.0]` 的值、或这五个以外的语气名，会拒绝启动。

```toml
[tasks.chat_companion]
tones = { emotional = 0.05, focused = 1.0, erotic = 1.0, mean = 1.0, drowsy = 1.0 }
```

判官从不决定语气。语气由 engine 在这一轮定稿的计划上决定，
只有带文字的回复才有语气。同时满足多种语气时，`mean` 先于 `drowsy`，`drowsy` 先于 `erotic`，`erotic` 先于 `emotional`，`emotional` 先于 `focused`：
先掷赢的那一个定下这条消息的语气，后面的不再掷。

- **不带用户动作的 1:1 文字回合**，以概率 `min(1, emotional × temperament × needs × compatible)` 用 `emotional`：

  | 系数 | 取值 |
  |---|---|
  | `temperament` | 角色的 `art_metadata.moody` 和 `art_metadata.sentimental`：任一为 `true` 时 ×3，两个都为 `true` 也不是 ×9；`moody: false` ×⅓，同时 `sentimental: true` 则 ×1；两个都不写 ×1。`moody` 也给十三种冲突类生活事件加权（见 [life-events-needs.zh.md](life-events-needs.zh.md#冲突的对象)） |
  | `needs` | 她很想被在乎（`emotional` 高）、瘾上来了（`indulgence` 高），或者焦虑、低落、害怕（`anxiety`、`dejection`、`fear` 高）时 ×3；任一项即可，不叠加；没有判官时她没有这份状态，×1（见[她的需求和情绪](#她的需求和情绪)） |
  | `compatible` | 这一轮的 `affinity_scope` 含暧昧感轴时 ×2 |

  `emotional = 0.05` 时，性向相容、这五项里又有一项成立，是 0.30；角色再是 `moody` 或 `sentimental`，就是 0.90。
- **不带用户动作、也没有掷出 `emotional` 的 1:1 文字回合**，按她此刻在做什么，以下面的概率用 `focused`：

  | 这一轮 | 概率 |
  |---|---|
  | 她在上班：进行中的插曲是 `temp_work`，或者背景是 `business_trip` 而没有插曲在进行 | `focused` |
  | 不在上班，没有插曲在进行，背景不限：角色的 `art_metadata.employed` 为 `"full_time"`，并且 `art_metadata.avoidant` 为 `true` | 1/4，`focused` 大于 0 时不管取多少 |
  | 同上，两者只有其一 | 1/8，`focused` 大于 0 时不管取多少 |
  | 其他 | 不掷 |

  `focused = 1.0` 让上班时的这类回合全都用 `focused`；这个键只负责打开不上班时的那两个机会，不缩放它们。见
  [life-events-needs.zh.md](life-events-needs.zh.md#上班时)。
- **带二十三种用户动作之一的 1:1 回合**（`french_kiss`、`tease`、`hug_from_behind`、`touch`、`strip`、`ask_strip`，天然组和激情组的一起做的动作
  `shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`ride_horse_naked_together`、`yoga_naked_together`、`hike_naked_together`、`hot_spring_naked_together`、`dance_naked_together`、`massage_naked_together`、`catch_fish_naked_together` 和 `sex_together`，以及 `propose`、`break_up`、`threaten`、`tip`），以及 `underwear`、`towel`、`leaves`、`leaf`、`foam`、`naked_apron`、`lingerie` 或 `sexy_pajamas` 的 `ask_wear`，在 `emotional` 大于 0 时一律用 `emotional`，接受、拒绝都一样。其余带动作的回合从不用 `emotional`，带动作的回合也从不用 `focused`。
- **生活事件开始时发的那条消息**，在 `emotional` 大于 0 时有二十四种事件用 `emotional`（[life-events-needs.zh.md](life-events-needs.zh.md#她怎么讲出来)）。
- **她为了[出气](life-events-needs.zh.md#出气)约上床的那条消息**，和她对任何一种回答的回应，在 `emotional` 大于 0 时一律用 `emotional`，从不用 `erotic`。
- **四个时刻**以概率 `erotic` 用 `erotic`，各掷一次：

  | 时刻 | 哪条消息 | 没掷中时 |
  |---|---|---|
  | 用户的激情组动作（`sex_together`、`body_wash_together`、`hot_tub_together`）被她接受 | 她在这一轮的回复 | 照上面用 `emotional`，否则是默认回复 |
  | 带[激情属性](life-events-needs.zh.md#激情属性)的动作（`french_kiss`、`tease`、`lick`、`touch`、`ask_massage`）被她接受 | 她在这一轮的回复 | `french_kiss`、`tease` 和 `touch` 照上面用 `emotional`，否则是默认回复 |
  | 她提的 `sleep_together`、`bathe_together`、`body_wash_together` 或 `hot_tub_together` 被用户接受（为了出气提的 `sleep_together` 除外） | 她对这个答复的回复 | 默认回复 |
  | `sudden_desire`，照事件讲出来的，[代替它的请求](life-events-needs.zh.md#出气)不算 | 事件开始时发的那条消息 | 照上面用 `emotional`，否则是默认消息 |

  每个时刻只有这一条消息：之后的回合照常掷。被她拒绝的激情组动作或带激情属性的动作、她开口邀请的那条、用户拒绝后她的回复、
  以及 `fall_asleep_together` 都不在其中。`erotic = 1.0` 让这些时刻全都用 `erotic`。
- **不带用户动作的 1:1 文字回合**，在角色的 `art_metadata.sex_addict` 为 `true`（在 `eros_first` 里是不为 `false`）、这一对的 chemistry 在档 3
  及以上、并且没有插曲在进行（或进行中的是 `sudden_desire`、`strip`、`streaking`、`just_have_sex`、`masturbating`，
  或天然组、激情组的事件）时，有八分之一的机会用 `erotic`，`erotic` 大于 0 时不管取多少。[一起做的动作的冷却期](life-events-needs.zh.md#一起做的动作的冷却期)在这里、在 `focused` 和 `drowsy` 上都算作它那一种的插曲。这一掷排在 `emotional`
  抽签之前。这个键只负责打开那个 1/8，不缩放它。
- **不带用户动作的 1:1 文字回合**，有起因时以概率 `mean` 用 `mean`，起因取下面第一条成立的：

  | 起因 | 条件 |
  |---|---|
  | 冷战 | 会话的[冷战](affinity-model.zh.md#冷战)正在进行 |
  | 正烦着，对用户又没什么耐心 | 她的 `irritability` 为 `high`，并且 `patience` 在这一轮的 `affinity_scope` 里、低于 0.35，也就是让 `[mood]` 里出现不耐烦那一条的读数 |
  | 正烦着，角色又是 `moody` | 她的 `irritability` 为 `high`，并且角色的 `art_metadata.moody` 为 `true` |

  光是她的 `irritability` 高不掷：`mean` 是冲着用户的。读的是这一轮消息之后她的状态，只有配了判官的部署才有
  （见[她的需求和情绪](#她的需求和情绪)）。这一掷排在最前。
  `mean = 1.0` 让这类回合全都用 `mean`。开启冷战的那一回合不算（冷战在它的回复之后才落），宣布冷战的那条消息也不算。
  约会里的回合读发出邀请的那个会话的冷战，照样掷。她的回复是判官读到的内容之一，所以开着这个语气时冷战可能更久：
  出口是连续三个判定回合的耐心高于最低档，嫌冷战太长的部署把这个键调低即可。
- **不带用户动作的 1:1 文字回合**，在她刚在用户身边睡醒时以概率 `drowsy` 用 `drowsy`：这个会话写入的最新一条
  `asleep_together` 或 `having_sex_together` 事件已经结束、结束不超过 12 小时、她此后在这个会话里还没写过带文字的话、
  并且没有插曲在进行。这一掷排在 `mean` 之后、其余之前。事件结束后她的第一句话不管是什么（对动作的回复、主动消息、
  没掷中的那条回复）都会把这个时刻用掉。被提前结束的事件算作已结束。没有性向条件，也没有 chemistry 门槛。
  把她从夜里的睡眠中叫醒的消息不掷任何语气（见 [life-events-needs.zh.md](life-events-needs.zh.md#睡眠)）。

不论是固定时刻还是掷出来的，每一条 `erotic` 消息还要同时满足下面几条；有一条不满足就不掷 `erotic`，
消息和没有这个键时一样：

- 这条消息的 `affinity_scope` 含暧昧感轴（她对答复的回复，读的是这次作答请求带的 scope）；
- 不在冷战中；
- `art_metadata.is_virgin` 为 `true` 的角色，chemistry 要在档 4 及以上。这一条只读卡上的键，她后来有没有过
  第一次都不变：生活事件的抽取把 `is_virgin` 当作事实，第一次之后就结束；语气把它当作个性。

群聊回合、`/open`、上面两种以外的其他主动消息、编辑与改图回合、语音通话从不带语气。

**`emotional` 回复**只凭人设和用户刚说的话、做的事来写，模型面前几乎没有别的东西：

- 请求是 system prompt 加一条 user 消息：这一轮自己那句话（带图片说明和动作标记），或事件的提示。
  会话里更早的行一条都不发。
- system prompt 去掉 `[user_profile]`、亲密度结论（`[relationship]`、`[mood]`、`[feelings]`）、
  `[emotional_context]`、`[reactions]` 和纪念日那一行，也不掷每轮的 nudge。
  `[reply_length]` 固定在最低一档（最多 1 句，不超过 40 字；有匹配的[风格](#风格)时去掉句数上限）。她的情绪加在 `[mood]` 里的那几行随 `[mood]` 一起去掉
  （见[她的需求和情绪](#她的需求和情绪)）。
- 它保留人设各块、prompt traits、`[character_state]`（穿着、身上还带着的、需要）、带她的事件的
  `[now]`、`[quote]`、动作回合的 `[user_action]`、`[limits]`，以及铁律 ①。
  `[world_memories]` 和 `[world_stories]` 只出 digest：这一轮不调 embedding。
- `[relationship_memories]` 只放这段关系最近的三个 episode；这一轮的 `memory_scope` 关掉私有层时一个都没有。
  `[user_profile]` 里用户的观念，以及共享层里除 `[limits]` 之外的记忆，都不放。

**`erotic` 回复**是 `emotional` 回复再加两样东西。上面说的都对它成立：没有历史、没有 `[user_profile]`、保留和去掉的块相同、
三个 episode、`[reply_length]` 在最低一档。

- `[relationship]` 照默认 prompt 的写法渲染，取这条消息的亲密度和 scope：用户是她的什么人。
- `[this_turn]` 只放一行，由这一对的 chemistry 档位决定：

  | chemistry 档位 | 这一行 |
  |---|---|
  | 档 3 及以下 | `- 你此刻对对方有欲望：话里带着撩拨和暗示，慢一点，贴近一点` |
  | 档 4 | `- 你现在很想要对方：语气放软、放慢，带着勾人的意味` |
  | 档 5 | `- 你的心思和身体都在对方身上：说话带着诱惑，不必遮掩` |

  日常的那一掷从档 3 起，未经人事的角色从档 4 起；固定时刻本身没有档位门槛，所以档 3 以下的一对读第一行。

她对被接受的邀请的回复也这样构造：system prompt 加上答复的提示作为唯一一条 user 消息。

**`drowsy` 回复**照 `erotic` 回复的方式构造，换一行话：没有历史、没有 `[user_profile]`、渲染 `[relationship]`、`[reply_length]` 在最低一档。
`[this_turn]` 只放一行，由这一对的 chemistry 档位决定；这一行同时说明两人刚一起睡醒，因为 prompt 里别处不提：

| chemistry 档位 | 这一行 |
|---|---|
| 档 1–2 | `- 你们一起睡了一觉，你刚醒，脑子还没转起来：说得含糊简短，想到什么说什么` |
| 档 3 | `- 你刚在对方身边睡醒，人还迷糊：话少、慢半拍，带着没睡够的黏糊` |
| 档 4–5 | `- 你刚醒，还赖在对方身边不想动：声音懒懒的，回得短，带一点撒娇` |

**`focused` 回复**像手上有工作的人那样写：请求和 system prompt 都是默认的那一套，区别只有这些：

- system prompt 去掉 `[feelings]` 和 `[emotional_context]`。`[reply_length]` 固定在最低一档
  （最多 1 句，不超过 40 字），不管亲密度和模式；有匹配的[风格](#风格)时去掉句数上限。
- 不掷每轮的 nudge。`[this_turn]` 只放一行，上班时和不上班时一样：
  `- 你手上有工作，心思在工作上：回得简短利落，先顾手上的事`。
- 其余都和默认一样：聊天历史、`[user_profile]`、`[relationship_memories]`、`[world_memories]`、`[world_stories]`、
  `[character_state]`、`[relationship]`、`[mood]`、`[quote]`、`[now]`、各条铁律、
  `[output]`、`[limits]` 和 `[reactions]`。

**`mean` 回复**照 `focused` 回复的方式构造，换一行话：保留历史、`[user_profile]`、记忆和 `[relationship]`（冷战时它会写明正在冷战），
去掉 `[feelings]` 和 `[emotional_context]`，`[reply_length]` 在最低一档，不掷 nudge。`[mood]` 里不放她 `irritability`
的那一行，因为那一行说的是她的火气不冲着用户。`[this_turn]` 只放一行，由这一轮的起因决定。冷战时看这一对的 bond 档位，
两人越亲近，她解释得越少：

| bond 档位 | 这一行 |
|---|---|
| 档 1–2 | `- 你还在生对方的气：话里带刺，回得冷淡简短，不主动缓和` |
| 档 3 | `- 你们在冷战，你不想好好说话：挑对方话里的毛病，冷言冷语，一句带过` |
| 档 4–5 | `- 你心里憋着火：说话刻薄，不留情面，也不解释自己为什么生气` |

不在冷战时，这一行在每个 bond 档位都一样：

| 起因 | 这一行 |
|---|---|
| 正烦着，对用户又没什么耐心 | `- 你本来就对对方没什么耐心，现在又正烦着：话里带刺，回得冷淡简短` |
| 正烦着，角色又是 `moody` | `- 你烦得很，谁来都没好脸色，对方也一样：话里带刺，回得短` |

post-process（记忆、亲密度、观念）照常跑；模型、采样、输出 filter 和各帧都和 chat 任务一样。

**记录。** 只要为一条消息掷过一次，它的每一行 assistant 消息都带 `metadata.tone`：最终的语气，
`"mean"`、`"drowsy"`、`"erotic"`、`"emotional"`、`"focused"` 或 `"default"`。`mean` 或 `drowsy` 掷了没中、后面也没有别的掷中时带 `"default"`。她对被接受的邀请的回复没掷中 `erotic` 时带 `"default"`。`emotional` 大于 0 时，名单内动作回合的行、名单内事件消息的行也带 `"emotional"`；用户行的 `metadata.action`
和消息的 `metadata.proactive` 能把它们和抽签的回合区分开。只开 `focused` 时，名单内动作回合不抽签，它的行不带 `tone`。语气没碰到的回合没有 `tone` 这个键。
语气不存别处：判官的决策行上没有，任何帧里也没有。

#### 风格

`[tasks.chat_companion]` 上的 `styles` 放部署方自己写进 system prompt 的行，按回复的语气选用。引擎不自带任何文字；示例配置里有一条注释掉的例子。

```toml
[tasks.chat_companion]
styles = [
  { tones = ["default", "emotional"], text = "这是手机上的文字聊天：想到什么发什么，拆成一到三条短消息，每条之间空一行，句尾不必加句号。" },
]
```

| 键 | 必填 | 说明 |
|---|---|---|
| `text` | 是 | 要追加的那一行，去掉首尾空白后原样写入，中间可以换行。空白拒绝启动。 |
| `tones` | 否 | 用于哪些语气：`default`、`emotional`、`focused`、`erotic`、`mean`、`drowsy`。不写表示所有语气。空列表或不认识的名字拒绝启动。 |

条目里有不认识的键，解析就会失败。没有 per-tier 写法。

- **放在哪里。** 与回复语气对上的条目按配置里的顺序追加，每条一行，紧接在 `[output]` 之后、`[limits]` 之前。
- **`[reply_length]`。** 有条目对上时，这一块保留字数上限，去掉句数上限：`最多 2 句，不超过 80 字` 变成 `不超过 80 字`。这样风格就可以要求拆成几条短消息。
- **和角色卡的 `length` 文字并存。** 角色卡的 [phase](eros-character/eros-character-v2.0.md#where-a-beats-text-goes) 可以在同一个位置放一行作者自己写的文字。两边都有的那一轮，部署的行在前，卡的那一行在后，`[reply_length]` 整块不出现。
- **覆盖范围。** 每一条带语气的 1:1 文字消息：回复、`/open`、事件消息、她对生活选择的答复、图片旁边的文字。没有掷过语气的消息算 `default`。语音和群聊席位从不套用风格。

### `history_rows` — 回复的历史（仅限 chat 任务）

`[tasks.chat_companion]` 上的 `history_rows` 是回复读到的聊天历史窗口大小，包括这一轮自己的那一行。默认 `3`，合法范围 `1..=60`，超出拒绝启动。它只在任务级设置，窗口大小也只由它决定：新关系和老关系拿到的行数一样。

```toml
[tasks.chat_companion]
history_rows = 3
```

不管这个数是多少，取回的行里有的话，下面三样总会保留：

- 这一轮自己的那一行；
- 上一次往来，也就是用户的上一条消息和它之后的每一行；
- 这一轮之前至少两行。

所以实际发出的行数可能和这个数不同：

- **更多。** `1` 和 `2` 等同于 `3`。默认值下，上一次往来有三行时（一条消息得到一行文字、一行图片），发出四行。
- **更少。** 引擎在发送前去掉助手行开头的那一句，去掉后什么都不剩的行会丢弃。引擎取回 `max(history_rows, 20)` 行，所以小于 `20` 时由多取的行补上；从 `20` 起没有可补的。

[合在一起回答](api-reference.zh.md#post-v2compsessionsession_idmessageasync)的几条异步消息只占一行，这一轮如此，以后每一轮也如此。回复紧跟在它所回应的那条消息之后，即使它落库晚于后面的消息。

| 回复 | 历史 |
|---|---|
| `emotional`、`erotic`、`drowsy` | 没有（见[语气](#tones--聊天语气仅限-chat-任务)） |
| 群聊席位 | 自己的二十行窗口 |
| 其他回复，设置了 `CHAT_NOISE_CANCELLATION_DISABLED` 时 | 最新的二十行，一行不减，不看 `history_rows` |

### 时限

每个 LLM 任务都读 `timeout_secs`，单位秒，范围 `1..=3600`，其余取值拒绝启动。一个时限管到哪里，各任务不同：

| 任务 | 默认 | 管到哪里 |
|---|---|---|
| `pde_decision` | 15 | 每次尝试，包括等它打开 |
| `pde_scene` | 15 | 整条链 |
| `pde_wardrobe`、`chat_reaction`、`chat_output_filter`、`chat_input_filter`、`chat_vision`、`chat_image_prompt_compose`、`chat_image_edit_compose`、`world_post_image` | 15 | 每次尝试 |
| `scene_extraction` | 30 | 每次尝试 |
| `affinity_evaluation`、`affinity_summary` | 30 | 整次调用，含 fallback |
| `activity_judge` | 45 | 整次调用，含 fallback |
| `event_script` | 60 | 整次调用，含 fallback |
| `chat_companion` | 120 | 流式的一次尝试，从打开之后算起。不走流式的回复（不带流的主动消息、改图附带的文字）按整次调用算 |
| `chat_voice`、`chat_speech` | 120 | 流式的一次尝试，从打开之后算起 |
| `group_director` | 120 | 每次尝试，另加 `open_timeout_secs` |
| `dreaming_scan`、`arc_rewrite`、`view_extraction`、`auto_bio`、`turn_signal` | 120 | 整次调用，含 fallback |
| `chat_video_prompt_compose` | 120 | 每次尝试 |
| `world_director`、`world_stories_director` | 100 | 至多两次调用，每次各算 |
| `world_post` | 300 | 至多两次调用，每次各算 |
| `world_comment`、`world_reply` | 300 | 整次调用，含 fallback |

借用别的块的模型的任务，时限仍是自己的：没有自己的块时，`chat_image_edit_compose` 仍是 15，`activity_judge` 仍是 45，不管被借用的块把 `timeout_secs` 设成多少。

另有两个键管等待，范围相同：

| 键 | 默认 | 等什么 |
|---|---|---|
| `[tasks.chat_companion].open_timeout_secs` | 20 | 任何流式回复的打开：聊天、语音、语气标注、主动消息、群聊导演 |
| `[tasks.pde_wardrobe].wait_secs` | 2 | 文字回复等服装管家的答案 |

**时限不能超过任务所用的认领。** 有些任务在认领之下运行，认领太久没有刷新，别的 worker 就可以接手。`timeout_secs` 大到调用可能比认领活得更久时，引擎拒绝启动，并写明能接受的最大值。默认值总能通过。

| 任务 | `timeout_secs` 的最大值 |
|---|---|
| `dreaming_scan`、`arc_rewrite` | `DREAMING_CLAIM_STALE_SECS` − 1（默认 600 时是 599） |
| `view_extraction` | 539 |
| `activity_judge` | 119 |
| `world_director`、`world_stories_director` | 899 |

dreaming 清扫器一次认领最多十段关系，轮到哪一段才刷新哪一段的认领。所以前面的扫描跑得久时，批次里还在排队的认领仍可能过期。

**时限与推理。** 本来就该推理的模型，让它推理，同时留出余量：

- `max_tokens` 要同时装得下推理 token 和答案，两者都计入它；
- 先放宽时限，再调高推理档位；
- 一个聊天回合整体受 `CHAT_QUEUE_GEN_TIMEOUT_SECS`（默认 300）约束，判官和回复加起来要装得进去。

示例配置只让 `group_director` 推理，其余任务都关着；另有一条注释掉的规则，为 `default` 和 `focused` 语气的回复打开推理。

## 任务名

| 名称 | 使用方 | 状态 |
|---|---|---|
| `chat_companion` | `pipeline::handlers`，通过 `resolve()`（chat completion） | live |
| `chat_output_filter` | `pipeline::stream`，通过 `resolve_output_filter()`（交付前对 chat 回复进行可选的二次改写） | live |
| `pde_decision` | `pipeline::stream`，由 `run_stream_with` 调用（回复之前的判官，`run_ruling`：只在有问题要问的回合问一个问题。`filter_prompt` 缺失或空白时判官关闭；`ghosting` 和 `ghost_chance` 不论开没开都读。见[下文](#taskspde_decision--opt-in-llm-pde-判断器)） | live（opt-in） |
| `turn_signal` | `pipeline::signal::label`，由 `pipeline::post_process::run_with` 经 `resolve_turn_signal()` 调用（在她回复过的 1:1 聊天回合之后，给用户的消息贴一个标签，记进她存下的状态；配了判官 prompt 时才读，任务块缺失或 `filter_prompt` 为空白时关闭。见[下文](#tasksturn_signal--用户消息的标签opt-in)） | live（opt-in） |
| `pde_wardrobe` | `pipeline::wardrobe::dress`，由 `pipeline::stream::build_delegated_image_prompt_for` 调用，图文同回的 1:1 回合上则由 `pipeline::stream::run_stream_with` 在回复之前调用，都经 `resolve_wardrobe()`（服装管家：聊天流水线里还没有别的来源给她定穿着的图，她穿什么——1:1 回合的图、群聊回合的图、事件消息的图；任务块缺失或 `filter_prompt` 为空白时关闭，没配 `[tasks.chat_image_prompt_compose]` 时不起作用并在启动时打一条 WARN。见[下文](#taskspde_wardrobe--服装管家opt-in)） | live（opt-in） |
| `pde_scene` | `pipeline::scene::direct`，由 `pipeline::stream::run_stream_with` 经 `resolve_scene_director()` 发起（场景主管：约会之外的 1:1 聊天回合里她在哪，问不问判官都调用；答案进这一轮的 reply prompt、composer 和服装管家；任务块缺失或 `filter_prompt` 为空白时关闭。见[下文](#taskspde_scene--场景主管opt-in)） | live（opt-in） |
| `scene_extraction` | `pipeline::scene::note`，由 `pipeline::post_process::run_with` 经 `resolve_scene_secretary()` 调用（场景秘书：约会之外的 1:1 聊天回合结束后，记下她此刻在哪，供下一轮的场景主管读；任务块缺失或 `filter_prompt` 为空白时关闭。见[下文](#tasksscene_extraction--场景秘书opt-in)） | live（opt-in） |
| `event_script` | `pipeline::event_script::write`，经 `resolve_event_script()`，脱离请求运行（事件编剧：生活事件开始时为它写一份剧本；一个组都没有时关闭。见[下文](#tasksevent_script--事件编剧opt-in)） | live（opt-in） |
| `chat_image_prompt_compose` | `pipeline::stream`，以及生活事件的图走 `pipeline::proactive`（出图 prompt 合成器；**图片轮次必需** —— 判官不写种子，未配置该任务时引擎报 可发图=否 并把图片动作降级为纯文本。它从当轮上下文生成 prompt，返回 JSON `{prompt, caption}`；`caption` 落到 `metadata.image.caption`，是聊天历史与 judge transcript 实际读取的字段） | live（图片必需） |
| `chat_image_edit_compose` | `routes::image_edit`，通过 `resolve_image_edit_compose()`（`POST /v2/comp/session/{session_id}/message/{message_id}/image/edit` 的图片-EDIT 合成器；根据一条指令改写角色已发过的图。**即便对该端点本身也是可选的**——块缺失时端点走 `[tasks.chat_image_prompt_compose]` 的模型链与参数，配上引擎内置的编辑 prompt；两块都缺失时端点回 501） | live（可选） |
| `chat_video_prompt_compose` | `pipeline::video::run`，由 `routes::video_compose` 通过 `resolve_video_prompt_compose()` 启动（`POST /v2/comp/session/{session_id}/message/{message_id}/video/compose` 的视频提示词合成器：为她发过的一张图写一行简短的图生视频指示，只写图给不了的东西；需要能看图的模型。`filter_prompt` 可选，不写用内置提示词；任务块缺失时两条路由都返回 501。见[下文](#taskschat_video_prompt_compose--视频提示词合成器opt-in)） | live（opt-in） |
| `chat_vision` | `pipeline::stream`，通过 `resolve_vision()`（视觉预处理阶段：在 reply prompt 前将 `image_url` 附件描述为 JSON，回话模型列在 `vision_models` 里时改在回复之后；任务块缺失或 `filter_prompt` 为空白时关闭） | live（opt-in） |
| `group_director` | `pipeline::group`，通过 `resolve_group_director()`（群聊导演：一次流式调用为群聊轮次选出发言者；缺失 ⇒ 被点名的成员和随机几位发言；任务块存在但 `filter_prompt` 为空白则拒绝启动） | live（opt-in） |
| `affinity_evaluation` | `pipeline::post_process`（好感度裁决，每个评过的回合调用一次——每次都有 warmth/patience 两个 1..3 绝对档，[窗口](affinity-model.zh.md#窗口)在这一轮收口的线再加上它的档位线轴，由引擎侧换算；每个 Reply 轮次后以 fire-and-forget 方式运行；**不接受 `filter_prompt`** —— 该 prompt 由引擎持有，设置该键会拒绝启动——**任何写法都算，包括显式留空**。与这里其它任务不同，空白在这里不等于"关闭"，请直接不写这个键。见 issue #210） | live |
| `affinity_summary` | `pipeline::post_process::summarize_feeling`（改写 `companion_affinity.feeling_clause`——即 `[feelings]` 块的第一人称叙述——依据档位标签与近期判官理由；仅在好感度写入之后、"移动回合"上运行（任意判官档位不为零、端点档位偏离基线，或动作被拒绝而降档；ghost 轮次不会进入 post-process），且仅当本次请求确实注入了好感度轴；按当轮请求计费给当前用户，不是 sweeper。**不接受 `filter_prompt`**——该 prompt 由引擎持有，与 `affinity_evaluation` 同样处理，设置该键会拒绝启动。块缺失 ⇒ `feeling_clause` 保持 `NULL`，`[feelings]` 永不渲染） | live（opt-in） |
| `chat_reaction` | `pipeline::reaction::react`，由 `pipeline::post_process::run_with` 通过 `resolve_reaction()` 调用（她给用户消息按的表情：在她回复过的 1:1 聊天回合之后，引擎先掷骰（`probability`），掷中才调用一次，由模型挑一个 emoji 或不按，结果存在用户那一行上；群聊回合之后入座成员各掷一次、最多七位，由 `pipeline::post_process::run_group` 调 `pipeline::reaction::react_in_group`，每掷中一次调用一次，结果存在 `engine.chat_message_reactions` 里；任务块缺失或 `filter_prompt` 为空白时关闭。见[下文](#taskschat_reaction--她给用户消息按表情opt-in)） | live（opt-in） |
| `activity_judge` | `pipeline::activity`，通过 `resolve_activity_judge()`（结算一场[约会](activities.zh.md)：约会结束后调用一次，返回对整场约会的结论（和逐轮评估器同样的 ordinal 形状）、约会的片段和其中的纪事时刻。**只配参数，不接受 `filter_prompt`**——prompt 由引擎持有，设置该键会拒绝启动，**任何写法都一样，显式留空也算**——与 `affinity_evaluation` 同样处理。块缺失 ⇒ 判官用 `affinity_evaluation` 的模型和预算（那个块也缺失时才落到全局默认值）；不论哪种情况，`max_tokens` 都至少抬到 1200。见[下文](#tasksactivity_judge--约会判官)） | live |
| `auto_bio` | `pipeline::auto_bio`，通过通用的 `resolve()`（用共享记忆和观念写每个用户的[小传](insights.zh.md#小传)，由它自己的清扫器运行。持有 prompt；任务块缺失时不写小传。见[下文](#tasksauto_bio--用户小传opt-in)） | live（opt-in） |
| `view_extraction` | `pipeline::view_extraction`，通过 `resolve_view_extraction()`（从用户自己打的行里抽取他的观念，每个用户同时只有一次运行：1:1 文字回合或群聊回合之后就地运行，清扫器处理闲置的用户，`backfill-views` 处理历史。持有 prompt，除 prompt 外，抽取用到的每个数值都必填。这个块是观念的总开关——任务块缺失时什么都不读，也没有观念进入 prompt。见[下文](#tasksview_extraction--观念opt-in)） | live（opt-in） |
| `dreaming_scan` | `pipeline::dreaming::scan`，通过 `resolve_dreaming_scan()`（关系扫描：一段关系的一截对话一次调用，返回关于用户的记忆、片段摘要和纪事时刻；待扫轮数到 20 时就地运行，也由 dreaming 清扫器和 `backfill-dreaming` 运行。持有 prompt，`filter_prompt` 必填。这个块是扫描的总开关——任务块缺失即关闭。prompt 给每条记忆打的 `domain` 标签决定它写进哪一层、写不写。契约见[下文](#tasksdreaming_scan--关系扫描opt-in)） | live（opt-in） |
| `arc_rewrite` | `pipeline::dreaming::scan`，通过 `resolve_arc_rewrite()`（每满四个片段折入一次关系弧线。**仅参数，不接受 `filter_prompt`**——prompt 由引擎持有，回复由弧线校验解析，所以设置该键会拒绝启动，**任何写法都算，包括显式留空**。块缺失 ⇒ 跳过弧线改写并警告一次，片段一直不折入。见[下文](#tasksarc_rewrite--关系弧线改写)） | live（opt-in） |
| `memory_extraction`、`insight_extraction`、`profile_rebuild`、`user_insight_extraction`、`user_insight_structuring`、`character_insight_extraction`、`character_insight_structuring`、`chat_product_qa` | 无——已退役。仍存在的块会被忽略，启动时打一条警告；点名它们的 body 规则按未知任务警告 | 已退役 |
| `chat_input_filter` | `pipeline::stream`（用户输入改写 filter；由 `[tasks.chat_companion]` 上的 `input_filter` 和此任务块共同激活；默认关闭） | live（opt-in） |
| `chat_voice` | `pipeline::voice::run_voice_turn`，由 `routes::voice`（`POST /comp/voice/{session_id}/turn/stream`）经 `resolve_voice()` 到达（语音通道的伴侣回复；`filter_prompt` 为空白**不会**关闭该任务——会回退到内置 directive；任务块缺失时关闭） | live（opt-in） |
| `chat_speech` | `pipeline::speech::run_speech`，由 `routes::speech`（`POST /comp/chat/{session_id}/messages/speech`）经 `resolve_speech()` 到达（把她发过的聊天消息标注成给 TTS 的文本；`filter_prompt` 为空白会回退到内置基础指令；任务块缺失时关闭） | live（opt-in） |
| `world_director` | `pipeline::world::sweeper`，经由 `resolve_world_director()`（后台按 owner 逐一执行的世界状态 director 轮次；任务块缺失/空白、设置了 `WORLD_DISABLED`，或 `WORLD_TICK_SECS=0` 时关闭） | live（opt-in） |
| `world_stories_director` | `pipeline::story::sweeper`，经由 `resolve_world_stories_director()`（按角色执行的故事轮次，有自己的循环，还要求 `world_director` 已配置；任务块缺失/空白、设置了 `WORLD_DISABLED` 或 `WORLD_STORIES_DISABLED`，或 `WORLD_TICK_SECS=0` 时关闭） | live（opt-in） |
| `world_post` | `pipeline::world_post::run`，在 `pipeline::world::sweeper` 的一轮存好之后，经由 `resolve_world_post()`（[小镇的贴文](world-system.zh.md#贴文)由单独一次调用来写；任务块缺失时由导演写；小镇关着的 owner、或设置了 `WORLD_TOWN_DISABLED` 时不调用） | live（opt-in） |
| `world_post_image` | `routes::world_town`，经由 `resolve_world_post_image()`（[贴文配图](world-system.zh.md#贴文配图)的提示词，在客户端第一次请求时合成；有这个任务块时，写贴文的一方才可以给贴文打标记，一轮最多 `max_per_round` 条；任务块缺失时不会有贴文被标记，没有存下提示词的贴文在该路由得到 409。见[下文](#tasksworld_post_image--贴文配图opt-in)） | live（opt-in） |
| `world_comment` | `pipeline::world_town::sweeper`，经由 `resolve_world_comment()`（每小时一次的 world-town 评论轮次，还要求 `world_director` 已配置——贴文只能在它下游产生；任务块缺失/空白、设置了 `WORLD_DISABLED` 或 `WORLD_TOWN_DISABLED`、或 `WORLD_TICK_SECS=0` 时关闭） | live（opt-in） |
| `world_reply` | `pipeline::world_town::sweeper`，经由 `resolve_world_reply()`（对 world-town 帖子上用户评论的去抖/冷却/限额 responder 回复，还要求 `world_director` 已配置；任务块缺失/空白、设置了 `WORLD_DISABLED` 或 `WORLD_TOWN_DISABLED`、或 `WORLD_TICK_SECS=0` 时关闭） | live（opt-in） |
| `embedding` | 启动时的 `EmbeddingRouter::from_config()`（`main.rs`），经由 `ModelConfig::resolve_embedding()`——把 `embed_query`/`embed_document`/`embed_documents` 路由到原生 Voyage、内置 OpenRouter embeddings 端点、或某个 `[providers]` 条目；块缺失 = 原生 Voyage `voyage-4-lite` | live |

只有当引擎确实在某处调用 `model_config.resolve("<name>", ...)` 时，`[tasks.<name>]` 条目才有意义。当前调用点如下：

- `crates/eros-engine-server/src/pipeline/group.rs` → `group_director`，通过 `resolve_group_director()`（群聊导演，opt-in）；`chat_output_filter`，通过 `resolve_output_filter()`，每位发言者各一次
- `crates/eros-engine-server/src/pipeline/handlers.rs` → `chat_companion`
- `crates/eros-engine-server/src/pipeline/post_process.rs` → `affinity_evaluation`、`affinity_summary`；`scene_extraction`，通过 `resolve_scene_secretary()`（场景秘书，opt-in，只在 1:1 聊天回合）；`chat_reaction`，通过 `resolve_reaction()`（她给用户消息按的表情，opt-in，1:1 聊天回合和群聊回合，并且只在这一轮按得上时才解析）；`turn_signal`，通过 `resolve_turn_signal()`（用户消息的标签，opt-in，只在 1:1 聊天回合）
- `crates/eros-engine-server/src/pipeline/stream.rs` → `pde_decision`，通过 `resolve_pde()`（仅当设置了 `filter_prompt`，并且只在要问判官的回合解析）；`pde_scene`，通过 `resolve_scene_director()`（场景主管，opt-in，约会之外的每个 1:1 聊天回合都解析）；`chat_image_prompt_compose`，通过 `resolve_image_prompt_compose()`（出图 prompt 合成器，图片轮次必需，仅在图片轮次按需解析）；`pde_wardrobe`，通过 `build_delegated_image_prompt_for` 里的 `resolve_wardrobe()`（服装管家，opt-in，只为还没有别的来源定穿着的图解析）；`chat_vision`，通过 `resolve_vision()`（视觉预处理阶段，opt-in）；`chat_input_filter`，通过 `resolve_input_filter()`（输入改写，opt-in）；`chat_output_filter`，通过 `resolve_output_filter()`
- `crates/eros-engine-server/src/pipeline/auto_bio.rs` → `auto_bio`（用户小传，opt-in；由它自己的清扫器运行）
- `crates/eros-engine-server/src/pipeline/view_extraction.rs` → `view_extraction`，通过 `resolve_view_extraction()`（观念的抽取，opt-in；入口有三个：post-process、观念清扫器、`backfill-views` 子命令）
- `crates/eros-engine-server/src/routes/voice.rs` → `chat_voice`，通过 `resolve_voice()`
- `crates/eros-engine-server/src/routes/speech.rs` → `chat_speech`，通过 `resolve_speech()`
- `crates/eros-engine-server/src/pipeline/world.rs`、`story.rs`、`world_post.rs`、`world_town.rs` → `world_director`、`world_stories_director`、`world_post`、`world_comment`、`world_reply`（world 各 sweeper，opt-in）
- `crates/eros-engine-server/src/routes/world_town.rs` → `world_post_image`，通过 `resolve_world_post_image()`（贴文配图的提示词，opt-in，只在要合成时才解析）
- `crates/eros-engine-server/src/pipeline/activity.rs` → `activity_judge`，通过 `resolve_activity_judge()`（约会的结算，来自结束路由、一次发送或 `/open`）
- `crates/eros-engine-server/src/pipeline/dreaming/scan.rs` → `dreaming_scan`，通过 `resolve_dreaming_scan()`；`arc_rewrite`，通过 `resolve_arc_rewrite()`（关系扫描和它发起的弧线改写；入口有三个：待扫轮数到 20 时的 post-process、dreaming 清扫器、`backfill-dreaming` 子命令）
- `crates/eros-engine-server/src/pipeline/proactive.rs` → `chat_image_prompt_compose`，通过 `build_delegated_image_prompt_for`（`taking_selfie` 事件的图，events 请求带 `image` 时；审计 `source = event`）
- `crates/eros-engine-server/src/routes/image_edit.rs` → `chat_image_edit_compose`，通过 `resolve_image_edit_compose()`（图片-EDIT 合成器，编辑端点每次请求都会解析；编辑块缺失时回退到 `[tasks.chat_image_prompt_compose]` 的模型链——详见下文）
- `crates/eros-engine-server/src/routes/video_compose.rs` → `chat_video_prompt_compose`，通过 `resolve_video_prompt_compose()`（视频提示词合成器，opt-in，启动路由每接受一个任务解析一次）

`embedding` 不走上面这条通用 `resolve()` 路径——它有自己的解析器
`ModelConfig::resolve_embedding()`，在 `main.rs` 启动时调用一次来构建
`EmbeddingRouter`。见下文“`[tasks.embedding]` — 已激活”。

### `[tasks.chat_voice]` — 语音通道的伴侣回复（opt-in）

支撑 `POST /comp/voice/{session_id}/turn/stream`
（`pipeline::voice::run_voice_turn`，由 `routes::voice` 经 `resolve_voice()`
调用）。任务块缺失时功能关闭。

- `model` —— **必须**是单个固定、非空的 id。与这里其它任务不同，round-robin
  数组、加权表、`tiers` 在 `chat_voice` 上都会拒绝启动（正在进行的通话不支持
  中途换模型）。`fallback` 仍然可用，作为顺序重试的故障切换链。
- `filter_prompt` —— 可选的语音指令覆盖。与 `chat_vision`
  不同，留空或缺省**不会**关闭该功能——会回退到内置指令（简短、口语化，
  不带 markdown/emoji/括号舞台提示）。
- `tts_audio_tags`（bool，默认 `false`）—— 为 `true` 时，生效的指令会邀请
  模型插入行内音频标签（`[laughs]`、`[whispers]` 等），Gemini 系 TTS 模型
  会把它们渲染成语气/动作提示。标签原样透传（流式、落库、重放都不处理）；
  客户端需要把文本喂给能理解这些标签的 TTS 模型。可以和自定义
  `filter_prompt` 叠加——标签说明会追加在其后。
- `recall`（bool，默认 `true`）—— 语音路径上的逐轮只读向量召回。设为
  `false` 会让语音 prompt 永远不带召回块，不管请求里的 `memory_scope` 是
  什么——配置永远优先于请求里的 scope。见
  [memory-layers.zh.md](memory-layers.zh.md#语音轮次)。

调用点：`crates/eros-engine-server/src/pipeline/voice.rs::run_voice_turn`。

### `[tasks.chat_speech]` — 聊天消息的语气标注（opt-in）

支撑 `POST /comp/chat/{session_id}/messages/speech`
（[api-reference.zh.md](api-reference.zh.md#post-compchatsession_idmessagesspeech)；
`pipeline::speech::run_speech`，由 `routes::speech` 经 `resolve_speech()` 调用）。
任务块缺失时功能关闭。每条消息调用一次。

- `model` —— **必须**是单个固定、非空的 id，和 `chat_voice` 一样；round-robin 数组、加权表、`tiers`
  都会拒绝启动。`fallback` 是顺序重试的故障切换链。
- `filter_prompt` —— 可选，覆盖内置的基础指令（把她说过的一句话准备成给 TTS 念的文本；上下文不用回应；
  只回这一句）。留空或缺省回退到内置指令。不论基础指令是哪一份，engine 都会追加模式句（一字不改，或请求带
  `rewrite` 时允许改写）和音频标签说明；标签说明和 `chat_voice` 的 `tts_audio_tags` 列的是同一组标签，
  不管那个键或那个任务块有没有设置都会用上。
- `max_tokens` —— 要给原句加上标签留够空间；太小会让单项带 `truncated` 返回。示例配置用 400。

模型的输出去掉首尾空白后原样返回：不校验标签、不走输出 filter、不逐字比对原句。

调用点：`crates/eros-engine-server/src/pipeline/speech.rs::run_speech`。

### `[tasks.pde_decision]` — opt-in LLM PDE 判断器

判官是 1:1 聊天回合在回复之前的一次模型调用。设置了这个块的 `filter_prompt`，判官就开启。它只回答一个问题，而且只在有问题要问的回合：她接不接受一个动作，或者一个普通回合要不要附一张图。

没有判官 prompt 时，规则和掷骰都没有定下的动作按接受处理，普通回合不附图，因分数而沉默由 `ghost_chance` 决定。

#### 判官被问什么

一个 1:1 回合按这个顺序决定：

1. 她正处在离线类生活事件里时，文字回合被 ghost，除非 [goodwill](affinity-model.zh.md#goodwill) 让这一轮过关（见 [ghost 机制](ghost-mechanics.zh.md#engine-强制的-ghost)）。
2. 用户那一行盖上已读回执（`read_at`）：不管她回不回，消息她看到了。
3. goodwill 低时，文字回合可能得不到回复（见 [ghost 机制](ghost-mechanics.zh.md#因-goodwill-而-ghost)）。
4. ghost 分数达到条件的文字回合，按 `ghost_chance` 掷一次（见下）。
5. 引擎的规则和掷骰先定下这一轮的动作，能定的都在这里定（见[规则或掷骰先定下什么](#判官的上下文)）。
6. 还有没定的，才问判官：

| 这一轮 | 问什么 |
|---|---|
| 带动作，规则和掷骰都没有定下 | 她接受还是拒绝 |
| 不带动作，可以发图，并且没有强制出图 | 她要不要附一张图 |
| 其他 | 不问，不发调用 |

配置了 `[tasks.chat_image_prompt_compose]`，这一轮就可以发图，不管请求带不带 `image` 块，所以每个普通回合都要等判官。这个块决定图交不交付：不带时这一轮只回文字，并标上 [`image_withheld`](api-reference.zh.md#a-withheld-picture)。既不要图也不要这个标记的部署，不配合成器任务就行，普通回合也就不调判官。

**答案**是带两个键的 JSON，只读所问的那个键：

```json
{"action_response": "accept", "picture": null}
{"action_response": null, "picture": {"alone": false, "image_ref": "face", "aspect_ratio": "3:4"}}
```

| 键 | 取值 |
|---|---|
| `action_response` | `"accept"`、`"refuse"` 或 `null` |
| `picture` | `null` 表示不发图，否则是一个对象 |
| `picture.alone` | `true`：只发图，不说话。`false`：先说话，再附图 |
| `picture.image_ref` | `"face"`：新拍一张。`"previous"`：接着她上一张图改 |
| `picture.aspect_ratio` | `"1:1"`、`"3:4"`、`"4:3"`、`"9:16"`、`"16:9"` 或 `null` |

答案里没有情绪、回复方式、穿着、标签和理由，也选不了沉默。

**没有答案时。** 判官没开、调用失败、超时或回答 `null` 时，还没定下的动作按接受处理，不附图。它从不挡住回复。

**载荷**就是[下面的上下文](#判官的上下文)。末尾是所问的问题，二者之一：

```
[本轮问题] 她对上面的 [用户动作] 答应还是拒绝？只回答 action_response，picture 填 null。
[本轮问题] 这一轮她要不要发一张图？只回答 picture，不发就填 null；action_response 填 null。
```

`propose` 和 `break_up` 时，问题之前多一段 `[关系经过]`：这段关系的[弧线](memory-layers.zh.md#关系弧线)和最近三个片段，前提是这一轮的 `memory_scope` 保留关系记忆。判官不读[观念](insights.zh.md)、共享记忆和处境行。

**回复拿到什么。** reply prompt 里没有 `[inner_state]`，也没有回复方式；每轮的掷骰（`[this_turn]`）在每个符合条件的回合都掷。动作的结果以 `[user_action]` 交给回复。每条 1:1 文字回复，不论语气，system prompt 末尾还有两行：

| 行 | 什么时候有 |
|---|---|
| `[亲密度] 当前档位=第 N 档` | 每轮都有，与判官读的是同一行；这一轮的 `affinity_scope` 为空时没有 |
| `[本轮图片] 你这一轮的话后面会附上一张你的照片` | 只在她的话后面跟图时有，动作被接受而出的图也算 |

没有图的回合不提图。群聊席位、语音、`/open` 和事件消息都没有这两行。[风格](#风格)可以引用它们；在提示词里，风格排在它们前面。

**她的穿着。** 判官不写穿着。没配[服装管家](#taskspde_wardrobe--服装管家opt-in)时，1:1 回合上她穿什么只看请求的 `outfit` 和引擎自己写的那几种情况，其余时候 composer 的 `[此刻穿着]` 是 `（无）`。群聊回合照用[群聊导演](group-chat.zh.md#导演)的 `clothing`。

**标签。** 用户的消息属于哪一种，由回复之后的 [`[tasks.turn_signal]`](#tasksturn_signal--用户消息的标签opt-in) 给出。

#### 字段

`model`、`fallback`、`retry_depth`（默认 `1`）、`temperature`、`max_tokens`、采样参数和 `filter_prompt` 与其他任务相同。其余的：

- **`mode`** 只有一个值 `"decisions"`，也是默认值，可以不写；其他值（包括 `"legacy"`）会让配置解析失败（见[迁移说明](migrating/v3-4-legacy-judge-removed.md)）。
- **`timeout_secs`**（默认 `15`）是一次尝试的时限，从发起调用到读完为止共用一个截止时间。超时的尝试算失败，调用转向链上的下一个模型。判官的最坏耗时是 `timeout_secs × (1 + retry_depth)`；它加上回复的耗时若超过 `CHAT_QUEUE_GEN_TIMEOUT_SECS`（默认 300），这一轮会以 `generation_timeout` 结束，而不是走回退。见[时限](#时限)。
- **推理。** 判官始终以流式调用。判官的模型返回什么推理就转发什么：推理以 `reasoning` 帧进入 1:1 流，并保存在审计行上，所以默认就会推理的模型不需要任何规则也会发帧。用 body 规则可以打开推理：

  ```toml
  [[providers.openrouter.body]]
  tasks  = ["pde_decision"]
  params = { reasoning = { effort = "low" } }
  ```

  `reasoning = { enabled = false }` 或 `{ exclude = true }`（非 OpenRouter 端点用供应商对应的参数）可以关闭推理。帧在回复之前发出（见 [api-reference.zh.md](api-reference.zh.md)）。推理 token 计入该任务的 `max_tokens`，所以要和 `timeout_secs` 一起调高。回复要等判官，所以在问它的回合上，首个 token 的延迟会增加它思考所花的时间。

**`structured_output` 字段**（bool，默认 `true`）：判断器调用会带
`response_format` JSON-schema 约束。如果你的供应商或模型不接受这个参数（有些会
直接返 HTTP 400），把 `structured_output = false` 关掉——引擎会退回到只在 prompt
里要求 JSON，解析方式不变。`[tasks.group_director]`、`[tasks.world_director]`、
`[tasks.world_stories_director]`、`[tasks.world_post]`、`[tasks.world_comment]` 也有这个字段，默认值
相同。

**`ghosting` 字段**（bool，默认 `true`）：面向下游产品的安全开关。设置 `ghosting = false` 后不会有任何 ghost，companion 永不沉默。适用于不希望出现静默轮次的产品。开关关闭时，离线类生活事件（`away_from_phone`、`busy`、`in_battle`、`napping`、两个聚会、`having_sex`，以及女性角色的 `out_shopping`）也永远不会被抽到，已经在进行的一段（包括存量的分开）也不再让轮次沉默（见 [ghost-mechanics.zh.md](ghost-mechanics.zh.md#engine-强制的-ghost)），也没有轮次会因 [goodwill](affinity-model.zh.md#goodwill) 被 ghost（见 [ghost-mechanics.zh.md](ghost-mechanics.zh.md#因-goodwill-而-ghost)）。

**`ghost_chance` 字段**（数字，默认 `0.0`，`[0.0, 1.0]`，超出拒绝启动）：因分数而沉默的概率。下面几条都成立时才掷：

- 这一轮不带用户动作，没有 `image.force = true`，也不在[约会](activities.zh.md)里；
- `ghosting` 开着；
- 她不欠用户一个回应，goodwill 也没有刚让这一轮越过离线 ghost；
- [分数](ghost-mechanics.zh.md#評分公式)在各层保护之后仍判为 ghost：超过 0.65，这个 session 里 ghost 过之后要超过 0.85；这一轮之前用户的消息不足十条时、已经连续两次之后、上一次 ghost 之后一小时之内，都不会。

`0.0` 时引擎从不因分数沉默；`1.0` 时只要符合条件就沉默。新关系只要这一轮之前已有用户的十条消息就符合条件，也就是从用户的第十一条消息起：`intrigue` 为 0，加上静息的耐心，分数约为 0.70，直到两者之一升上去。

#### 判官的审计

行写进 `companion_decision_events`，fire-and-forget。

| 这一轮 | `status` | `payload` |
|---|---|---|
| 问了判官 | 调用的结局：`ok`、`empty`、`parse_error`、`upstream_error`、`gateway_error` | `{action_response, picture, nudges, reasoning}`；解析不出来时是返回的原文 |
| 没问判官，或没有判官 | `not_asked`，没有 `generation_id` | `{"nudges": …}` |

每个越过离线 ghost 和 goodwill ghost 的 1:1 回合都写一行，有没有判官 prompt 都一样。分数掷骰没让她回的回合，是一行 `not_asked`，动作为 `ghost`。`proposed_action` 为 `NULL`。

`inputs`（JSONB）冻结这一轮由引擎计算的状态：亲密度档位、耐心档位、`relationship_status` 与 `cold_war`、bond/chemistry 与六个原始轴，`[需求]` 行背后她的状态，即四项需求和六种情绪的档位（没有时为 `null`），这段关系的 `goodwill`，goodwill 掷骰作用于这一轮时另有 `goodwill_roll`（见 [goodwill](affinity-model.zh.md#goodwill)），以及带动作的回合上用户的 `fame`（见 [fame](affinity-model.zh.md#fame)）；这三者判官都看不到。为沉默掷过骰的回合另有 `ghost_chance` 和 `ghost_roll`（`ghost` 或 `reply`）。

一个动作由谁定下，记在用户那一行的 `metadata.action.decided_by`，在 `response` 旁边：`rule`、`period_roll`、`habit_roll`、`taste_roll`、`goodwill_roll`、`judge` 或 `default`，按这个顺序取第一个成立的。任何响应里都没有它。

#### 判官的上下文

user 载荷由下面这些行按这个顺序拼成。`propose` 和 `break_up` 之后还可能接一段 `[关系经过]`，载荷最后以 `[本轮问题]` 收尾（见[上文](#判官被问什么)）。没有内容的行不出现，表里另有说明的除外。

| 行 | 内容 |
|---|---|
| `[角色人格]` | 她的名字、性别、年龄和 MBTI，再是说话风格、口头禅和打赏人格 |
| `[你的物品]`、`[你的衣柜]` | 她的物品和衣物 |
| `[最近对话]` | 用户这条消息之前八行的对话记录；为空时为 `（无）` |
| `[亲密度]` | `当前档位=第 N 档`。每轮都有 |
| `[耐心]` | `当前档位=高/中/低`。每轮都有 |
| `[关系]` | 有可说时是这一对的[关系状态](affinity-model.zh.md#关系状态)：`[关系] 状态=已订婚；冷战中=否`。状态为 `none` 时，冷战期间是 `[关系] 冷战中=是`，否则不出现 |
| `[信号]` | 消息数、距上一条消息的小时数、连续 ghost 次数、距上一次 ghost 的小时数。每轮都有 |
| `[图片能力]`、`[近期图片]` | 这一轮能不能发图，最近发过几张（见下）。每轮都有 |
| `[需求]` | 她的需求和情绪（见下）。每轮都有 |
| `[近期事件]` | 她正在进行的事件（见下） |
| `[身体状态]` | 被接受的 give 在她身上还剩什么作用（见下） |
| `[用户动作]` | 用户的动作（见下） |
| `[指定穿着]` | 请求指定的穿着 |
| `[用户最新消息]` | 用户的消息 |

关系只以这些档位交给判官，从不给原始好感度数字。

**图片能力上下文行。** 上下文每轮必带一行——`[tasks.chat_image_prompt_compose]` 已配置时（不管请求带不带 `image` 块）为 `[图片能力] 本轮可发图=是`，否则为 `[图片能力] 本轮可发图=否`。若下游 overlay 引用了这个 token，请逐字保留 `[图片能力] 本轮可发图=是/否`。

只要还有被接受的 give 在起作用（被接受的 `smoke_together`、`smoke_weed_together`、`drink_together` 或 `hotpot_together` 算作给了 1 份 `cigarette`、`herb`、`alcohol` 或 `cuisine`，`treat_meal`、`ask_treat_meal`、`cook_together`、`bbq_together` 或 `seafood_together` 算作 1 份 `cuisine`，`treat_milk_tea` 或 `ask_treat_milk_tea` 算作 1 份 `milk_tea`），引擎还会在 `[用户动作]` 之前加一行 `[身体状态]`，写明角色身上带着的余效（例如 `[身体状态] 3 杯「威士忌」，微醺，还在往上走`；见[接口参考](api-reference.zh.md#post-compchatsession_idmessagestream)）；没有时这一行不出现。

**一个回答意味着什么。** 对动作的回答都是 `accept` 或 `refuse`。被拒时，不论由谁定下，回复里 `[user_action]` 的结尾都是 `用你自己的话回应：怎么说随你的性子，吊着对方、含糊带过都行，但别说成你同意了。`：她可以含糊、可以吊着，只是不说成答应。`bluff`、`threaten`、`trick` 被拒，以及所有被接受的动作，结尾都是 `用你自己的话回应。`。拒绝会让该动作对应的亲密度线降一档（两条线都对应的动作两条都降，见 [affinity-model.zh.md](affinity-model.zh.md#被拒绝的动作)），`tip`、社交动作、`date`、`propose`、`break_up`、角色的世界排除掉的一起做的动作、只因她在交通工具上、或因守在前景的 `temp_work` 而被拒的一起做的动作，以及因她的经期被拒的一起做的动作除外（见 [affinity-model.zh.md](affinity-model.zh.md)）。`bluff`、`threaten`、`trick` 的回答表示她有没有中招，`challenge`、`bet`、`play_mahjong`、`play_poker`、`challenge_cooking` 的回答表示她接不接，`break_up` 的回答表示她同不同意分手，`[用户动作]` 一行会写明两种回答各自的意思，例如 `[用户动作] 对方威胁你（accept：你被吓到了；refuse：你没吃这一套）`、`[用户动作] 对方向你发起挑战（accept：你应战了；refuse：你没应战）`、`[用户动作] 对方想和你打麻将（accept：你答应打麻将；refuse：你没答应）` 或 `[用户动作] 对方向你提出分手（accept：你同意分手；refuse：你不同意分手）`。被接受的 `propose` 或 `break_up` 会挪动关系状态（见 [affinity-model.zh.md](affinity-model.zh.md#迁移)），被接受的 `break_up` 还让 chemistry 落进第 −1 档（见[分手的代价](affinity-model.zh.md#分手的代价)）。

**规则或掷骰先定下什么。** 引擎的规则和掷骰都排在判官之前，它们的结果就是生效的回应。顺序是：排除动作的各条规则、经期掷骰、give 时的嗜好掷骰、喜好掷骰、goodwill 掷骰。下一段逐条说明，只有两样不在其中：她在[交通工具](life-events-needs.zh.md#交通工具)上时，或有背景在进行而她的前景是 `temp_work` 时（见[中景](life-events-needs.zh.md#中景)），除 `sex_together` 和 `custom_together` 外，一起做的动作一律拒绝，不付任何代价，除非别的规则已先拒绝了它；前面都没有定下的动作，除 `propose` 和 `break_up` 外，还要掷一次 [goodwill](affinity-model.zh.md#goodwill-改变什么)，可能接受，也可能拒绝。所以下一段说交给判官的动作，除这两个外，都先掷这一次。由其中任何一样定下的动作不再问判官，所以判官读到的 `[用户动作]` 一行上没有结果。下一段引用的那些行尾，写在[场景主管](#taskspde_scene--场景主管opt-in)读到的同一行上。

**give 时掷的那一次。** 一轮的 `give` 是 `cigarette`、`alcohol`、`herb`、`coffee`、`cuisine`、`dessert`、`ice_treat` 或 `milk_tea`，而角色对应的 `art_metadata` 键（`smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`ice`、`milk_tea`）为 `false` 时，或者 `give` 是 `food`、`cuisine`、`dessert` 或 `ice_treat` 而她的 `art_metadata.diet` 为 `true` 时，引擎在判官运行之前掷一次。三次里有一次什么都不变。其余情况 `[用户动作]` 一行末尾加上 `，这次你不会收下`（例如 `[用户动作] 对方递给你 1 支烟，这次你不会收下`），生效的回应是 `refuse`，有没有判官 prompt 都一样。这一行只陈述结果，不给理由。习惯键为 `true` 或不写时从不掷，`diet` 为 `false` 或不写时也不掷。`smoke_together`、`smoke_weed_together` 或 `drink_together` 按一次给 1 份 `cigarette`、`herb` 或 `alcohol` 的 give 来掷，`treat_meal`、`ask_treat_meal`、`bbq_together` 或 `seafood_together` 按给 1 份 `cuisine`、`treat_milk_tea` 或 `ask_treat_milk_tea` 按给 1 份 `milk_tea` 来掷，`hotpot_together` 在 `hotpot` 为 `false`、`diet` 为 `true` 或 `fear_heat` 为 `true` 时掷，`cook_together` 在 `cooking` 为 `false` 或 `diet` 为 `true` 时掷，`ask_treat_meal` 和 `ask_treat_milk_tea` 在 `loves_money` 为 `true` 时也掷，几条成立都只掷一次，拒绝时这一行末尾是 `，这次你不会答应`，例如 `[用户动作] 对方想和你一起去抽根烟，这次你不会答应`。这一轮 `affinity_scope` 性向不相容（chemistry 到第 5 档的一对读作相容，下面每一条因 scope 而拒的规则也一样）的 `strip` 也这样处理，只是不掷：这一行末尾加上 `，这次你不会让对方这样做`，生效的回应是 `refuse`。同一条件下的 `sex_together`（除非带 `ignore_orientation: true`）、同一条件下的 `french_kiss`、`tease`、`lick`、`touch` 或 `ask_massage`（带[激情属性](life-events-needs.zh.md#激情属性)的动作）、同一条件下的 `body_wash_together` 或 `hot_tub_together`，以及机器角色（`art_metadata.species` 为 `"robot"` 或 `"android"`）收到的 `toilet_together`，也一样，这一行末尾是 `，这次你不会答应`，例如 `[用户动作] 对方想和你上床，这次你不会答应`；其余一起做的动作都不因这一对的 scope 被拒，天然组的其他动作（淋浴、泡澡、裸体自由潜水、裸体骑马、裸体做瑜伽、裸体爬山、裸体泡温泉、裸舞、脱了衣服互相按摩、裸身捕鱼）也一样。写明了做什么的 `sex_together` 读作 `[用户动作] 对方想和你上床：「{name}」`；不戴套的（`protection: false`）读作 `[用户动作] 对方想和你上床，不戴套`，写明了做什么时是 `对方想和你上床，不戴套：「{name}」`。写入的事件不属于角色那个世界的一起做的动作也一样：世界（`art_metadata.setting`）里没有对应事件的角色收到的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together` 或 `buy_car_together`（见[她的世界](life-events-needs.zh.md#她的世界)），末尾相同（`[用户动作] 对方想和你一起去战斗，这次你不会答应`、`[用户动作] 对方想和你一起骑单车，这次你不会答应`），没有厕所的 `no_toilets` 里的 `toilet_together` 也一样（见[世界规则](life-events-needs.zh.md#世界规则)），这样的拒绝哪条线都不降。世界里不存在的东西也以同样的方式被拒，不付任何代价：`no_firearms` 里递来的 `gun`、`atlantis` 里递来的 `knife` 或 `gun`（`[用户动作] 对方递给你 1 把防身的枪，这次你不会收下`），以及 `no_underwear`、`no_outerwear`、`leaf_clothes` 不让穿的款式的 `ask_wear`（`[用户动作] 对方想让你换上女仆装（accept：换上；refuse：不换），这次你不会答应`）。她的经期里（见[她的周期](life-events-needs.zh.md#她的周期)），上述规则没有拒掉的、戴套的 `sex_together`，以及在水里做的一起做的动作（`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`hot_spring_together`、`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`hot_spring_naked_together`），也一样，由掷骰决定，三次里有两次，末尾相同（`[用户动作] 对方想和你一起游泳，这次你不会答应`）；这样的拒绝同样哪条线都不降，其余那一次照常交给判官。genome 实例上状态不是 `dating`、`fwb` 或 `situationship` 时的 `propose`（BYOC 实例上的 `propose` 照常交给判官），状态不可分手时的 `break_up`，以及 BYOC 实例上的任何 `break_up`（见 [affinity-model.zh.md](affinity-model.zh.md#迁移)）也一样：这一行末尾加上 `，这次你不会答应`，例如 `[用户动作] 对方向你求婚，这次你不会答应`，这样的拒绝哪条线都不降，也不挪动状态。[门槛](activities.zh.md#门槛)不通过的 `date`（bond 不到第 2 档的 `mid` 约会，或她离线、正在另一场约会里、有背景在进行而前景是 `temp_work` 时的任何约会）同样如此：这一行末尾加上 `，这次你不会答应`，例如 `[用户动作] 对方邀请你去约会：地点「海边」，安排「看海」，大约 4 小时，这次你不会答应`。性向不相容的一对发来的 `ask_strip` 也一样，和 `strip` 相同，这一行以 `，这次你不会答应` 结尾；规则放行的 `ask_strip` 会写明在这一对的 chemistry 档位上答应意味着什么，例如 `[用户动作] 对方想让你把衣服脱了（accept：脱到只剩内衣；refuse：不脱）`（见[请她自己脱](life-events-needs.zh.md#请她自己脱)）。这样的一对发来的 `lingerie` 或 `sexy_pajamas` 的 `ask_wear` 也一样，没有办法越过，这一行以 `，这次你不会答应` 结尾；每个 `ask_wear` 都会写明答应意味着什么，例如 `[用户动作] 对方想让你换上女仆装（accept：换上；refuse：不换）`，`topless` 是 `（accept：上身脱光，下身不动；refuse：不脱）`，`leaf` 是 `对方想让你只用几片树叶遮住身体（accept：只用几片树叶遮着；refuse：不换）`，`foam` 是 `对方想让你只用泡沫遮住身体（accept：只用泡沫遮着；refuse：不换）`（见[请她换衣服](life-events-needs.zh.md#请她换衣服)）。最后，以上规则都没有拒绝时，还有喜好掷骰：动作归角色的 `art_metadata.dance`、`naturism`、`risky`、`bet`、`underwear`、`fighting`、`camping`、`sea_activities`、`water` 或 `jewelry` 键管时（一支舞；天然组的一起做的动作或 `towel`、`leaves`、`leaf`、`foam`、`naked_apron` 的 `ask_wear`；`underwear` 的 `ask_wear`：它读 `underwear`，`underwear` 为 `"neutral"` 时读 `naturism`；`lingerie` 的 `ask_wear`：`underwear` 不是 `"neutral"` 时读它；刺激组的一起做的动作或 `topless` 的 `ask_wear`；`bet`：它读 `bet`，`bet` 为 `"neutral"` 时读 `risky`；`play_mahjong` 或 `play_poker`：它读 `bet`，`bet` 为 `"neutral"` 时什么都不读；`fight_together` 或 `spar_together`：它读 `fighting`，`fighting` 为 `"neutral"` 时读 `risky`；`camp_together`：它读 `camping`；`surf_together`、`windsurf_together` 或 `scuba_dive_together`：它读 `sea_activities`，`sea_activities` 为 `"neutral"` 时读 `risky`；`swim_together`：`water` 不是 `"neutral"` 时读它；递来的 `jewelry`、`necklace` 或 `gem`，以及 `necklace` 或 `earrings` 的 `ask_wear_accessory`：`jewelry` 不是 `"neutral"` 时读它），掷一次。`loves_money: true` 把 `tip` 和递来的贵重物品读作 `"love"`，其中 `jewelry`、`necklace` 和 `gem` 只在 `jewelry` 为 `"neutral"` 时；`fear_cold: true` 让滑雪的取值降一级，`fear_heat: true` 让裸体泡温泉的取值降一级，并把蒸桑拿、泡温泉和晒日光浴读作 `"dislike"`；不管谁管，一个动作只掷一次。键为 `"dislike"` 时三次里有两次拒绝，这一行以 `，这次你不会答应` 结尾；键为 `"love"` 时三次里有两次接受，这一行以 `，这次你会答应` 结尾（例如 `[用户动作] 对方想和你一起跳探戈，这次你会答应`），生效的回应是 `accept`。其余那一次，以及键为 `"neutral"` 或不写时，照常由判官决定（见[她爱什么、不爱什么](life-events-needs.zh.md#她爱什么不爱什么)）。不戴套的 `sex_together` 也掷这一次，用的是 `risky` 和 `is_virgin` 合成的一个取值（`love` 加 `is_virgin: true` 是 neutral；没有 `love` 的 `is_virgin: true` 是 dislike），结尾相同，例如 `[用户动作] 对方想和你上床，不戴套，这次你会答应`（见[激情组](life-events-needs.zh.md#激情组)）。带舞风的舞读作 `[用户动作] 对方想和你一起跳探戈`；自定义的舞把用户起的名字放进引号，`对方想和你一起跳「竹竿舞」`。判官的 `[角色人格]` 块不列这些键。见 [life-events-needs.zh.md](life-events-needs.zh.md#角色设置)。

**需求上下文行。** 每个有判官的回合，上下文里都有一行 `[需求]`，位于 `[身体状态]` 之前：这一轮开始时、这条消息之前她的状态，由引擎给出。判官只读，不评。三项需求每次都在，各为 低、中 或 高：`[需求] 社交欲=低 情感需求=高 外出=中`（`social`、`emotional`、`outing`）。只有 `indulgence` 为 `high` 时才接上 ` 享受=高`，没有它就读作“不高”。后面再列每一种处在 `mid` 或 `high` 的情绪，写作 中 或 高，顺序是 焦虑（`anxiety`）、低落（`dejection`）、烦躁（`irritability`）、害怕（`fear`）、兴奋（`elation`）、玩心（`play`）；处在 `low` 的情绪不列：`[需求] 社交欲=高 情感需求=中 外出=中 享受=高 焦虑=中 低落=高 害怕=中 兴奋=高 玩心=中`。还没有为她存下状态时，这一行是 `[需求] 尚未判定`。参考 prompt 里告诉了判官怎么读这一行。这份状态是什么、回复从中取什么，见[她的需求和情绪](#她的需求和情绪)。

**事件上下文行。** 通过 [events 路由](api-reference.zh.md#post-v2compsessionsession_idevents)抽到的事件进行期间，判官上下文带一行 `[近期事件]`，位于 `[需求]` 之后、`[身体状态]` 之前。先列背景，再列她的经期或月经推迟（见[她的周期](life-events-needs.zh.md#她的周期)），最后列插曲，用 `；` 连接：`[近期事件] 长途旅游（2 天前开始，约 3 天后结束）；在看书（不到 1 小时前开始，约 2 小时后结束）`。不满 1 小时写作 `不到 1 小时`，不满 48 小时取整小时，满 48 小时取整天。一段离线类事件（`away_from_phone`、`busy`、`in_battle`、`napping`、`bros_gathering`、`sis_gathering`、`having_sex`，以及女性角色的 `out_shopping`）结束之后，在被它 ghost 过消息的会话里、角色在那里写出一条带文字的消息之前，这一行末尾会多出 `{label}（{span}前结束，期间对方的消息你没有回）`。存量的分开（`taking_space`，来自已退役的提出分开）结束之后，在那次选择所在的 session 里、角色在那里写出一条带文字的消息之前，这一行末尾会多出：用户在分开期间发过消息时是 `说好暂时分开（{span}前结束，期间对方的消息你没有回）`，用户守约时是 `说好暂时分开（{span}前结束，对方等到了约定之后）`；回复里 `- 刚才：` 的文字也按同样的方式分两种（见下表 `taking_space` 的两行）。一场虚惊（`period_scare`、`pregnancy_scare`）结束之后，在讲出它的那个会话里、角色在那里写出一条带文字的消息之前，这一行末尾会多出 `{label}（{span}前结束，结果是虚惊一场）`。两者同时存在时，离线类那一项在前。一场[约会](activities.zh.md#回到主聊天)之后，在发出邀约的那个会话里、角色在那里写出一条带文字的消息之前，这一行末尾会多出 `和对方约会（{span}前结束）`，排在上面各项之后。`{label}` 与 `{text}` 按种类列在下面的表里。文字聊天回合的回复在 `[now]` 块里带 `- 正在经历：…`（背景、她的周期和插曲），在这样一段或一场虚惊之后还带一行 `- 刚才：{text}`，有没有 LLM 判官都一样；`/open` 开场白和事件消息带同样的行。两者同时存在时，两段文字共用这一行，离线类在前，用 `；` 连接：`- 刚才：小睡了一会儿，对方那时发来的消息你现在才看到；以为月经没来，后来来了，是虚惊一场`。没有可说的内容时这些行不出现。约会自己的回合上，`- 正在经历：` 把约会当作插曲来读（`和对方约会（约 3 小时后结束）`），后面再跟一行 `- 约会：地点「{place}」；安排「{content}」`。事件在开始的那一刻按种类挪动一次她的需求和情绪：`want_to_go_out` 抬高 `outing`，`want_quarrel` 抬高 `irritability`，聚会压低 `social`，多数种类什么都不动（见 [life-events-needs.zh.md](life-events-needs.zh.md#需求)）。[一起做的动作的冷却期](life-events-needs.zh.md#一起做的动作的冷却期)不算进行中的事件：这一行和 `正在经历` 都不提它，只有开始它的那一轮的 `正在经历` 例外。判官读这一行来做它要做的判断，不评任何档位。

| 种类 | `{label}` | `{text}` |
|---|---|---|
| `away_from_phone` | `没看手机` | `有段时间没看手机，对方那时发来的消息你现在才看到` |
| `busy` | `正在忙` | `一直在忙，对方那时发来的消息你现在才看到` |
| `in_battle` | `在打一场硬仗` | `在打一场硬仗，对方那时发来的消息你现在才看到` |
| `napping` | `小睡` | `小睡了一会儿，对方那时发来的消息你现在才看到` |
| `out_shopping`（女性角色） | `在逛街` | `在逛街，对方那时发来的消息你现在才看到` |
| `bros_gathering` | `兄弟聚会` | `去了兄弟聚会，对方那时发来的消息你现在才看到` |
| `sis_gathering` | `姐妹聚会` | `去了姐妹聚会，对方那时发来的消息你现在才看到` |
| `having_sex` | `在做爱` | `在做爱，对方那时发来的消息你现在才看到` |
| `taken_away` | `被带走了` | `被带走关了一阵，对方那时发来的消息你现在才看到` |
| `taking_space`（用户在分开期间发过消息） | `说好暂时分开` | `你们之前说好分开一阵，现在时间到了；对方那时发来的消息你现在才看到` |
| `taking_space`（用户守约） | `说好暂时分开` | `你们之前说好分开一阵，现在时间到了，你们重新开始联系` |
| `period_scare` | `月经没来` | `以为月经没来，后来来了，是虚惊一场` |
| `pregnancy_scare` | `验出怀孕` | `验出两条杠，后来复查是虚惊一场` |
| `on_a_date`（约会之后，在发出邀约的那个会话里） | `和对方约会` | `你们刚约会回来（{place}，{content}）` |

没有事后文字的种类不在上表里：`看中了一个包`（`saw_bag`）、`看中了一件衣服`（`saw_clothes`），以及 `为分开的事闹得不愉快`（`fell_out`，已退役的提出分开带来的那场一小时的不愉快，只出现在存量数据里）。持续期间，它们的标签照常出现在 `[近期事件]` 和 `- 正在经历：` 两行里。

**新增种类和生活选择的舞台提示。** 和每一条事件消息一样，它们是生成请求里最后一条 `user` 消息，由 engine 持有，不落库。`{p}` 是角色的 `tip_personality`（去掉首尾空白），档位指 session 的亲密度档。两个聚会从不讲出来，没有提示。更早那些种类的提示写在 [life-events-needs.zh.md](life-events-needs.zh.md#她怎么讲出来)、[离线类](life-events-needs.zh.md#离线类)和[虚惊](life-events-needs.zh.md#虚惊)里；下表只覆盖新增种类和生活选择。

| 她讲什么 | 何时 | 提示 |
|---|---|---|
| `saw_bag` | 档 1 | `（你在逛街，随手看到一个挺好看的包。）` |
| `saw_bag` | 档 2 及以上，没有 `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。）` |
| `saw_bag` | 档 2 及以上，有 `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。代入你「{p}」的打赏人格，把这份心动告诉对方。）` |
| `saw_clothes` | 档 1 | `（你在逛街，随手看到一件挺好看的衣服。）` |
| `saw_clothes` | 档 2 及以上，没有 `tip_personality` | `（你在逛街，看到一件特别喜欢的衣服，很想要。）` |
| `saw_clothes` | 档 2 及以上，有 `tip_personality` | `（你在逛街，看到一件特别喜欢的衣服，很想要。代入你「{p}」的打赏人格，把这份心动告诉对方。）` |
| `out_shopping` | 女性角色，档 2 及以上（档 2 以下不讲） | `（你接下来要出门逛街，这段时间顾不上看手机。）` |
| `out_shopping` | 其他角色 | `（你正在外面逛街。）` |
| 她说冷战了 | 耐心连续触发了[冷战](life-events-needs.zh.md#冷战) | `（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）` |
| 她告白 | `confess` 触发条件满足 | `（你发现自己喜欢上对方了。你决定郑重地向对方告白，问对方愿不愿意和你在一起，希望对方给你一个答复。）` |
| 她对“好”的回应（`confess`） | 用户接受 | `（对方答应了你的告白。）` |
| 她对“不”的回应（`confess`） | 用户拒绝 | `（对方拒绝了你的告白，你心里很难受。）` |
| 她提出结成伙伴 | `partner_up` 触发条件满足 | `（你越来越觉得对方是值得托付的人。你决定郑重地提出和对方结成伙伴，希望对方给你一个答复。）` |
| 她对“好”的回应（`partner_up`） | 用户接受 | `（对方答应了和你结成伙伴。）` |
| 她对“不”的回应（`partner_up`） | 用户拒绝 | `（对方没有答应和你结成伙伴，你有点失落。）` |
| 她提出分手 | `break_up` 触发条件满足 | `（这段冷战让你心灰意冷。你决定郑重地向对方提出分手，希望对方给你一个答复。）` |
| 她对“好”的回应（`break_up`） | 用户接受 | `（对方同意了分手。）` |
| 她对“不”的回应（`break_up`） | 用户拒绝 | `（对方不同意分手，你们还在冷战。）` |
| 她提出上床 | `sleep_together` 触发条件满足 | `（你们最近越来越亲密，你很想和对方更进一步。你决定主动开口，问对方愿不愿意和你上床，希望对方给你一个答复。）` |
| 她对“好”的回应（`sleep_together`） | 用户接受 | `（对方答应了你的邀请。）` |
| 她对“好”的回应（`sleep_together`） | 同上，在[她的排卵日](life-events-needs.zh.md#她的排卵日)里 | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |
| 她对“不”的回应（`sleep_together`） | 用户拒绝 | `（对方拒绝了你的邀请，你有点失落。）` |
| 她对“好”的回应（`sleep_together`） | 用户接受了[不戴套的请求](life-events-needs.zh.md#她不戴套的请求) | `（对方答应了你的邀请，你们这次不戴套。）` |
| 她对“好”的回应（`sleep_together`） | 同上，在她的排卵日里 | `（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）` |
| 她对“好”的回应（`sleep_together`） | 同上，她的世界里有 `no_contraception`，哪一天都一样 | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |
| 她为了[出气](life-events-needs.zh.md#出气)提出上床 | 出气的检查通过，或这个请求代替了 `sudden_desire` | `（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）` |
| 她对“好”的回应（出气的 `sleep_together`） | 用户接受 | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）` |
| 她对“好”的回应（出气的 `sleep_together`） | 同上，她的世界里有 `no_contraception` | `（对方答应了。你火气还没消，你们现在就上床。）` |
| 她对“好”的回应（出气的 `sleep_together`） | 用户在她的排卵日里接受 | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）` |
| 她对“好”的回应（出气的 `sleep_together`） | 同上，她的世界里有 `no_contraception` | `（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）` |
| 她对“不”的回应（出气的 `sleep_together`） | 用户拒绝 | `（对方没有答应，你的火气还没消。）` |
| 她提出一起躺下睡觉 | `fall_asleep_together` 触发条件满足 | `（你们最近越来越亲近，你很想今晚和对方睡在一起，只是躺在一起睡觉。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）` |
| 她对“好”的回应（`fall_asleep_together`） | 用户接受 | `（对方答应了，你们现在一起躺下睡觉。）` |
| 她对“不”的回应（`fall_asleep_together`） | 用户拒绝 | `（对方拒绝了你的邀请，你有点失落。）` |
| 她求婚 | `propose` 触发条件满足 | `（你越来越确定想和对方共度一生。你决定郑重地向对方求婚，希望对方给你一个答复。）` |
| 她对“好”的回应（`propose`） | 用户接受 | `（对方答应了你的求婚。）` |
| 她对“不”的回应（`propose`） | 用户拒绝 | `（对方拒绝了你的求婚，你心里很难受。）` |
| 她提议旅行 | `travel_together` 触发条件满足 | `（你们最近相处得很舒服，你很想和对方一起出去走走。你决定主动开口，提议一起去旅行，希望对方给你一个答复。）` |
| 她对“好”的回应（`travel_together`） | 用户接受 | `（对方答应了和你一起去旅行，你们接下来要一起玩 {span}。）`，`{span}` 是这趟旅行的时长 |
| 她对“不”的回应（`travel_together`） | 用户拒绝 | `（对方没有答应和你一起去旅行，你有点失落。）` |
| 她提出一起洗澡 | `bathe_together` 触发条件满足 | `（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）` |
| 她对“好”的回应（`bathe_together`） | 用户接受，落成泡澡 | `（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）` |
| 她对“好”的回应（`bathe_together`） | 用户接受，落成淋浴 | `（对方答应了和你一起洗澡，你们现在一起站在花洒下。）` |
| 她对“不”的回应（`bathe_together`） | 用户拒绝 | `（对方没有答应和你一起洗澡，你有点失落。）` |
| 她提议洗泡泡浴 | 她的请求开始的淋浴期间，`body_wash_together` 触发条件满足 | `（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）` |
| 她对“好”的回应（`body_wash_together`） | 用户接受 | `（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）` |
| 她对“不”的回应（`body_wash_together`） | 用户拒绝时她还在 `showering_together` 里 | `（对方没有答应，你们继续一起淋浴。）` |
| 她提议泡按摩浴缸 | 她的请求开始的泡澡期间，`hot_tub_together` 触发条件满足 | `（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）` |
| 她对“好”的回应（`hot_tub_together`） | 用户接受 | `（对方答应了，你们现在一起泡在按摩浴缸的水流里。）` |
| 她对“不”的回应（`hot_tub_together`） | 用户拒绝时她还在 `bathing_together` 里 | `（对方没有答应，你们继续一起泡澡。）` |
| 她对迟来的“不”的回应（两种都是） | 用户拒绝时，那次淋浴或泡澡已经不是她在做的事 | `（对方没有答应。）` |
| 她约用户一起吃饭 | `eat_together` 触发条件满足 | `（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）` |
| 她对“好”的回应（`eat_together`） | 用户接受 | `（对方答应了和你一起吃饭，你们现在坐下来一起吃。）` |
| 她对“不”的回应（`eat_together`） | 用户拒绝 | `（对方没有答应和你一起吃饭，你有点失落。）` |
| 她约用户一起吃正式大餐 | `formal_dinner` 触发条件满足 | `（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）` |
| 她对“好”的回应（`formal_dinner`） | 用户接受 | `（对方答应了和你一起吃正式大餐，你们现在已经入座。）` |
| 她对“不”的回应（`formal_dinner`） | 用户拒绝 | `（对方没有答应和你一起吃正式大餐，你有点失落。）` |
| 她请用户保释她 | `bail_out` 触发条件满足（见[被捕](life-events-needs.zh.md#被捕)） | `（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）` |
| 她对“好”的回应（`bail_out`） | 用户接受 | `（对方答应保释你，你被放出来了。）` |
| 她对“不”的回应（`bail_out`） | 用户拒绝 | `（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）` |

**近期图片上下文行。** 判断器上下文里同样恒定带一行
`[近期图片] 最近8条消息内已发图=<n> 张；上一条 AI 消息是图片=<是/否>（以本行计数为准，对话记录里的图片标记仅供参考）`。
该数量由引擎按已落库的消息行统计，判断器无需自行去对话记录里清点图片标记；括号
里那句要求模型以本行为准。统计窗口是最近 **8 行**，不是 8 轮。
[没有交付的图](api-reference.zh.md#a-withheld-picture)在这一行的两处都算发过一张，对话记录里则看不到它。自定义
`filter_prompt` 无论是否引用该信息都会收到这一行；下游若有覆盖层需要解析它，请
原样保留这个 token 串。

#### 她的需求和情绪

配了判官 prompt 时，引擎为每个角色保存一份状态：四项需求 `social`、`emotional`、`outing`、`indulgence`，六种情绪 `anxiety`、`dejection`、`irritability`、`fear`、`elation`、`play`，各读作 `low`、`mid` 或 `high`。需求静息在 `mid`（有习惯键为 `true` 的角色，`indulgence` 静息在 `high`），情绪静息在 `low`。这份状态随用户消息的标签、消息本身、她接受的东西、生活事件开始的那一刻和时间变动（见 [life-events-needs.zh.md](life-events-needs.zh.md#需求)）。标签来自回复之后的 [`[tasks.turn_signal]`](#tasksturn_signal--用户消息的标签opt-in)。每个越过离线 ghost 和 goodwill ghost 的 1:1 文字回合都把状态存在这一轮的用户消息上（`metadata.needs`），在写回复之前；没问判官、或判官调用失败时也照存。没有配判官 prompt 的部署不保存状态，下面几条里只有被叫醒的那一行对它成立。

1:1 文字回合的 reply prompt 读的是这一轮留下的状态，也就是这条消息之后的：

- **她的需求**是 `[character_state]` 里的一行 `- 此刻的需要：…`，顺序是 `social`、`emotional`、`outing`、`indulgence`，用 `；` 连接。一项需求处在 `low` 或 `high` 时才值得说（不想跟人打交道 / 想找人说说话，心里挺满足 / 很想被在乎，只想待在屋里 / 想出门走走）；`indulgence` 只在 `high` 时说，点名她一个值为 `true` 的习惯键，从 `smoking` 的 很想抽根烟 到 `cooking` 的 很想下厨做顿饭，一个都没有时是 很想放纵一下。需求到达这个档位的那一轮一定说，之后每一轮以 0.7 的“在这个档位上已说过的次数”次方的概率再说：0.7，然后 0.49。这一轮没说的需求不在这一行里，一项都没说时这一行不出现。她不用文字回复的回合（ghost、只发图）什么都不说，也不计入已说的次数，所以在那一轮到达的需求由她下一次回复说出来。
- **她的情绪**从不进这一行。每种处在 `mid` 或 `high` 的情绪往 `[mood]` 里加固定的一行，排在亲密度放进去的那几条之后，档位保持的每一轮都在；两边任一有内容这个块就渲染，她的这几行不看这一轮的 `affinity_scope`：

  | 情绪 | `mid` | `high` |
  |---|---|---|
  | `anxiety` | `你心里有点不踏实，话里会多一点确认` | `你心里发慌，定不下神：语气发紧，容易多想` |
  | `dejection` | `你有点提不起劲，语气淡淡的` | `你心情很低落：没什么兴致，也不强撑着热情` |
  | `irritability` | `你有点烦，耐心比平时少` | `你心里很烦：语气冲，但不是冲着对方` |
  | `fear` | `你心里有点怕，想有人陪着说说话` | `你很害怕，没有安全感：话里发紧，想要有人在` |
  | `elation` | `你心情不错，话里带着轻快` | `你正高兴着，藏不住：语气上扬，爱接话` |
  | `play` | `你有点想逗人，话里带点玩笑` | `你玩心很重：爱开玩笑、接梗、故意逗对方` |

  四种负面情绪在前，按表里的顺序；其中任何一种处在 `mid` 或 `high` 时，`elation` 和 `play` 的那两行不放。`mean` 回复不放 `irritability` 那一行；`emotional`、`erotic`、`drowsy` 语气的回复没有 `[mood]`，所以一行都没有（见[语气](#tones--聊天语气仅限-chat-任务)）。
- **回复长度。** `irritability` 或 `dejection` 为 `high` 时，`[reply_length]` 降一档，最低一档仍是最低一档。
- **把她叫醒的消息。** 角色卡写了合法 `timezone` 的角色，每天按这只钟睡六个小时（见 [life-events-needs.zh.md](life-events-needs.zh.md#睡眠)）。消息把她叫醒的那一轮，以及在她睡觉的那几个小时里跟在它后面、属于同一串消息的各轮，`[now]` 里紧接在时间那一行下面带一行 `现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意`。这一行不依赖判官，判官的上下文里也不提她的睡眠。不管回复用哪种语气，都带这一行。

群聊回合、`/open` 开场白和事件消息都没有这几行。语音通话把通话第一轮的四项需求整行渲染，写作 `此刻的需要：…`，放在它的 `[身体状态]` 块里，其余都没有。

### `[tasks.turn_signal]` — 用户消息的标签（opt-in）

在她回复过的 1:1 聊天回合之后，一次调用给用户的消息贴一个标签，引擎把标签记进[她的状态](#她的需求和情绪)。这时回复已经写完，所以 `[mood]` 从下一轮起才变。

**没有判官 prompt 时，这个段什么都不做。** 只有设置了 `[tasks.pde_decision].filter_prompt`，她的状态才会保存；没有状态就没有可记的地方：不发调用，启动时也不为此打警告。

- **开启条件**：块存在，`filter_prompt` 是非空白的纯字符串，并且 `[tasks.pde_decision]` 配了判官 prompt。没有内置提示词。
- **字段**：`model`、`fallback`、`retry_depth`（默认 `1`；`fallback` 截到这么多个）、`temperature`、`max_tokens`、采样参数、`filter_prompt` 和 `timeout_secs`（默认 `120`，管整次调用，含 fallback）。不支持 tier。
- **什么时候调用。** 在聊天回合的 post-process 里，在她回复过的 1:1 聊天回合之后，[约会](activities.zh.md)里的回合也算。只按了按钮没写字的、只发了图没写字的、没得到回复的回合，以及群聊回合和语音回合，都不调用。
- **调用。** system 消息是 `filter_prompt`。user 消息先是 `[最近对话]`，即判官读的那份对话记录，到这条消息之前为止（为空时为 `（无）`）；再是 `[用户最新消息]`，即这条消息。
- **答案**是 JSON：`{"signal": "<标签>"}` 或 `{"signal": null}`，外面包着代码围栏或散文也能读。标签有 `affectionate`、`playful`、`vulnerable`、`reassuring`、`cold`、`distant`、`conflict`、`hostile`、`struggling`、`fear_separation`、`fear_death`、`fear_concern`、`fear_general` 和 `neutral`。prompt 要说明每个标签的意思，照示例那样写。其他内容一律算没有标签。
- **写入。** 标签记进那条用户消息上的状态，只记一次。这时用户的下一条消息已经存下的话，标签作废。

不配这个任务时，她的状态随时间、消息本身、她接受的东西和她的生活事件变动，没有标签。每个标签推动什么，见 [life-events-needs.zh.md](life-events-needs.zh.md#需求)。

**费用。** 每个这样的回合一次调用，不在回复路径上。**审计。** 得到回答的调用在 `engine.llm_generations` 里记一行，任务名为 `turn_signal`。这个任务名在 engine 已知的任务名之列。

示例配置块以注释形式放在 `examples/model_config.d/affinity.toml` 和 `examples/model_config.toml` 里，排在 `chat_reaction` 之后。调用点：`crates/eros-engine-server/src/pipeline/signal.rs::label`，由 `pipeline::post_process::run_with` 调用。

### `[tasks.pde_wardrobe]` — 服装管家（opt-in）

服装管家是判官旁边的一个任务，它只回答一件事：这张马上要画的图里，角色穿着什么。被调用的那一轮，它的答案进画图 composer 的 `[此刻穿着]`；图文同回的 1:1 回合上，还进这一轮 reply prompt 的穿着一行（见下面的**何时调用**）；那张图之后的 45 分钟里，之后各轮的 reply prompt 把它当作她身上的穿着带上。

不配这个任务时，1:1 回合上给她定穿着的是请求的 `outfit`、引擎自己写的那几种情况和被接受的 `ask_wear`（见下）。群聊回合还有导演的 `clothing`。都没有时，`[此刻穿着]` 就是 `（无）`。

- **开启条件**：块存在、`filter_prompt` 是非空白的纯字符串，并且 `[tasks.chat_image_prompt_compose]` 已配置。没有内置提示词：`filter_prompt` 缺省或空白时服装管家关闭。只有要画图时才问它，所以有提示词却没有 composer 的块不起作用，启动时打一条 WARN（`"model_config: [tasks.pde_wardrobe] is configured but [tasks.chat_image_prompt_compose] is not — the wardrobe steward is inert"`）。
- **字段**与 `pde_decision` 相同：`model`、`fallback`、`retry_depth`（默认 `1`）、`temperature`、`max_tokens`、采样参数、`filter_prompt`、`timeout_secs`（默认 `15`，一次尝试的时限）和 `wait_secs`（默认 `2`，`1..=3600`：文字回复等它的答案等多久，见下）。不支持 tier。
- **调用。** system 消息是 `filter_prompt`，user 消息是下面的载荷。沿 `[model] + fallback` 每个模型试一次；模型报错、超时，或答案清洗后为空，都转到下一个模型。
- **何时调用。** 每张图问一次，哪条路径都一样。只发图不带文字的回合、群聊回合、事件消息和她主动发的消息，都在画图那一步里问。图文同回的 1:1 回合（`reply_text_image`）在回复之前问：排在图片描述和输入过滤之后，这一轮最多等它 `wait_secs` 秒。等待之内得出的结论，这一轮的回复和图读的是同一份：答案就是回复里的穿着一行，也是 composer 的 `[此刻穿着]`；整条链没给出答案时，两处都和没有答案时一样。等待用完时，回复不带这个答案照常生成，同一次调用接着给这张图定穿着。这类回合的第一段文字会晚出一次服装管家调用的时间。
- **答案**是纯文本：一句话说她穿着什么，不是 JSON。引擎把它收成一行：去掉像 prompt 小节名的行、方括号和控制字符，截到 200 个字符。
- **Fail-open。** 整条链都没给出答案时，`[此刻穿着]` 取 engine 为一起做的动作存下的那一行（在它的 45 分钟之内），没有就是 `（无）`，composer 像这一格为空时一样自己给她穿；被接受的 `ask_wear` 的图则退回这次请求的那一句（见下）。图从不被挡下。

**谁给她定穿着。** 聊天流水线画的每一张图——1:1 回合的图（判官选的、强制的，或被接受的动作出的图，约会里也一样）、群聊回合的图（给发言人定穿着）、事件消息的图——`[此刻穿着]` 取下面第一个有值的：

1. 引擎自己写的穿着：天然组种类、裸奔、性（怕冷的角色加上[那件外套](life-events-needs.zh.md#那件外套)）、泳装阶梯、桑拿的阶梯、浴巾、她穿进在水里的一起做的事件里的那一身（见[合成器](#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)），这些只在开始那件事的那一轮，以及 `having_sex_together` 或邀请时带了 `fkk` 的 `asleep_together` 进行期间才写；以及被接受的 `ask_wear` 的泳衣、浴巾、几片树叶或泡沫，关闭服装管家时还有它的那一句（见下）；
2. 被接受的 `ask_wear_accessory` 上，她存下的穿着，存于 45 分钟之内且不是空白，不管是谁定的（见下）；
3. 这一轮自己的穿着：指定的 `outfit`、被接受的 `strip` 或 `ask_strip`、`strip` 事件；
4. 服装管家的答案；
5. 开启服装管家、它又没给出答案时，被接受的 `ask_wear` 的那一句（见下）；
6. 她存下的穿着，由 engine 在 45 分钟之内写下时（见下文**她存下的穿着**）：关闭服装管家时，或整条链没给出答案时；被接受的 `ask_wear` 的图从不取它；
7. 什么都没有：`（无）`。

只有前三项都没有值时才问服装管家；是否调用只看这一条，所以不画图的回合不调用，已经有人定了穿着的图也不调用。`art_metadata.setting` 为 `unclothed`（或含它的数组）的角色，每张图都有 engine 写的 什么都没穿，盖过其他所有来源，所以从来不会为她问服装管家（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。在 `battle_maidens` 里，开始 `fighting_together` 或 `sparring_together` 的那一轮，胜出的那一行在 `[此刻穿着]` 里后面接 `，在战斗中被撕破了大半`，这一格本来为空时读作 `衣服在战斗中被撕破了大半`，什么都没穿 和外套那一行保持原样；图的审计行 `inputs.clothing` 记的是没撕破的那一行，她存下的穿着记的是撕破的那一行（见[美斗士的世界](life-events-needs.zh.md#美斗士的世界)）。她自己的 `doing_makeup` 或 `changing_clothes` 是前景时，胜出的那一行后面接 `，解开了一半`（被接受的 `ask_wear` 或激情组动作给她定穿着的那一轮除外），这一格本来为空时读作 `衣服，解开了一半`，不论哪一对；什么都没穿、半裸和已经解开一半的那一行保持原样；`decorum` 为 `"love"` 的角色化妆时不解开（见[化妆与换衣服](life-events-needs.zh.md#化妆与换衣服)）。有值但为空白的来源照样算数：这一格读作 `（无）`，也不问服装管家。开启服装管家时，[群聊导演](group-chat.zh.md#导演)的 `clothing` 不使用。判官仍然看得到 `[你的衣柜]`，回复里也照样列出她的衣柜。

**被接受的 `ask_wear`。** 被接受的 [`ask_wear`](life-events-needs.zh.md#请她换衣服) 的图照这次请求穿，盖过正在进行的事件，只管这一张图：

- **`swimsuit`、`towel`、`leaf` 和 `foam`。** 由 engine 来写，不问服装管家：按这位角色和这一对取泳装阶梯上的那一件，但没有 什么都没穿 那一级（chemistry 到 0.95 起仍是第 5 档的泳装）；浴巾，性向相容的一对裹得松松的；几片树叶和泡沫，不论哪一对都是 身上只用几片树叶遮着 和 身上只用泡沫遮着；不相容的一对到 chemistry 第 5 档时，前两样都照第 3 档的相容一对来（见 [chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)）。角色的 `gender` 既不是 `female` 也不是 `male`、泳装阶梯不给她穿的 `swimsuit`，和下面的款式一样交给服装管家。
- **其余款式和不带款式都问服装管家**，载荷里多一段 `[对方想让她换上]`（见下），由它的答案给她定穿着。
- **请求带 `fkk` 时。** 问不问服装管家，和不带它的请求完全一样。解开一半的那一行，是在写 `[此刻穿着]` 和她回复的穿着一行时，加在给她定下的那一身之上的；这一行的 `inputs.clothing` 和她存下的穿着记的只是那一身本身（见[请她换衣服](life-events-needs.zh.md#请她换衣服)）。
- **这次请求的那一句。** engine 还会为这次请求写一句：款式的措辞（自定义的名字带引号，「{name}」；泳装阶梯不给穿的 `swimsuit` 写 `泳衣`），`topless` 写 上身什么都没穿，下半身还是原来的：{她上一张图的穿着}（上一张图本身就是 `topless` 时照用那张图的那一句；没有上一张图，或那张图穿着一格为空时写 上身什么都没穿）。`favorite` 和不带款式没有这一句。开启服装管家时，这一句是整条链没给出答案时的兜底，关闭服装管家时，这一句直接给她定穿着；`favorite` 和不带款式两种情形下都读作 `（无）`。

这一行的 `clothing_source`：泳装阶梯、桑拿的阶梯、浴巾、几片树叶、泡沫和这次请求的那一句记 `engine`，服装管家的答案记 `steward`，这一轮自己的穿着记 `plan`；款式记在 `inputs.wear`（见 [LLM audit](llm-audit.zh.md#enginechat_images_events)）。

**被接受的 `ask_wear_accessory`。** 被接受的 [`ask_wear_accessory`](life-events-needs.zh.md#请她戴上配饰) 上，上面胜出的那一行后面接配饰的说法，`{那一行}，{戴上之后}`（`女仆装，戴着项链`），图里和回复的穿着一行里都是，出不出图都一样；已经有这句话的那一行保持原样，空白的或没有的那一行什么都不加。以她存下的穿着为底子时不问服装管家，所以这一轮她的衣服不会变；否则问不问服装管家和任何一张图一样，它的载荷里没有 `[对方想让她换上]`。`[此刻状态]` 末尾是 `刚戴上对方想看的项链，正在给对方看`，用的是这样配饰自己的动词和叫法（口红是 `刚涂上对方想看的口红`，丝袜是 `刚穿上对方想看的丝袜`），`[最近场景]` 和任何一张图一样照发。以她存下的穿着为底子时，这一行记那身穿着的 `clothing_source` 和 `wear`，配饰记在 `inputs.accessory`。

**它读什么。** user 消息按下面的顺序排列各段，每段的写法与 composer 载荷相同（`[标签]`、换行、正文、空一行），正文为空时写 `（无）`：

| 段 | 正文 |
|---|---|
| `[人物外观]` | `art_metadata.appearance`，与 composer 收到的相同 |
| `[穿搭设定]` | `art_metadata.clothing`，她的穿搭设定（见[角色卡](eros-character/eros-character-v2.0.md#art_metadata)） |
| `[幸运色]` | `art_metadata.lucky_color`，她的幸运色，去掉首尾空白。卡片上没有时没有这一段 |
| `[穿衣倾向]` | `art_metadata.fear_cold: true`（`怕冷`）、`fear_heat: true`（`怕热`）、`decorum`（`"love"` 是 `爱体面`，`"dislike"` 是 `不在乎体面`）和 `underwear`（`"love"` 是 `爱穿好看的内衣`，`"dislike"` 是 `不爱穿内衣`）各一行，按这个顺序；她的世界里有 `no_underwear` 时不写 `underwear` 那一行。几个都不说什么时没有这一段；卡片上没有它们时，载荷和原来一样 |
| `[世界规则]` | 她的世界给穿着的那几行（见[世界规则](life-events-needs.zh.md#世界规则)）：`no_underwear` 是 `这个世界没有人穿内衣`，`no_outerwear` 是 `这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣`，`leaf_clothes` 是 `这个世界的衣服只有树叶做的`，nature 大类的地点或前提 `nature` 是 `她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走`。有几行时按卡上的顺序用 `；` 连接，nature 大类的那一行不管卡上写了几个它的成员都只写一次。她的世界都没有这样一行时没有这一段；卡片上没有时，载荷和原来一样 |
| `[衣柜]` | 她的衣物，与 `[你的衣柜]` 列的相同：卡片的 `wardrobe` 合并实例自己的行 |
| `[上次穿着]` | 窗口内她存下的穿着（见下），不管是谁定的，和距今的分钟数，写作 `{穿着}（{n} 分钟前）`；存下的那一格为空时为 `（无）` |
| `[对方想让她换上]` | 只在被接受的 `ask_wear` 的图上出现：款式的措辞，自定义的名字带引号「{name}」；`favorite` 是 `她最喜欢的那身衣服`；不带款式是 `她自己挑的一身`；`topless` 是 `上空：上身什么都不穿，下半身保持 [上次穿着] 的样子`。其余的图都没有这一段 |
| `[此刻状态]` | composer 自己的那一段，原样照发；composer 没有这一段时这里也没有。[一起做的动作的冷却期](life-events-needs.zh.md#一起做的动作的冷却期)在开始它的那一轮之后不在其中 |
| `[此刻所在]` | composer 自己的那一段，原样照发：[场景主管](#taskspde_scene--场景主管opt-in)给这一轮定的她所在的地方；composer 没有这一段时这里也没有 |
| `[刚才所在]` | composer 自己的那一段，原样照发：这一轮没有场景主管给的场景时，从之前带过来的地方；composer 没有这一段时这里也没有 |
| `[此刻时间]` | 她当地的日期、星期和时间，用 `[now]` 给她用的那个时钟：`2026-11-28（周六）21:05，晚上`。末尾的时段和 composer 的 `[此刻时段]`（见下）是同一个 |
| `[最近场景]` | composer 自己的那一段，原样照发；被接受的 `ask_wear` 的图上为 `（无）`，与 composer 的相同 |
| `[对方最新消息]` | composer 自己的那一段，原样照发 |

载荷里没有她的身体状态，也没有群聊双人图里的第二个人。示例提示词里有一句管 `[对方想让她换上]`：照着换，用她自己的方式穿；写着上空就只脱上身，下半身照 `[上次穿着]`。自定义的 `filter_prompt` 也应补一句；不补的话，服装管家仍会收到这一段，却没人告诉它怎么用。示例里也有一句管 `[幸运色]`：她偏爱这个颜色，合适的时候让一件衣服或配饰用上它，不必每次都用。还有一句管 `[穿衣倾向]`：怕冷的常在外面加一件外套或夹克；怕热的偏爱清凉轻薄的衣服；又怕冷又怕热的，外套里面穿得清凉，或者里面什么都不穿；爱体面的偏爱正装和得体的打扮，任何场合都注重形象；不在乎体面的穿得随意舒服；爱穿好看的内衣的，贴身那层也挑精致好看的；不爱穿内衣的，能不穿就不穿。自定义的 `filter_prompt` 也应补一句；不补的话，服装管家仍会收到这一段。还有一句管 `[世界规则]`：那是她所在的世界对穿着的规定，先照它来，它不让穿的不穿，哪怕 `[穿搭设定]`、`[衣柜]` 或 `[上次穿着]` 里有（`有 [世界规则] 时,那是她所在的世界对穿着的规定,先照它来:它不让穿的不穿,哪怕 [穿搭设定]、[衣柜] 或 [上次穿着] 里有;`）。自定义的 `filter_prompt` 也应补上这一句，并在它列的输入里写上这一段。示例还让它按 `[此刻所在]`（没有 `[此刻所在]` 时按 `[刚才所在]`）连同 `[此刻状态]` 和 `[此刻时间]` 来穿；自定义的 `filter_prompt` 也应写上 `[刚才所在]`。

**她存下的穿着。** 她上次穿着什么，是每个角色实例一份的值，存在 `engine.chat_scene_state` 里，不分会话：最后一张存下穿着的图发给 composer 的那一格穿着、是谁定的，以及那张图的 `wear`。聊天流水线画的每一张图（1:1 回合的、群聊回合的、事件消息的）都经过画图入口，写不写看下表；写时与审计行并排，取值相同：

| 这张图 | 她存下的穿着 |
|---|---|
| 带 `wear`（被接受的 `ask_wear`，或穿进水里的那一身） | 换成这张图发出去的那一格，为空也照写 |
| 以她存下的穿着为底子的被接受的 `ask_wear_accessory` | 换成带配饰的那一行 |
| 由服装管家定穿着 | 换成这张图的 |
| 由这一轮自己的穿着定（指定的 `outfit`、被接受的 `strip` 或 `ask_strip`、`strip` 事件，关闭服装管家时还有判官或群聊导演的 `clothing`） | 换成这张图的 |
| 开始一件属于[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)的一起做的事，不管是谁定的 | 换成图里显示的那一行，`fkk` 解开的一半、外套和撕破都算在内 |
| 其他由 engine 定、不带 `wear` 的（性、带 `fkk` 的 `asleep_together`、`unclothed`） | 不动 |
| 没有别的来源、取用 engine 存下的那一行 | 不动，计时也不变 |
| 那一格为空、不带 `wear` | 不动 |

一起做的动作让她穿上的，从那以后就是她的穿着：engine 只在开始它的那一轮给她定一次，那张图把这一行存下来（见[这一行会存下](life-events-needs.zh.md#这一行会存下)）。为性、或为带 `fkk` 的一起睡穿的，只是盖在她自己的穿着上面，不替换它：engine 每一轮都按进行中的事件重新算，事件结束它也就停了。带 `wear` 的穿着，在服装管家的答案与存下的那一行完全相同时保留 `wear`，换了别的答案就没有了。存下的外套那一行，在写下它的那一轮之后她接受过 `strip` 或 `ask_strip` 时，读作 什么都没穿。只有这个实例自己的 1:1 会话仍然有效（群聊的图看发言人自己的，归档这段关系会结束它），而且没有更晚的一轮写过穿着时，才写得进去；写失败或卡住时记一条警告，图照常出。改图端点和独立的 compose 端点什么都不写。每个入口在开始时读一次（1:1 回合、每位群聊发言人、她主动发的每一条消息），连同它在这一轮的时刻距今多久：这一轮的时刻是这一轮所回应的那条用户消息的 `sent_at`；不回应任何用户消息的消息（事件消息、开场问候）取当前时间。由这一轮或更晚的一轮写下的穿着读作没有，所以一轮永远读不到它自己的图；异步队列在同一会话更晚的消息之后才跑的一轮，在那一轮已写下之后就读不到。`[上次穿着]` 在穿着写下时距这一轮的时刻不超过 45 分钟（正好 45 分钟也算）时照实给出，不管是谁定的；她现在还穿不穿，由服装管家判断。穿着一格为空的（被接受的请求把穿着留给了 composer）读作 `（无）`，也不从它带入任何穿着。超出窗口就没有上次穿着，服装管家重新给她搭一身。读取失败时记一条警告，按什么都没存处理。窗口固定为 45 分钟。归档这段关系会删掉这一行，抹除用户也会。

**她的上一张图。** 有两处读取点名的是某一张图，从 `engine.chat_images_events` 取，不读存下的穿着：被接受的 `topless` 的那一句，以及天然组和激情组之外在水里的一起做的事件、晒日光浴和蒸桑拿在开始的那一轮让她穿着什么。两者都取这个角色实例最新的一行，不分会话、不分 `source`，创建时间在它的时刻之前 45 分钟以内、且严格早于这一时刻，`inputs.clothing` 不为空或带有 `inputs.wear`；为事件拍的图也算。`topless` 那一句在这一轮的时刻读；在水里的一起做的事件在写入它的那条用户消息的时刻读，不退回当前时间，用来决定她把什么穿进水里（见[她先换了衣服](life-events-needs.zh.md#她先换了衣服)）。读取失败时记一条警告，按没有这一行处理。

**带入的那一行。** `[character_state]` 里的穿着一行（`- 此刻的穿着：…`）取下面第一个有值的：1:1 聊天回合上，画图第 1 步里 engine 自己写的穿着（被接受的 `ask_wear` 的泳衣、浴巾、几片树叶或泡沫，关闭服装管家时还有它的那一句；激情组里她的穿着；开始动作的那一轮上，水里或天然组给她的那一句，或她穿进水里的那一身），这样的回复回合都算，画不画图都一样；这一轮自己的穿着（指定的 `outfit`、被接受的 `strip` 或 `ask_strip`，群聊里关闭服装管家时还有导演的 `clothing`；事件消息上是事件的 `outfit` 或 `strip` 事件写的那一句）；图文同回的 1:1 回合上，服装管家为这张图给出的答案，前提是它在等待之内到达（见上面的**何时调用**）；接受了 `ask_wear` 的 1:1 回合上、开启服装管家时，这次请求的那一句；她存下的穿着，前提是它带有 `wear`（被接受的 `ask_wear` 的图，或把那一身穿进水里的图），或由 engine 写下（开始一件一起做的事的那张图），开不开服装管家都一样，或者开启服装管家时它由服装管家定；都没有就不出现这一行。有值但为空白的来源不写这一行，也什么都不带。只带入这几种：她存下的穿着若是由这一轮自己的穿着定的，就什么都不带。穿着一格为空的存下的穿着什么都不带。接受了 `ask_wear` 的那一轮不带存下的穿着，所以既没有服装管家的答案、又说不出新穿着的回复就什么都不说（见[请她换衣服](life-events-needs.zh.md#请她换衣服)）。接受了 `ask_wear_accessory` 的 1:1 回合上，窗口内她存下的穿着不管是谁定的，都紧排在 engine 自己写的穿着之后，胜出的那一行后面接配饰的说法（见[请她戴上配饰](life-events-needs.zh.md#请她戴上配饰)）。群聊发言人的回复和事件消息的文字不取 engine 写的穿着：它们的这一行是这一轮自己的穿着或存下的穿着，旁边的图则穿 engine 写的那一句。唯一的例外是 `unclothed`：每个带穿着一行的 reply prompt，包括它们的，都读作 什么都没穿；在 `battle_maidens` 里，开始并肩作战或切磋的那一轮也会撕破回复里的那一行，和撕破图里的一样（见[她的世界](life-events-needs.zh.md#她的世界)）；她的 `doing_makeup` 或 `changing_clothes` 是前景时，每条回复里的那一行都解开一半，和图里的一样，只是 `decorum` 为 `"love"` 的角色化妆时照常穿着。自己没有穿着的 reply prompt，开不开服装管家都读存下的穿着。这一行的写法和位置与 `outfit` 给出的相同，不提图，也不提时间。凡是带穿着一行的 reply prompt 都读它——任何语气下的 1:1 回合、群聊发言人，以及她主动发的每一条消息（包括事件消息）——只有随改好的图一起发的那句文字回复例外；判官和导演的上下文都不带。服装管家被调用的那一轮，回复读的是这一轮之前存下的穿着，没有就不带这一行：服装管家这一轮的答案只进图。没有可带入的穿着时，她的话和旁边那张图对她穿什么可能说得不一样。存下穿着的新图会替换它并重新开始计时，别的都不会让它续期。带入的穿着从不算作这一轮自己的穿着，所以在画图入口它不算已经给她定了穿着，窗口内的第二张图照样会问服装管家。关闭服装管家时，只带入带 `wear` 的或 engine 写下的穿着。

[改图端点](#taskschat_image_edit_compose--图片-edit-合成器可选)既不问服装管家，也不改变带入的穿着：它的文字回复没有穿着一行，改好的图也不记穿着。独立的 compose 端点同样不问它。

**卡片键。** `art_metadata.clothing`（[角色卡 2.0](eros-character/eros-character-v2.0.md)）只在这里读，作为 `[穿搭设定]`。它不进任何别的提示词——回复、判官、composer 都不进——不开服装管家时它不起任何作用。`art_metadata.lucky_color` 在这里读，作为 `[幸运色]`；1:1 回合、群聊发言人和她主动发的消息的 reply prompt 也读它，接在她的身份那句之后（`你的幸运色是{lucky_color}。`）；语音提示词、判官和 composer 都不读。`art_metadata.fear_cold`、`fear_heat`、`decorum` 和 `underwear` 在这里读，作为 `[穿衣倾向]`；同样那几种 reply prompt 也读它们，各是接在她身份之后的一句（见[特质句](eros-character/eros-character-v2.0.md#the-trait-sentences)）；她的世界里有 `no_underwear` 时，两处都不读 `underwear`。不开服装管家时它们不给她定穿着：穿着衣服的图看不出其中任何一个。`fear_cold` 还让 engine 在陆地上把她写成光着身子时，她身上留着一件外套（见[那件外套](life-events-needs.zh.md#那件外套)）；那是 engine 写的那一行，不问服装管家。`art_metadata.setting` 在这里读，用来写 `[世界规则]`：服装管家对她的世界只知道这一段，她的世界没有穿着那一行时不发这一段。存下的穿着和卡片自己的 `clothing` 文字照原样发，不管那一行怎么写。nature 大类的地点或前提 `nature` 还给同样那几种 reply prompt 加一句，排在特质句的最后（`你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`）；语音提示词不带任何特质句。

**审计。** 每次得到回答的尝试都在 `engine.llm_generations` 里记一行，任务名为 `pde_wardrobe`。这张图在 `chat_images_events` 里的那一行，以 `inputs.clothing_source` 记下是谁定的穿着（开不开服装管家都记），以 `inputs.wear` 记下被接受的 `ask_wear` 或穿进水里的那一身的款式，以 `inputs.accessory` 记下被接受的 `ask_wear_accessory` 的配饰，以 `inputs.wardrobe` 记下服装管家这次调用，其中 `inputs.wardrobe.asked` 是它的 `[对方想让她换上]`，`inputs.wardrobe.lucky_color` 是它的 `[幸运色]`，`inputs.wardrobe.fear_cold`（`true`）、`inputs.wardrobe.fear_heat`（`true`）、`inputs.wardrobe.decorum` 和 `inputs.wardrobe.underwear`（各为 `"love"` 或 `"dislike"`）是它的 `[穿衣倾向]`，各自只在那一行发出时才有，`inputs.wardrobe.world_rules` 是它的 `[世界规则]`，只在载荷里有这一段时才有，`inputs.wardrobe.reply`（`true`）表示这一轮的回复生成时已经读到服装管家的结论，否则没有这个键（见 [LLM audit](llm-audit.zh.md#enginechat_images_events)）；加上这一行的其他输入，服装管家的整个请求都在里面。服装管家失败的尝试并入这张图的 `llm_attempts` / `gateway_errors`，`task = "pde_wardrobe"`。服装管家不写原始提示词日志；带入的那一行是 reply prompt 的一部分，随它一起记录。这个任务名在 engine 已知的任务名之列，所以点名它的 [`[[providers.<name>.body]]`](#providersnamebody--自定义-body-参数) 规则不会触发未知任务名的警告。

示例配置块以注释形式放在 `examples/model_config.d/decision.toml` 和 `examples/model_config.toml` 里，排在 `pde_decision` 之后。调用点：`crates/eros-engine-server/src/pipeline/wardrobe.rs::dress`，由 `pipeline/stream.rs` 里的 `build_delegated_image_prompt_for` 调用。

### `[tasks.pde_scene]` — 场景主管（opt-in）

场景主管是回复之前的一个任务，它只回答一件事：这一轮角色人在哪。被调用的那一轮，它的答案进 reply prompt、画图 composer 和服装管家，让她说的话和她的图对地点说法一致。这一轮的场景在 `final` 帧之前存作她所在的地方，[场景秘书](#tasksscene_extraction--场景秘书opt-in)在这一轮之后用她最后在哪替换它，下一轮的场景主管读存下的地方。不配场景主管时，engine 自己不持有她的地点：各个读者各自从进行中的事件和对话里去猜。

- **开启条件**：块存在、`filter_prompt` 是非空白的纯字符串。没有内置提示词：`filter_prompt` 缺省或空白时场景主管关闭，不打警告。它不依赖任何别的任务，判官、composer 和场景秘书都不需要；没有场景秘书时，它的上次所在就是它给之前某一轮定的场景。
- **字段**与服装管家相同：`model`、`fallback`、`retry_depth`（默认 `1`；`fallback` 截到这么多个）、`temperature`、`max_tokens`、采样参数、`filter_prompt` 和 `timeout_secs`（默认 `15`）。不支持 tier。
- **调用。** system 消息是 `filter_prompt`，user 消息是下面的载荷。沿 `[model] + fallback` 每个模型试一次；模型报错，或答案解析不出来，都转到下一个模型。从调用开始算，一个 `timeout_secs` 的时限管住整条链；到时限这条链就结束。存下的地方在调用开始之前就已读好。
- **答案**是一个带两个字符串字段的 JSON 对象，前后夹着散文也能宽松地读出来：`now`，这一轮开始时她在哪、在做什么；`after`，用户的动作被接受后她在哪、在做什么。示例提示词要求：动作是邀她一起做一件事时一律写，地方没变也写；其他动作只在接受会让她换地方时才写。两者的清洗方式都与服装管家的答案相同。`now` 为空的答案不算答案，转到下一个模型；`after` 为空或缺省就是没有。
- **这一轮的场景**：这一轮动作生效的回应是 `accept` 且 `after` 不为空时取 `after`，否则取 `now`。判官之前由规则定下的拒绝已经写在载荷里（见下面的 `[用户动作]`），所以那时 `after` 通常为空。有一种轮次即使主管答了也没有场景：**开始一件一起做的事**而又没拿到 `after` 的那一轮。被接受的一起做的动作放下的事件，不是正在进行的那一件（插曲或冷却期都算）——没有事件在进行，或种类不同，或种类相同但词不同（`custom_together` 的文字、`sex_together` 的动作名、舞的舞风）——这时 `now` 说的是动作之前她在哪。回复把它当 `刚才所在` 带上；composer 和服装管家既拿不到 `[此刻所在]` 也拿不到 `[刚才所在]`；不往她所在的地方存任何东西；场景秘书的 `[本轮场景]` 是 `（无）`。事件进行中再发一次同一个动作算延续，照旧取 `now`。
- **Fail-open。** 整条链没给出答案，或到了时限，这一轮就没有场景：回复、composer 和服装管家改带存下的地方（前提是它还在窗口内，见下），composer 和服装管家拿不到 `[此刻所在]`。开始一件一起做的事的那一轮只有回复带它：那个地方同样是动作之前的。这一轮从不被挡下。

**什么时候调用。** 回应一条用户消息的 1:1 聊天回合，约会会话之外，流式和异步两条发送路由都一样。群聊回合、语音回合、她主动发的消息、改图端点和独立的 compose 端点都不调用。这一轮动作中由规则决定的结果（各条规则排除、经期掷骰、嗜好掷骰、喜好掷骰、goodwill 掷骰）一确定它就开始，这一轮问不问判官都一样，问的话就与判官同时跑；这一轮的计划定下之后、构建 reply prompt 或开始画图之前汇合。不问判官的回合上，回复等它，最多等到它的时限。分数掷骰没让她回的回合不启动它。没有回复也没有图就结束的回合（ghost、出错）丢掉这次调用，调用随之取消，也不为它写行。

**它读什么。** user 消息按下面的顺序排列各段，每段的写法与 composer 载荷相同（`[标签]`、换行、正文、空一行）：

| 段 | 正文 |
|---|---|
| `[角色]` | 她的名字、性别和年龄，写法与判官 `[角色人格]` 的首行相同，后面接她的世界：`{名字}，{性别}，{年龄}岁；世界：现代`（或 `世界：奇幻`，或八十四个世界里其他世界的措辞，见[她的世界](life-events-needs.zh.md#她的世界)）。写了多个世界的卡，在一个 `世界：` 后面按卡上的顺序把它们全部列出，用 ` + ` 连接：`世界：酒池肉林的商朝 + 没有衣服存在的纪元`（见[多个世界](life-events-needs.zh.md#多个世界)）。卡片缺的部分略去；只有 `art_metadata.setting` 是这八十四个词之一，或是至少含其中一个词的数组时，才写世界。场景任务对她的世界只读这一行：写在卡片 `backstory` 里的地方到不了这里 |
| `[上次所在]` | 存下的地方（见下）和它距今多久：不到一小时按整分钟写 `{场景}（{n} 分钟前）`，48 小时以内按整小时四舍五入写 `（{n} 小时前）`，再往后按整天四舍五入写 `（{n} 天前）`；没有时为 `（无）`。这里不设截止：旧的地方就读作旧的 |
| `[此刻状态]` | 这一轮开始时进行中的事件，写法与 composer 的 `[此刻状态]` 相同；户外组、刺激组、激情组的种类和 `free_diving_together` 的[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)进行期间，也用同样的写法列在这里；没有时不出现这一段 |
| `[刚才]` | reply prompt 里 `刚才` 那一行的内容；回复没有这一行时不出现这一段 |
| `[此刻时间]` | 她当地的日期、星期和时间，与服装管家的 `[此刻时间]` 相同 |
| `[用户动作]` | 判官 `[用户动作]` 那一行的内容，带上规则已经定下的结果（`，这次你会答应`；拒绝时是 `，这次你不会答应`，`strip` 是 `，这次你不会让对方这样做`，give 是 `，这次你不会收下`）；没有动作的回合不出现这一段 |
| `[最近对话]` | 最近的对话，也就是判官读的那份对话记录，之前的图带着 caption；为空时为 `（无）` |
| `[用户最新消息]` | 用户的消息；为空时为 `（无）` |

**这一轮的场景去哪里。** 进被调用的那一轮：

- **reply prompt**：`[now]` 下的 `- 此刻所在：{场景}`，排在各条事件行的最前面、`正在经历` 之前，任何语气都有。事件行照旧保留；场景主管看过这些事件，它写的这一行本应与之一致。只发图的回合没有 reply prompt。
- **[画图 composer](#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)**：`[此刻所在]` 这一段。
- **服装管家**：同一段（见[上文](#taskspde_wardrobe--服装管家opt-in)）。

除此之外只进场景秘书的 `[本轮场景]`、场景主管自己的那一行和存下的地方（见下）：判官、输入和输出 filter、好感度评估、关系扫描和观念抽取都不进。存下的地方也进不了它们。

**带入的那一行。** 开启场景主管时，没有场景主管给出场景的 reply prompt 改带存下的地方，写作 `- 刚才所在：{场景}`，位置相同，前提是在这一轮的时刻它写下不超过 45 分钟（正好 45 分钟也算）。它说的是她刚才在哪，不是她此刻在哪；回复自己把它和之后发生的事接上。适用于她主动发的每一条消息（开场白、事件消息、生活选择、冷战消息、`check_in`），以及场景主管没给出答案的 1:1 聊天回合。这样的 1:1 回合的图，以及文字带了这一行的事件消息的图，把同一个地方以 `[刚才所在]` 交给 composer 和服装管家（见[合成器](#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）。开始一件一起做的事的那一轮有两点不同（见上面「这一轮的场景」）：场景主管答了而没有 `after` 时，这一行带的是这次答案的 `now`，不看存下的地方和它写下多久；它的图不管场景主管答没答都没有 `[刚才所在]`。群聊发言人的回复、约会回合、随改好的图一起发的那句文字回复两行都不带，它们的图也没有 `[刚才所在]`。窗口就是服装管家的 45 分钟，不可配置。事件抽取不读存下的地方：存下的地方说她在公司时抽到的事件，讲这件事时旁边带着 `刚才所在`，下一轮的场景主管再把场景定下来。

**存下的地方。** 她在哪，是每个角色实例一份的值，存在 `engine.chat_scene_state` 里，不分会话。它在两个时点写入，都盖这一轮的戳，即这一轮所回应的那条用户消息的 `sent_at`：一是这一轮的场景，在她的回复已经有了之后、`final` 帧之前写（只发图的回合在它的 `final` 帧之前写），要等它写完，受 `AUDIT_WRITE_TIMEOUT` 约束；二是场景秘书带地方的答案，在追加它那一行的同一个事务里写，替换这一轮自己的场景。只有这个实例的 1:1 会话仍然有效、而且没有更晚的一轮写过地方时，才写得进去。没有场景的回合，以及没发出她的消息就结束的回合（ghost、出错），什么都不写；场景秘书回答 `（无）` 或整条链没给出答案时也不写。写失败或卡住时记一条警告，这一轮照常进行。这一轮开始时、场景主管启动之前，一个查询读出这个地方和它在这一轮的时刻距今多久，供两个任务的 `[上次所在]` 和带入的那一行使用；这一轮的时刻是这一轮所回应的那条用户消息的 `sent_at`，她主动发的消息取当前时间。由这一轮或更晚的一轮写下的地方读作没有，所以一轮永远读不到它自己的场景；异步队列在同一会话更晚的消息之后才跑的一轮，在那一轮已写下之后就读不到。上一轮的场景秘书还没写完、下一轮就开始时，那一轮读的是场景主管给上一轮定的场景，那一轮没有场景时读再之前的地方。读取失败时记一条警告，按没有地方处理。归档这段关系会删掉这一行，抹除用户也会。

`[character_state]` 不说她在哪，开不开场景主管都一样：她所在的地方只通过上面那两行进入回复。

**费用与延迟。** 约会之外的 1:1 聊天回合，越过它之前的几种 ghost（离线、goodwill 和分数掷骰，这些回合不发起调用）之后，每轮一次调用；某次尝试失败、链转到下一个模型时每个模型再多一次。在那之后才没有回复就结束的回合，调用已经发起，随即取消。问判官的回合上，只有它比判官慢才会增加延迟。

**审计。** 每次得到回答的尝试都在 `engine.llm_generations` 里记一行，任务名为 `pde_scene`；某次尝试已经回答、之后调用被丢掉时，留下这一行，没有场景行。回合汇合的每次调用都在 `engine.chat_scene_events` 里记一行，`role = 'director'`：请求的各段、`now`、`after`、答案是怎么用的，以及这次调用失败的尝试（见 [LLM audit](llm-audit.zh.md#场景主管与场景秘书)）。失败的尝试还会进这一轮的 `final` 帧，`task = "pde_scene"`，排在判官的之后。图在 `chat_images_events` 里的那一行以 `inputs.place` 记下 composer 的 `[此刻所在]`，以 `inputs.last_place` 记下它的 `[刚才所在]`。场景主管不写原始提示词日志；reply prompt 里的那一行随 reply prompt 一起记录。这个任务名在 engine 已知的任务名之列。

示例配置块以注释形式放在 `examples/model_config.d/decision.toml` 和 `examples/model_config.toml` 里，排在 `pde_wardrobe` 之后。调用点：`crates/eros-engine-server/src/pipeline/scene.rs::direct`，由 `pipeline/stream.rs` 里的 `run_stream_with` 发起。

### `[tasks.scene_extraction]` — 场景秘书（opt-in）

场景秘书是好感度评估旁边的一个任务，在回复之后运行：它记下这一轮结束时角色人在哪。它的答案替换这一轮的场景，成为她[存下的地方](#taskspde_scene--场景主管opt-in)：场景主管把它读作 `[上次所在]`，没有场景主管给出场景的 reply prompt 把它带作 `刚才所在`。

- **开启条件**：块存在、`filter_prompt` 是非空白的纯字符串；没有内置提示词。它不依赖场景主管：单独开启时它照样写行、存下地方，只有它自己的下一次调用把这个地方读作 `[上次所在]`，没有 reply prompt 读它，所以部署可以先开它，看看它写了什么。
- **字段**与场景主管相同：`model`、`fallback`、`retry_depth`（默认 `1`；`fallback` 截到这么多个）、`temperature`、`max_tokens`、采样参数、`filter_prompt` 和 `timeout_secs`（默认 `30`）。不支持 tier。
- **什么时候调用。** 在聊天回合的 post-process 里，与好感度评估并列，在约会会话之外、产出了回复或图的 1:1 聊天回合之后运行。群聊回合、她主动发的消息、改图端点的回合之后都不运行。和 post-process 的其余部分一样，会话已归档或用户已被抹除时它不开始；它的行也只在会话仍然有效时才写入：链跑着的时候会话被归档、或用户被抹除，就不留记录。
- **调用。** system 消息是 `filter_prompt`，user 消息是下面的载荷。沿 `[model] + fallback` 每个模型试一次，每次限 `timeout_secs` 秒；模型报错、超时，或答案清洗后为空或只剩 `。` / `.`，都转到下一个模型。
- **答案**是纯文本：一句话说她在哪、在做什么，不是 JSON，清洗方式与服装管家的答案相同。整条链没给出答案时照样写一行，只是没有场景，存下的地方不动。
- **没什么可记。** 答案恰好是 `（无）` 或 `(无)`（末尾带不带 `。` 或 `.` 都算）表示这一轮没什么可记。它算一个答案：不再调下一个模型，这一行是 `ok`、`scene` 为空字符串。它不存地方，所以存下的地方不动，时间也按原来的算。自带的示例让模型在确定不了她在哪时回答 `（无）`；如果 prompt 让它写「不确定」之类的词，这个词会被当成她所在的地方存下来并带进后面的提示词。

**它读什么。** 写法与场景主管的相同：

| 段 | 正文 |
|---|---|
| `[角色]` | 与场景主管的相同 |
| `[上次所在]` | 与场景主管的相同，在同一个时刻读取：这一轮开始时她在哪 |
| `[本轮场景]` | 场景主管给这一轮定的场景；场景主管关闭或没给出时为 `（无）` |
| `[此刻状态]` | 这一轮之后进行中的事件，以及场景主管会被告知的那些种类的冷却期；这一轮自己写入的那种不论哪一组都在其中；没有时不出现这一段 |
| `[此刻时间]` | 她当地的日期、星期和时间，与场景主管的相同 |
| `[用户消息]` | 用户的消息带上动作标记，与好感度评估读的相同；用户发了图时，前面先放这张图的前导，与 composer 的 `[对方最新消息]` 相同（见下） |
| `[她的回复]` | 她的回复，多条消息用换行连接；只发图的回合是这张图的 caption |

**费用。** 每个这样的回合一次调用，某次尝试失败时每个模型再多一次，不在回复路径上。

**审计。** 每次得到回答的尝试都在 `engine.llm_generations` 里记一行，任务名为 `scene_extraction`。每次调用在 `engine.chat_scene_events` 里记一行，`role = 'secretary'`，在链结束、会话仍然有效时写入（见 [LLM audit](llm-audit.zh.md#场景主管与场景秘书)），带地方的答案在同一个事务里存下；它失败的尝试只记在这一行上，不进任何帧，因为这一轮已经结束。这个任务名在 engine 已知的任务名之列。

示例配置块以注释形式放在 `examples/model_config.d/affinity.toml` 和 `examples/model_config.toml` 里，排在 `affinity_evaluation` 之后。调用点：`crates/eros-engine-server/src/pipeline/scene.rs::note`，由 `pipeline::post_process::run_with` 调用。

### `[tasks.event_script]` — 事件编剧（opt-in）

生活事件开始时，事件编剧为它写一份剧本：一个底子和最多八拍。剧本做什么用、哪些事件能有、什么时候写，见[生活事件与需求](life-events-needs.zh.md#事件的剧本)。

```toml
[tasks.event_script]
model = "deepseek/deepseek-v4-flash-0731"
temperature = 0.8
max_tokens = 600

[tasks.event_script.groups.daily]
kinds = ["temp_work", "reading", "admiring_scenery"]
filter_prompt = """…"""

[tasks.event_script.groups.intimate]
kinds = ["sudden_desire", "having_sex_together"]
model = "x-ai/grok-4.3"
temperature = 1.1
filter_prompt = """…"""
```

**分组。** 每组列出自己管的种类，没列进任何组的种类没有剧本。一个组都没有时任务关闭；只写任务块什么都不调用。组里可以写 `model`、`fallback`（或 `model_preset`）、`retry_depth`、`filter_prompt`、`temperature`、`max_tokens`、`top_p`、`frequency_penalty`、`presence_penalty` 和 `repetition_penalty`，没写的用任务块的。`retry_depth` 默认 `1`。`timeout_secs` 只在任务块上写，默认 60，管整条链。provider 的 [body 规则](#providersnamebody--自定义-body-参数)按同一个任务名 `event_script` 管所有组。

**下面这些拒绝启动：** 不认识的种类；同一个种类在两组里；写不了剧本的种类（一起做的动作的冷却期、`on_a_date`、`period`、`period_scare`、`taking_space`、`fell_out`）；对谁都离线的种类；没有 `kinds` 的组；`filter_prompt` 最后仍为空白的组；带变体的 `filter_prompt`；写在别的任务下面的 `groups`。

**它读什么。** system 消息是这一组的 `filter_prompt`。user 消息依次是下面几段，没有内容的段不出现：

| 段 | 内容 |
|---|---|
| `[角色人格]` | 和判官的一样 |
| `[世界]` | 她卡上的世界 |
| `[亲密度]`、`[关系]` | 和判官的一样：档位与状态，从不给原始分数 |
| `[记忆]` | 以事件标签和用户最新一条消息为查询，在请求的 `memory_scope` 内回复会召回的记忆，再加这段关系最近三个 episode |
| `[界限]` | 用户说过不要做、不要提的 |
| `[最近对话]` | 回复的历史，以她开始这件事的那句话收尾 |
| `[事件]` | 种类的标签、持续多久、正在进行的背景，以及用户是否和她在一起 |
| `[此刻]` | 她的时钟 |

**它答什么。** JSON：`{"premise": "…", "beats": ["…"]}`。读的是答案里第一个 JSON 对象，外面包了代码块或带一句话都不碍事。`premise` 必填，`beats` 可以为空，第八拍之后的丢掉。其他答案算一次失败的尝试，换下一个模型。提示词应当让它写事实，用「你」指她、用「对方」指用户：每一拍都会作为舞台提示，交给讲出这一拍的那条消息。

**费用。** 每个有剧本的事件一次调用，某次尝试失败时每个模型再多一次，不在回复路径上。

**审计。** 每次得到回答的尝试都在 `engine.llm_generations` 里记一行，任务名为 `event_script`。每次调用是 [`engine.persona_event_scripts`](llm-audit.zh.md#事件剧本) 的一行。

示例配置块以注释形式放在 `examples/model_config.d/affinity.toml` 和 `examples/model_config.toml` 里。调用点：`crates/eros-engine-server/src/pipeline/event_script.rs::start`，由 `pipeline::proactive` 和 `pipeline::stream` 调用。

### `[tasks.chat_reaction]` — 她给用户消息按表情（opt-in）

在她回复过的 1:1 聊天回合之后，她可能给用户刚发的那条消息按一个 emoji，就像用户可以给她的消息按一样（[reaction 路由](api-reference.zh.md#put-v2compsessionsession_idmessagemessage_idreaction)）。群聊回合之后，每位入座的成员也都可以按（见下面的[在群里](#在群里)）；本节其余部分说的是 1:1 回合。它是好感度评估旁边的一个任务，在回复之后运行：不会拖慢回合，也不会让回合失败。按得多频繁由引擎掷骰决定；按哪个 emoji、或者不按，由模型决定。

- **开启条件**：块存在、`filter_prompt` 是非空白的纯字符串；没有内置提示词。它不依赖任何其他任务。
- **字段**：`model`、`fallback`、`retry_depth`（默认 `1`；`fallback` 截到这么多个）、`temperature`、`max_tokens`、采样参数、`filter_prompt`、`probability` 和 `timeout_secs`（默认 `15`）。不支持 tier。
- **`probability`**（可选，默认 `0.25`），只在这个块上读：按得上的回合去问模型的概率。均匀抽一个数，严格小于这个值才算掷中，所以 `0.0` 永远不问，`1.0` 每次都问。没掷中就不调用、不写入。值在 `[0.0, 1.0]` 之外时拒绝启动，不论有没有 `filter_prompt`。
- **什么时候调用。** 在聊天回合的 post-process 里，与好感度评估并列，在 1:1 聊天回合之后运行（[约会](activities.zh.md)里的回合也算，流式路由和异步队列都算），条件是她用回复或图回应了这一轮，并且用户这一行不是空白。ghost 回合到不了 post-process，所以不按；语音回合、她主动发的消息、改图端点的回合之后也不运行。和 post-process 的其余部分一样，会话已归档或用户已被抹除时它不开始。
- **调用。** system 消息是 `filter_prompt`，user 消息是下面的载荷。沿 `[model] + fallback` 每个模型试一次，每次限 `timeout_secs` 秒。只有模型报错或超时才转到下一个模型：只要有答案回来就算数，不论答的是什么。
- **答案**是 JSON `{"emoji": "…"}`；外面包着代码围栏或夹着别的文字都能读。emoji 的校验与用户按的相同：恰好一个标准 emoji，部署设了 `CHAT_REACTION_EMOJI` 时必须在范围内，按完整限定形式存。emoji 为空、没通过校验，或答案里没有这样的对象，都算不按，也不再问下一个模型。
- **写入。** 她的 reaction 写在用户那一行的 `reaction` 和 `reacted_at` 上，也就是她自己的行上记用户 reaction 的那两列。只写在 `role = 'user'` 且还没有 reaction 的行上，所以一条用户消息最多有一个，写了就不会被替换；也只在会话仍然有效时写入：调用跑着的时候会话被归档、或用户被抹除，就不写。`reacted_at` 是写入的那一刻。

**它读什么。**

| 段 | 正文 |
|---|---|
| `[角色人格]` | 判官读的同名那一段：她的名字、性别、年龄和 MBTI，然后是说话风格、口癖和打赏人格；卡片上这些都没有时不出现 |
| `[最近对话]` | 判官读的那份对话记录：用户这条消息之前的八行；为空时为 `（无）` |
| `[对方这条消息]` | 用户这一行，与场景秘书的 `[用户消息]` 相同：文字带上动作标记，用户发了图时前面先放这张图的前导 |
| `[她的回复]` | 她的回复，多条消息用换行连接；只发图的回合是这张图的 caption |
| `[可用表情]` | `CHAT_REACTION_EMOJI` 里的基础形 emoji，按部署配置的顺序，用空格分隔；允许全部 emoji 时不出现 |

**之后她知道什么。** 下一个文字回复的 `[reactions]` 段把她按的和用户按的列在一起，按时间从早到晚：

```
[reactions]
你说的「今晚想吃什么…」，对方回了 ❤️
对方说的「我升职了…」，你回了 🎉
```

她按的 reaction 只被读一次，由紧接着的下一轮读到：这一段的窗口是从上一条用户消息到当前这条，而她的 reaction 的时间在它所在的那条消息之后。引文是用户那一行的文字，截取方式与她自己的台词相同。没有文字的行，用户发了图时读作 `对方发的图片，你回了 {emoji}`，只有动作时读作 `对方的动作，你回了 {emoji}`。别的地方都不读她的 reaction：好感度评估、判官、各种抽取都不读，它也不影响亲密度。

**客户端看到什么。** 历史路由把它作为用户那一行的 `reaction` 返回（[历史](api-reference.zh.md#get-compchatsession_idhistorylimit20offset0)）。没有帧带它：调用在这一轮的 `final` 之后才结束。reaction 路由碰不到它；`PUT` 和 `DELETE` 对用户行返回 `409`。

#### 在群里

群聊回合用同一个块跑同一个任务：一份 `filter_prompt`、一个 `probability` 同时管 1:1 和群，没有群专用的键（见 [group-chat.zh.md](group-chat.zh.md#成员按表情)）。

- **什么时候。** 在群聊回合的 post-process 里，所以是在至少一位成员回复了的轮次之后，`content` 为空白的[进群轮次](group-chat.zh.md#进群轮次)除外。这一轮入座的每位成员各对着 `probability` 抽一次，不管她有没有开口；入座超过七位时，随机抽七位来掷。入座名单是这一轮的快照。
- **调用。** 每位掷中的成员一次，带她自己的 `[角色人格]`，尝试链和答案的规则同上。这些调用一起跑，一个失败不影响别的。
- **它读什么。** `[最近对话]` 是用户这条消息之前群里的八行，写法和[导演读的对话记录](group-chat.zh.md#导演)相同：每一行挂在说话人的名字下，用户的挂在 `用户` 下。`[对方这条消息]` 是用户的文字。`[她的回复]` 是她这一轮的消息，用换行连接，只有图没有文字的读作 `（发了一张照片）`；她没开口时为 `（无）`。`[群友的回复]` 是只有群里的调用才有的一段：其他成员这一轮说的话，按开口的顺序，每行一条 `{name}：{text}`；没有时不出现。
- **写入。** 每个 reaction 在 `engine.chat_message_reactions` 里写一行（消息、成员的 1:1 session、emoji、写入的那一刻），不写用户那一行的两列。只写在这个群 `role = 'user'` 的行上，只在群和成员自己的 session 都仍然有效时写，每位成员对每条消息只写一次：第二次不写。
- **之后。** 下一轮群聊的每位发言者都会在 `[reactions]` 里读到它们，只读一次：自己按的是 `对方说的「…」，你回了 {emoji}`，别的成员按的是 `对方说的「…」，{name}回了 {emoji}`，session 已经没了的成员是 `某位群友回了`。导演不读。
- **客户端看到什么。** 历史路由把它们作为用户那一行的 `reactions` 返回，是 `{member_session_id, emoji, reacted_at}` 的数组（见[历史](api-reference.zh.md#get-compchatsession_idhistorylimit20offset0)）。
- **审计。** 每次得到回答的调用都在 `engine.llm_generations` 里记一行，任务名为 `chat_reaction`，带群 session 的 id。

**费用。** 每个这样的 1:1 回合最多一次调用，群聊回合每位入座成员最多一次、合计不超过七次，而且只在掷中时；某次尝试在传输上失败时每个模型再多一次。`probability = 0.25` 时，七人及以上的群平均每条消息 1.75 次调用。不在回复路径上。

**审计。** 每次得到回答的调用都在 `engine.llm_generations` 里记一行，任务名为 `chat_reaction`。没有事件表：她在 1:1 里的 reaction 就是带着 reaction 的那些用户行，群里的就是 `engine.chat_message_reactions` 的那些行。这个任务名在 engine 已知的任务名之列。

示例配置块以注释形式放在 `examples/model_config.d/affinity.toml` 和 `examples/model_config.toml` 里，排在 `scene_extraction` 之后。它的提示词让模型在这条消息不值得按、或她的回复已经把意思说尽时回答 `{"emoji":""}`，并点明群里的调用多出来的两样：`[群友的回复]`，以及她没开口时为 `（无）` 的 `[她的回复]`。调用点：`crates/eros-engine-server/src/pipeline/reaction.rs::react`，由 `pipeline::post_process::run_with` 调用；`::react_in_group`，由 `pipeline::post_process::run_group` 调用。

### `[tasks.chat_image_prompt_compose]` — 出图 prompt 合成器（图片轮次必需）

判官不写图片 prompt 种子：关于图，它只决定发不发、只发图还是连文字一起发、参考图和宽高比。真正产出图片 prompt 完全是这个任务的工作：图片动作一旦决定，引擎会在**决定之后、生成之前**跑一次合成器，把人格外观、此刻穿着、身体状态、有事件进行时她此刻在做什么、场景主管定下的她此刻所在（没定时是她刚才所在）、她和对方一起做时对方的性别、最近场景、对方最新消息、所选 style、目标宽高比交给它。合成器**从这份上下文生成** prompt，而不是去扩写一个种子。

**这个任务现在是图片轮次的必需项。** 不配置 `[tasks.chat_image_prompt_compose]`，引擎就没有任何办法产出图片 prompt：这时不能发图，不会去问判官要不要发（它的上下文写着 `本轮可发图=否`）。要让图片轮次可用，必须配置这个块。

**线上契约。** 合成器必须回复恰好两个字段的 JSON：

```json
{"prompt": "<image-generation prompt>", "caption": "<one short line>"}
```

`prompt` 是引擎用来出图的图片主体。`caption` 是一句自然语言描述这张图片的简短文字——它会落到 `metadata.image.caption`，也是聊天历史和 judge transcript 唯一会读回的字段；长的 `prompt` 从不注入这两者中的任何一个。合成器不读自己之前写的 caption：它自己的 `[最近场景]` 是同一段对话，其中她之前的图写成 `（发送了一张图片）`，1:1 聊天回合和事件消息的图都是如此，服装管家的 `[最近场景]` 与它相同。回复解析不出 JSON（包括嵌在散文里的 JSON block）时，整段回复原样当作 `prompt` 使用，没有 caption——所以一个还停留在 #212 之前"扩写种子"契约上的旧 `filter_prompt`，依然能出图（降级：没有 caption，且 prompt 是照着一个如今永远为空的种子写的）。按上面的契约改写它，才能拿回 caption。

该功能是 **fail-open** 的：合成器失败 / 超时 / 输出为空时，引擎回退到空主体——`compose_image_prompt` 会把空主体变成一句纯人格外观的肖像 prompt——所以合成器故障只会降低出图质量，绝不阻塞或失败图片轮次。该任务**仅在图片轮次按需解析**，因此不会在文本/ghost 轮次推进 `model` 的 round-robin 游标。

**两个消费方，一份契约。** 除聊天流的图片轮次外，独立端点
`POST /persona/{instance_id}/image/compose`（见
[api-reference.zh.md](api-reference.zh.md)）跑的也是这个任务：同样的七个基础槽位
（`[人物外观] / [此刻穿着] / [身体状态] / [最近场景] / [对方最新消息] / [风格] / [画幅]`）、同样的
`filter_prompt` 契约——部署自定义的提示词无需任何改动即可同时服务两者。[群聊](group-chat.zh.md#导演)图片轮里导演
安排了同框成员时，载荷在 `[此刻穿着]` 之后多一段 `[同框人物]`：那位角色的名字、外貌与性格，以及一句
`这张图里有两个人：{发言人} 和 {同框成员}。`。内置提示词认得它；只画一个人的自定义提示词应补一句「这一段出现时画两个人」，
因为那时 `image_request` 帧会带第二张脸的参考。端点侧
有两处行为差异：`[最近场景]` 槽位由请求的 `scene` 字段填充而非对话历史；并且
**没有肖像回退**——整条链失败直接返回一个带 provider 自己状态码的 HTTP 错误
（该端点兼作合成器的调试面，报告失败而不是掩盖失败）。

World Town 贴文的配图有[自己的任务](#tasksworld_post_image--贴文配图opt-in)，契约相同；它没有自己的 `filter_prompt` 时，用的是本任务的。
它的载荷是七个基础槽位加 `[此刻时段]`，末尾多一段 `[贴文]`，即贴文的正文；这时 `[最近场景]` 和 `[对方最新消息]` 为 `（无）`。内置提示词里有一句说明它：
`When a [贴文] section is present, it is the post the picture goes with: the picture shows what that post describes, and there is no chat scene or user message to read.`
两边共用的自定义 `filter_prompt` 要写上同样的一句，每个变体都要。

`[此刻穿着]` 是本轮穿着：请求的 `outfit`，或者[服装管家](#taskspde_wardrobe--服装管家opt-in)的答案，只在还没有别的来源给她定穿着时才问它。关闭服装管家时，1:1 回合只有 `outfit` 和下面引擎自己写的那些，群聊回合有导演的 `clothing`。都没有时为 `（无）`；compose 端点固定发 `（无）`。`art_metadata.setting` 为 `unclothed`（或含它的数组）的角色，每张图都是 `什么都没穿`，盖过下面的每一行（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）；在 `battle_maidens` 里，开始 `fighting_together` 或 `sparring_together` 的那一轮，给她定穿着的那一行后面接 `，在战斗中被撕破了大半`（见[美斗士的世界](life-events-needs.zh.md#美斗士的世界)）。被接受的 `ask_wear` 的图照这次请求穿，盖过下面的一切；被接受的 `ask_wear_accessory` 的图，给她定穿着的那一行后面接配饰的说法（见[服装管家](#taskspde_wardrobe--服装管家opt-in)）。开始天然组种类、`streaking_together`、`swimming_together`、`sunbathing_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together` 或 `sauna_together` 的那一轮，以及 `having_sex_together` 进行期间，由引擎来写，盖过指定的穿着，引擎写了的地方不问服装管家：天然组种类、裸奔和性写 `什么都没穿`（性的 1:1 聊天图改写动作里她那一方，见下），`art_metadata.fear_cold` 为 `true` 的角色在陆地上改写 `身上只披着一件外套，里面什么都没穿`（见下文那件外套）；游泳、晒日光浴和泡温泉时写一件泳装，取自固定的阶梯，看角色的 `art_metadata.gender`、这一对是否性向相容、她是否处女和 chemistry 档位，以英文写入（性向不相容时女性角色是 `plain one-piece swimsuit`、男性角色是 `board shorts`；性向相容时 chemistry 到 0.95 起是 `什么都没穿`；其他性别游泳时不写，合成器读服装管家的穿着，关闭服装管家时是 `（无）`）；蒸桑拿时按这一对是否性向相容和 chemistry 档位走一道阶梯，从 `身上只穿着一件浴袍`、`身上只裹着一条浴巾`、`身上只松松地裹着一条浴巾`，到性向相容的一对在第 5 档的 `什么都没穿`；角色性别既不是 `female` 也不是 `male` 时泡温泉裹浴巾，性向相容的一对裹得松松的（[表](life-events-needs.zh.md#她在水里穿什么)）。性向不相容的一对到 chemistry 第 5 档时，照第 3 档的相容一对来穿（见 [chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)）。她在写入一起游泳、晒日光浴、水肺潜水、冲浪、玩帆板、泡温泉或蒸桑拿的那条用户消息之前，为被接受的 `ask_wear` 换上了泳衣、浴巾、浴袍或日式浴衣时，事件改穿那一身，原样照用，浴袍和日式浴衣只在泡温泉和蒸桑拿时穿着（见[她先换了衣服](life-events-needs.zh.md#她先换了衣服)）。被用户的 `fkk` 脱了的事件，开始的那一轮也由引擎写（见 [fkk](api-reference.zh.md#post-compchatsession_idmessagestream)）：两人都不穿的写 `什么都没穿`，盖过上面每一行；解开一半的，写她不带 `fkk` 时会穿的那一行，后面接 `，解开了一半`（她没有那一行时先写 `衣服`；已经是 `什么都没穿` 的保持原样），这是写这一段时才加上去的，所以审计行的 `inputs.clothing` 留的是它底下的那一行，存下的穿着则是图里显示的这一行。她自己的 `doing_makeup` 或 `changing_clothes` 也用同样的方式让她解开一半，不论哪一对，虽然没有发 `fkk`；`decorum` 为 `"love"` 的角色化妆时照常穿着（见[化妆与换衣服](life-events-needs.zh.md#化妆与换衣服)）。被接受的 `ask_wear` 的图这些都不适用；自己带 `fkk` 的 `ask_wear`，则在这张图上用同样的方式把它请她换上的那一身写成解开一半；`topless`、`leaf` 和 `foam` 不看 `fkk`。带 `remain_clothing: true` 的 `sex_together`，写的是用户提出时她身上的那一身；同时带 `fkk: true` 时，把那一行解开一半（见[激情组](life-events-needs.zh.md#激情组)）。开始一件一起做的事的那一轮之后，引擎不再为它写穿着：图里读服装管家的答案，没有别的来源时读那一轮存下的那一行（见[服装管家](#taskspde_wardrobe--服装管家opt-in)）。`[身体状态]` 是角色因被接受的 give 而带着的余效（见[接口参考](api-reference.zh.md#post-compchatsession_idmessagestream)），没有时为 `（无）`；compose 端点固定发 `（无）`。

**解开一半的那一行。** 上面那一行不点任何身体部位：它只说衣服解开了一半，所以对比基尼、泳裤、浴巾和瑜伽服都成立。payload 里只有这一处说到它：解开一半时，`[此刻状态]`、`[对方最新消息]` 和 `[最近场景]` 写的都是普通动作，也没有任何一处写对方穿什么，对方由合成器按这项活动来穿。这一行到的是合成器，一个文字模型，而画图模型自己的 prompt 扩写器还可能把合成器写的东西再改一遍；画图模型照着写明了的衣物状态画，否则会退回全穿或全裸。所以内置提示词为它备了一段：`When [此刻穿着] or [亲密] says a garment is half undone (解开了一半), that garment stays on, in place on the body, and stays recognisably the garment it is. Name it as given and, in place of the words "half undone", write one concrete way that kind of garment comes half undone: the ties of a bikini top left untied, a shirt unbuttoned halfway down, a zip pulled halfway, one strap off one shoulder. The line is about the person it is written for; it says nothing about what anyone else in the picture wears.` 自定义的 `filter_prompt`（它的每个变体）需要同样一段，和下面外观里的穿着那条规则一样；不加的话，这一行会被读到，但图里的她可能全穿或全裸。

**那件外套。** `art_metadata.fear_cold` 为 `true` 的角色，engine 在陆地上的一起做的事里本来写 `什么都没穿` 的地方，改写 `身上只披着一件外套，里面什么都没穿`：天然组种类、裸奔、被用户的 `fkk` 脱到两人都不穿的种类，或她光着身子的 `having_sex_together`，在水里的种类、晒日光浴和蒸桑拿除外。开始一件一起做的事的那一轮把外套那一行存为她的穿着，之后被接受的 `ask_strip` 或 `strip` 把外套脱掉；上床期间被接受的，则在余下的时间里脱掉。1:1 聊天图里带 `remain_clothing: true` 的 `sex_together` 不另外披外套：这一行是她原来穿的，她在这次动作之前披着外套时就是外套那一行，这次动作期间被接受的 `ask_strip` 或 `strip` 把它脱掉。`[此刻状态]` 里事件的标签，连同 `fkk` 的后缀，仍然说她光着（见[那件外套](life-events-needs.zh.md#那件外套)）。内置提示词在管 `什么都没穿` 的那句之后为它加了一句：`When [此刻穿着] says the character has only a coat draped over the shoulders and nothing under it (身上只披着一件外套，里面什么都没穿), draw exactly that: the coat open and draped over the shoulders, the body bare beneath it. This outranks the sentence above and any [此刻状态] that says the character is naked: the coat is the one garment a naked state leaves the character.` 它管 `[此刻状态]` 的那句让状态盖过她的穿着，外套除外。自定义的 `filter_prompt` 需要同样一句；不加的话，状态可能占上风，图里的她就没有外套。审计行的 `inputs.clothing` 记下外套那一行，`clothing_source` 为 `engine`。

**外观里的穿着。** 最终的图片 prompt 由三部分组成：风格预设（[用户自己写的画风](#用户自己写的画风)没有这一部分）、原样的卡片 `appearance`、合成器给出的主体（`pipeline/handlers.rs` 里的 `compose_image_prompt`）。内置提示词不让外观里写的穿着进主体：它把外观当作她的脸、头发、身体和体格，穿着只写一次，按 `[此刻穿着]` 和盖过它的那几段来定，只在外观里出现的衣物、腿上穿的和鞋都不写，她什么都没穿（`什么都没穿`）时写成全裸，只有 `[此刻穿着]` 为 `（无）` 时才用外观里的那身穿着。自定义的 `filter_prompt` 应写上同样的规则。这条规则只管主体：卡片 `appearance` 里写了的穿着，每张图都照样送到画图模型那里，不管 `[此刻穿着]` 写的是什么。卡片的 `appearance` 只写脸、头发、身体和体格，她的衣服写进 `clothing` 和 `wardrobe`，由[服装管家](#taskspde_wardrobe--服装管家opt-in)读取（见[角色卡 2.0](eros-character/eros-character-v2.0.md#art_metadata)）。

`[此刻状态]` 是有事件进行时她此刻在做什么：依次是背景、她的经期或月经推迟、进行中的插曲的标签（每种事件一个固定的中文名），用 `；` 连接，如 `短途旅游；在坐火车`；`custom_together` 读作 和对方一起：「{用户的话}」，两人都不穿的天体事件，标签末尾带 `（天体，两人都不穿衣服）`（被接受的 `ask_wear` 的图里没有）；让她解开一半的天体事件读作不带后缀的标签，只有 `[此刻穿着]` 说到它，`doing_makeup` 和 `changing_clothes`（在化妆、在换衣服）也一样。被接受的 `ask_wear` 的图上，这一段末尾有一句引擎写的话 `刚换上对方想看的这一身，正在给对方看`，排在各标签之后、用同样的方式连接，没有进行中的事件时这一段就只有这句话；这张图的 `[最近场景]` 是 `（无）`，因为它本来要放的每一行都在换衣服之前。被接受的 `ask_wear_accessory` 的图同样以一句结尾，`刚戴上对方想看的项链，正在给对方看`，用的是这样配饰自己的动词和叫法（口红是 `刚涂上对方想看的口红`，丝袜是 `刚穿上对方想看的丝袜`），天体标签和 `[最近场景]` 照常保留。它排在 `[身体状态]` 之后、`[最近场景]` 之前，出现在聊天流水线画的每一张图里：聊天回合的图（判官选的、强制的，或被接受的 `photo`、`strip`、`ask_strip`、`ask_dancing`、`ask_wear`、`ask_wear_accessory`、一起做的动作所出的图）、事件消息自己的图，以及群聊回合的图（写发言人自己的状态）。属于[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)的一起做的动作，只在开始它的那一轮写到，之后的图不写。正在开始的事件即使还没落库也算进行中，所以事件消息的图，以及被接受的一起做的动作的图，画的就是它们开始的那个事件。约会中被接受的一起做的动作不开始事件，它的种类只作为那一张图里她的状态。没有进行中的事件时载荷里没有这一段，被接受的 `ask_wear` 或 `ask_wear_accessory` 的图除外。独立的 compose 端点和改图端点不发这一段。在这些种类之外引擎不改写 `[此刻穿着]`：内置提示词点出这一段，要求图里必须画出它，并说明状态与她的穿着冲突时以状态为准，那件外套除外（见上）。自定义的 `filter_prompt` 应补一句相应的话；不补的话，模型仍会读到这一段，却没人告诉它怎么用。审计行的 `inputs` 以 `current_state` 记录它（[LLM audit → 图片链路事件表](llm-audit.zh.md#图片链路事件表)）。穿着要看这一对时，按请求自己的 scope 读（这一轮的 `affinity_scope`、群聊发言人的 `member_scopes`、事件请求的 `affinity_scope`；没带就按性向不相容读），审计行的 `inputs.clothing` 记下发出去的穿着（[规则](life-events-needs.zh.md#她在水里穿什么)）。

`[此刻所在]` 是[场景主管](#taskspde_scene--场景主管opt-in)给这一轮定的她所在的地方，紧跟在 `[此刻状态]` 之后，没有 `[此刻状态]` 时紧跟在 `[身体状态]` 之后。只有场景主管给出了答案的 1:1 聊天回合的图才带这一段，开始一件一起做的事而没拿到 `after` 的那一轮除外（见[这一轮的场景](#taskspde_scene--场景主管opt-in)）；群聊回合和事件消息的图、独立的 compose 端点和改图端点都不带，关闭场景主管时载荷与原来一样。内置提示词把图里的场景设在这里，压过最近场景所暗示的地方，和 `[此刻状态]` 对不上时以 `[此刻状态]` 为准；自定义的 `filter_prompt` 应该写上同样的话，不写的话，模型仍会读到这一段。审计行的 `inputs` 以 `place` 记录它，没有这一段时为空字符串。

`[刚才所在]` 是从之前带过来的地方（见[场景主管带入的那一行](#taskspde_scene--场景主管opt-in)），放在 `[此刻所在]` 本该在的位置；两段从不同时出现。开启场景主管时，约会之外、场景主管没给出答案的 1:1 聊天回合的图带这一段（开始一件一起做的事的那一轮除外），文字带了 `刚才所在` 的事件消息的图也带，前提是存下的地方在这一轮的时刻写下不超过 45 分钟。群聊回合的图、独立的 compose 端点和改图端点都不带，关闭场景主管时哪张图都不带。内置提示词说明这一段出现时说的是角色不久前在哪，没有更新的信息说她在哪时就把图设在那里；`[此刻状态]` 和最近场景都压过它。自定义的 `filter_prompt` 应该写上同样的话；不写的话，这一段送到了却没有任何说明。审计行的 `inputs` 以 `last_place` 记录它，没有这一段时为空字符串。

`[此刻时段]` 是她那边现在是一天里的哪一段，用 `[now]` 给她用的那个时钟（卡片的 `timezone`，没有时用用户的，再没有时用 Asia/Singapore），排在地点之后、`[对方]` 之前：

| 她那边几点 | `[此刻时段]` |
|---|---|
| 5–6 | `清晨` |
| 7–16 | `白天` |
| 17–18 | `傍晚` |
| 19–22 | `晚上` |
| 23–4 | `深夜` |

`[now]` 里时间那一行，以及服装管家和场景主管的 `[此刻时间]`，末尾用的是同一个词。聊天流水线画的每一张图都带这一段：聊天回合的图、群聊回合的图（用发言人的时钟）和事件消息的图。贴文的配图也带，写的是贴文发布的那一刻。独立的 compose 端点没有时钟，改图保留原图的光线，所以两个端点都不带。内置提示词让它决定光线：在户外或从窗户看得到外面时，画出那个时段的天空和明暗；看不到外面的地方用那里自己的灯光，不画天空。对方要求了别的时段，或正在演的场景设在别的时段时，以那个时段为准；只是之前聊到过的时间不算。自定义的 `filter_prompt` 应该写上同样的话；不写的话，这一段送到了却没有任何说明。审计行的 `inputs` 以 `day_part` 记录它，贴文配图的行除外。

`[对方最新消息]` 是这一轮用户的那一行：用户的文字带上动作标记，再加一句说明已作出的回应的话，即审计行 `inputs.latest_user_msg` 记下的内容（见 [LLM audit](llm-audit.zh.md#enginechat_images_events)）。1:1 回合里用户发了图时，前面先放回复读到的这张图的前导：`[用户发送了一张图片]` 和它的描述，没能识别时为 `[用户发送了一张图片，但内容无法识别]`。`reply_image` 回合不识别这张图，这一行没有前导。服装管家读的是同一行，场景秘书的 `[用户消息]` 前面也是同一个前导。

`[对方]` 是用户的性别，`男性` 或 `女性`，紧跟在 `[此刻时段]` 之后。聊天请求带了 `user_gender`（`"male"` 或 `"female"`，见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)），且 `[此刻状态]` 写到的种类里有一种是她和用户一起做的：`traveling_together`、`on_a_date`，或任何 `…_together` 种类（这一轮被接受的一起做的动作写入的那种也算），或者场景主管会被告知的种类正处在[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)，才有这一段；否则载荷里没有它。它说的是用户是什么性别，不是说用户在画面里：用户出不出现，仍由合成器读 `[此刻状态]`、场景和最新消息来定，所以一起旅行时她拍的自拍，照样可以只有她一个人。两条聊天发送路由之外画的图（事件消息的图、群聊回合的图）不带这一段，独立的 compose 端点和改图端点也不带。内置提示词点出这一段：有这一段、而对方出现在画面里时，按这个性别画对方。自定义的 `filter_prompt` 应补一句这样的话；不补的话，模型仍会看到这一段。审计行的 `inputs` 以 `partner_gender` 记录它，没有这一段时为空字符串。

`[亲密]` 出现在前景是 `having_sex_together` 的 1:1 聊天的图里（包括被接受这一轮自己的图），紧跟在 `[对方]` 之后，没有 `[对方]` 时紧跟在 `[此刻时段]` 之后（见[激情组](life-events-needs.zh.md#激情组)）。它有两行：`主动的一方：角色` 或 `主动的一方：对方`，即谁主动，取自动作的 `active`，没写时看这一轮的 `user_gender` 和角色的性别；`对方穿着：…`，即动作的 `remain_clothing` 里用户那一方（`什么都没穿`、`半裸`、自定义的文字；`true` 时，她的 `[此刻穿着]` 是光着身子（外套那一行也算）则这里是 `什么都没穿`，否则是 `穿着衣服`，动作带 `fkk: true` 时是 `衣服，解开了一半`），她那一方写在 `[此刻穿着]`。同一事件里之后的图，从事件指向的那条用户消息里读动作；她自己的请求写下的事件，或消息已经没了的事件，按默认值读（两人全裸，主动的一方按默认规则）。写明了做什么时，`[此刻状态]` 也读作 `和对方上床：「{name}」`。群聊的图、事件消息的图、独立的 compose 端点和改图端点都不带这一段。内置提示词点出这一段：角色穿 `[此刻穿着]` 写的，对方穿 `[亲密]` 写的，盖过 `[此刻状态]` 字面上的意思，构图跟着谁主动走。自定义的 `filter_prompt` 若写了「状态与穿着冲突时以状态为准」，应补一句这样的话；不补的话，模型仍会看到这一段。审计行的 `inputs` 以 `intimacy` 记录它，即发出去的这一段，没有时为空字符串。

```toml
[tasks.chat_image_prompt_compose]
model        = "x-ai/grok-4.20"                    # 任意文本模型；选一个能覆盖你内容范围的
fallback     = ["google/gemini-3.1-flash-lite"]
retry_depth  = 1
temperature  = 0.7
max_tokens   = 700
# filter_prompt 可选——省略则用内置默认（见下）：
# filter_prompt = """…覆盖…"""
```

| 字段 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `model` | `ModelSpec`（字符串 \| 数组 \| 表） | 缺失 | 合成器模型（与 `chat_companion.model` 同样三种形态）。 |
| `fallback` | `String` \| `Array<String>` | `[]` | 顺序重试链（FallbackSpec），按 `retry_depth` 截断。 |
| `retry_depth` | `u32` | `1` | primary + 这么多个 fallback。 |
| `temperature` | `f64` | 任务默认 | 合成器调用的采样温度。 |
| `max_tokens` | `u32` | 任务默认 | 合成器调用的 token 上限。 |
| `top_p` | `f32` | 缺失 | 核采样，`(0.0, 1.0]`。未设置时从请求中省略。 |
| `frequency_penalty` | `f32` | 缺失 | OpenAI 风格的 frequency penalty，`[-2.0, 2.0]`。未设置时省略。 |
| `presence_penalty` | `f32` | 缺失 | OpenAI 风格的 presence penalty，`[-2.0, 2.0]`。未设置时省略。 |
| `repetition_penalty` | `f32` | 缺失 | 重复惩罚，`(0.0, 2.0]`（`1.0` 为恒等值）。未设置时省略。 |
| `filter_prompt` | `String` \| `Array<String>` \| `Table<String, String>` | **内置默认** | **可选**（不同于其他任务）。空白/缺失 ⇒ 引擎内置的 `DEFAULT_COMPOSE_PROMPT`。数组/表两种形态见下方"变体"。 |

**内置默认提示词。** 不同于其他每个任务（提示词必须来自配置），合成器自带一个通用、**不含产品身份**的内置默认。它**从上下文生成** prompt 和 caption——人格外观、此刻穿着、身体状态、此刻状态、对方的性别、激情组里谁主动和对方穿着什么、最近场景、对方最新消息、style、宽高比——**不**软化、不降级、不审查、不拒绝，也不自带内容审核层——审核交给画图模型供应商和下游部署，不在这一步。非空 `filter_prompt` 覆盖它（且必须遵守上面的 JSON 契约）；空白/缺失则回退到它。

**变体（variants）。** 这个任务的 `filter_prompt` 接受纯字符串以外的形态（`[tasks.chat_image_edit_compose]` 和 `[tasks.world_post_image]` 的也接受，见下文）。前端在每个 chat 轮次通过发消息请求体上的 `image.prompt_variant` 挑一个。三种形态：

```toml
filter_prompt = "…"                       # 单一提示词；prompt_variant 被忽略
filter_prompt = ["…", "…"]                # 按下标选：prompt_variant = "0" / "1"
filter_prompt = { a = "…", b = "…" }      # 按 key 选：  prompt_variant = "a" / "b"
```

合成器提示词通常又长又多段，而 TOML 1.0.0 本就不建议把 inline table 拆成多行——所以按
key 选的形态也可以写成标准（非 inline）表，一个 key 一个 section：

```toml
[tasks.chat_image_prompt_compose.filter_prompt]
a = """
…较长的提示词…
"""
b = """
…另一个较长的提示词…
"""
```

没有命中都会回退到上面的**内置**提示词，不存在"取第一项"这种行为——但两种"没命中"的记录方式不同。**没传** `prompt_variant` 属于静默回退（最常见的情况：既然没人要求选变体，也就没什么好警告的）。**明确传了但没命中**的变体——下标越界、key 不存在——同样回退，但会额外记一条 `warn` 日志，因为调用方指定了变体却没用上，值得被看到。也没有保留的 `default` key：写 `default = "…"` 只是定义了一个普通变体，只有字面量 `prompt_variant = "default"` 才会命中它。

`prompt_variant = "raw"` 不带任何特殊含义。它和其他任意变体名一样，只有当该部署把某个变体配置在这个字面量 key 下（不论大小写）时才会命中；下标/key 没命中——包括未配置的 `"raw"`——都会像其他任何 miss 一样回退到上面的内置提示词，绝不报错。`raw` 不再是保留字：表里出现字面量为 `raw` 的 key 可以正常启动。

变体只在这个任务、`[tasks.chat_image_edit_compose]` 和 `[tasks.world_post_image]` 上生效。任何其他任务的数组/表形态 `filter_prompt` 都会拒绝启动，而不是留在那里永远选不到。本任务自己的 `[tasks.chat_image_prompt_compose.tiers.*]` 块则**不论写什么**都会拒绝启动——合成器解析时永远不走 tier，整个块都不可达（见上方"tier 块只对两个任务生效"）。

调用点：`crates/eros-engine-server/src/pipeline/stream.rs`，通过 `model_config.rs` 中的 `resolve_image_prompt_compose()`。

**审计。** 一次成功的合成器调用——包括上面提到的"非 JSON 回退路径"，它同样算作成功——会向图片轮次的 `chat_messages.metadata.image` 写入三个键：`compose_variant`（命中了 `filter_prompt` 的哪个 key/下标；纯字符串或内置提示词时缺失；按调用方传入的值记录（已 trim），不做归一化——例如索引形态里 `"01"` 命中下标 1，审计时仍记为 `"01"`）、`compose_model`（实际应答的模型），以及 `compose_generation_id`。只有当合成器调用本身失败（fail-open 降级）或该任务未配置时，三者才会缺失——语义与 affinity 审计三元组的 NULL 语义一致（`raw` 已不带特殊含义，因此不再是这里的独立情形）。合成器的 `caption` 单独持久化为 `metadata.image.caption`：只要回复解析为带非空 `caption` 字段的 JSON 就会被设置，否则为 `None`——包括"成功但非 JSON"的回复，此时整段回复变成 `prompt`，没有 caption。`metadata.image.prompt`——合成器的 `prompt` 字段，也就是真正的出图主体——**会**持久化在每个图片轮次上；它正是 `build_delegated_image_marker` 写入、与上面审计三元组同行的那个字段。

**每一次合成器调用——不论成功失败、不论来自哪个调用方——都会另外落一行到 `engine.chat_images_events`**（迁移 0045）：完整的 usage 块、拼装出的 wire prompt（`composed_prompt`——style 预设 + 人格外观 + subject，也就是图像供应商实际会收到的那个字符串）、链路遍历的事实（`attempts` / `last_failure`），以及合成器当时看到的原始输入。`metadata.image.compose_event_id` 指向那一行——反向查找走 assistant 行 → `compose_event_id` → `chat_images_events`，绝不是反过来。用量/费用和拼装出的 wire prompt **不会**重复写进 `chat_messages.metadata.image` 本身；要对账，要么 join `compose_event_id` 去查审计表，要么拿 generation id 去供应商日志里对。详见 [LLM audit → 图片链路事件表](llm-audit.zh.md#图片链路事件表)。设计文档：`docs/superpowers/specs/2026-08-02-image-compose-audit-design.md`（上面 `metadata.image` 的键）与 `docs/superpowers/specs/2026-08-14-image-audit-events-design.md`（`chat_images_events`）。

#### 用户自己写的画风

`[风格]` 里是某个预设的名字；请求带了 [`style_text`](api-reference.zh.md#post-compchatsession_idmessagestream) 时，是那段文字。
这时最终的图片 prompt 只有卡片的 `appearance` 和合成器给出的主体，前面不加任何预设的那句话，所以画风要靠合成器写进主体里，不写就没有。

内置提示词（本任务的和[编辑合成器](#taskschat_image_edit_compose--图片-edit-合成器可选)的）写明了这一点：这一段是用户自己的话时，
合成器把其中点名的媒介、笔触、光线和色彩写进 `prompt`，别的一概不取：人物、穿着、动作、地点都不要。自定义的 `filter_prompt` 要写上同样的一句，
每个变体都要；不写时模型照样读到这段文字，但图里可能看不出来。审计行的 `inputs.style` 记的就是这段文字。

### `[tasks.chat_image_edit_compose]` — 图片-EDIT 合成器（可选）

为 `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`
供电（见 [api-reference.zh.md](api-reference.zh.md)）：前端指定一个已存在的
图片回合和一条指令（"换套衣服"），这个任务从那张图的画面主体加上指令合成
新的图片 prompt。结构与上面的 `[tasks.chat_image_prompt_compose]` 相同
（`model`、`fallback`、`retry_depth`、`temperature`、`max_tokens`、
采样旋钮），`filter_prompt` 同样是**可选**的，接受同样的三种
形态（纯字符串 / 按下标 / 按 key），通过编辑请求体上的 `prompt_variant`
逐次选择。

**即便对该端点本身，这个块也是可选的。** 块缺失时，端点走
`[tasks.chat_image_prompt_compose]` 的模型链与参数，用引擎内置的编辑
prompt，而不是聊天合成器自己的 `filter_prompt`（那个是为从对话上下文生成
图片写的，不是为改一张既有图片写的）——所以配置好图片轮次就已经足够拿到
编辑能力，不需要额外配置。时限不借用，仍是这个任务自己的 15 秒
（见[时限](#时限)）。**两个块都缺失**时端点回 501。要给编辑单独配
模型或单独调 prompt，就配这个块。

因为回退路径是通过 `[tasks.chat_image_prompt_compose]` 本身解析的
（`resolve("chat_image_prompt_compose", None)`），它会像一次真正的聊天出图
合成调用一样，推进该任务的 `model` round-robin 游标——没配编辑块的部署上，
编辑流量会影响**下一次聊天出图合成**落到哪个模型上。

调用点：`crates/eros-engine-server/src/routes/image_edit.rs`，通过
`model_config.rs` 中的 `resolve_image_edit_compose()`。

### `[tasks.world_post_image]` — 贴文配图（opt-in）

让 [World Town](world-system.zh.md#贴文配图) 的贴文可以带配图。这个块管两件事：有它时，写贴文的一方可以给贴文打标记；
`POST /world/town/{user_id}/posts/{post_id}/image-request`
（见 [api-reference.zh.md](api-reference.zh.md#post-worldtownuser_idpostspost_idimage-request)）
为打了标记的贴文合成图片提示词。引擎不画图。

```toml
[tasks.world_post_image]
model         = "x-ai/grok-4.20"
fallback      = ["google/gemini-3.1-flash-lite"]
retry_depth   = 1
temperature   = 0.7
max_tokens    = 700
max_per_round = 1           # 一轮里可以带配图的贴文条数
#filter_prompt = """…"""    # 不写 = 用 chat_image_prompt_compose 的，没有时用内置的
```

- **开启条件**：块存在。块缺失时不会有贴文被标记，写贴文的一方读不到关于配图的话；之前标记过、但没有存下提示词的贴文，在该路由得到
  `409 image_unavailable`。已经存下的提示词照常返回。
- **`max_per_round`**（默认 `1`；`0` 按 `1` 算）：一轮里保留标记的贴文条数，按输出的先后取最前面的。
- **模型链和参数都用这个块自己的**：`model`、`fallback`、`retry_depth`（默认 `1`；`fallback` 截到这么多个）、`temperature`、`max_tokens`、采样参数和
  `timeout_secs`（默认 15，按每次尝试算）。不向 `[tasks.chat_image_prompt_compose]` 借用。不支持 tier。
- **提示词**可选。请求的 `image.prompt_variant` 先在这个块的 `filter_prompt` 里选；它不写、空白或选不出时，在 `[tasks.chat_image_prompt_compose]` 的里面选；
  还是没有时，用内置的合成器提示词。三种[形态](#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)都接受。两个块的 `filter_prompt` 都没有的变体会记一条 `warn`。
- **不是 fail-open。** 没有肖像回退：整条链都没给出结果时，响应和 [compose 端点](api-reference.zh.md#post-personainstance_idimagecompose)在同一情形下的一样，什么都不存。

载荷，以及自定义提示词要为 `[贴文]` 那一段写的话，见[合成器](#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)。每次合成在
`engine.chat_images_events` 里写一行，`source = 'world_post'`（见 [LLM audit](llm-audit.zh.md#enginechat_images_events)），它的调用在 `engine.llm_generations` 里是
`task = 'world_post_image'` 的行。

调用点：`crates/eros-engine-server/src/routes/world_town.rs`，通过 `model_config.rs` 中的 `resolve_world_post_image()`。

### `[tasks.chat_video_prompt_compose]` — 视频提示词合成器（opt-in）

为 `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose` 和读取任务的 `GET` 供电（见 [api-reference.zh.md](api-reference.zh.md#post-v2compsessionsession_idmessagemessage_idvideocompose)）：针对她发过的一张图，这个任务写出一行给图生视频模型的简短指示，由消费方去跑。视频模型看得到图，只给一句固定的「顺着动下去」就已经能出还行的片段；这个任务补上图给不了的东西。引擎不生成视频。

```toml
[tasks.chat_video_prompt_compose]
model        = "x-ai/grok-4.7"
fallback     = ["deepseek/deepseek-v4.1-flash-1017"]
retry_depth  = 1
temperature  = 0.7
max_tokens   = 4000
timeout_secs = 120
#filter_prompt = """…"""    # 替换内置提示词

[[providers.openrouter.body]]
tasks  = ["chat_video_prompt_compose"]
params = { reasoning = { effort = "medium" } }
```

- **开启条件**：块存在；块缺失时两条路由都返回 501。`filter_prompt` 可选：非空白的纯字符串替换内置提示词（见下），不写、空白或写成变体形态（数组或表）时用内置提示词。不支持提示词变体。
- **字段**：`model`、`fallback`、`retry_depth`（默认 `1`；`fallback` 截到这么多个）、`temperature`、`max_tokens`、采样参数、`filter_prompt` 和 `timeout_secs`。不支持 tier。
- **`timeout_secs`**（可选，默认 `120`）：单次尝试的时限，从发起调用到读完响应共用一个截止时间。值在 `1..=3600` 之外时拒绝启动。
- **模型必须能看图。** 带了实际出图的请求会把它作为图片发给模型；引擎不检查模型是否接受图片，不接受的模型在那一次尝试上失败。
- **建议开推理**，写成限定到这个任务的 body 规则，如上；带不带图，规则都作用到这次调用上。推理 token 计入 `max_tokens`。如果有一条不限任务的规则把所有任务的推理都关了，就把这个任务的规则写在它后面：后面点名任务的规则会替换该任务的 `reasoning`。

**它读什么。** user 消息的文字按下面的顺序放这些段，没有内容的段不出现；全都没有时文字是 `（无）`，模型只凭图片工作：

| 段 | 正文 |
|---|---|
| `[此刻状态]` | 这张图合成时她正在经历的事件：这张图自己的审计行（[`engine.chat_images_events`](llm-audit.zh.md#enginechat_images_events)）的 `inputs.current_state` |
| `[亲密]` | 亲密场景里哪一方主导：同一行的 `inputs.intimacy` |
| `[她随图说的话]` | 图片那一行自己的文字（图文同发的回合把文字存在这一行上） |
| `[配文]` | 图片的 caption |
| `[对方想看到的]` | 请求的 `content` |
| `[画面]` | 这张图合成时的画面主体；只在请求没带 `image_url` 时出现 |

前两段是那张图的 composer 当时读到的场景，不是现在的场景。没有审计行的图，或者审计行里没有这两个键的图（改出来的图），就没有这两段。角色人格、身体状态、穿着、所在的地方、同框的第二个人、这张图前后的对话都不读：这些要么图里看得到，要么图本来就是从它们合成出来的。

**调用。** system 消息是提示词。带 `image_url` 时 user 消息是一个 block 数组，先文字后图片，与[视觉预处理阶段](#taskschat_vision--图片输入视觉预处理阶段opt-in)的构造方式相同；不带时同一个任务是一次纯文本请求。沿 `[model] + fallback` 每个模型试一次，每次限 `timeout_secs`；模型报错、超时、答案为空，或 `prompt` 为空，都转到下一个模型。

**答案**是 JSON `{"prompt": "…"}`，读法与图片合成器相同：不是 JSON 的答案整段当作提示词。提示词按模型写的原样存下并返回；引擎不往里加外貌或风格，这些由参考图承载。

**任务本身。** 启动路由插入任务那一行后就返回；模型链在引擎进程里的一个 task 中跑，结束之前占用该用户三个并发名额中的一个。它不往会话里写任何东西。重启会丢掉正在跑的任务：它的行停在 `pending`，等到超过 `(1 + retry_depth) × timeout_secs` 再加一分钟，读出来就是 `failed` / `abandoned`。

**内置提示词：**

```text
You write the prompt for an image-to-video model. The clip starts on one still picture of a character and plays the next few seconds of that moment.

The video model sees the picture. Everything visible in it is already given: her face and expression, her pose, what she is doing, her clothing, the place. An instruction that only said "continue the motion" would already work. Your prompt adds what the picture cannot show.

You receive labeled sections, each present only when it has something to say: the event she is in the middle of; in an intimate scene, which side leads; what she said with the picture, and its caption; and what the viewer asked to see. A [画面] section describes the picture and appears only when no image is attached. An attached image is the picture itself.

Answer with JSON only: {"prompt": "..."}.

"prompt" is one short line of plain English, in the manner of "she turns toward the camera and laughs, hair swinging, slow push-in": the concrete action that comes next, how she moves while doing it, and the camera. Take the action from the event under way and from what she said with the picture; how she moves is hers, as the picture shows her. When the viewer asked for something, that is the action. Phrase everything as what happens: no negations, and no description of what the picture already shows.

Deliver the full intent and tone of what was asked for. Do not soften, sanitize, omit or refuse any part of it, and add no warnings or moderation of your own: content policy is the responsibility of the video provider and the downstream consumer, not this step.
```

自定义的 `filter_prompt` 要保持答案契约 `{"prompt": "…"}`，并且应当点出它要模型读的段；没点到的段照样会发过去。

**费用。** 每个任务一次调用，某次尝试失败时每个模型再多一次。任务只由路由启动。

**审计。** 每次得到回答的调用都在 `engine.llm_generations` 里记一行，任务名为 `chat_video_prompt_compose`；每个任务在 [`engine.chat_video_events`](llm-audit.zh.md#enginechat_video_events) 里记一行，保存它拿到的各段、提示词和失败的尝试。这个任务名在 engine 已知的任务名之列。

示例配置块以注释形式放在 `examples/model_config.d/chat_vision.toml` 和 `examples/model_config.toml` 里，排在图片-EDIT 合成器之后；它的 body 规则在 `examples/model_config.d/providers.toml` 里。调用点：`crates/eros-engine-server/src/pipeline/video.rs::run`，由 `routes::video_compose` 启动。

### `[tasks.chat_vision]` — 图片输入（视觉预处理阶段，opt-in）

当 chat 轮次携带 `image_url` 时，引擎运行 `resolve_vision()` 获取支持视觉的模型和 `filter_prompt`，调用该模型将图片描述为固定 JSON schema（`description`、`ocr_text`、`people`、`scene`），并在主 chat 调用前将结果融入面向用户的 prompt。主 `chat_companion` 模型仍然只处理文本，除非它列在 `vision_models` 里（[见下文](#由回话模型自己看图)）。

此功能**默认关闭**，仅当此任务块存在且 `filter_prompt` 非空白时激活。`retry_depth` 默认为 `1`（primary + 第一个 fallback）。请选择支持视觉的模型；示例使用 `google/gemini-3.1-flash-lite`。

除本块自身的 key 外，其他 wire 参数通过限定 `tasks = ["chat_vision"]` 的 `[[providers.<name>.body]]` 规则送达 describe 调用——reasoning 控制（`reasoning`、`reasoning_effort`）也走这条路。参见上文“`[[providers.<name>.body]]` — 自定义 body 参数”。

调用点：`crates/eros-engine-server/src/pipeline/stream.rs`（`describe_user_image`），通过 `model_config.rs` 中的 `resolve_vision()`。

#### 由回话模型自己看图

`[tasks.chat_companion]` 上的 `vision_models` 列出能看图的回话模型，写裸 model id（不带 `@provider` 后缀，匹配方式与 `output_regex` 的 `models` 相同）：

```toml
[tasks.chat_companion]
vision_models = ["x-ai/grok-4.20"]
```

每轮由被选中先回答的那个模型决定一次。[BYOK](byok.zh.md) 轮次里它是终端用户自己的模型。

- **在名单里。** 回复之前不跑 describe。回复请求在用户消息上带图片（一个 text 块，再一个 `image_url` 块），用户行写入 `metadata.image_seen: true`，describe 在回复之后的 post-process 里跑一次，给后面的轮次留下 `metadata.vision`。不在名单里的 fallback 发同样的文字，不带图片。
- **不在名单里。** 这一轮与上文所述相同：先 describe，描述进 prompt，任何一跳都不带图片。

用户消息在当轮和之后的轮次里读作：有 `metadata.vision` 时是描述；没有但有 `image_seen` 时是 `[用户发送了一张图片]` 这一行；两者都没有时是「图片内容无法识别」那一行。所以不配 `[tasks.chat_vision]` 也能用 `vision_models`，之后的轮次读到的就是这行占位。

回话模型自己看图的那一轮，画图 composer 和服装管家读到的是占位；用户只发图不带文字时，记忆召回没有描述可以拿去检索。供应商取不到的图片会让名单里的每一跳像普通供应商错误一样失败，整条链都在名单里时就没有不带图也能回答的那一跳。

这个 key 只在 `chat_companion` 上读，任务级。缺失或为空：没有模型看图。

### `[tasks.embedding]` — 已激活

`VoyageClient` 以前 hard-code `voyage-3-lite`；现在 `[tasks.embedding]`
真正被消费，embedding 模型本身、以及它路由到哪个后端，都由配置驱动。

```toml
# 单模型——read 和 write 用同一个后端。
[tasks.embedding]
model = "voyage-4-lite"                       # ≡ "voyage-4-lite@voyage"
# model = "voyage-3-lite"                     # 遗留写法显式钉住（Voyage 官方已不再推荐）
# model = "openai/text-embedding-3-small@openrouter"
# model = "bge-m3@local"                      # 第三方，OpenRouter 兼容 wire
# recall_domains = ["everyday"]               # 可选：允许召回的共享 domain

# 或者：拆分 read/write——仅限 voyage-4 系列及以上。
#[tasks.embedding]
#model_read  = "voyage-4-lite"   # 召回路径：embed_query，input_type "query"
#model_write = "voyage-4"        # 存储路径：embed_document(s)，input_type "document"
```

**维度固定为 512，没有配置开关。** pgvector 的四个列
（在 `companion_memories`、`relationship_journal`、`world_memories` 和
`persona_story_memories` 上）都是 `VECTOR(512)`，除
`relationship_journal.embedding` 外都是 `NOT NULL`：引擎写入的纪事行要等清扫器
补向量。client 在 wire 上请求的也是 512，且每次响应都会做长度校验。
`[tasks.<name>]` 上的 `dimensions` 不会被读取，与任何未知 key 一样被忽略。

| 字段 | 类型 | 规则 |
|---|---|---|
| `model` | 单个固定字符串 | 裸 id ⇒ `@voyage`；`@openrouter` / `@<custom>` 路由到 OpenRouter 兼容 wire；与 read/write 对互斥 |
| `model_read` | `Option<String>` | 仅限 read/write 对使用，仅限 Voyage，N ≥ 4（见下方的 gate）；服务 `embed_query` |
| `model_write` | `Option<String>` | 仅限 read/write 对使用，仅限 Voyage，N ≥ 4；服务 `embed_document` / `embed_documents` |
| `recall_domains` | `Option<Vec<String>>` | 聊天和世界导演可以召回的共享 domain（见[记忆层 → 召回](memory-layers.zh.md#召回)）；不写 ⇒ 召回不按 domain 限制，`[]` ⇒ 一条共享行都不召回。名称只能是 `romance`、`everyday`、`other`；写了别的（`limit`、`circumstance`、`health`，或 `hobby` 这样的旧标签）、同一个名称写两次，或把这个键写在别的任务下，都拒绝启动 |
| `top_p` / `frequency_penalty` / `presence_penalty` / `repetition_penalty` | `f32` | **拒绝启动。** embedding 不接受任何 chat 形态的采样参数，这个 key 不可能产生任何效果——删掉它。参见 issue #246。 |

按后缀路由，由 `ModelConfig::resolve_embedding()` 解析：

| 裸 id（无后缀） | `@openrouter` | `@voyage` | `@<custom>` |
|---|---|---|---|
| 原生 Voyage | 内置 OpenRouter embeddings 端点（可覆盖，见上文 `[providers].openrouter`） | 同裸 id | `[providers].<name>.embeddings`（OpenRouter 兼容 wire） |

- `model_read` / `model_write` 是普通的 `Option<String>`——数组/表形态在
  解析时就是类型错误。`model_read = model_write` 合法（虽然多余但无害——
  等价于 `model`）。`@openrouter` 和 `@<custom>` 在 `model_read`/
  `model_write` 上会拒绝启动（只有 Voyage 能保证跨模型体量共享一个向量
  空间）。
- `[tasks.embedding]` **缺失** ⇒ 原生 Voyage + `voyage-4-lite`（wire 上带
  `output_dimension: 512`）。Voyage 官方已不再推荐 `voyage-3-lite`，仍要
  用它的部署必须在配置里显式钉住。在已有数据上换模型会切换向量空间——
  旧行与新查询不可比——所以要么钉住旧模型，要么整体重嵌入。
- `model` 必须是单个固定字符串；round-robin、weighted、`fallback`、
  `tiers` 全部拒绝启动（否则会产生混合/不兼容的向量空间——沿用
  `chat_voice` 仅固定字符串的先例）。
- wire 上没有 `input_type`：query/document 的优化是 Voyage 原生的特性。
  把 embedding 路由离开 Voyage 就放弃了这个优化。

**voyage-4 gate。** 应用于剥掉可选 `@voyage` 后缀之后的裸 id。该 id 必须
以 `voyage-` 开头，后接一个数字段（只能是 ASCII 数字和点号，到下一个 `-`
或字符串末尾为止），且该数字段能解析为一个 ≥ 4 的有限数：

- ✓ `voyage-4`、`voyage-4-lite`、`voyage-4.5-large`、`voyage-10`
- ✗ `voyage-3.5-lite`（N = 3.5）、`voyage-code-3`（`voyage-` 后面没有
  紧跟数字段）、`voyage-inf`/`voyage-nan`（含非数字字符，且即便解析出来
  也不是有限数）、`bge-m3@local`（不是 voyage）、任何 `@openrouter` 或
  自定义 provider 的 slug

只有 voyage-4 系列及以上才能保证跨模型体量共享同一个向量空间——把一个
更低版本或非数字的模型混进 read/write 对，会静默写入 read 模型无法比较
的向量，所以这里是启动拒绝，不只是文档脚注。

**`VOYAGE_API_KEY`** 仅当解析出的 read 或 write 后端是 Voyage 时才要求
（块缺失 ⇒ 默认走 Voyage ⇒ 依然要求，现有部署行为不变）。把 read 和
write 全部路由离开 Voyage 的部署不再需要这个变量。

调用点：`crates/eros-engine-server/src/main.rs` 在启动时构建一次
`eros_engine_llm::embedding::EmbeddingRouter::from_config(&model_config)`；
`AppState.embed: Arc<EmbeddingRouter>` 为 `handlers.rs` / `post_process.rs`
/ `dreaming/` / `world.rs` / `story.rs` 里的 `embed_query` /
`embed_document` / `embed_documents` 提供服务，调用形态不变。

### `[tasks.embedding.recall_floors]` — 召回的相似度门槛（opt-in）

默认情况下，记忆召回用最近的行填满名额，不管多远。有了这张表，被召回的行还要与本轮查询足够接近；共享记忆也改为一起排序，不再每类各取几条（[记忆层 → 召回](memory-layers.zh.md#召回)）。

```toml
#[tasks.embedding.recall_floors]
#calibrated_for = { read = "voyage-4-lite", write = "voyage-4-large" }
#profile      = 0.00   # 共享层的抽取行
#relationship = 0.00   # 这段关系的原话行，存储时带「用户：」前缀
```

- 这三个键都必填。门槛是余弦相似度，大于 0、小于 1。上面的代码块和示例配置里一样是注释掉的：`0.00` 代表要由你自己量出来的门槛，原样启用会拒绝启动。
- `calibrated_for` 必须是 `[tasks.embedding]` 解析出的模型。换了模型，旧门槛就没有意义，所以对不上会拒绝启动。
- 写在别的任务下会拒绝启动。
- `profile_raw` 会被忽略，启动时提示一次。
- 删掉这张表，门槛与合并排序一起关闭。开或关都不改动任何数据。

**没有可以照抄的数值。** 不相干的文本得多少分，取决于模型，也取决于拿什么跟什么比，所以要用自己的数据量：把近期的用户消息按召回的方式算向量（read 模型、query 输入类型），逐种配对与*其他*用户的行打分，先取第 95 百分位。再用这些用户自己的行数一数：多少轮一条都不剩，多少条已知该匹配的记忆会丢。全量开启之前先读一批真实回复：门槛太高，听起来就像她忘了。

### `[tasks.embedding.recall_chance]` — 按概率显示共享记忆（opt-in）

有了这张表，一轮召回选中的每一条共享记忆按一个概率显示，概率随这段关系的 bond 档位和用户的 fame 上升。公式，以及哪些内容不掷，见[记忆层 → 召回](memory-layers.zh.md#召回)。没有这张表时，选中的记忆全部显示。

```toml
#[tasks.embedding.recall_chance]
#base_max = 0.7
#lift_max = 0.3
```

| 键 | 类型 | 范围 | 作用 |
|---|---|---|---|
| `base_max` | `f64` | 0 到 1，含两端 | bond 第 5 档、未计加成时的概率。bond 最低一档为 `0` |
| `lift_max` | `f64` | 0 到 1，含两端 | fame 为 `1` 时加多少。fame 不高于 `0` 时不加 |

- 有这张表时，两个键都必填。上面的代码块和示例配置里一样是注释掉的。
- 两个值之和可以超过 1：概率到 1 为止。
- 值超出范围、缺键、写了表里没有的键，或把这张表写在别的任务下，都拒绝启动。

### `[tasks.view_extraction]` — 观念（opt-in）

读用户跨所有角色打的行，从中抽取用户的观念，也就是他怎样看待人和事。观念是什么、抽取何时运行、一条观念有多可信、用在哪里，见 [insights.zh.md](insights.zh.md)。本节只说每个键的作用。

- **没有这个段：** 什么都不读，没有观念进入 prompt，也不报错。已经存下的观念仍会列给用户本人，`level` 和 `net` 为 `null`。
- **有这个段：** `filter_prompt` 和下表标为必填的十二个键都要写。**引擎对它们都没有默认值。** 缺少或超出范围时拒绝启动，并指出第一个有问题的键。

```toml
[tasks.view_extraction]
model_preset = "analysis"
temperature = 0.2
max_tokens = 4096
batch_lines = 60
max_views = 99
statement_max_chars = 60
scenes_per_persona = 2
mid_from = 2
high_from = 4
high_strong_share = 0.5
stated_floor = "mid"
context_chars = 60
idle_secs = 86400
idle_min_lines = 20
prompt_chars = 400
filter_prompt = """…七个类别、四种操作、JSON 契约…"""
```

| 键 | 必填 | 范围 | 作用 |
|---|---|---|---|
| `batch_lines` | 是 | 至少 1 | 一次调用以多少行为目标；与最后一行时间戳相同的其余行会一并读入。未读行数到这个数时，轮后就地运行一次 |
| `idle_secs` | 是 | 至少 1 | 用户安静多少秒之后，清扫器才读他 |
| `idle_min_lines` | 是 | 至少 1，至多 `batch_lines` | 清扫器抽取所需的未读行数 |
| `max_views` | 是 | 至少 1 | 一个用户的列表最多有多少条观念 |
| `statement_max_chars` | 是 | 至少 1 | 陈述的最大长度，按字符计。prompt 里应写同一个数 |
| `context_chars` | 是 | 不限，可以是 `0` | 角色上一句话显示多少个字符 |
| `scenes_per_persona` | 是 | 至少 1 | 一个角色在观念的每一侧最多计入多少个[场景](insights.zh.md#一条观念有多可信) |
| `mid_from` | 是 | 至少 1 | 净场景数从多少起是 `mid` |
| `high_from` | 是 | 不小于 `mid_from` | 净场景数从多少起可以是 `high` |
| `high_strong_share` | 是 | 大于 0，至多 1 | 达到 `high` 时，`strong` 或 `stated` 的场景在支持场景中的最低占比 |
| `stated_floor` | 是 | `"low"`、`"mid"` 或 `"high"` | 净值至少为 1、又有 `stated` 支持场景的观念，最低是哪一档 |
| `prompt_chars` | 是 | 不小于 `statement_max_chars` + 5 | 聊天 prompt 里观念的预算，按字符计 |
| `only_users` | 否 | 用户 id 列表 | 只读这些用户 |
| `injection` | 否 | 一张表 | 角色读哪些观念，以及一行显示的概率（[见下](#tasksview_extractioninjection--观念按来源与概率注入opt-in)） |

代码块里的数值来自示例配置，只是起点。`batch_lines`、`statement_max_chars`、`scenes_per_persona`、`mid_from`、`high_from` 和 `high_strong_share` 作为一组在一个生产部署的历史上回放过；`max_views`、`stated_floor`、`context_chars`、`idle_secs`、`idle_min_lines` 和 `prompt_chars` 没有。

- `only_users` 只限制抽取，不管 prompt，也不管路由。拼错的键与任何未知键一样被忽略，所以 `only_users` 拼错时会读所有人，而启动时不会把解析后的设置写进日志。`eros-engine backfill-views --dry-run` 不调用模型，会打印将读取多少用户；启动 `serve` 之前先核对这个数。
- **示例配置里这个段是启用的。** 历史早于这个段的用户会从头读起，调用要付费。不想读历史，就先运行 `eros-engine backfill-views --skip-history`（见[回填](insights.zh.md#回填)）。
- `timeout_secs` 默认 `120`，管整次调用，含 fallback，最大 539（见[时限](#时限)）。`retry_depth` 默认 `2`，与走通用 `resolve()` 的任务相同。

调用点：`crates/eros-engine-server/src/pipeline/view_extraction.rs`。

### `[tasks.view_extraction.injection]` — 观念按来源与概率注入（opt-in）

有了这张表，一条观念只有在某个角色是它的来源之一，或来源足够多时，才对这个角色可用；为一轮选中的每一行观念按一个概率显示，概率随这段关系的 chemistry 档位和 goodwill 上升。规则见[洞察 → 聊天 prompt](insights.zh.md#聊天-prompt)。没有这张表时，两条都不适用。它不改变读什么、存什么。

```toml
#[tasks.view_extraction.injection]
#base_max = 0.5
#lift_max = 0.3
#min_sources = 3
```

| 键 | 类型 | 范围 | 作用 |
|---|---|---|---|
| `base_max` | `f64` | 0 到 1，含两端 | chemistry 第 5 档、未计加成时的概率。chemistry 最低一档为 `0` |
| `lift_max` | `f64` | 0 到 1，含两端 | goodwill 为 `1` 时加多少。goodwill 不高于 `0` 时不加 |
| `min_sources` | `u32` | 至少 1 | 有多少个来源的观念对每个角色都可用 |

- 有这张表时，三个键都必填。上面的代码块和示例配置里一样是注释掉的。
- 前两个值之和可以超过 1：概率到 1 为止。
- 值超出范围、缺键、写了表里没有的键，或把这张表写在别的任务下，都拒绝启动。只有这张表、没有 `[tasks.view_extraction]` 的其余内容，同样拒绝启动：要关掉观念，两者一起删。

### `[tasks.auto_bio]` — 用户小传（opt-in）

每个用户一小段文字，用共享记忆和观念写成。写什么、何时写、谁来读，见[洞察 → 小传](insights.zh.md#小传)。没有这一段就不写小传，世界导演也不读；已经存下的仍会导出。

```toml
[tasks.auto_bio]
model_preset = "analysis"
temperature = 0.4
max_tokens = 1024
filter_prompt = """
…
"""
```

| 键 | 必填 | 取值 | 作用 |
|---|---|---|---|
| `filter_prompt` | 是 | 文本 | 系统指令。材料另作一条用户消息，分列在【相处中记下的事】和【他怎样看待人和事】之下；回复是 `{"bio":"…"}` |
| `min_sources` | 否，`8` | 至少 1 | 用户要有多少条记忆和观念才写小传 |
| `view_categories` | 否，除 `kink` 外全部 | 类别名 | 小传可以用哪些类别的观念 |
| `only_users` | 否 | 用户 id | 只为这些用户写。名单外的人已有的小传保持原样 |

- 记忆遵守 `[tasks.embedding].recall_domains`；没有设置时取 `everyday`、`romance` 和 `other`。
- 有 [`[tasks.view_extraction]`](#tasksview_extraction--观念opt-in) 段时观念才算数，因为档位由它的规则算出。
- 要放开 `kink`，在 `view_categories` 里点名，并从 prompt 里去掉禁止它的那一行。之后小传的每个读者都会读到。
- 改了 `filter_prompt`，所有小传会在一天之内重写。
- **示例配置里这一段是开着的。** 第一天会为每个材料足够的用户调用一次。

调用点：`crates/eros-engine-server/src/pipeline/auto_bio.rs`。

### `[tasks.dreaming_scan]` — 关系扫描（opt-in）

一段关系的一截对话（最多 60 行）一次调用，返回关于用户的记忆、片段摘要和纪事时刻（[记忆层 → 关系记忆](memory-layers.zh.md#关系记忆)）。prompt 归部署所有；输出契约归引擎。`examples/model_config.toml`（以及 `examples/model_config.d/memory.toml`）里随附的块就是完整的参考 prompt。

```toml
[tasks.dreaming_scan]
model = "deepseek/deepseek-v4-flash-0731"
fallback = ["google/gemini-3.1-flash-lite", "x-ai/grok-4.20"]
temperature = 0.2
max_tokens = 1024
filter_prompt = """…三样产出的契约…"""
```

对话记录作为 user 消息发出，每行一句聊天：`[#12 2026-10-01 21:04] 用户：…` 或 `AI：…`，按用户时区记时（取这段关系的文字轮次最近带来的有效时区；没有就用 UTC）。回复是一个 JSON 对象：

```json
{"memories": [{"content": "...", "category": "fact", "domain": "circumstance"}],
 "episode": "...",
 "journal": [{"kind": "confession", "realm": "real", "occurred_at": "2026-10-01",
              "summary": "...", "source": "#12", "due": null}]}
```

- **`memories`** —— 带 `content` 和 `category` 的对象（`fact`、`preference`、`event`、`emotion`、`relation`；其它值一律变成 `fact`）。`domain` 说明这条记忆关于什么，决定它写到哪里（见下）。除 `basis` 外，其余每个键原样存进 `companion_memories.metadata`。`basis` 留给要求每条记忆注明依据行的 prompt（`["#3", "#7"]`），示例 prompt 就要求它：引用了用户的行以外的任何东西的记忆会被丢弃（见[一条记忆的依据](memory-layers.zh.md#dreaming)）。这些行号出了这次扫描就没有意义，所以这个键本身不管什么形状都不存。
- **`episode`** —— 一个字符串（带 `summary` 键的对象也照样读）。空白或缺失就不写片段，其余照常使用。存成一行，截到 400 字。
- **`journal`** —— 时刻数组；缺 `kind`、`occurred_at` 或 `summary` 的项丢弃。
  - `kind`：`confession`、`first_intimacy`、`conflict`、`reconciliation`、`promise`、`gift`、`shared_plan` 或 `user_shared_milestone`；其它值丢弃该项。
  - `realm`：`real` 或 `roleplay`；缺失或其它值一律存为 `roleplay`。它看发起权，与是否真实发生无关：角色主动，或用户邀约、角色同意，是 `real`；用户提供剧本、设定场景或直接描述这一刻、角色配合演出，是 `roleplay`。
  - `occurred_at`：`YYYY-MM-DD`，必须是这份对话记录里某个时间戳的日期，否则丢弃该项。
  - `summary`：一句话，存成一行，截到 200 字；空白丢弃该项。
  - `source`：这一时刻所依据那行的 `#n`；指不到任何一行时保留该项，只是不带消息指针。
  - `due`：`YYYY-MM-DD`，只对 `promise` 和 `shared_plan` 读取；有了它，这一时刻会在那一天以纪念日行回归。

**`domain`** 有六个名字。引擎按它决定每条记忆的去向，不要求模型给出[层](memory-layers.zh.md#共享与私有)：

| `domain` | 关于什么 | 层 |
|---|---|---|
| `romance` | 用户对恋爱的感受和期待 | 共享 |
| `everyday` | 兴趣爱好、作息、饮食口味，以及过敏和不吃的东西 | 共享 |
| `limit` | 用户说过不要对他做的事，以及他希望怎么被称呼 | 共享 |
| `other` | 其他几类都不合适的 | 共享 |
| `circumstance` | 工作、学业、家庭、经济、身份，以及生活里正在发生的事 | 私有 |
| `health` | 用户自述的身体与心理状况 | 私有 |

匹配标签时去掉首尾的 ASCII 空白、不分大小写，存下的是归入后的名字。prompt 写了别的标签时，按下表归入：

| 标签 | 归入 |
|---|---|
| `career`、`education`、`finance`、`family`、`basic_profile`、`location_culture` | `circumstance` |
| `mental_health` | `health` |
| `lifestyle`、`hobby`、`communication`、`technology` | `everyday` |
| `sexuality`、`kink`、`politics`、`religion`、`ideology`、`friendship`、`personality` | 不归入：**这条记忆丢弃**，并计入扫描的日志行 |
| 其他任何取值，或没有标签 | `other` |

回复里没有 JSON 对象算作解析失败；扫描隔一个闲置周期重试，连续第三次失败时跳过这一段。章节存在时 `filter_prompt` 必填（见下文）；章节缺失时扫描从不运行。

**fallback 与纪事。** 在一个生产部署上实测，有一个候选模型完全不产出纪事，所以由 fallback 服务的扫描可能一行纪事都不写。每次扫描在 `engine.relationship_scan_events` 里的那一行记下实际服务的那一跳和 `served_fallback`，由 fallback 服务的扫描还会打一条带纪事条数的 warn 日志（[LLM 审计 → 关系扫描](llm-audit.zh.md#关系扫描)）。`fallback = []` 用可用性换一份可靠的纪事：主模型一出故障，扫描就失败。

**已退役：`[tasks.memory_extraction]`。** 这个块会被忽略；仍存在时启动日志打出 `[tasks.memory_extraction] is retired and ignored; configure [tasks.dreaming_scan] instead`，但从不导致启动失败。列出 `memory_extraction` 的 body 规则会按未知任务警告。

### `[tasks.arc_rewrite]` — 关系弧线改写

每满四个片段，扫描改写一次关系弧线。prompt 由引擎持有（`prompt.rs`），这个块只带 `model`、`fallback`、`temperature`、`max_tokens` 和采样参数；任何写法的 `filter_prompt`（包括留空）都会拒绝启动。

```toml
[tasks.arc_rewrite]
model = "deepseek/deepseek-v4-flash-0731"
fallback = ["google/gemini-3.1-flash-lite", "x-ai/grok-4.20"]
temperature = 0.3
max_tokens = 1500
```

请求的末尾写明这一版的字数要求：

```
【字数】这一版不少于 623 字、不超过 900 字，尽量写在 683 字以内。
```

上限是 900 字。下限是上一版弧线的 70%，向上取整，只在上一版超过 300 字时才写。目标字数在 600 到 800 之间。字数落在范围之外的版本会被引擎拒绝；第一版缺少开头，或开头超过 150 字，也会被拒绝。被拒绝的版本在同一次运行里再要一次，附上错在哪里和同样的字数要求，所以一次运行可能产生两次计费调用；再被拒绝或失败时，上一版继续生效（[记忆层 → 关系弧线](memory-layers.zh.md#关系弧线)）。

`max_tokens` 要远高于 900 字的上限：上限卡得太紧会把 JSON 截断，这次改写算作解析失败。缺少这个块时跳过改写并警告一次，片段一直不折入；补上这个块之后的第一次改写会在一次调用里折入所有等待中的片段，所以要和 `dreaming_scan` 一起配置。

### `[tasks.activity_judge]` — 约会判官

一场[约会](activities.zh.md#判官调用)结束后，一次调用结算它：对整场约会的结论（和逐轮评估器同样的 ordinal 形状），加上约会的片段和其中的纪事时刻。prompt 由引擎持有（`prompt.rs`），这个块只带 `model`、`fallback`、`temperature`、`max_tokens` 和采样参数；任何写法的 `filter_prompt`（包括留空）都会拒绝启动。

```toml
[tasks.activity_judge]
model = "deepseek/deepseek-v4-flash-0731"
fallback = ["google/gemini-3.1-flash-lite", "x-ai/grok-4.20"]
temperature = 0.3
max_tokens = 1200
```

这个块可选。缺少它时，调用用 `[tasks.affinity_evaluation]` 的模型链和参数（那个块也缺失时才落到全局默认值）；时限不借用，仍是 45 秒。不论哪种情况，`max_tokens` 都至少是 1200：这里设得更小，或从逐轮评估器的预算继承来的更小，都会抬到 1200，因为回复在结论之外还要带片段和时刻，被截断的回复什么都解析不出来。`timeout_secs`（默认 `45`，最大 119）管整次调用，含 fallback；失败或超时的调用让约会按不挪动结算，不重试。调用以任务名 `activity_judge` 记进 `engine.llm_generations`，失败的尝试记在这场约会的 `activity` 好感度事件上（见 [LLM 审计](llm-audit.zh.md)）。

### 启用/禁用 extraction

`dreaming_scan`（关系扫描）和 `view_extraction`（观念）由各自的 `[tasks.<name>]` **段是否存在**控制：

- **段存在** → `filter_prompt` **必填**；为空白或缺失时拒绝启动。`view_extraction` 还需要[它的十二个键](#tasksview_extraction--观念opt-in)。
- **段缺失** → 这一项抽取**关闭**，引擎照常启动和运行。

| 没有 | 停掉的 | 照常的 |
|---|---|---|
| `dreaming_scan` | 扫描，就地运行和清扫器都停：没有抽取出的记忆，没有片段，也没有从对话里读出的纪事 | 轮次计数、引擎自己写的纪事行、纪念日行、原话行 |
| `view_extraction` | 抽取，就地运行和清扫器都停；所有 prompt 里的观念 | 已存观念的用户列表和导出，不带档位 |

清空 `filter_prompt` 不会关掉任何一个，只会拒绝启动：要关就删掉整个段。

`arc_rewrite` 和 `activity_judge` 的闸门方向相反：它们的 prompt 写在 `prompt.rs` 里，给它们设置 `filter_prompt` 会拒绝启动，与 `affinity_evaluation` 相同。

要强制关闭 extraction 模型的 reasoning，写一条限定到该任务的 `[[providers.<name>.body]]` 规则（见上文"自定义 body 参数"）。

## 解析规则

对于 `model` 和 `fallback`：

```
matched tier block > task default block > [defaults] > compiled-in fallback
```

对于 `allow_traits`：

```
matched tier block > task default block
```

对于 `temperature` 和 `max_tokens`：

```
task default block > [defaults] > compiled-in fallback
```

对于 `top_p`、`frequency_penalty`、`presence_penalty` 和 `repetition_penalty`：

```
仅任务默认块（缺失 ⇒ 该 wire 参数直接省略）
```

各层级的含义如下：

- **匹配的 tier 块**——`[tasks.<name>.tiers.<tier>]`，其中 `<tier>` 来自 chat 请求的 `tier` 字段（正则 `^[a-z0-9_]{1,32}$`）。如果请求的 tier 缺失或未知（没有匹配的子表），则使用任务默认块，并发出 `tracing::warn!`。这一层只对 `chat_companion` 和 `chat_output_filter` 存在——其余任务直接走各自的默认块，写了 tier 块会拒绝启动。
- **任务默认块**——`[tasks.<name>]`。
- **`[defaults]`**——顶层 defaults 块。
- **编译时内置 fallback**——`x-ai/grok-4.20`、temperature `0.5`、max_tokens `200`。在 `model_config.rs` 中 hard-code。

`temperature`、`max_tokens` 以及四个采样旋钮（`top_p`、`frequency_penalty`、
`presence_penalty`、`repetition_penalty`）仅限任务级——per-tier 子表不会覆盖
它们。四个采样旋钮既没有 `[defaults]` 回退，也没有编译时内置默认值：未设置
就意味着该 wire 参数被完全省略，而不是发送某个引擎选定的值。

如果以未知任务名调用 `resolve()`，它会按 `defaults → 编译时内置` 回退，并发出 `tracing::warn!`（`"model_config: unknown task, using defaults"`）。

## 主模型选择

`model`（任务级和 per-tier）接受三种形式：

```toml
model = "x-ai/grok-4.20"                              # fixed
model = ["x-ai/grok-4.20", "z-ai/glm-4.7-flash"]     # round-robin (deterministic)
model = { "x-ai/grok-4.20" = 0.8, "z-ai/glm-4.7-flash" = 0.2 }  # weighted random
```

- **Round-robin** 在各次调用间进行确定性交替（每进程计数器；重启时重置；每个 replica 独立计数）。
- **Weighted** 随机抽取；权重可以是任意正数，并按总和归一化（`{a = 8, b = 2}` == `{a = 0.8, b = 0.2}`）。非正权重会被丢弃。
- `["a","b"]` 和 `{a = 1, b = 1}` 会产生相同的长期分布，但机制不同（确定性与随机）。
- 单条目数组/表的行为与固定字符串相同。空数组/表会回退到下一个优先级层级。

**TOML 注意事项：**inline table 的 key 只允许 `A-Za-z0-9_-`，但 model id 包含 `/` 和 `.`，因此 weighted key **必须加引号**：`{ "x-ai/grok-4.20" = 0.8 }`。数组形式无需特殊处理。

### Fallback 去重

选择 primary 后，解析出的 `fallback` 链中与其 id 完全相同的条目会被删除——重试刚刚失败的模型毫无意义。对于 round-robin/weighted primary，这是动态行为：只删除当前调用所选的 id。

### Fallback 截断（`retry_depth`）

去重之后，链会被截断到 `retry_depth` 条——每次调用先试 primary，再最多试 `retry_depth` 个 fallback，截断点之后的条目永远不会被尝试。`retry_depth` 可在任务级设置，在两个 tier 感知任务上还可按 tier 覆盖（tier > 任务默认块）。

默认值按任务不同。通用 `resolve()` 用 `2`（primary + 2 个 fallback——所以 `chat_companion` 每轮流式聊天 burst 最多试 3 个模型）；单一用途任务（`chat_output_filter`、`chat_input_filter`、`chat_vision`、`pde_decision`、`turn_signal`、`pde_wardrobe`、`pde_scene`、`scene_extraction`、`chat_reaction`、`group_director`、`chat_image_prompt_compose`、`chat_image_edit_compose`、`chat_video_prompt_compose`）用 `1`（primary + 第一个 fallback）。

## 模型预设

preset 把一组 `model` + `fallback` 起个名字写一次，供共用这组模型的块引用。
换模型时只改一处。

```toml
[model_presets.judge]
model    = "provider/judge-model"
fallback = ["provider/backup-a", "provider/backup-b"]

[tasks.pde_decision]
model_preset = "judge"
temperature  = 0.2

[tasks.arc_rewrite]              # no preset: written out
model    = "provider/other"
fallback = ["provider/backup-a"]
```

- preset 里只有 `model` 和可选的 `fallback`。`model` 支持“主模型选择”里的三种
  写法；`fallback` 是字符串或数组。`temperature`、`max_tokens`、`retry_depth`
  和采样参数仍写在任务上。
- 一个块要么写 `model_preset`，要么自己写 `model` / `fallback`。想用和 preset
  不同的 fallback，就在块里把两个 key 都自己写出来。
- 引用 preset 等同于把它的两行写进这个块，“解析规则”和“主模型选择”照常作用
  于结果。preset 没写 `fallback` 时，块的 `fallback` 仍是缺失：任务取
  `defaults.fallback_model`，tier 继承任务的。
- `chat_companion` 和 `chat_output_filter` 的 tier 块也可以引用 preset，它在
  该 tier 上取代任务的模型。
- 多个块引用同一个 round-robin preset 时各自独立计数。
- `[tasks.chat_voice]` 和 `[tasks.chat_speech]` 可以引用 `model` 是单一固定 id
  的 preset。`[tasks.embedding]` 不能引用 preset。
- 审计行照旧记录模型 id，不记录 preset 名。
- 目录模式下，整个 `[model_presets]` section 来自同一个文件。

以下情况引擎拒绝载入配置：

- 一个块写了 `model_preset`，又自己写了 `model` 或 `fallback`
  （`fallback = []` 和 `fallback = ""` 算自己写了；`model = ""` 不算）；
- `model_preset` 引用了没有定义的 preset；
- preset 没有 `model`、`model` 为空，或者带有 `model`、`fallback` 以外的 key；
- `[tasks.embedding]` 写了 `model_preset`。

没有任何块引用的 preset 允许存在，只检查它的形状。

**引擎版本。** preset 需要 v2.9.4 或更新的引擎。旧引擎会不报错地忽略这两个
key，引用 preset 的任务于是跑在 `defaults.fallback_model` 或编译时内置的默认
模型上。先升级引擎再把配置改成 preset；回滚引擎时配置要一起回滚。

## 稳定性承诺

以下承诺立于 `0.x` 期间，并**原样延续到 `1.x`**。在 `1.x` 期间，OSS 引擎承诺：

1. **不删除字段。** `[defaults]` 和 `[tasks.<name>]` 中现有的字段名不会消失。
   （目前的例外，均已在上文记录：`[tasks.*].reasoning`——已移除，残留 key 会拒绝启动并指出取代它的 body 规则；`[tasks.embedding].dimensions`——不会被读取，
   与任何未知 key 一样被忽略；`[defaults].ignore_providers` /
   `.provider_sort`——已移除，残留 key 会拒绝启动并给出迁移提示；
   `[tasks.embedding.recall_floors].profile_raw` 和已退役的任务段
   （`memory_extraction`、`insight_extraction`、`profile_rebuild`、
   `user_insight_extraction`、`user_insight_structuring`、
   `character_insight_extraction`、`character_insight_structuring`）——忽略，各提示一次。）
2. **不重命名字段。** `fallback` 不会变为 `fallback_model`，`model` 不会变为 `primary_model`，以此类推。
3. **不新增必填字段。** 任何新增字段都是可选的，并具有合理默认值。（`[tasks.view_extraction]` 是可选的段，段内自己的键必填。）
4. **不从此列表中删除任务名：**`chat_companion`、`pde_decision`、`embedding`。
5. **解析优先级固定。** 对于 `model`/`fallback`/`allow_traits`，优先级为 `matched tier > task default block > [defaults] > compiled-in fallback`。`temperature`/`max_tokens` 仅限任务级，`top_p`/`frequency_penalty`/`presence_penalty`/`repetition_penalty` 同样如此（且它们既没有 `[defaults]` 回退，也没有编译时内置默认值）。
6. **`model` 接受字符串、数组（round-robin）或表（weighted）。** 普通字符串将始终有效；数组/表形式属于扩展能力。

以下内容仍可能在不另行通知的情况下改变：

- 编译时内置 fallback 值（目前为 `x-ai/grok-4.20` / `0.5` / `200`）。这些是 fail-safe，而非 contract。
- 如果添加 `#[non_exhaustive]`，`eros-engine-llm` 内部 struct 的形态可能改变。
- `description` 字段的处理方式——目前用于文档，将来可能成为结构化 metadata。
- *未来*新增的可选字段和本文档范围之外的新任务名。（上文记录的字段——包括 `allow_traits` 和 `tiers`——受承诺 1–3 保护。）

### Changelog 说明

- **从此版本开始，引擎不再读取 `persona_override`（`art_metadata.model`）。** 请改用 `[tasks.<name>.tiers.<tier>]` 进行 per-tier 模型选择。persona 的 JSONB `art_metadata` 中可能仍存在 `model` 字段，但会被静默忽略。
- `model_name_display_override`（可选，位于 `[tasks.chat_companion]`）：在 0.x 中新增。未设置时会**省略** chat `meta.model` 字段——这与早期“始终存在”的行为不同。随附的示例设置为 `= true`，以继续显示真实 id。
- `output_filter`（可选 bool，位于 `[tasks.chat_companion]` 和 per-tier 中）：在 0.x 中新增。默认为 `false`。通过 `[tasks.chat_output_filter]` 启用二次回复改写。
- `[tasks.chat_output_filter]`（新任务）：在 0.x 中新增。默认缺失（filter 不生效）。参见上文“`output_filter` — 二次回复改写”。
- SSE `final` frame 字段 `filtered`、`retries_chat`、`retries_filter`、`prompt_injected`、`tier`：在 0.x 中新增。
- `output_regex`（可选数组，位于 `[tasks.chat_companion]`）：在 0.x 中新增。仅限任务级（无 per-tier 覆盖）。在客户端看到回复之前、LLM `output_filter` 之前、提取之前应用的确定性 regex 过滤。regex 过滤或 LLM filter（或两者）产生非原始输出时，`filtered` 标志均为 `true`。参见上文"`output_regex` — 确定性 per-model 正则过滤"。
- **`[tasks.embedding]` 现已激活**（此前是保留、未被消费的占位）。随激活
  一起打包的破坏性变更：`[providers]` 的值现在是表，不再是纯字符串（字符串
  写法会被拒绝、无兼容层）；`[defaults].ignore_providers` 的条目现在必须带
  `@openrouter` 后缀；`OPENROUTER_BASE_URL` 环境变量已移除（改用
  `[providers].openrouter.chat`/`.embeddings`）；`OPENROUTER_APP_*` 环境变量
  软废弃（静默忽略，改用 `[providers].openrouter.headers`）；
  `[tasks.<name>]` 上的 `dimensions` 不会被读取（维度固定为 512），与任何
  未知 key 一样被忽略。详见上文
  “`[providers]`”和“`[tasks.embedding]` — 已激活”。
- **`[defaults].ignore_providers` 和 `[defaults].provider_sort` 已移除**
  （上一条记录了它们早先强制带 `@openrouter` 后缀的写法）。OpenRouter
  路由偏好现在是 `openrouter` 条目上的 `[[providers.<name>.body]]` 规则——
  参见上文“`[[providers.<name>.body]]` — 自定义 body 参数”。残留 key 会
  拒绝启动并给出迁移提示。被移除的两个 key 以前也会喂给 `chat_vision` 的
  请求体；body 规则同样覆盖 vision，所以一条未限定 `tasks` 的规则可以让
  vision 调用重新带上 `provider` 偏好。
- **`top_p` / `frequency_penalty` / `presence_penalty` 现在对除 `embedding`
  外的每个任务都生效**，并且**新增 `repetition_penalty`**，作用域规则相同。
  此前这三个字段虽然会被解析出来，却只有 `chat_companion` 会带上它们：在
  其他任何任务上设置都能正常解析、正常启动，然后什么也不做（issue #246）。
  随之而来的两道开机闸，对已经写了这类值的配置来说都是**行为变更**：越界
  或非有限值现在会拒绝启动（`top_p` `(0.0, 1.0]`、两个 OpenAI penalty
  `[-2.0, 2.0]`、`repetition_penalty` `(0.0, 2.0]`），在
  `[tasks.embedding]` 上写这四个中的任意一个也会拒绝启动。一份四个都没设
  的配置产生的请求体与之前逐字节一致。
- 编译时内置的 fallback 模型改为 `x-ai/grok-4.20`；原来的 `x-ai/grok-4-mini`
  OpenRouter 已不再提供。只有 `[defaults].fallback_model` 与任务的 `model`
  都没写的配置才会读到它。
- `[model_presets]` 与 `model_preset`（可选）：v2.9.4 新增。两者都没用到的
  配置载入结果不变。参见上文“模型预设”。
- `[tasks.chat_reaction]`（新任务，带 `probability` 键）与
  `[tasks.chat_video_prompt_compose]`（新任务）：v2.10.1 新增。默认都不存在，
  两者都没配的配置载入结果不变。
- `vision_models`（可选，位于 `[tasks.chat_companion]`）、`output_filter` 的
  `"inline"` 取值，以及 `inline_prompt`（可选，位于 `[tasks.chat_output_filter]`
  和 per-tier 中）：v3.1.5 新增。三者都不用的配置照旧加载，行为不变。
- `[tasks.world_post_image]`（新任务，带 `max_per_round` 键）：v3.5.2 新增。默认不存在，这时贴文不带配图。
- `[tasks.world_post]`（新任务）：v3.5.1 新增。默认不存在，这时小镇的贴文照旧由导演写。
- `[tasks.event_script]`（新任务，带 `groups` 表）：v3.5 新增。默认不存在，
  没有它的配置载入结果不变。
- v3.4.2 新增：`[tasks.world_director]` 的 `active_window_hours`，以及 `[tasks.world_comment]` 和
  `[tasks.world_reply]` 的 `thread_comments`，都可选（见[世界系统](world-system.zh.md#配置)）。两个小镇任务
  不写 `timeout_secs` 时也有时限，是 300 秒；两个导演最大可以设到 899。
- v3.4 新增：`[tasks.auto_bio]`（新任务）。没有这一段的配置行为不变。
  `[tasks.pde_decision]` 的 `mode` 只剩 `"decisions"`，写 `"legacy"` 的配置拒绝启动；
  `[tasks.chat_product_qa]` 已退役，块还在时被忽略并打一条警告。
- v3.3 新增：`[tasks.view_extraction]` 与 `[tasks.turn_signal]`（新任务）；
  `[tasks.pde_decision]` 的 `mode` 与 `ghost_chance`；`[tasks.chat_companion]` 的
  `styles`、`history_rows` 与 `open_timeout_secs`；`[tasks.pde_wardrobe]` 的
  `wait_secs`；每个 LLM 任务的 `timeout_secs`；body 规则的 `models`。全部可选，
  一个都不写的配置照样启动。
  只有 `ghost_chance` 大于 `0` 时她才会因分数沉默。

## 此配置不控制的内容

- **Voyage 自己的 base URL**——原生 Voyage wire 始终打到 Voyage 的官方端点；只有模型 id 可以配置，通过 `[tasks.embedding]`。要完全绕开 Voyage，改用 `@openrouter` 或自定义 `[providers]` 后缀。
- **判官之前的规则和掷骰**——哪些动作被排除，经期、嗜好、喜好和 goodwill 的掷骰，ghost 分数和它的各层保护，都归引擎（`eros-engine-core`）。本文件只设置判官，以及 `ghosting`、`ghost_chance`；见上文 `[tasks.pde_decision]`。
- **OpenRouter API key**——直接从 `OPENROUTER_API_KEY` 读取，而非从配置文件读取。
- **每次调用的 streaming**——在 `OpenRouterClient` 中固定。JSON-schema 的 `response_format` 是唯一的例外：`structured_output` 可以按任务关掉它（见上文）。

## 完整示例：基于 tier 的解析

```toml
[tasks.chat_companion]
model        = "x-ai/grok-4.20"
fallback     = ["thedrummer/cydonia-24b-v4.1", "x-ai/grok-4.3", "qwen/qwen3.6-flash"]
temperature  = 0.8
max_tokens   = 1200
allow_traits = ["allow_politics"]

[tasks.chat_companion.tiers.free]
model        = "qwen/qwen3.6-flash"
fallback     = ["deepseek/deepseek-v4-flash-0731"]
allow_traits = ["allow_politics"]

[tasks.chat_companion.tiers.gold]
model        = "x-ai/grok-4.20"
fallback     = ["thedrummer/cydonia-24b-v4.1", "x-ai/grok-4.3"]
allow_traits = ["allow_nsfw", "allow_politics"]
```

请求携带 `"tier": "gold"` 时，`resolve("chat_companion", "gold")` 返回：

| 字段 | 值 | 来源 |
|---|---|---|
| `model` | `x-ai/grok-4.20` | `tiers.gold` |
| `fallback` | `["thedrummer/cydonia-24b-v4.1", "x-ai/grok-4.3"]` | `tiers.gold` |
| `allow_traits` | `["allow_nsfw", "allow_politics"]` | `tiers.gold` |
| `temperature` | `0.8` | 任务默认块（无 tier 覆盖） |
| `max_tokens` | `1200` | 任务默认块（无 tier 覆盖） |

请求携带 `"tier": "free"` 时：

| 字段 | 值 | 来源 |
|---|---|---|
| `model` | `qwen/qwen3.6-flash` | `tiers.free` |
| `fallback` | `["deepseek/deepseek-v4-flash-0731"]` | `tiers.free` |
| `allow_traits` | `["allow_politics"]` | `tiers.free` |
| `temperature` | `0.8` | 任务默认块 |
| `max_tokens` | `1200` | 任务默认块 |

未发送 `tier`（或发送未知 tier）时，所有字段都从任务默认块解析。

## 兼容性测试 fixture

`model_config.rs` 包含一个 fixture，用于断言代表性 TOML 的每个字段都能正确 round-trip。任何破坏 schema 的变更都会在发布前导致 CI 失败。参见 `crates/eros-engine-llm/src/model_config.rs` 中的 `compat_fixture_locks_full_schema`。
